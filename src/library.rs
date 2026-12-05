//! Поиск файлов, чтение тегов через ffprobe и простой текстовый кэш.

use crate::{config, Event};
use std::collections::{HashMap, HashSet, VecDeque};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{mpsc::Sender, Arc, Mutex};
use std::time::UNIX_EPOCH;

#[derive(Clone, Default, Debug)]
pub struct Meta {
    pub title: String,
    pub artist: String,
    pub album: String,
    pub duration: f64,
}

pub struct Track {
    pub path: PathBuf,
    /// Путь относительно папки с музыкой.
    pub rel: String,
    pub meta: Meta,
    pub stamp: String,
    pub loaded: bool,
    haystack: String,
}

impl Track {
    fn new(path: PathBuf, root: &Path) -> Self {
        let rel = clean(&path.strip_prefix(root).unwrap_or(&path).to_string_lossy());
        let stamp = fs::metadata(&path)
            .map(|m| {
                let t = m.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok());
                format!("{}:{}", t.map_or(0, |d| d.as_secs()), m.len())
            })
            .unwrap_or_default();
        let meta = Meta {
            title: clean(&path.file_stem().unwrap_or_default().to_string_lossy()),
            ..Meta::default()
        };
        let mut track = Track { path, rel, meta, stamp, loaded: false, haystack: String::new() };
        track.index();
        track
    }

    pub fn set_meta(&mut self, mut meta: Meta) {
        if meta.title.is_empty() {
            meta.title = std::mem::take(&mut self.meta.title);
        }
        self.meta = meta;
        self.loaded = true;
        self.index();
    }

    fn index(&mut self) {
        let m = &self.meta;
        self.haystack = normalize(&format!("{} {} {} {}", m.artist, m.title, m.album, self.rel));
    }

    /// Все слова запроса должны встретиться в названии, артисте, альбоме или пути.
    pub fn matches(&self, words: &[String]) -> bool {
        words.iter().all(|w| self.haystack.contains(w.as_str()))
    }

    pub fn label(&self) -> String {
        if self.meta.artist.is_empty() {
            self.meta.title.clone()
        } else {
            format!("{} — {}", self.meta.artist, self.meta.title)
        }
    }
}

pub fn normalize(s: &str) -> String {
    s.to_lowercase().replace('ё', "е")
}

/// Убирает управляющие символы, чтобы теги не могли испортить терминал.
pub fn clean(s: &str) -> String {
    s.chars().map(|c| if c.is_control() { ' ' } else { c }).collect::<String>().trim().to_string()
}

fn is_music(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| config::EXTENSIONS.iter().any(|x| x.eq_ignore_ascii_case(e)))
}

/// Рекурсивный обход со всеми подпапками. Скрытые файлы и петли из симлинков пропускаются.
pub fn scan(root: &Path) -> Vec<Track> {
    let mut found = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    let mut seen = HashSet::new();
    while let Some(dir) = stack.pop() {
        if !seen.insert(fs::canonicalize(&dir).unwrap_or_else(|_| dir.clone())) {
            continue;
        }
        let Ok(entries) = fs::read_dir(&dir) else { continue };
        for entry in entries.flatten() {
            if entry.file_name().to_string_lossy().starts_with('.') {
                continue;
            }
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else if path.is_file() && is_music(&path) {
                found.push(path);
            }
        }
    }
    found.sort_by_cached_key(|p| p.to_string_lossy().to_lowercase());
    found.into_iter().map(|p| Track::new(p, root)).collect()
}

pub fn parse_probe(text: &str) -> Meta {
    let mut meta = Meta::default();
    for line in text.lines() {
        let Some((key, value)) = line.split_once('=') else { continue };
        let key = key.trim_start_matches("TAG:").to_ascii_lowercase();
        let value = clean(value);
        let slot = match key.as_str() {
            "duration" => {
                if let Ok(d) = value.parse() {
                    meta.duration = d;
                }
                continue;
            }
            "title" => &mut meta.title,
            "artist" => &mut meta.artist,
            "album" => &mut meta.album,
            _ => continue,
        };
        // Теги контейнера идут после тегов потока и важнее их.
        if !value.is_empty() {
            *slot = value;
        }
    }
    meta
}

fn probe(path: &Path) -> Option<Meta> {
    let out = Command::new("ffprobe")
        // Только звуковой поток: у картинки обложки свой title ("Album cover").
        .args(["-v", "error", "-select_streams", "a:0", "-show_entries"])
        .arg("format=duration:format_tags=title,artist,album:stream_tags=title,artist,album")
        .args(["-of", "default=noprint_wrappers=1", "-i"])
        .arg(path)
        .stdin(Stdio::null())
        .output()
        .ok()?;
    out.status.success().then(|| parse_probe(&String::from_utf8_lossy(&out.stdout)))
}

/// Читает теги в фоне несколькими потоками, интерфейс при этом не ждёт.
pub fn load_meta(jobs: Vec<(usize, PathBuf)>, tx: Sender<Event>) {
    let workers = std::thread::available_parallelism().map_or(4, |n| n.get()).min(8);
    let queue = Arc::new(Mutex::new(VecDeque::from(jobs)));
    for _ in 0..workers {
        let (queue, tx) = (queue.clone(), tx.clone());
        std::thread::spawn(move || loop {
            let job = queue.lock().unwrap().pop_front();
            let Some((i, path)) = job else { break };
            if tx.send(Event::Meta(i, probe(&path))).is_err() {
                break;
            }
        });
    }
}

pub fn cache_dir() -> PathBuf {
    std::env::var("XDG_CACHE_HOME")
        .ok()
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| config::expand("~/.cache"))
        .join("bubbles")
}

fn cache_file() -> PathBuf {
    cache_dir().join("tags-v2.tsv")
}

/// Кэш тегов: обычный текстовый файл, его можно удалить в любой момент.
pub fn apply_cache(tracks: &mut [Track]) {
    let Ok(text) = fs::read_to_string(cache_file()) else { return };
    let map: HashMap<&str, Vec<&str>> = text
        .lines()
        .filter_map(|l| {
            let f: Vec<&str> = l.split('\t').collect();
            (f.len() == 6).then(|| (f[0], f))
        })
        .collect();
    for t in tracks {
        if let Some(f) = t.path.to_str().and_then(|p| map.get(p)) {
            if f[1] == t.stamp {
                t.set_meta(Meta {
                    duration: f[2].parse().unwrap_or(0.0),
                    title: clean(f[3]),
                    artist: clean(f[4]),
                    album: clean(f[5]),
                });
            }
        }
    }
}

pub fn save_cache(tracks: &[Track]) -> std::io::Result<()> {
    let file = cache_file();
    if let Some(dir) = file.parent() {
        fs::create_dir_all(dir)?;
    }
    let mut out = std::io::BufWriter::new(fs::File::create(file)?);
    for t in tracks.iter().filter(|t| t.loaded) {
        let Some(path) = t.path.to_str().filter(|p| !p.contains(['\t', '\n'])) else { continue };
        let m = &t.meta;
        writeln!(out, "{path}\t{}\t{}\t{}\t{}\t{}", t.stamp, m.duration, m.title, m.artist, m.album)?;
    }
    out.flush()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn probe_output_is_parsed() {
        let m = parse_probe("TAG:TITLE=Песня\nduration=12.5\nTAG:artist=A\x1b[2J\n");
        assert_eq!((m.title.as_str(), m.duration), ("Песня", 12.5));
        assert!(!m.artist.contains('\x1b'));
    }

    #[test]
    fn container_tags_win_over_stream_tags() {
        let m = parse_probe("TAG:title=Stream\nduration=1\nTAG:title=Song\n");
        assert_eq!(m.title, "Song");
    }

    #[test]
    fn search_ignores_case_and_yo() {
        let t = Track::new(PathBuf::from("/m/Кино/Зелёные Глаза.mp3"), Path::new("/m"));
        assert!(t.matches(&[normalize("КИНО"), normalize("зеленые")]));
        assert!(!t.matches(&[normalize("ария")]));
    }
}
