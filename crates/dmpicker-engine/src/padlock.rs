//! 재킷에 자물쇠가 그려져 있는지
//!
//! 아직 안 푼 곡은 제 재킷 대신 팩 그림에 자물쇠를 얹은 흑백 그림으로 나옴
//! 색으로는 못 가름, 원래 흑백인 재킷도 있고 잠긴 그림에 색 있는 CP+ 표시가 붙기도 함
//! 자물쇠는 어느 팩이나 같은 모양, 몸통이 둘레에서 가장 밝고 고르게 밝은데 가운데 X만 어두움
//! 선택 안 된 줄은 어둡게 깔려서 밝기 값이 아니라 비율로 봄

use std::sync::LazyLock;

use crate::img::RgbView;

/// 아래 자리들의 기준이 되는 재킷 한 변
const ART: f32 = 120.0;
/// 자물쇠 몸통의 가운데, X가 있는 곳
const CENTER: (f32, f32) = (93.5, 98.5);
/// 자물쇠가 놓이는 두 자리, 옛 팩 몇 개만 조금 왼쪽 위
const PLACES: [(f32, f32); 2] = [(0.0, 0.0), (-4.0, -2.0)];
/// 재킷을 자르는 자리가 한 픽셀까지 어긋남
const SLACK: [f32; 5] = [-1.0, -0.5, 0.0, 0.5, 1.0];
/// 몸통의 얼룩과 가운데 X의 명암 비
/// 자물쇠는 0.17 이하, 원래 흑백인 재킷은 0.60 이상
const EVEN: f32 = 0.3;
/// 이보다 흐리면 안 봄
const MIN_CONTRAST: f32 = 25.0;

/// 몸통에서 X를 뺀 자리
static BODY: LazyLock<Vec<(f32, f32)>> = LazyLock::new(|| {
    let cells = (87..110).flat_map(|y| (76..111).map(move |x| (x as f32 + 0.5, y as f32 + 0.5)));
    cells
        .filter(|(x, y)| {
            let (dx, dy) = ((x - CENTER.0).abs(), (y - CENTER.1).abs());
            (dx - dy).abs() > 4.0 || dx > 12.0
        })
        .collect()
});

/// 재킷 크롭 `v`에 자물쇠가 그려져 있는지
pub fn has_padlock(v: RgbView) -> bool {
    if v.is_empty() {
        return false;
    }
    let luma: Vec<f32> = (0..v.height)
        .flat_map(|y| v.row(y).chunks_exact(3))
        .map(|p| 0.299 * p[0] as f32 + 0.587 * p[1] as f32 + 0.114 * p[2] as f32)
        .collect();
    let scale = v.width as f32 / ART;
    // 자물쇠가 어긋난 만큼 (dx, dy)를 화면 픽셀로 더한 자리의 밝기
    let at = |(x, y): (f32, f32), dx: f32, dy: f32| {
        let x = ((x * scale + dx).max(0.0) as usize).min(v.width - 1);
        let y = ((y * scale + dy).max(0.0) as usize).min(v.height - 1);
        luma[y * v.width + x]
    };
    let mut near: Vec<f32> = (56..114).step_by(2).flat_map(|y| (64..114).step_by(2).map(move |x| (x as f32 + 0.5, y as f32 + 0.5))).map(|p| at(p, 0.0, 0.0)).collect();
    let brightest = rank(&mut near, 0.98);
    let mut body = Vec::with_capacity(BODY.len());
    PLACES.iter().any(|&(px, py)| {
        SLACK.iter().flat_map(|sx| SLACK.iter().map(move |sy| (px * scale + sx, py * scale + sy))).any(|(dx, dy)| {
            body.clear();
            body.extend(BODY.iter().map(|&p| at(p, dx, dy)));
            let mean = body.iter().sum::<f32>() / body.len() as f32;
            let hole = (0..9).map(|i| at((CENTER.0 + (i % 3) as f32 - 1.0, CENTER.1 + (i / 3) as f32 - 1.0), dx, dy)).sum::<f32>() / 9.0;
            let contrast = mean - hole;
            contrast >= MIN_CONTRAST && brightest - rank(&mut body, 0.05) <= EVEN * contrast
        })
    })
}

/// 작은 쪽에서 `part` 비율 자리의 값
fn rank(v: &mut [f32], part: f32) -> f32 {
    let k = ((v.len() - 1) as f32 * part) as usize;
    *v.select_nth_unstable_by(k, f32::total_cmp).1
}
