//! Настройки. Поменяйте здесь или задайте переменную окружения MUSIC_DIR.

use std::path::PathBuf;

/// Папка с музыкой по умолчанию.
pub const DEFAULT_MUSIC_DIR: &str = "~/Music";
/// Расширения файлов, которые считаются музыкой.
pub const EXTENSIONS: &[&str] = &[
    "mp3", "flac", "ogg", "oga", "opus", "m4a", "aac", "wav", "wma", "aiff", "aif", "ape", "wv", "mka",
];
/// Шаг перемотки в секундах.
pub const SEEK_STEP: f64 = 5.0;
/// Начальная громкость, 0..=100.
pub const VOLUME: u8 = 80;

pub fn expand(path: &str) -> PathBuf {
    let home = std::env::var("HOME").unwrap_or_else(|_| ".".into());
    if path == "~" {
        PathBuf::from(home)
    } else if let Some(rest) = path.strip_prefix("~/") {
        PathBuf::from(home).join(rest)
    } else {
        PathBuf::from(path)
    }
}

/// Приоритет: аргумент командной строки, затем MUSIC_DIR, затем значение по умолчанию.
pub fn music_dir() -> PathBuf {
    let chosen = std::env::args()
        .nth(1)
        .or_else(|| std::env::var("MUSIC_DIR").ok().filter(|s| !s.is_empty()))
        .unwrap_or_else(|| DEFAULT_MUSIC_DIR.into());
    expand(&chosen)
}
