//! Обложка: берётся из тегов файла или картинки в папке.
//! Рисуется настоящими пикселями (протокол kitty или sixel), а где их нет — блоками.

use crate::term::{Colors, Graphics};
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// Картинка в формате RGB.
pub struct Image {
    pub w: usize,
    pub h: usize,
    pub rgb: Vec<u8>,
}

/// Готовая к выводу обложка размером cols × rows знакомест.
pub struct Art {
    pub cols: usize,
    pub rows: usize,
    pub content: Content,
}

pub enum Content {
    /// Строки из цветных символов.
    Cells(Vec<String>),
    /// Escape-последовательность, рисующая пиксели с позиции курсора.
    Pixels(String),
}

/// Размеры обложки: в знакоместах и в пикселях декодирования.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Size {
    pub cols: usize,
    pub rows: usize,
    pub px_w: usize,
    pub px_h: usize,
}

/// Вписывает квадрат в область max_cols × max_rows при размере знакоместа cell (в пикселях).
pub fn fit_square(graphics: Graphics, cell: (usize, usize), max_cols: usize, max_rows: usize) -> Option<Size> {
    let (cw, ch) = (cell.0.max(1), cell.1.max(1));
    let side = (max_cols * cw).min(max_rows * ch);
    let (cols, rows) = (side / cw, side / ch);
    if cols < 4 || rows < 2 {
        return None;
    }
    let (px_w, px_h) = match graphics {
        // Четыре «пикселя» на знакоместо.
        Graphics::Blocks => (cols * 2, rows * 2),
        // Kitty сам растянет картинку на cols × rows.
        Graphics::Kitty => (side.min(1000), side.min(1000)),
        Graphics::Sixel => {
            let s = (cols * cw).min(rows * ch).min(1000);
            (s, s)
        }
    };
    Some(Size { cols, rows, px_w, px_h })
}

impl Image {
    pub fn pixel(&self, x: usize, y: usize) -> (u8, u8, u8) {
        let i = (y * self.w + x) * 3;
        (self.rgb[i], self.rgb[i + 1], self.rgb[i + 2])
    }
}

fn decode(input: &Path, w: usize, h: usize) -> Option<Image> {
    let filter = format!("crop='min(iw,ih)':'min(iw,ih)',scale={w}:{h}:flags=lanczos");
    let out = Command::new("ffmpeg")
        .args(["-v", "quiet", "-nostdin", "-i"])
        .arg(input)
        .args(["-map", "0:v:0", "-frames:v", "1", "-vf", &filter])
        .args(["-f", "rawvideo", "-pix_fmt", "rgb24", "-"])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    (out.stdout.len() == w * h * 3).then(|| Image { w, h, rgb: out.stdout })
}

fn folder_cover(track: &Path) -> Option<PathBuf> {
    let mut images: Vec<PathBuf> = std::fs::read_dir(track.parent()?)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            let ext = p.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
            ["jpg", "jpeg", "png", "webp", "bmp"].contains(&ext.as_str())
        })
        .collect();
    images.sort();
    let named = ["cover", "folder", "front", "album"].iter().find_map(|name| {
        images
            .iter()
            .find(|p| p.file_stem().is_some_and(|s| s.to_string_lossy().to_lowercase().starts_with(name)))
    });
    // Картинку со случайным именем берём, только если она в папке одна.
    named.or(if images.len() == 1 { images.first() } else { None }).cloned()
}

fn load(track: &Path, w: usize, h: usize) -> Option<Image> {
    decode(track, w, h).or_else(|| decode(&folder_cover(track)?, w, h))
}

/// Сохраняет обложку в PNG для панели и возвращает ссылку file://.
pub fn export(track: &Path) -> Option<String> {
    let dir = crate::library::cache_dir().join("art");
    std::fs::create_dir_all(&dir).ok()?;
    let stamp = std::fs::metadata(track).and_then(|m| m.modified()).ok();
    let mut hasher = DefaultHasher::new();
    (track, stamp).hash(&mut hasher);
    let file = dir.join(format!("{:016x}.png", hasher.finish()));
    let save = |input: &Path| {
        Command::new("ffmpeg")
            .args(["-v", "quiet", "-nostdin", "-y", "-i"])
            .arg(input)
            .args(["-map", "0:v:0", "-frames:v", "1", "-vf", "scale=512:512:force_original_aspect_ratio=decrease"])
            .arg(&file)
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
            && file.is_file()
    };
    (file.is_file() || save(track) || save(&folder_cover(track)?)).then(|| file_url(&file))
}

fn file_url(path: &Path) -> String {
    let mut url = String::from("file://");
    for &b in path.as_os_str().as_encoded_bytes() {
        if b.is_ascii_alphanumeric() || b"/-._~".contains(&b) {
            url.push(b as char);
        } else {
            url += &format!("%{b:02X}");
        }
    }
    url
}

pub fn render(track: &Path, seed: &str, size: Size, graphics: Graphics, colors: Colors) -> Art {
    let image = load(track, size.px_w, size.px_h).unwrap_or_else(|| placeholder(seed, size.px_w, size.px_h));
    let content = match graphics {
        Graphics::Blocks => Content::Cells(blocks(&image, colors)),
        Graphics::Kitty => Content::Pixels(kitty(&image, size.cols, size.rows)),
        Graphics::Sixel => Content::Pixels(crate::sixel::encode(&image)),
    };
    Art { cols: size.cols, rows: size.rows, content }
}

/// Символы по маске: 1 — левый верхний, 2 — правый верхний, 4 — левый нижний, 8 — правый нижний.
const QUADRANTS: [char; 8] = [' ', '▘', '▝', '▀', '▖', '▌', '▞', '▛'];

/// Каждое знакоместо — 2×2 пикселя, разделённые на два самых подходящих цвета.
fn blocks(img: &Image, c: Colors) -> Vec<String> {
    let mean = |px: &[(u8, u8, u8); 4], mask: usize, want: bool| {
        let (mut sum, mut n) = ([0u32; 3], 0);
        for (i, p) in px.iter().enumerate() {
            if (mask >> i & 1 == 1) == want {
                sum = [sum[0] + p.0 as u32, sum[1] + p.1 as u32, sum[2] + p.2 as u32];
                n += 1;
            }
        }
        let n = n.max(1);
        ((sum[0] / n) as u8, (sum[1] / n) as u8, (sum[2] / n) as u8)
    };
    (0..img.h / 2)
        .map(|row| {
            let mut line = String::new();
            for col in 0..img.w / 2 {
                let (x, y) = (col * 2, row * 2);
                let px = [img.pixel(x, y), img.pixel(x + 1, y), img.pixel(x, y + 1), img.pixel(x + 1, y + 1)];
                let (mask, fg, bg) = (0..8)
                    .map(|m| (m, mean(&px, m, true), mean(&px, m, false)))
                    .min_by_key(|&(m, fg, bg)| {
                        px.iter()
                            .enumerate()
                            .map(|(i, &p)| distance(p, if m >> i & 1 == 1 { fg } else { bg }))
                            .sum::<u32>()
                    })
                    .unwrap_or((0, px[0], px[0]));
                line += &c.fg(fg);
                line += &c.bg(bg);
                line.push(QUADRANTS[mask]);
            }
            line + "\x1b[0m"
        })
        .collect()
}

fn distance(a: (u8, u8, u8), b: (u8, u8, u8)) -> u32 {
    let d = |x: u8, y: u8| (x as i32 - y as i32).pow(2) as u32;
    d(a.0, b.0) + d(a.1, b.1) + d(a.2, b.2)
}

fn base64(data: &[u8]) -> String {
    const T: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let b = [chunk[0], *chunk.get(1).unwrap_or(&0), *chunk.get(2).unwrap_or(&0)];
        let n = u32::from_be_bytes([0, b[0], b[1], b[2]]);
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(T[(n >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// Графический протокол kitty: данные передаются порциями по 4096 байт.
fn kitty(img: &Image, cols: usize, rows: usize) -> String {
    let data = base64(&img.rgb);
    let chunks: Vec<&[u8]> = data.as_bytes().chunks(4096).collect();
    let mut out = String::new();
    for (i, chunk) in chunks.iter().enumerate() {
        let more = u8::from(i + 1 < chunks.len());
        out += "\x1b_G";
        if i == 0 {
            out += &format!("a=T,f=24,s={},v={},c={cols},r={rows},i=1,C=1,q=2,", img.w, img.h);
        }
        out += &format!("m={more};{}\x1b\\", String::from_utf8_lossy(chunk));
    }
    out
}

/// Если обложки нет, рисуем «пластинку», цвет которой зависит от названия альбома.
fn placeholder(seed: &str, w: usize, h: usize) -> Image {
    let hash = seed.bytes().fold(2166136261u32, |h, b| (h ^ b as u32).wrapping_mul(16777619));
    let palette = [(236, 112, 99), (175, 122, 197), (93, 173, 226), (72, 201, 176), (245, 176, 65)];
    let a = palette[hash as usize % palette.len()];
    let b = palette[(hash as usize / 7 + 2) % palette.len()];
    let mut rgb = Vec::with_capacity(w * h * 3);
    for y in 0..h {
        for x in 0..w {
            let (u, v) = ((x as f32 + 0.5) / w as f32, (y as f32 + 0.5) / h as f32);
            let k = (u + v) / 2.0;
            let mix = |p: u8, q: u8| p as f32 * (1.0 - k) + q as f32 * k;
            let d = ((u - 0.5).powi(2) + (v - 0.5).powi(2)).sqrt();
            let shade = if d < 0.05 {
                0.15
            } else if d < 0.13 {
                1.0
            } else if d < 0.40 {
                if (d * 40.0) as u32 % 2 == 0 { 0.16 } else { 0.22 }
            } else {
                0.75
            };
            for v in [mix(a.0, b.0), mix(a.1, b.1), mix(a.2, b.2)] {
                rgb.push((v * shade) as u8);
            }
        }
    }
    Image { w, h, rgb }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_matches_reference() {
        for (i, o) in [("", ""), ("f", "Zg=="), ("fo", "Zm8="), ("foo", "Zm9v"), ("foobar", "Zm9vYmFy")] {
            assert_eq!(base64(i.as_bytes()), o);
        }
    }

    #[test]
    fn art_fits_the_area() {
        for g in [Graphics::Blocks, Graphics::Kitty, Graphics::Sixel] {
            let s = fit_square(g, (9, 19), 40, 15).unwrap();
            assert!(s.cols <= 40 && s.rows <= 15, "{s:?}");
        }
    }
}
