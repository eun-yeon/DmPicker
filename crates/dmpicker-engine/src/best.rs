//! 프리스타일 선곡 화면과 온라인 방의 기록 판독

use crate::geom::value;
use crate::music_data::digits::{find_digit, max_badge};
use crate::result::{lift, part, Record};
use crate::{Rect, Rgb};

// 1440p에서 두 화면 모두 한 자리 17px, 소수점 7px
const FIRST: i32 = 14;
const STEP: i32 = 17;
const POINT: i32 = 7;

/// 숫자 `n`개, 끝의 `decimals`개는 소수점 뒤
/// 글자 간격이 해상도마다 정수 픽셀로 맞춰져서(1080p 17.3, 1152p 16.3) 앞 숫자가 있던 자리를 따라감
fn number(row: &Rgb, n: i32, decimals: i32) -> Option<u32> {
    let mut x = FIRST;
    (0..n).try_fold(0, |value, i| {
        if i == n - decimals {
            x += POINT;
        }
        let (digit, dx) = find_digit(row.view(), Rect::new(x, 6, STEP, 28), 3, 0.88, 0.10)?;
        x += dx + STEP;
        Some(value * 10 + digit)
    })
}

/// 점수와 레이트 두 칸이 서로 맞을 때만
fn score(high: &Rgb, rate: &Rgb) -> Option<u32> {
    // 팩마다 글자 색이 달라 가장 밝은 채널을 씀
    let [high, rate] = [high, rate].map(|im| lift(im, value));
    let right = (0..high.width).rev().find(|&x| (0..high.height).any(|y| high.pixel(x, y)[0] > 110))? as i32 + 1;
    let n = (right - FIRST + STEP / 2) / STEP;
    if !(1..=7).contains(&n) {
        return None;
    }
    let score = number(&high, n, 0)?;
    let fits = match score / 100 {
        // 만점은 100%로도 100.00%로도 뜸
        10_000 => score == 1_000_000 && number(&rate, 3, 0)? == 100,
        shown => shown < 10_000 && number(&rate, shown.max(100).ilog10() as i32 + 1, 2)? == shown,
    };
    fits.then_some(score)
}

pub(crate) fn room_record(frame: &Rgb) -> Option<Record> {
    let mut text = part(frame, 95, 739, 304, 36)?;
    // 위쪽 네 줄에 Record 글자가 걸려 한 자리 점수가 길게 보임
    text.data[..text.width * 4 * 3].fill(0);
    let score = score(&text.crop(Rect::new(0, 0, 144, 36)), &text.crop(Rect::new(160, 0, 144, 36)))?;
    let max_combo = score == 1_000_000 || max_badge(part(frame, 514, 783, 77, 84)?.view())?;
    Some(Record { score, rate: score / 100, max_combo })
}

pub fn read_best(frame: &Rgb) -> Option<Record> {
    let score = score(&part(frame, 224, 742, 144, 36)?, &part(frame, 224, 774, 144, 36)?)?;
    // 만점은 MAX COMBO 자리에 다른 배지가 뜸
    let max_combo = score == 1_000_000 || max_badge(part(frame, 532, 761, 77, 84)?.view())?;
    Some(Record { score, rate: score / 100, max_combo })
}

