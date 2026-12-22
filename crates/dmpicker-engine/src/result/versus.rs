//! 버서스와 래더의 라운드 판과 점수표 판독

use super::{edges, header, lift, near, part, scaled, score_digits_in, white, width, with_jacket, Pattern};
use crate::geom::value;
use crate::img::resize_bands;
use crate::panel::Difficulty;
use crate::proof::Place;
use crate::{Rect, RefSet, Rgb, RgbView};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Judge {
    Standard,
    Hard,
    Max,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Round {
    /// 판 머리글의 숫자, 깜빡이는 글자라 안 보일 때가 있음
    /// 3라운드가 동점이면 다시 쳐도 3 그대로임
    pub number: Option<u32>,
    pub pattern: Pattern,
    pub judge: Judge,
    pub right: bool,
    pub rate: u32,
    pub breaks: u32,
}

fn red(p: &[u8]) -> bool {
    p[0] >= 180 && p[0].saturating_sub(p[1].max(p[2])) >= 80
}

// 두 배치에서 글자가 깜빡이지 않는 띠 양끝, 사라지기 전 바탕은 RGB 224, 38, 61
pub fn probe_rect(frame: Rect) -> Rect {
    scaled(frame, 602, 146, 472, 14)
}

pub fn panel_x(probe: RgbView<'_>) -> Option<i32> {
    let edge = (probe.width / 12) as i32;
    let hit = |x| {
        let v = probe.sub(Rect::new(x, 0, edge, probe.height as i32));
        !v.is_empty() && (0..v.height).all(|y| v.row(y).chunks_exact(3).all(|p| p[0] >= 210 && p[1] < 60 && p[2] < 90))
    };
    match (hit(0), hit(probe.width as i32 - edge)) {
        (true, false) => Some(108),
        (false, true) => Some(988),
        _ => None,
    }
}

pub fn panel_rect(frame: Rect, x: i32) -> Rect {
    scaled(frame, x - 10, 120, 604, 1080)
}

/// [`panel_rect`]로 자른 판의 밝기, 한 판이 끝나면 숫자가 멈춘 채 0.5초쯤 걸려 까맣게 어두워짐
/// 어두워져도 띠의 색 비율은 그대로라 다른 게 비치거나 덮은 것과 갈림
pub fn glow(im: &Rgb, x: i32) -> Option<f32> {
    let s = im.height as f32 / 1080.0;
    let px = |v: i32| (v as f32 * s).round() as i32;
    let v = im.sub(Rect::new(px(if x < 540 { 508 } else { 61 }), px(28), px(30), px(8)));
    let mut sum = [0u32; 3];
    for p in (0..v.height).flat_map(|y| v.row(y).chunks_exact(3)) {
        sum.iter_mut().zip(p).for_each(|(s, &c)| *s += u32::from(c));
    }
    let [r, g, b] = sum.map(|s| s as f32 / (v.width * v.height).max(1) as f32);
    (r >= 10.0 && g < r * 0.3 && b < r * 0.45).then_some((r / 224.0).min(1.0))
}

pub fn brighten(im: &mut Rgb, glow: f32) {
    im.data.iter_mut().for_each(|v| *v = (f32::from(*v) / glow) as u8);
}

const RESULT: (i32, i32) = (1013, 71);

pub fn result_rect(frame: Rect) -> Rect {
    scaled(frame, RESULT.0, RESULT.1, 312, 125)
}

/// 매치가 끝나면 뜨는 RESULT 글자, 중간에 나가면 안 뜸
pub fn result_visible(frame: Rect, probe: RgbView<'_>) -> bool {
    // 띠가 지나갈 땐 붉은 띠에 흰 글자, 지나간 뒤엔 회색 바탕에 붉은 글자
    [0, 255].into_iter().any(|flip| {
        let mut tone = Rgb::new(probe.width, probe.height);
        let ink = (0..probe.height).flat_map(|y| probe.row(y).chunks_exact(3)).map(|p| p[0].saturating_sub(p[1]) ^ flip);
        tone.data.chunks_exact_mut(3).zip(ink).for_each(|(d, v)| d.fill(v));
        super::label(tone.view(), super::spot(RESULT, frame, 1017, 75, super::RESULT), super::RESULT, 0.80)
    })
}

// ROUND 글자 양옆은 구경할 때보다 80px 아래에 있음
fn origin(im: &Rgb) -> Option<(i32, i32)> {
    let x = (7..=13).find(|&x| red(&im.pixel(x, 42)))? as i32 + 1;
    let y = (87..=98).rev().find(|&y| red(&im.pixel(90, y)))? as i32 - 212;
    if !red(&im.pixel(510, 28)) || !red(&im.pixel(510, 82)) {
        return None;
    }
    Some((x, y))
}

fn my_side(im: &Rgb, x: i32, y: i32) -> Option<bool> {
    // 이름표 위로 파란 그림이 걸쳐도 바깥 세로선과 바탕이 둘 다 맞아야 함
    let blue = |edge, inside| {
        (948..998)
            .filter(|&j| {
                let row = |i: i32| im.pixel((x + i) as usize, (y + j) as usize);
                let [r, g, b] = row(inside);
                b.saturating_sub(r) > 48
                    && g.saturating_sub(r) > 24
                    && (edge - 4..=edge + 4).any(|i| {
                        let [r, g, b] = row(i);
                        b > 160 && g > 95 && b.saturating_sub(r) > 120
                    })
            })
            .count()
            >= 36
    };
    match (blue(-2, 15), blue(585, 567)) {
        (true, false) => return Some(false),
        (false, true) => return Some(true),
        _ => {}
    }
    // 배경 영상이 붉으면 비치는 바탕의 파랑이 묽어짐, 불투명한 양끝 선이 파랑과 주황으로 짝이 맞으면 그걸로 봄
    let line = |edge: i32, ink: fn([u8; 3]) -> bool| {
        let hit = |j: &i32| (edge - 2..=edge + 2).any(|i| ink(im.pixel((x + i) as usize, (y + j) as usize)));
        (948..998).filter(hit).count() >= 45
    };
    let blue = |[r, g, b]: [u8; 3]| b > 190 && (110..180).contains(&g) && r < 70;
    let orange = |[r, g, b]: [u8; 3]| r > 200 && (90..165).contains(&g) && b < 70;
    match (line(-2, blue), line(-2, orange), line(585, blue), line(585, orange)) {
        (true, false, false, true) => Some(false),
        (false, true, true, false) => Some(true),
        _ => None,
    }
}

fn judge(im: &Rgb, x: i32, y: i32) -> Option<Judge> {
    // 캐릭터가 오른쪽을 가려도 판정을 구분하는 첫 단어는 왼쪽에 남음
    let word = Rect::new(x + 190, y + 897, 70, 24);
    let matches = |name| super::label(im.view(), word, name, 0.94);
    let badge = im.sub(Rect::new(x + 184, y + 898, 216, 22));
    // 배지는 불투명해서 가려져도 배지색이 칸의 25% 넘게 남음, 없을 땐 배경 영상이 밝아도 0%
    let inked = (0..badge.height).flat_map(|j| badge.row(j).chunks_exact(3)).filter(|p| p[0] >= 140 && p[1] < 90).count();
    if inked * 50 < badge.width * badge.height {
        // 어두워지는 중인 배지는 색이 안 잡혀도 글자가 남음
        let faint = |name| super::label(im.view(), word, name, 0.6);
        return (!faint(super::HARD_JUDGE) && !faint(super::MAX_JUDGE)).then_some(Judge::Standard);
    }
    let v = im.sub(word);
    let (mut red, mut purple) = (0, 0);
    for p in (0..v.height).flat_map(|j| v.row(j).chunks_exact(3)) {
        if p[0] >= 140 && p[1] < 90 {
            red += usize::from(p[2] < 110);
            purple += usize::from(p[2] > 145);
        }
    }
    // 첫 단어 칸에서 배지색이 차지하는 비율은 하드 51% 이상, 맥스 60% 이상
    let min = v.width * v.height * 2 / 5;
    match (red, purple) {
        (r, 0) if r >= min && matches(super::HARD_JUDGE) => Some(Judge::Hard),
        (0, p) if p >= min && matches(super::MAX_JUDGE) => Some(Judge::Max),
        _ => None,
    }
}

fn band(im: &Rgb, x: i32, y: i32) -> Option<(u8, Difficulty)> {
    let [buttons, levels] = header::samples();
    let digit = lift(&im.crop(Rect::new(x + 12, y + 356, 26, 33)), |p| p[0].min(p[1]).min(p[2]));
    let mode = header::only(header::around(digit.view(), Rect::new(0, 0, 22, 29), (34, 44), buttons), 0.82)?;
    let text = lift(&im.crop(Rect::new(x + 431, y + 361, 130, 26)), value);
    let diff = header::only(header::around(text.view(), Rect::new(0, 0, 126, 22), (60, 11), levels), 0.78)?;
    Some((header::BUTTONS[mode], Difficulty::ALL[diff]))
}

fn number(im: &Rgb, cx: i32, cy: i32, rate: bool) -> Option<u32> {
    let cell = im.crop(Rect::new(cx - 86, cy - 24, 172, 48));
    let ink = if rate {
        lift(&cell, |p| p[0].min(p[1]).saturating_sub(p[2]))
    } else {
        lift(&cell, |p| p[0].saturating_sub(p[1].max(p[2])))
    };
    let span = width(&ink)?;
    let rows = (0..48).filter(|&j| ink.view().row(j).iter().any(|&p| p > 110)).count();
    // 앞선 쪽은 한 자리 22px, 비기거나 뒤진 쪽은 18px
    let (step, h) = match rows {
        21..=27 => (18, 30),
        28..=33 => (22, 37),
        _ => return None,
    };
    // 레이트는 소수점과 %를 합해 두 자리
    let n = (span + step / 2) / step - if rate { 2 } else { 0 };
    let min = if rate { 3 } else { 1 };
    if !(min..=5).contains(&n) {
        return None;
    }
    let mut x = 86 - n * step / 2 - if rate { step } else { 0 };
    let mut value = 0;
    for i in 0..n {
        if rate && i == n - 2 {
            x += step / 2;
        }
        let d = near(&ink, Rect::new(x, 24 - h / 2, step, h))?;
        if i == 0 && d == 0 && n > min {
            return None;
        }
        value = value * 10 + d;
        x += step;
    }
    (!rate || value <= 10_000).then_some(value)
}

pub fn panel(im: &Rgb, refs: &RefSet, verify: impl FnOnce(Pattern, Place, RgbView) -> bool) -> Option<Round> {
    let resized;
    let im = if (im.width, im.height) == (604, 1080) {
        im
    } else {
        // 띠, 재킷, 버튼과 난이도, 배지, 이름표, 레이트, BREAK 줄만
        const READ: [(usize, usize); 7] = [(26, 100), (102, 220), (230, 276), (771, 810), (822, 885), (907, 968), (1001, 1062)];
        resized = resize_bands(im.view(), 604, 1080, &READ);
        &resized
    };
    let (x, y) = origin(im)?;
    let judge = judge(im, x, y)?;
    let right = my_side(im, x, y)?;
    let jacket = im.sub(Rect::new(x + 12, y + 227, 106, 106));
    let pattern = with_jacket(jacket, refs, band(im, x, y)?)?;
    if !verify(pattern, Place { width: 106, size: 106.0, left: 0.0 }, jacket) {
        return None;
    }
    let cx = x + if right { 452 } else { 132 };
    let rate = number(im, cx, y + 1057, true)?;
    let breaks = number(im, cx, y + 1151, false)?;
    let head = lift(&im.crop(Rect::new(x + 376, y + 137, 48, 68)), |p| p[1].min(p[2]));
    let number = near(&head, Rect::new(8, 8, 32, 52));
    Some(Round { number, pattern, judge, right, rate, breaks })
}

pub fn board_probe(frame: Rect) -> Rect {
    scaled(frame, 1470, 176, 12, 146)
}

pub fn board_visible(probe: RgbView<'_>) -> bool {
    // 첫 ROUND 띠 아래에 흰 곡 제목 칸이 있음, 긴 제목은 칸 끝까지 차서 글자 위쪽 줄을 봄
    let row = |y: usize| probe.row(y * probe.height / 146);
    !probe.is_empty()
        && [10, 106].into_iter().any(|y| row(y).chunks_exact(3).all(red) && (17..=26).any(|d| row(y + d).iter().all(|&v| v > 200)))
}

/// 마지막 득점 줄의 라운드와 내 점수
pub fn board(frame: &Rgb, right: bool) -> Option<(u32, u32)> {
    // 왼쪽은 빛줄기가 지나가서 띠 오른쪽을 봄
    let band = |y: i32| part(frame, 1448, y + 10, 30, 16);
    let round = |y| band(y).is_some_and(|im| im.data.chunks_exact(3).all(red));
    let (number, y) = if round(168) {
        // 두 번째 곡이 아직이면 띠 자리에 흰 제목 칸이 있음
        let title = || part(frame, 1448, 566, 30, 12).is_some_and(|im| (0..im.height).any(|y| im.view().row(y).iter().all(|&v| v > 200)));
        if round(568) {
            (2, 746)
        } else if title() {
            (1, 346)
        } else {
            return None;
        }
    } else if round(264) && round(636) && round(1008) {
        // 최종 점수표가 차례로 뜨는 동안은 빈칸과 미플레이 표시를 구별함
        if dash(frame, 1118) && dash(frame, 1410) {
            (2, 814)
        } else {
            (3, 1187)
        }
    } else {
        return None;
    };

    // 왼쪽 점수는 오른쪽 정렬, 오른쪽 점수는 왼쪽 정렬
    let im = white(frame, if right { 1408 } else { 902 }, y - 26, 250, 52)?;
    let (start, end) = edges(&im)?;
    let span = end - start;
    // 폭 33px에 글자 위치를 옮겨 볼 여백, 홀수 폭은 정렬 방향에 맞춰 반올림
    let cell = im.sub(Rect::new(start - 8, 0, span + 16 + i32::from(right), 52));
    // 숫자가 작아 768p의 0은 0.854까지 내려감, 2등과는 0.3 가까이 벌어짐
    Some((number, score_digits_in(cell, 33, span, 0.80)?))
}

fn dash(frame: &Rgb, x: i32) -> bool {
    let Some(im) = part(frame, x, 1160, 30, 54) else { return false };
    // 미플레이 표시는 흰 가로획 14×4px
    let mut rows = 0;
    for y in 0..im.height {
        let n = im.view().row(y).chunks_exact(3).filter(|p| p.iter().all(|&v| v >= 190)).count();
        if n != 0 {
            if !(25..=34).contains(&y) {
                return false;
            }
            rows += usize::from(n >= 10);
        }
    }
    (2..=6).contains(&rows)
}
