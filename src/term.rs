//! Минимальная работа с терминалом: raw-режим, размер, клавиши, мышь, цвета.

use std::io::{self, Read, Write};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Graphics {
    Kitty,
    Sixel,
    Blocks,
}

pub struct Probe {
    pub graphics: Graphics,
    /// Размер знакоместа в пикселях, если терминал его сообщил.
    pub cell: Option<(usize, usize)>,
}

/// Параметры ответа DA1: ESC [ ? 62 ; 4 ; ... c
fn device_attributes(reply: &[u8]) -> Option<Vec<u32>> {
    let text = String::from_utf8_lossy(reply);
    let rest = &text[text.find("\x1b[?")? + 3..];
    let end = rest.find('c')?;
    Some(rest[..end].split(';').filter_map(|v| v.parse().ok()).collect())
}

fn read_probe(reply: &[u8]) -> Probe {
    let graphics = if String::from_utf8_lossy(reply).contains("_Gi=31;OK") {
        Graphics::Kitty
    } else if device_attributes(reply).is_some_and(|a| a.iter().skip(1).any(|&v| v == 4)) {
        Graphics::Sixel
    } else {
        Graphics::Blocks
    };
    let cell = parse(reply).into_iter().find_map(|k| match k {
        Key::CellSize { w, h } => Some((w, h)),
        _ => None,
    });
    Probe { graphics, cell }
}

fn stty(args: &[&str]) -> io::Result<String> {
    let out = Command::new("stty").args(args).stdin(Stdio::inherit()).output()?;
    if !out.status.success() {
        return Err(io::Error::other("команда stty завершилась с ошибкой"));
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

/// Восстанавливает терминал при выходе, в том числе после паники.
pub struct Terminal {
    saved: String,
}

impl Terminal {
    pub fn enter() -> io::Result<Self> {
        let saved = stty(&["-g"])?;
        stty(&["-icanon", "-echo", "-isig", "-ixon", "min", "1", "time", "0"])?;
        write("\x1b[?1049h\x1b[?25l\x1b[?7l\x1b[?1000h\x1b[?1002h\x1b[?1006h\x1b[2J")?;
        Ok(Terminal { saved })
    }

    /// Спрашивает терминал, какую графику он умеет. Вызывать до запуска потока ввода.
    pub fn probe(&self) -> io::Result<Probe> {
        stty(&["min", "0", "time", "2"])?;
        // Запрос графики kitty, размер знакоместа и DA1 — на него отвечают все терминалы.
        write("\x1b_Gi=31,s=1,v=1,a=q,t=d,f=24;AAAA\x1b\\\x1b[16t\x1b[c")?;
        let mut reply = Vec::new();
        let mut buf = [0u8; 256];
        let started = Instant::now();
        let mut stdin = io::stdin().lock();
        while started.elapsed() < Duration::from_secs(1) && device_attributes(&reply).is_none() {
            let n = stdin.read(&mut buf)?;
            reply.extend_from_slice(&buf[..n]);
        }
        stty(&["min", "1", "time", "0"])?;
        Ok(read_probe(&reply))
    }
}

impl Drop for Terminal {
    fn drop(&mut self) {
        let _ = write("\x1b[?1006l\x1b[?1002l\x1b[?1000l\x1b[0m\x1b[?7h\x1b[?25h\x1b[?1049l");
        let _ = stty(&[&self.saved]);
    }
}

pub fn write(s: &str) -> io::Result<()> {
    let mut out = io::stdout().lock();
    out.write_all(s.as_bytes())?;
    out.flush()
}

/// (ширина, высота)
pub fn size() -> (usize, usize) {
    stty(&["size"])
        .ok()
        .and_then(|s| {
            let (h, w) = s.split_once(' ')?;
            Some((w.parse().ok()?, h.parse().ok()?))
        })
        .filter(|&(w, h)| w > 0 && h > 0)
        .unwrap_or((80, 24))
}

#[derive(Debug, PartialEq)]
pub enum Key {
    Char(char),
    Enter,
    Esc,
    Backspace,
    Tab,
    Up,
    Down,
    Left,
    Right,
    PageUp,
    PageDown,
    Home,
    End,
    CtrlC,
    CtrlU,
    /// Координаты с нуля.
    Click { x: usize, y: usize },
    Drag { x: usize, y: usize },
    Wheel(i32),
    /// Ответ терминала на запрос размера знакоместа.
    CellSize { w: usize, h: usize },
}

/// Разбирает пачку байтов из терминала.
pub fn parse(bytes: &[u8]) -> Vec<Key> {
    let text = String::from_utf8_lossy(bytes);
    let mut chars = text.chars().peekable();
    let mut keys = Vec::new();
    while let Some(c) = chars.next() {
        let key = match c {
            '\x1b' => {
                if !matches!(chars.peek(), Some('[' | 'O')) {
                    Some(Key::Esc)
                } else {
                    chars.next();
                    let mut seq = String::new();
                    for c in chars.by_ref() {
                        seq.push(c);
                        if ('@'..='~').contains(&c) {
                            break;
                        }
                    }
                    escape(&seq)
                }
            }
            '\r' | '\n' => Some(Key::Enter),
            '\x7f' | '\x08' => Some(Key::Backspace),
            '\t' => Some(Key::Tab),
            '\x03' => Some(Key::CtrlC),
            '\x15' => Some(Key::CtrlU),
            c if c.is_control() => None,
            c => Some(Key::Char(c)),
        };
        keys.extend(key);
    }
    keys
}

fn escape(seq: &str) -> Option<Key> {
    if let Some(mouse) = seq.strip_prefix('<') {
        let pressed = mouse.ends_with('M');
        let mut n = mouse.trim_end_matches(['M', 'm']).split(';').map(|v| v.parse::<usize>().ok());
        let (b, x, y) = (n.next()??, n.next()??.saturating_sub(1), n.next()??.saturating_sub(1));
        return match b {
            0 if pressed => Some(Key::Click { x, y }),
            32 if pressed => Some(Key::Drag { x, y }),
            64 => Some(Key::Wheel(-3)),
            65 => Some(Key::Wheel(3)),
            _ => None,
        };
    }
    if let Some(report) = seq.strip_prefix("6;").and_then(|s| s.strip_suffix('t')) {
        let (h, w) = report.split_once(';')?;
        let (w, h) = (w.parse().ok()?, h.parse().ok()?);
        return (w > 0 && h > 0).then_some(Key::CellSize { w, h });
    }
    Some(match seq {
        "A" => Key::Up,
        "B" => Key::Down,
        "C" => Key::Right,
        "D" => Key::Left,
        "H" | "1~" | "7~" => Key::Home,
        "F" | "4~" | "8~" => Key::End,
        "5~" => Key::PageUp,
        "6~" => Key::PageDown,
        _ => return None,
    })
}

/// 24-битный цвет, а если терминал его не заявляет — ближайший из 256.
#[derive(Clone, Copy)]
pub struct Colors {
    truecolor: bool,
}

impl Colors {
    pub fn detect() -> Self {
        let var = |n| std::env::var(n).unwrap_or_default();
        let ct = var("COLORTERM");
        let term = var("TERM");
        let truecolor = ct.contains("truecolor")
            || ct.contains("24bit")
            || ["kitty", "alacritty", "foot", "ghostty", "direct"].iter().any(|t| term.contains(t));
        Colors { truecolor }
    }

    fn code(self, layer: u8, (r, g, b): (u8, u8, u8)) -> String {
        if self.truecolor {
            format!("\x1b[{layer};2;{r};{g};{b}m")
        } else {
            let q = |v: u8| (v as u16 * 5 + 127) / 255;
            format!("\x1b[{layer};5;{}m", 16 + 36 * q(r) + 6 * q(g) + q(b))
        }
    }

    pub fn fg(self, c: (u8, u8, u8)) -> String {
        self.code(38, c)
    }

    pub fn bg(self, c: (u8, u8, u8)) -> String {
        self.code(48, c)
    }
}

/// Сколько колонок занимает символ.
pub fn char_width(c: char) -> usize {
    match c as u32 {
        0x0300..=0x036F | 0x200B..=0x200F | 0x20D0..=0x20FF | 0xFE00..=0xFE0F | 0xFE20..=0xFE2F => 0,
        0x1100..=0x115F | 0x2E80..=0x303E | 0x3041..=0x33FF | 0x3400..=0x4DBF | 0x4E00..=0x9FFF
        | 0xA000..=0xA4CF | 0xAC00..=0xD7A3 | 0xF900..=0xFAFF | 0xFE30..=0xFE4F | 0xFF00..=0xFF60
        | 0xFFE0..=0xFFE6 | 0x1F300..=0x1F64F | 0x1F900..=0x1F9FF | 0x20000..=0x3FFFD => 2,
        _ => 1,
    }
}

pub fn width(s: &str) -> usize {
    s.chars().map(char_width).sum()
}

/// Обрезает или дополняет строку пробелами ровно до `w` колонок.
pub fn fit(s: &str, w: usize) -> String {
    let full = width(s);
    let limit = if full > w { w.saturating_sub(1) } else { w };
    let mut out = String::new();
    let mut used = 0;
    for c in s.chars() {
        let cw = char_width(c);
        if used + cw > limit {
            break;
        }
        out.push(c);
        used += cw;
    }
    if full > w && w > 0 {
        out.push('…');
        used += 1;
    }
    out.extend(std::iter::repeat(' ').take(w - used));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fit_is_exact() {
        for s in ["", "abc", "Очень длинное название", "日本語のタイトル"] {
            for w in 0..12 {
                assert_eq!(width(&fit(s, w)), w, "{s:?} {w}");
            }
        }
    }

    #[test]
    fn graphics_are_detected() {
        let kitty = read_probe(b"\x1b_Gi=31;OK\x1b\\\x1b[6;20;10t\x1b[?62;c");
        assert_eq!((kitty.graphics, kitty.cell), (Graphics::Kitty, Some((10, 20))));
        assert_eq!(read_probe(b"\x1b[?62;4;22c").graphics, Graphics::Sixel);
        assert_eq!(read_probe(b"\x1b[?6c").graphics, Graphics::Blocks);
    }

    #[test]
    fn keys_are_parsed() {
        assert_eq!(parse(b"\x1b[A\x1b"), vec![Key::Up, Key::Esc]);
        assert_eq!(parse(b"\x1b[<0;5;3M"), vec![Key::Click { x: 4, y: 2 }]);
        assert_eq!(parse("я".as_bytes()), vec![Key::Char('я')]);
    }
}
