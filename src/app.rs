//! Состояние плеера и обработка клавиш.

use crate::library::{normalize, Track};
use crate::mpris::{self, Command};
use crate::player::{Player, Status};
use crate::term::Key;
use crate::{config, ui};
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Clone, Copy, PartialEq)]
pub enum Repeat {
    Off,
    All,
    One,
}

pub struct App {
    pub tracks: Vec<Track>,
    /// Индексы треков, подходящих под поиск.
    pub view: Vec<usize>,
    pub query: String,
    pub searching: bool,
    pub selected: usize,
    pub offset: usize,
    pub current: Option<usize>,
    /// Список, который был на экране в момент запуска трека.
    queue: Vec<usize>,
    history: Vec<usize>,
    pub shuffle: bool,
    pub repeat: Repeat,
    pub player: Player,
    pub message: String,
    /// Открыто ли окно с подсказками.
    pub help: bool,
    pub quit: bool,
    failures: usize,
    seed: u64,
}

impl App {
    pub fn new(tracks: Vec<Track>) -> Self {
        let view = (0..tracks.len()).collect();
        let seed = SystemTime::now().duration_since(UNIX_EPOCH).map_or(1, |d| d.as_nanos() as u64) | 1;
        App {
            tracks,
            view,
            query: String::new(),
            searching: false,
            selected: 0,
            offset: 0,
            current: None,
            queue: Vec::new(),
            history: Vec::new(),
            shuffle: false,
            repeat: Repeat::All,
            player: Player::new(config::VOLUME),
            message: String::new(),
            help: false,
            quit: false,
            failures: 0,
            seed,
        }
    }

    pub fn filter(&mut self) {
        let keep = self.view.get(self.selected).copied();
        let words: Vec<String> = normalize(&self.query).split_whitespace().map(String::from).collect();
        self.view = (0..self.tracks.len()).filter(|&i| self.tracks[i].matches(&words)).collect();
        self.selected = keep.and_then(|k| self.view.iter().position(|&i| i == k)).unwrap_or(0);
    }

    fn random(&mut self, n: usize) -> usize {
        self.seed ^= self.seed << 13;
        self.seed ^= self.seed >> 7;
        self.seed ^= self.seed << 17;
        (self.seed % n.max(1) as u64) as usize
    }

    fn start(&mut self, i: usize) {
        self.current = Some(i);
        self.message.clear();
        let t = &self.tracks[i];
        self.player.play(t.path.clone(), t.meta.duration);
    }

    fn play_selected(&mut self) {
        let Some(&i) = self.view.get(self.selected) else { return };
        if let Some(old) = self.current {
            self.history.push(old);
        }
        self.queue = self.view.clone();
        self.failures = 0;
        self.start(i);
    }

    /// `auto` — трек закончился сам.
    pub fn next(&mut self, auto: bool) {
        let Some(cur) = self.current else { return self.play_selected() };
        if auto && self.repeat == Repeat::One {
            return self.start(cur);
        }
        let len = self.queue.len();
        let pos = self.queue.iter().position(|&i| i == cur).unwrap_or(0);
        let next = if self.shuffle && len > 1 {
            let step = 1 + self.random(len - 1);
            Some(self.queue[(pos + step) % len])
        } else if pos + 1 < len {
            Some(self.queue[pos + 1])
        } else if self.repeat != Repeat::Off || !auto {
            self.queue.first().copied()
        } else {
            None
        };
        match next {
            Some(i) => {
                self.history.push(cur);
                self.follow(cur, i);
                self.start(i);
            }
            None => self.player.stop(),
        }
    }

    fn previous(&mut self) {
        // Как в обычных плеерах: сначала в начало трека, потом к предыдущему.
        if self.player.position() > 3.0 {
            return self.player.seek_to(0.0);
        }
        let Some(cur) = self.current else { return };
        let prev = self.history.pop().or_else(|| {
            let pos = self.queue.iter().position(|&i| i == cur)?;
            self.queue.get(pos.checked_sub(1)?).copied()
        });
        if let Some(i) = prev {
            self.follow(cur, i);
            self.start(i);
        }
    }

    /// Курсор идёт за играющим треком, если пользователь его не увёл.
    fn follow(&mut self, from: usize, to: usize) {
        if !self.searching && self.view.get(self.selected) == Some(&from) {
            if let Some(p) = self.view.iter().position(|&i| i == to) {
                self.selected = p;
            }
        }
    }

    /// Состояние для панели.
    pub fn snapshot(&self, art_url: &str) -> mpris::State {
        let track = self.current.filter(|_| self.player.active()).map(|i| {
            let t = &self.tracks[i];
            mpris::Track {
                id: track_id(i),
                title: t.meta.title.clone(),
                artist: t.meta.artist.clone(),
                album: t.meta.album.clone(),
                duration: self.player.duration,
                art_url: art_url.to_string(),
            }
        });
        mpris::State {
            status: match (self.player.active(), self.player.paused) {
                (false, _) => "Stopped",
                (true, true) => "Paused",
                (true, false) => "Playing",
            },
            loop_status: match self.repeat {
                Repeat::Off => "None",
                Repeat::All => "Playlist",
                Repeat::One => "Track",
            },
            shuffle: self.shuffle,
            volume: self.player.volume as f64 / 100.0,
            position: self.player.position(),
            track,
        }
    }

    /// Команда от панели или медиаклавиш.
    pub fn remote(&mut self, command: Command) {
        let (active, paused) = (self.player.active(), self.player.paused);
        match command {
            Command::PlayPause if active => self.player.toggle_pause(),
            Command::Play if active && paused => self.player.toggle_pause(),
            Command::Pause if active && !paused => self.player.toggle_pause(),
            Command::Play | Command::PlayPause if !active => self.play_selected(),
            Command::Play | Command::Pause | Command::PlayPause => {}
            Command::Stop => self.player.stop(),
            Command::Next => self.next(false),
            Command::Previous => self.previous(),
            Command::SeekBy(secs) => self.player.seek_to(self.player.position() + secs),
            Command::SetPosition(id, secs) => {
                if self.current.map(track_id) == Some(id) {
                    self.player.seek_to(secs);
                }
            }
            Command::Volume(v) => {
                let target = (v.clamp(0.0, 1.0) * 100.0).round() as i32;
                if target != self.player.volume as i32 {
                    self.player.change_volume(target - self.player.volume as i32);
                }
            }
            Command::Shuffle(on) => self.shuffle = on,
            Command::Loop(mode) => {
                self.repeat = match mode.as_str() {
                    "Track" => Repeat::One,
                    "Playlist" => Repeat::All,
                    _ => Repeat::Off,
                }
            }
            Command::Quit => self.quit = true,
        }
    }

    pub fn tick(&mut self) {
        match self.player.tick() {
            Status::Idle => {
                if self.player.position() > 1.0 {
                    self.failures = 0;
                }
            }
            Status::Finished => self.next(true),
            Status::Failed(e) => {
                self.failures += 1;
                if self.failures < 3 {
                    self.next(false);
                }
                self.message = e;
            }
        }
    }

    fn move_by(&mut self, delta: isize) {
        let last = self.view.len().saturating_sub(1) as isize;
        self.selected = (self.selected as isize + delta).clamp(0, last) as usize;
    }

    fn click(&mut self, x: usize, y: usize, size: (usize, usize), drag: bool) {
        let layout = ui::Layout::new(size.0, size.1);
        if y == layout.slider_y {
            if let Some(f) = layout.slider_fraction(x) {
                if self.player.duration > 0.0 {
                    self.player.seek_to(f * self.player.duration);
                }
            }
        } else if !drag && y >= layout.list_y && y < layout.list_y + layout.list_h && x < layout.list_w {
            let row = self.offset + y - layout.list_y;
            if row < self.view.len() {
                // Повторный клик по выбранной строке запускает трек.
                if row == self.selected {
                    self.play_selected();
                } else {
                    self.selected = row;
                }
            }
        } else if !drag && y == 1 {
            self.searching = true;
        }
    }

    pub fn key(&mut self, key: Key, size: (usize, usize)) {
        let page = ui::Layout::new(size.0, size.1).list_h.max(1) as isize;
        // Пока открыто окно подсказок, клавиши не действуют на плеер под ним.
        if self.help && key != Key::CtrlC {
            if matches!(key, Key::Esc | Key::Enter | Key::Click { .. } | Key::Char('h' | 'р' | '?' | 'q' | 'й')) {
                self.help = false;
            }
            return;
        }
        match key {
            Key::CtrlC => self.quit = true,
            Key::Up => self.move_by(-1),
            Key::Down => self.move_by(1),
            Key::PageUp => self.move_by(-page),
            Key::PageDown => self.move_by(page),
            Key::Home => self.selected = 0,
            Key::End => self.selected = self.view.len().saturating_sub(1),
            Key::Wheel(d) => self.move_by(d as isize),
            Key::Click { x, y } => self.click(x, y, size, false),
            Key::Drag { x, y } => self.click(x, y, size, true),
            Key::Enter => {
                self.searching = false;
                self.play_selected();
            }
            Key::Esc => {
                self.searching = false;
                self.query.clear();
                self.filter();
            }
            Key::Tab => self.searching = !self.searching,
            Key::Left => self.player.seek_to(self.player.position() - config::SEEK_STEP),
            Key::Right => self.player.seek_to(self.player.position() + config::SEEK_STEP),
            Key::Backspace if self.searching => {
                self.query.pop();
                self.filter();
            }
            Key::CtrlU => {
                self.query.clear();
                self.filter();
            }
            Key::Char(c) if self.searching => {
                self.query.push(c);
                self.filter();
                self.selected = 0;
            }
            Key::Char(c) => self.command(c),
            Key::Backspace | Key::CellSize { .. } => {}
        }
    }

    fn command(&mut self, c: char) {
        // Горячие клавиши работают и в русской раскладке.
        match c {
            'q' | 'й' => self.quit = true,
            'h' | 'р' | '?' => self.help = true,
            '/' | '.' => self.searching = true,
            'j' | 'о' => self.move_by(1),
            'k' | 'л' => self.move_by(-1),
            'g' | 'п' => self.selected = 0,
            'G' | 'П' => self.selected = self.view.len().saturating_sub(1),
            ' ' => {
                if self.player.active() {
                    self.player.toggle_pause();
                } else {
                    self.play_selected();
                }
            }
            'n' | 'т' => self.next(false),
            'p' | 'з' => self.previous(),
            's' | 'ы' => self.shuffle = !self.shuffle,
            'r' | 'к' => {
                self.repeat = match self.repeat {
                    Repeat::All => Repeat::One,
                    Repeat::One => Repeat::Off,
                    Repeat::Off => Repeat::All,
                }
            }
            '+' | '=' => self.player.change_volume(5),
            '-' | '_' => self.player.change_volume(-5),
            'c' | 'с' => {
                if let Some(p) = self.current.and_then(|c| self.view.iter().position(|&i| i == c)) {
                    self.selected = p;
                }
            }
            _ => {}
        }
    }
}

fn track_id(i: usize) -> String {
    format!("/org/bubbles/track/{i}")
}
