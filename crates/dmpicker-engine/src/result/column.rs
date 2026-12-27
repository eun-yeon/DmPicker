//! 프리 매치 결과 한 칸의 점수와 레이트, MAX COMBO 판독

use super::{lift, likeness, part, rate_fits, score_digits, white, Record, MAX_COMBO, TONES};
use crate::music_data::digits::read_near;
use crate::{Rect, Rgb};

/// 검산할 합계가 없어서 BREAK 끝자리 0과 MAX COMBO 배지를 둘 다 봐야 참
/// 배지는 BREAK보다 늦게 떨어지고, 앞자리가 가려진 10도 끝자리는 0이라 그동안은 모름
pub(super) fn max_combo(frame: &Rgb, x: i32) -> Option<bool> {
    // 오른쪽 끝은 띠 시작에서 480px, 한 자리 26px
    let im = part(frame, x + 319, 338, 170, 48)?;
    // 주황에 가까운 빨강이라 초록을 빼면 노란 빛줄기가 지나가도 남음
    let tones: [fn(&[u8]) -> u8; 2] = [|p| p[0].saturating_sub(p[1]), |p| p[0]];
    tones.iter().find_map(|&tone| {
        let im = lift(&im, tone);
        let digit = |j, min| read_near(im.view(), Rect::new(135 - j * 26, 2, 26, 44), 2, min, 0.08);
        // 커서가 살짝 덮은 0은 3과 0.91까지 닮고, 안 가려진 숫자는 0.96 이상
        let clear = |j| digit(j, 0.93).map(|_| false);
        Some(match digit(0, 0.88)? {
            0 if badge(frame, x) => Some(true),
            0 => clear(1),
            _ => clear(0).filter(|_| !badge(frame, x)),
        })
    })?
}

fn badge(frame: &Rgb, x: i32) -> bool {
    // 빛줄기가 걸쳐도 0.67 이상, 배지가 없으면 0.32 이하
    part(frame, x + 266, 768, 148, 121).is_some_and(|im| {
        (0..=4).step_by(2).any(|dy| (0..=4).step_by(2).any(|dx| likeness(im.sub(Rect::new(dx, dy, 144, 117)), MAX_COMBO) >= 0.55))
    })
}

pub(super) fn record(frame: &Rgb, x: i32) -> Option<Record> {
    let score = score_digits(&white(frame, x, 1004, 422, 90)?, 60)?;
    let rate = part(frame, x + 105, 897, 208, 48)?;
    if !TONES.iter().any(|&tone| rate_fits(&lift(&rate, tone), score)) {
        return None;
    }
    Some(Record { score, rate: score / 100, max_combo: score == 1_000_000 || max_combo(frame, x)? })
}
