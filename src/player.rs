//! Воспроизведение через ffplay: пауза и перемотка перезапускают его с нужной позиции.

use std::io::Read;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Задержка перед перезапуском, чтобы зажатая стрелка не плодила процессы.
const DEBOUNCE: Duration = Duration::from_millis(150);

type Clock = Arc<Mutex<Option<(f64, Instant)>>>;

struct Running {
    child: Child,
    clock: Clock,
    started: Instant,
}

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

pub enum Status {
    Idle,
    Finished,
    Failed(String),
}

pub struct Player {
    file: Option<PathBuf>,
    pub duration: f64,
    pub volume: u8,
    pub paused: bool,
    base: f64,
    running: Option<Running>,
    start_at: Option<Instant>,
}

impl Player {
    pub fn new(volume: u8) -> Self {
        Player { file: None, duration: 0.0, volume, paused: false, base: 0.0, running: None, start_at: None }
    }

    pub fn active(&self) -> bool {
        self.file.is_some()
    }

    pub fn play(&mut self, file: PathBuf, duration: f64) {
        self.stop();
        self.file = Some(file);
        self.duration = duration;
        self.start_at = Some(Instant::now());
    }

    pub fn stop(&mut self) {
        self.running = None;
        self.start_at = None;
        self.file = None;
        self.paused = false;
        self.base = 0.0;
    }

    pub fn position(&self) -> f64 {
        let pos = match &self.running {
            None => self.base,
            Some(r) => match *r.clock.lock().unwrap() {
                // Точное время, которое сообщает сам ffplay.
                Some((t, at)) => t + at.elapsed().as_secs_f64().min(0.5),
                // Запасной вариант, если ffplay молчит.
                None => self.base + (r.started.elapsed().as_secs_f64() - 1.0).max(0.0),
            },
        };
        if self.duration > 0.0 { pos.clamp(0.0, self.duration) } else { pos.max(0.0) }
    }

    pub fn toggle_pause(&mut self) {
        if !self.active() {
            return;
        }
        if self.paused {
            self.paused = false;
            self.start_at = Some(Instant::now());
        } else {
            self.base = self.position();
            self.paused = true;
            self.running = None;
            self.start_at = None;
        }
    }

    fn restart_from(&mut self, pos: f64) {
        self.base = pos;
        self.running = None;
        if !self.paused {
            self.start_at = Some(Instant::now() + DEBOUNCE);
        }
    }

    pub fn seek_to(&mut self, pos: f64) {
        if !self.active() {
            return;
        }
        let max = if self.duration > 0.0 { (self.duration - 0.5).max(0.0) } else { f64::MAX };
        self.restart_from(pos.clamp(0.0, max));
    }

    pub fn change_volume(&mut self, delta: i32) {
        self.volume = (self.volume as i32 + delta).clamp(0, 100) as u8;
        if self.active() {
            let pos = self.position();
            self.restart_from(pos);
        }
    }

    pub fn tick(&mut self) -> Status {
        if self.start_at.is_some_and(|t| Instant::now() >= t) {
            self.start_at = None;
            if let Err(e) = self.spawn() {
                self.stop();
                return Status::Failed(format!("не удалось запустить ffplay: {e}"));
            }
        }
        let Some(r) = &mut self.running else { return Status::Idle };
        match r.child.try_wait() {
            Ok(Some(code)) => {
                let ok = code.success();
                self.stop();
                if ok {
                    Status::Finished
                } else {
                    Status::Failed("ffplay не смог проиграть файл".into())
                }
            }
            _ => Status::Idle,
        }
    }

    fn spawn(&mut self) -> std::io::Result<()> {
        let Some(file) = &self.file else { return Ok(()) };
        let mut child = Command::new("ffplay")
            .args(["-nodisp", "-autoexit", "-vn", "-sn", "-loglevel", "quiet", "-stats"])
            .args(["-volume", &self.volume.to_string()])
            .args(["-ss", &format!("{:.3}", self.base), "-i"])
            .arg(file)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()?;
        let clock: Clock = Arc::default();
        if let Some(mut err) = child.stderr.take() {
            let clock = clock.clone();
            std::thread::spawn(move || {
                let mut buf = [0u8; 512];
                let mut line = Vec::new();
                while let Ok(n @ 1..) = err.read(&mut buf) {
                    for &b in &buf[..n] {
                        if b == b'\r' || b == b'\n' {
                            if let Some(t) = parse_clock(&String::from_utf8_lossy(&line)) {
                                *clock.lock().unwrap() = Some((t, Instant::now()));
                            }
                            line.clear();
                        } else if line.len() < 256 {
                            line.push(b);
                        }
                    }
                }
            });
        }
        self.running = Some(Running { child, clock, started: Instant::now() });
        Ok(())
    }
}

/// Строка статистики ffplay начинается с текущего времени: "  12.34 M-A: ...".
fn parse_clock(line: &str) -> Option<f64> {
    let mut words = line.split_whitespace();
    let t: f64 = words.next()?.parse().ok()?;
    (words.next()?.starts_with("M-") && t.is_finite()).then_some(t)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clock_is_parsed() {
        assert_eq!(parse_clock("  12.34 M-A:  0.000 fd=   0"), Some(12.34));
        assert_eq!(parse_clock("    nan M-A:  0.000"), None);
    }
}
