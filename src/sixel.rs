//! Кодировщик sixel: палитра методом медианного сечения и дизеринг Флойда — Стейнберга.

use crate::art::Image;

type Rgb = [i32; 3];

/// Подбирает до 255 цветов по гистограмме с 5 битами на канал.
fn palette(img: &Image) -> Vec<Rgb> {
    let mut hist = vec![0u32; 1 << 15];
    for p in img.rgb.chunks_exact(3) {
        hist[(p[0] as usize >> 3) << 10 | (p[1] as usize >> 3) << 5 | p[2] as usize >> 3] += 1;
    }
    let colors: Vec<(Rgb, u32)> = hist
        .iter()
        .enumerate()
        .filter(|(_, &n)| n > 0)
        .map(|(i, &n)| {
            let c = |s: usize| ((i >> s & 31) * 255 / 31) as i32;
            ([c(10), c(5), c(0)], n)
        })
        .collect();
    let spread = |b: &[(Rgb, u32)]| {
        (0..3)
            .map(|ch| {
                let max = b.iter().map(|c| c.0[ch]).max().unwrap_or(0);
                let min = b.iter().map(|c| c.0[ch]).min().unwrap_or(0);
                (max - min, ch)
            })
            .max()
            .unwrap_or((0, 0))
    };
    let mut boxes = vec![colors];
    while boxes.len() < 255 {
        let best = boxes
            .iter()
            .enumerate()
            .filter(|(_, b)| b.len() > 1)
            .map(|(i, b)| {
                let (range, ch) = spread(b);
                let count: u64 = b.iter().map(|c| c.1 as u64).sum();
                (range as u64 * count, i, ch)
            })
            .max();
        let Some((_, i, ch)) = best else { break };
        let mut b = boxes.swap_remove(i);
        b.sort_by_key(|c| c.0[ch]);
        let half: u64 = b.iter().map(|c| c.1 as u64).sum::<u64>() / 2;
        let mut sum = 0;
        let cut = b
            .iter()
            .position(|c| {
                sum += c.1 as u64;
                sum > half
            })
            .unwrap_or(0)
            .clamp(1, b.len() - 1);
        let tail = b.split_off(cut);
        boxes.push(b);
        boxes.push(tail);
    }
    boxes
        .iter()
        .filter(|b| !b.is_empty())
        .map(|b| {
            let n: u64 = b.iter().map(|c| c.1 as u64).sum();
            let avg = |ch: usize| (b.iter().map(|c| c.0[ch] as u64 * c.1 as u64).sum::<u64>() / n) as i32;
            [avg(0), avg(1), avg(2)]
        })
        .collect()
}

fn dither(img: &Image, pal: &[Rgb]) -> Vec<u8> {
    let mut cache = vec![u16::MAX; 1 << 15];
    let mut out = vec![0u8; img.w * img.h];
    let mut cur = vec![[0i32; 3]; img.w + 2];
    let mut next = cur.clone();
    for y in 0..img.h {
        for x in 0..img.w {
            let p = img.pixel(x, y);
            let mut want = [p.0 as i32, p.1 as i32, p.2 as i32];
            for ch in 0..3 {
                want[ch] = (want[ch] + cur[x + 1][ch] / 16).clamp(0, 255);
            }
            let key = (want[0] as usize >> 3) << 10 | (want[1] as usize >> 3) << 5 | want[2] as usize >> 3;
            if cache[key] == u16::MAX {
                cache[key] = (0..pal.len())
                    .min_by_key(|&i| (0..3).map(|ch| (pal[i][ch] - want[ch]).pow(2)).sum::<i32>())
                    .unwrap_or(0) as u16;
            }
            let i = cache[key] as usize;
            out[y * img.w + x] = i as u8;
            for ch in 0..3 {
                let e = want[ch] - pal[i][ch];
                cur[x + 2][ch] += e * 7;
                next[x][ch] += e * 3;
                next[x + 1][ch] += e * 5;
                next[x + 2][ch] += e;
            }
        }
        std::mem::swap(&mut cur, &mut next);
        next.fill([0; 3]);
    }
    out
}

fn run(out: &mut String, ch: u8, n: usize) {
    if n > 3 {
        *out += &format!("!{n}{}", ch as char);
    } else {
        out.extend(std::iter::repeat(ch as char).take(n));
    }
}

pub fn encode(img: &Image) -> String {
    let pal = palette(img);
    let pixels = dither(img, &pal);
    let mut out = format!("\x1bP0;1;0q\"1;1;{};{}", img.w, img.h);
    for (i, c) in pal.iter().enumerate() {
        let pc = |v: i32| (v * 100 + 127) / 255;
        out += &format!("#{i};2;{};{};{}", pc(c[0]), pc(c[1]), pc(c[2]));
    }
    // Полоса — 6 строк пикселей; каждый цвет полосы выводится отдельным проходом.
    let mut masks = vec![0u8; pal.len() * img.w];
    for band in pixels.chunks(img.w * 6) {
        masks.fill(0);
        let mut used = vec![false; pal.len()];
        for (n, &i) in band.iter().enumerate() {
            masks[i as usize * img.w + n % img.w] |= 1 << (n / img.w);
            used[i as usize] = true;
        }
        for (i, _) in used.iter().enumerate().filter(|(_, &u)| u) {
            out += &format!("#{i}");
            let line = &masks[i * img.w..(i + 1) * img.w];
            let (mut last, mut n) = (line[0], 0);
            for &m in line {
                if m != last {
                    run(&mut out, 63 + last, n);
                    (last, n) = (m, 0);
                }
                n += 1;
            }
            run(&mut out, 63 + last, n);
            out.push('$');
        }
        out.push('-');
    }
    out + "\x1b\\"
}
