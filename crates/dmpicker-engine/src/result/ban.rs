//! 버서스와 래더에서 제외할 곡을 고르는 화면 판독

use super::{header, label, part, scaled, spot, with_jacket, Pattern, RATE};
use crate::state::DESIGN_W;
use crate::{Rect, RefSet, Rgb, RgbView};

/// 1440p에서의 곡 칸 폭
const WIDTH: i32 = 241;

/// `i`번째 곡 칸의 왼쪽 끝, 화면을 여섯으로 나눈 선이 칸 가운데
fn column(i: usize) -> i32 {
    ((i as f32 + 1.0) * DESIGN_W / 6.0 - WIDTH as f32 / 2.0).round() as i32
}

const STRIP: (i32, i32) = (304, 915);

/// 곡마다 있는 RATE 꼬리표가 모두 들어오는 띠, 플레이 중에도 찍어서 작게 둠
pub fn probe_rect(frame: Rect) -> Rect {
    scaled(frame, STRIP.0, STRIP.1, 1786, 33)
}

/// 고르는 곡에 게임이 두르는 노란 테두리의 아래쪽이 모두 들어오는 띠
pub fn edge_rect(frame: Rect) -> Rect {
    scaled(frame, column(0), 832, column(4) - column(0) + WIDTH, 5)
}

/// `i`번째 곡의 재킷
pub fn jacket_rect(frame: Rect, i: usize) -> Rect {
    scaled(frame, column(i), 545, WIDTH, 240)
}

/// 노란 테두리가 있는 곡, 구경하는 화면엔 없음
/// 커서 그림이 가려도 테두리는 절반 넘게 남음
pub fn picked(frame: Rect, edge: RgbView<'_>) -> Option<usize> {
    let yellow = |p: &&[u8]| p[0].min(p[1]) > 130 && p[2] < p[0].min(p[1]) / 2;
    (0..5).find(|&i| {
        let jacket = jacket_rect(frame, i);
        let card = edge.sub(Rect::new(jacket.x - edge_rect(frame).x, 0, jacket.w, edge.height as i32));
        (0..card.height).flat_map(|y| card.row(y).chunks_exact(3)).filter(yellow).count() > card.width * card.height / 3
    })
}

fn mean(v: RgbView<'_>) -> f32 {
    let sum: u32 = (0..v.height).flat_map(|y| v.row(y)).map(|&c| u32::from(c)).sum();
    sum as f32 / (v.width * v.height * 3) as f32
}

/// 곡마다 제외됐는지, 커서가 가린 칸은 None, 절반 넘게 안 보이면 다른 화면
/// 제외한 곡은 꼬리표까지 절반 밝기로 어두워짐
pub fn bans(frame: Rect, probe: RgbView<'_>) -> Option<[Option<bool>; 5]> {
    let tones: [Option<f32>; 5] = std::array::from_fn(|i| {
        let at = spot(STRIP, frame, column(i), 917, RATE);
        label(probe, at, RATE, 0.8).then(|| mean(probe.sub(at)))
    });
    let seen = tones.iter().flatten();
    let bright = seen.clone().copied().fold(0.0, f32::max);
    (seen.count() >= 3).then(|| tones.map(|t| t.map(|t| t < bright * 0.75)))
}

/// `i`번째 곡, 제외한 곡은 재킷을 X가 덮어서 대개 못 읽음
pub fn song(frame: &Rgb, refs: &RefSet, i: usize) -> Option<Pattern> {
    let x = column(i);
    let digit = part(frame, x + 10, 791, 25, 31)?;
    let text = part(frame, x + 120, 796, 107, 23)?;
    with_jacket(frame.sub(jacket_rect(frame.rect(), i)), refs, header::small(&digit, &text)?)
}
