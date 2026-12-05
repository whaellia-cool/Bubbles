mod app;
mod art;
mod config;
mod dbus;
mod library;
mod mpris;
mod player;
mod sixel;
mod term;
mod ui;

use std::io::{IsTerminal, Read};
use std::path::PathBuf;
use std::process::{Command, ExitCode, Stdio};
use std::sync::mpsc::{self, Sender};
use std::time::{Duration, Instant};

pub enum Event {
    Input(Vec<u8>),
    InputClosed,
    Meta(usize, Option<library::Meta>),
    Art(ArtKey, art::Art),
    /// Ссылка на файл обложки для панели.
    ArtUrl(PathBuf, String),
    Remote(mpris::Command),
}

type ArtKey = (PathBuf, art::Size);

/// Графику можно задать вручную: BUBBLES_ART=kitty|sixel|blocks.
fn forced_graphics() -> Option<term::Graphics> {
    match std::env::var("BUBBLES_ART").ok()?.as_str() {
        "kitty" => Some(term::Graphics::Kitty),
        "sixel" => Some(term::Graphics::Sixel),
        "blocks" => Some(term::Graphics::Blocks),
        _ => None,
    }
}

fn read_input(tx: Sender<Event>) {
    std::thread::spawn(move || {
        let mut stdin = std::io::stdin().lock();
        let mut buf = [0u8; 1024];
        let mut pending = Vec::new();
        while let Ok(n @ 1..) = stdin.read(&mut buf) {
            pending.extend_from_slice(&buf[..n]);
            // Не разрываем многобайтовый символ между двумя чтениями.
            let end = match std::str::from_utf8(&pending) {
                Err(e) if e.error_len().is_none() => e.valid_up_to(),
                _ => pending.len(),
            };
            if end > 0 && tx.send(Event::Input(pending.drain(..end).collect())).is_err() {
                return;
            }
        }
        let _ = tx.send(Event::InputClosed);
    });
}

fn run() -> Result<(), String> {
    for tool in ["ffplay", "ffprobe", "ffmpeg"] {
        let ok = Command::new(tool)
            .arg("-version")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success());
        if !ok {
            return Err(format!("не найдена программа {tool}. Установите пакет ffmpeg."));
        }
    }
    let dir = config::music_dir();
    if !dir.is_dir() {
        return Err(format!("папка {} не найдена. Укажите другую: bubbles /путь/к/музыке", dir.display()));
    }
    if !std::io::stdin().is_terminal() || !std::io::stdout().is_terminal() {
        return Err("плеер нужно запускать в терминале".into());
    }
    eprintln!("Сканирую {} …", dir.display());
    let mut tracks = library::scan(&dir);
    if tracks.is_empty() {
        return Err(format!("в {} нет музыкальных файлов", dir.display()));
    }
    library::apply_cache(&mut tracks);

    let (tx, rx) = mpsc::channel();
    let jobs: Vec<_> = tracks
        .iter()
        .enumerate()
        .filter(|(_, t)| !t.loaded)
        .map(|(i, t)| (i, t.path.clone()))
        .collect();
    let mut pending = jobs.len();
    library::load_meta(jobs, tx.clone());

    let mut app = app::App::new(tracks);
    let colors = term::Colors::detect();
    let terminal = term::Terminal::enter().map_err(|e| format!("не удалось настроить терминал: {e}"))?;
    let probe = terminal.probe().map_err(|e| format!("не удалось опросить терминал: {e}"))?;
    let graphics = forced_graphics().unwrap_or(probe.graphics);
    let mut cell = probe.cell.unwrap_or((10, 20));
    read_input(tx.clone());

    let mut size = term::size();
    let mut size_checked = Instant::now();
    let mut art_wanted: Option<ArtKey> = None;
    let mut art: Option<art::Art> = None;
    // Экран надо очистить и нарисовать заново, включая пиксели.
    let mut repaint = true;
    let mut help_shown = false;
    // Без D-Bus плеер работает как обычно, только панель его не видит.
    let mut panel = mpris::Mpris::start(tx.clone());
    if let Err(e) = &panel {
        app.message = format!("панель не подключена (MPRIS): {e}");
    }
    let mut art_url: (PathBuf, String) = Default::default();
    let mut last_frame = String::new();
    let mut refilter = false;
    let mut filtered = Instant::now();

    while !app.quit {
        // Ждём событие, затем разбираем всё, что накопилось, и рисуем один раз.
        let first = rx.recv_timeout(Duration::from_millis(100)).ok();
        for event in first.into_iter().chain(rx.try_iter().take(2000)) {
            match event {
                Event::Input(bytes) => {
                    for key in term::parse(&bytes) {
                        if let term::Key::CellSize { w, h } = key {
                            cell = (w, h);
                        }
                        app.key(key, size);
                    }
                }
                Event::InputClosed => app.quit = true,
                Event::Remote(command) => app.remote(command),
                Event::ArtUrl(path, url) => {
                    if art_url.0 == path {
                        art_url.1 = url;
                    }
                }
                Event::Meta(i, meta) => {
                    pending -= 1;
                    if let Some(meta) = meta {
                        if app.current == Some(i) {
                            app.player.duration = meta.duration;
                        }
                        app.tracks[i].set_meta(meta);
                        refilter = true;
                    }
                }
                Event::Art(key, image) => {
                    if art_wanted.as_ref() == Some(&key) {
                        art = Some(image);
                        repaint = true;
                    }
                }
            }
        }
        if refilter && !app.query.is_empty() && (pending == 0 || filtered.elapsed().as_millis() > 500) {
            app.filter();
            refilter = false;
            filtered = Instant::now();
        }
        app.tick();

        if size_checked.elapsed() > Duration::from_millis(700) {
            let new = term::size();
            if new != size {
                size = new;
                repaint = true;
                // Размер шрифта тоже мог измениться.
                term::write("\x1b[16t").map_err(|e| e.to_string())?;
            }
            size_checked = Instant::now();
        }

        if let Ok(panel) = &mut panel {
            if let Some(path) = app.current.map(|i| &app.tracks[i].path) {
                if *path != art_url.0 {
                    art_url = (path.clone(), String::new());
                    let (tx, path) = (tx.clone(), path.clone());
                    std::thread::spawn(move || {
                        if let Some(url) = art::export(&path) {
                            let _ = tx.send(Event::ArtUrl(path, url));
                        }
                    });
                }
            }
            panel.update(app.snapshot(&art_url.1));
        }

        let (cols, rows) = ui::Layout::new(size.0, size.1).art_area();
        let key = app.current.and_then(|i| {
            let fitted = art::fit_square(graphics, cell, cols, rows)?;
            Some((app.tracks[i].path.clone(), fitted))
        });
        if key != art_wanted {
            art_wanted = key.clone();
            repaint |= art.take().is_some();
            if let (Some(key), Some(i)) = (key, app.current) {
                let tx = tx.clone();
                let folder = app.tracks[i].path.parent().map_or(String::new(), |p| p.display().to_string());
                let seed = format!("{}{folder}", app.tracks[i].meta.artist);
                std::thread::spawn(move || {
                    let rendered = art::render(&key.0, &seed, key.1, graphics, colors);
                    let _ = tx.send(Event::Art(key, rendered));
                });
            }
        }

        // Пиксельная картинка перекрыла бы окно, поэтому на это время она убирается.
        if app.help != help_shown {
            help_shown = app.help;
            repaint = true;
        }

        let frame = ui::draw(&mut app, colors, art.as_ref(), size.0, size.1, pending);
        if repaint || frame != last_frame {
            let mut out = String::from("\x1b[?2026h");
            if repaint {
                if graphics == term::Graphics::Kitty {
                    out += "\x1b_Ga=d,d=A,q=2\x1b\\";
                }
                out += "\x1b[2J";
            }
            out += &frame;
            if repaint && !app.help {
                out += &art.as_ref().and_then(|a| ui::pixels(a, size.0, size.1)).unwrap_or_default();
            }
            out += "\x1b[?2026l";
            term::write(&out).map_err(|e| e.to_string())?;
            last_frame = frame;
            repaint = false;
        }
    }

    app.player.stop();
    if graphics == term::Graphics::Kitty {
        let _ = term::write("\x1b_Ga=d,d=A,q=2\x1b\\");
    }
    drop(terminal);
    if let Err(e) = library::save_cache(&app.tracks) {
        eprintln!("Не удалось сохранить кэш тегов: {e}");
    }
    Ok(())
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("bubbles: {e}");
            if std::io::stdin().is_terminal() {
                eprintln!("Нажмите Enter, чтобы закрыть.");
                let _ = std::io::stdin().read_line(&mut String::new());
            }
            ExitCode::FAILURE
        }
    }
}
