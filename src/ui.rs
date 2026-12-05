//! Отрисовка кадра.

use crate::app::{App, Repeat};
use crate::art::{Art, Content};
use crate::term::{fit, width, Colors};

type Rgb = (u8, u8, u8);
const ACCENT: Rgb = (129, 199, 245);
const PLAYING: Rgb = (138, 226, 160);
const DIM: Rgb = (125, 130, 145);
const SELECT_BG: Rgb = (52, 60, 84);
const RESET: &str = "\x1b[0m";
const BOLD: &str = "\x1b[1m";

pub struct Layout {
    pub w: usize,
    pub h: usize,
    pub list_y: usize,
    pub list_h: usize,
    pub list_w: usize,
    /// Ширина правой панели, 0 — не помещается.
    pub side_w: usize,
    pub slider_y: usize,
}

const TIME_W: usize = 9;

impl Layout {
    pub fn new(w: usize, h: usize) -> Self {
        let list_h = h.saturating_sub(6);
        let side_w = if w >= 70 && list_h >= 10 { (w * 2 / 5).min(60) } else { 0 };
        let list_w = if side_w > 0 { w - side_w - 1 } else { w };
        Layout { w, h, list_y: 3, list_h, list_w, side_w, slider_y: h.saturating_sub(2) }
    }

    /// Сколько колонок и строк можно отдать обложке.
    pub fn art_area(&self) -> (usize, usize) {
        if self.side_w == 0 {
            return (0, 0);
        }
        (self.side_w - 2, self.list_h.saturating_sub(4))
    }

    fn slider_w(&self) -> usize {
        self.w.saturating_sub(2 * TIME_W + 2)
    }

    pub fn slider_fraction(&self, x: usize) -> Option<f64> {
        let (start, w) = (TIME_W + 1, self.slider_w());
        (w > 1 && x >= start && x < start + w).then(|| (x - start) as f64 / (w - 1) as f64)
    }
}

pub fn time(secs: f64) -> String {
    let s = secs.max(0.0) as u64;
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
    } else {
        format!("{}:{:02}", s / 60, s % 60)
    }
}

fn center(s: &str, w: usize) -> String {
    let pad = w.saturating_sub(width(s)) / 2;
    fit(&format!("{}{s}", " ".repeat(pad)), w)
}

fn list_row(app: &App, c: Colors, row: usize, w: usize) -> String {
    let n = app.offset + row;
    let Some(&i) = app.view.get(n) else {
        let hint = if row == 1 && app.view.is_empty() { "  Ничего не найдено" } else { "" };
        return format!("{}{}{RESET}", c.fg(DIM), fit(hint, w));
    };
    let t = &app.tracks[i];
    let playing = app.current == Some(i) && app.player.active();
    let mark = if !playing { "  " } else if app.player.paused { "‖ " } else { "▶ " };
    let dur = if t.meta.duration > 0.0 { time(t.meta.duration) } else { String::new() };
    let name_w = w.saturating_sub(2 + 9);
    let bg = if n == app.selected { c.bg(SELECT_BG) + BOLD } else { String::new() };
    let color = if playing { c.fg(PLAYING) } else { String::new() };
    let line = format!("{mark}{}", fit(&t.label(), name_w));
    format!("{bg}{color}{}{}{}{RESET}", line, c.fg(DIM), fit(&format!("{dur:>8} "), w.saturating_sub(2 + name_w)))
}

fn side_row(app: &App, c: Colors, art: Option<&Art>, row: usize, w: usize) -> String {
    let rows = art.map_or(0, |a| a.rows);
    if let Some(art) = art {
        if row < rows {
            let left = w.saturating_sub(art.cols) / 2;
            let right = w.saturating_sub(art.cols + left);
            let middle = match &art.content {
                Content::Cells(lines) => lines[row].clone(),
                // Курсор только перешагивает: пробелы стёрли бы картинку.
                Content::Pixels(_) => format!("\x1b[{}C", art.cols),
            };
            return format!("{}{middle}{}", " ".repeat(left), " ".repeat(right));
        }
    }
    let Some(t) = app.current.map(|i| &app.tracks[i]) else {
        let hint = if row == 1 { "Нажмите Enter, чтобы играть" } else { "" };
        return format!("{}{}{RESET}", c.fg(DIM), center(hint, w));
    };
    match row.checked_sub(rows) {
        Some(1) => format!("{BOLD}{}{RESET}", center(&t.meta.title, w)),
        Some(2) => format!("{}{}{RESET}", c.fg(ACCENT), center(&t.meta.artist, w)),
        Some(3) => format!("{}{}{RESET}", c.fg(DIM), center(&t.meta.album, w)),
        _ => " ".repeat(w),
    }
}

fn slider(app: &App, c: Colors, l: &Layout) -> String {
    let (pos, dur) = (app.player.position(), app.player.duration);
    let w = l.slider_w();
    let knob = if dur > 0.0 && w > 0 { ((pos / dur) * (w - 1) as f64).round() as usize } else { 0 };
    let mut bar = c.fg(ACCENT);
    for x in 0..w {
        if x == knob && app.player.active() {
            bar += "●";
            bar += &c.fg(DIM);
        } else if x < knob && app.player.active() {
            bar += "━";
        } else {
            if x == 0 {
                bar += &c.fg(DIM);
            }
            bar += "─";
        }
    }
    let total = if dur > 0.0 { time(dur) } else { "--:--".into() };
    format!("{:>TIME_W$} {bar}{RESET} {}", time(pos), fit(&total, TIME_W))
}

const HELP: &[(&str, &str)] = &[
    ("↑ ↓  j k", "движение по списку"),
    ("PgUp PgDn g G", "листать, в начало и конец"),
    ("Enter", "играть"),
    ("Пробел", "пауза"),
    ("← →", "перемотка"),
    ("n  p", "следующий и предыдущий"),
    ("/  Tab", "поиск"),
    ("Esc", "сбросить поиск"),
    ("s", "вперемешку"),
    ("r", "режим повтора"),
    ("+  -", "громкость"),
    ("c", "к играющему треку"),
    ("h  ?", "закрыть это окно"),
    ("q", "выход"),
];

/// Окно подсказок по центру экрана. В низком окне клавиши идут в два столбца.
fn help_window(c: Colors, w: usize, h: usize) -> String {
    let columns = if h < HELP.len() + 2 && w >= 90 { 2 } else { 1 };
    let cell = 44.min((w - 2) / columns);
    let inner = cell * columns;
    let rows = HELP.len().div_ceil(columns).min(h - 2);
    let (x, y) = ((w - inner - 2) / 2 + 1, (h - rows - 2) / 2 + 1);
    let border = c.fg(ACCENT);
    let title = " Клавиши ";
    let mut out = format!("\x1b[{y};{x}H{border}╭─{BOLD}{title}{RESET}{border}{}╮", "─".repeat(inner - width(title) - 1));
    for row in 0..rows {
        out += &format!("\x1b[{};{x}H{border}│{RESET}", y + 1 + row);
        for column in 0..columns {
            match HELP.get(column * rows + row) {
                Some((keys, what)) => {
                    out += &format!("{BOLD}  {}{RESET}{}", fit(keys, 15), fit(what, cell - 17));
                }
                None => out += &" ".repeat(cell),
            }
        }
        out += &format!("{border}│");
    }
    out + &format!("\x1b[{};{x}H╰{}╯{RESET}", y + rows + 1, "─".repeat(inner))
}

/// Строит весь кадр одной строкой, чтобы экран не мерцал. Ещё сдвигает прокрутку списка.
pub fn draw(app: &mut App, c: Colors, art: Option<&Art>, w: usize, h: usize, pending: usize) -> String {
    let l = Layout::new(w, h);
    if w < 30 || h < 10 {
        return format!("\x1b[H\x1b[2J{}", fit("Окно слишком маленькое", w));
    }
    if app.selected < app.offset {
        app.offset = app.selected;
    } else if app.selected >= app.offset + l.list_h {
        app.offset = app.selected + 1 - l.list_h;
    }
    app.offset = app.offset.min(app.view.len().saturating_sub(l.list_h));

    let mut lines = Vec::with_capacity(l.h);
    let loading = if pending > 0 { format!("читаю теги: {pending}  ") } else { String::new() };
    let count = format!("{loading}{} из {} ", app.view.len(), app.tracks.len());
    lines.push(format!(
        "{BOLD}{}{}{RESET}{}{count}{RESET}",
        c.fg(ACCENT),
        fit(" ♫ bubbles", w.saturating_sub(width(&count))),
        c.fg(DIM)
    ));
    let search = if app.searching {
        format!("{}{BOLD} Поиск: {RESET}{}", c.fg(ACCENT), fit(&format!("{}▏", app.query), w - 8))
    } else if app.query.is_empty() {
        format!("{}{}{RESET}", c.fg(DIM), fit(" / — поиск", w))
    } else {
        format!("{} Фильтр: {RESET}{}", c.fg(DIM), fit(&format!("{}  (Esc — сбросить)", app.query), w - 9))
    };
    lines.push(search);
    lines.push(format!("{}{}{RESET}", c.fg(DIM), "─".repeat(w)));
    for row in 0..l.list_h {
        let mut line = list_row(app, c, row, l.list_w);
        if l.side_w > 0 {
            line += &format!("{}│{RESET}{}", c.fg(DIM), side_row(app, c, art, row, l.side_w));
        }
        lines.push(line);
    }
    lines.push(format!("{}{}{RESET}", c.fg(DIM), "─".repeat(w)));
    lines.push(slider(app, c, &l));

    // Ошибка занимает место названия трека.
    let (now, now_color) = match app.current {
        _ if !app.message.is_empty() => (format!(" {}", app.message), (240, 120, 120)),
        Some(i) if app.player.active() => {
            let icon = if app.player.paused { "‖" } else { "▶" };
            (format!(" {icon} {}", app.tracks[i].label()), PLAYING)
        }
        _ => (" ■ остановлено".into(), PLAYING),
    };
    let repeat = match app.repeat {
        Repeat::Off => "выкл",
        Repeat::All => "все",
        Repeat::One => "один",
    };
    let shuffle = if app.shuffle { "да" } else { "нет" };
    let modes = format!("вперемешку: {shuffle}  повтор: {repeat}  громкость: {}% ", app.player.volume);
    let modes = if width(&modes) + 20 > w { format!("{}% ", app.player.volume) } else { modes };
    lines.push(format!("{}{}{}{modes}{RESET}", c.fg(now_color), fit(&now, w - width(&modes)), c.fg(DIM)));

    let mut frame = String::new();
    for (y, line) in lines.iter().enumerate() {
        frame += &format!("\x1b[{};1H{line}", y + 1);
    }
    if app.help {
        frame += &help_window(c, w, h);
    }
    frame
}

/// Последовательность, выводящая пиксельную обложку на её место.
pub fn pixels(art: &Art, w: usize, h: usize) -> Option<String> {
    let l = Layout::new(w, h);
    let Content::Pixels(data) = &art.content else { return None };
    let x = l.list_w + 1 + l.side_w.saturating_sub(art.cols) / 2;
    Some(format!("\x1b[{};{}H{data}", l.list_y + 1, x + 1))
}
