//! 승급 줄의 도는 티어 그림

use windows::Win32::Graphics::Direct2D::{ID2D1Bitmap1, D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC};

use crate::gfx::{rect, Gfx};

/// 그림 하나에 한 바퀴를 `COLS`칸씩 이어 담음, 칸 한 변은 가장 큰 배율에서 그리는 크기
const FRAMES: usize = 90;
const COLS: usize = 10;
const CELL: usize = 96;
/// 한 바퀴 도는 시간 (초)
pub const LAP: f32 = 2.7;
/// 그림 한 변 (DIP), 재킷 자리와 가운데가 같음
pub const SIZE: f32 = 48.0;

const ART: [(&str, &[u8]); 8] = [
    ("Iron", include_bytes!("../assets/tier/iron.webp")),
    ("Bronze", include_bytes!("../assets/tier/bronze.webp")),
    ("Silver", include_bytes!("../assets/tier/silver.webp")),
    ("Gold", include_bytes!("../assets/tier/gold.webp")),
    ("Platinum", include_bytes!("../assets/tier/platinum.webp")),
    ("Diamond", include_bytes!("../assets/tier/diamond.webp")),
    ("Master", include_bytes!("../assets/tier/master.webp")),
    ("Grand Master", include_bytes!("../assets/tier/grandmaster.webp")),
];

/// `Gold III` 같은 티어의 그림 번호, 그림이 없는 티어도 있음
pub fn art(name: &str) -> Option<usize> {
    ART.iter().position(|(tier, _)| name.starts_with(tier))
}

pub fn load(g: &Gfx, art: usize) -> Option<ID2D1Bitmap1> {
    let (w, h, bgra) = pixels(ART[art].1)?;
    g.bitmap_from_bgra(w, h, &bgra).ok()
}

/// 검은 바탕에 그린 그림이라 가장 밝은 색만큼만 불투명하게, 번진 빛도 판 위에 자연스럽게 겹침
fn pixels(webp: &[u8]) -> Option<(u32, u32, Vec<u8>)> {
    let im = image::load_from_memory_with_format(webp, image::ImageFormat::WebP).ok()?.to_rgb8();
    let bgra = im.pixels().flat_map(|&image::Rgb([r, g, b])| [b, g, r, r.max(g).max(b)]).collect();
    Some((im.width(), im.height(), bgra))
}

/// 돌기 시작한 지 `turn`초인 때의 칸, 티어가 여럿이어도 같은 때엔 같은 각도
pub fn frame(turn: f32) -> usize {
    (turn / LAP * FRAMES as f32) as usize % FRAMES
}

pub fn draw(g: &Gfx, sheet: &ID2D1Bitmap1, frame: usize, (x, y): (f32, f32), size: f32, alpha: f32) {
    let (left, top) = ((frame % COLS * CELL) as f32, (frame / COLS * CELL) as f32);
    let cell = rect(left, top, left + CELL as f32, top + CELL as f32);
    unsafe { g.dc.DrawBitmap(sheet, Some(&rect(x, y, x + size, y + size)), alpha, D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC, Some(&cell), None) };
}
