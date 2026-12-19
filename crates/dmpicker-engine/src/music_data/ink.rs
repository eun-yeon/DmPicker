use image::codecs::webp::WebPEncoder;
use image::{ExtendedColorType, ImageEncoder, ImageFormat};

use super::{field_rects, scale, RgbView, FIELD_PITCH};

/// 미리 곱한 BGRA, 한 줄에 `w` 픽셀
pub struct Ink {
    pub w: u32,
    pub h: u32,
    pub bgra: Vec<u8>,
}

pub struct CellInk {
    pub score: Ink,
    pub rate: Ink,
    pub combo: Ink,
}

/// 확인 중 열어 본 한 칸만 픽셀로 풀어 씀
pub struct StoredInk {
    height: u32,
    parts: [Box<[u8]>; 3],
}

impl StoredInk {
    fn cells(area: RgbView<'_>, mode: usize, diff: usize) -> [RgbView<'_>; 3] {
        // 숫자 판독에는 안 쓰는 위아래 여백까지 있어야 왕관 끝이 안 잘림
        let s = scale(area);
        field_rects(area, mode, diff).map(|mut r| {
            r.x -= s.round() as i32;
            r.y -= s.round() as i32;
            r.h = (FIELD_PITCH as f32 * s).round() as i32;
            area.sub(r)
        })
    }

    pub fn capture(area: RgbView<'_>, mode: usize, diff: usize) -> Self {
        let cells = Self::cells(area, mode, diff);
        Self { height: cells[0].height as u32, parts: cells.map(pack) }
    }

    pub fn open(&self) -> Option<CellInk> {
        let [score, rate, combo] = &self.parts;
        let read = |bytes: &[u8]| -> Option<Ink> {
            if bytes.is_empty() {
                return Some(Ink { w: 0, h: self.height, bgra: Vec::new() });
            }
            let img = image::load_from_memory_with_format(bytes, ImageFormat::WebP).ok()?.into_rgba8();
            Some(Ink { w: img.width(), h: img.height(), bgra: img.into_raw() })
        };
        Some(CellInk { score: read(score)?, rate: read(rate)?, combo: read(combo)? })
    }
}

fn background(cell: RgbView<'_>) -> [u8; 3] {
    let mut counts = [[0usize; 256]; 3];
    for y in 0..cell.height {
        for rgb in cell.row(y).chunks_exact(3) {
            for c in 0..3 {
                counts[c][rgb[c] as usize] += 1;
            }
        }
    }
    counts.map(|hist| {
        let mut sum = 0;
        hist.iter().position(|n| {
            sum += n;
            sum > cell.width * cell.height / 2
        }).unwrap() as u8
    })
}

// 노란 무늬도 칸 중앙값과 멀지만 가장 밝은 채널이 120 이하
// 흰 획과 색 배지는 한 채널만 140 이상이어도 가장자리 1px까지 살림
fn near_stroke(cell: RgbView<'_>, x: usize, y: usize) -> bool {
    let start = x.saturating_sub(1) * 3;
    let end = (x + 2).min(cell.width) * 3;
    (y.saturating_sub(1)..(y + 2).min(cell.height))
        .any(|row| cell.row(row)[start..end].iter().any(|&v| v >= 140))
}

fn foreground(cell: RgbView<'_>) -> (std::ops::Range<usize>, Vec<u8>) {
    let bg = background(cell);
    let (mut left, mut right) = (cell.width, 0);
    let mut pixels = vec![0; cell.width * cell.height * 4];
    for y in 0..cell.height {
        for (x, rgb) in cell.row(y).chunks_exact(3).enumerate() {
            let delta = |c: usize| rgb[c] as i32 - bg[c] as i32;
            let d = [delta(0), delta(1), delta(2)];
            let dist = d[0] * d[0] + d[1] * d[1] + d[2] * d[2];
            if dist <= 28 * 28 || d.iter().all(|&v| v <= 0) || !near_stroke(cell, x, y) {
                continue;
            }
            let a = (((dist as f32).sqrt() - 28.0) * (255.0 / (150.0 - 28.0))).min(255.0);
            if a < 1.0 {
                continue;
            }
            left = left.min(x);
            right = right.max(x + 1);
            let i = (y * cell.width + x) * 4;
            // 미리 곱한 색은 원본에서 비쳐 보인 바탕만 빼면 됨
            for c in 0..3 {
                pixels[i + 2 - c] = (d[c] as f32 + bg[c] as f32 * (a / 255.0)).clamp(0.0, a) as u8;
            }
            pixels[i + 3] = a as u8;
        }
    }
    (left..right, pixels)
}

fn pack(cell: RgbView<'_>) -> Box<[u8]> {
    let (cols, mut pixels) = foreground(cell);
    if cols.is_empty() {
        return Box::default();
    }
    let w = cols.len();
    for y in 0..cell.height {
        let start = (y * cell.width + cols.start) * 4;
        pixels.copy_within(start..start + w * 4, y * w * 4);
    }
    // 만점이면 레이트 칸에도 색 배지가 있어 네 채널을 그대로 압축
    let mut bytes = Vec::new();
    WebPEncoder::new_lossless(&mut bytes)
        .write_image(&pixels[..w * cell.height * 4], w as u32, cell.height as u32, ExtendedColorType::Rgba8)
        .unwrap();
    bytes.into_boxed_slice()
}
