use std::sync::OnceLock;

use crate::features::dot;
use crate::img::{luma_feature, luma_shifts, normalize_luma, Rect, Rgb, RgbView};

// 1440p 점수, 레이트, 콤보 한 칸, 점수와 레이트는 이 크기로 맞춰서 읽음
const CELL_W: usize = super::FIELD_W as usize;
const CELL_H: usize = super::FIELD_H as usize;
// 1440p 칸 기준 숫자 한 자리 견본 폭 12px
const W: usize = 12;
// 숫자와 100% 견본 공통 높이 20px
const H: usize = 20;
// 점수 칸 왼쪽에서 첫 숫자까지 15.5px
const FIRST: f32 = 15.5;
// 160px 중 오른쪽 PERFECT 배지 자리를 뺀 120px만 판독
const WIDTH: usize = 120;
// 만점일 때 소수점 없이 붙어 나오는 100% 견본 폭 52px
const PERFECT: usize = 52;
const MIN_SCORE: f32 = 0.78;
const MIN_GAP: f32 = 0.04;

struct Samples {
    digits: [Vec<f32>; 10],
    perfect: Vec<f32>,
}

fn samples() -> &'static Samples {
    static SAMPLES: OnceLock<Samples> = OnceLock::new();
    SAMPLES.get_or_init(|| {
        let png = Rgb::decode(include_bytes!("../../assets/music_digits.png")).expect("digits");
        let part = |x: usize, w: usize| luma_feature(png.sub(Rect::new(x as i32, 0, w as i32, H as i32)), w, H);
        Samples { digits: std::array::from_fn(|i| part(i * W, W)), perfect: part(10 * W, PERFECT) }
    })
}

fn compare_digit(scores: &mut [f32; 10], feature: &[f32]) {
    for (score, sample) in scores.iter_mut().zip(&samples().digits) {
        *score = score.max(dot(feature, sample));
    }
}

pub(crate) fn match_digit(mut scores: [f32; 10], min_score: f32, min_gap: f32) -> Option<u32> {
    let (digit, &best) = scores.iter().enumerate().max_by(|a, b| a.1.total_cmp(b.1))?;
    scores[digit] = 0.0;
    let gap = best - scores.into_iter().fold(0.0, f32::max);
    (best >= min_score && gap >= min_gap).then_some(digit as u32)
}

/// 사방 `reach` 픽셀 안에서 가장 잘 맞는 자리로 읽음
pub(crate) fn read_near(row: RgbView<'_>, r: Rect, reach: i32, min_score: f32, min_gap: f32) -> Option<u32> {
    find_digit(row, r, reach, min_score, min_gap).map(|(digit, _)| digit)
}

/// [`read_near`]와 같되 옆으로 얼마나 밀려 있었는지도 돌려줌
pub(crate) fn find_digit(row: RgbView<'_>, r: Rect, reach: i32, min_score: f32, min_gap: f32) -> Option<(u32, i32)> {
    let mut scores = [0.0f32; 10];
    let mut best = (0.0, 0);
    let around: Vec<_> = (-reach..=reach).collect();
    luma_shifts(row, r, &around, &around, (W, H), |x, ink| {
        compare_digit(&mut scores, ink);
        let top = scores.iter().copied().fold(0.0, f32::max);
        if top > best.0 {
            best = (top, x);
        }
    });
    match_digit(scores, min_score, min_gap).map(|digit| (digit, best.1))
}

pub(super) struct Text {
    right: f32,
    pitch: f32,
    ink: Vec<f32>,
}

/// 노란 배경이 움직여도 흰 획만 남도록 가장 약한 채널로 봄
pub(super) fn text(cell: RgbView<'_>) -> Option<Text> {
    let mut im = if (cell.width, cell.height) == (CELL_W, CELL_H) { cell.to_rgb() } else { cell.resize(CELL_W, CELL_H) };
    let mut right = 0;
    let mut rows = 0;
    for row in im.data.chunks_exact_mut(CELL_W * 3) {
        let mut seen = false;
        for (x, p) in row.chunks_exact_mut(3).take(WIDTH).enumerate() {
            let v = p[0].min(p[1]).min(p[2]);
            if v > 180 {
                right = right.max(x + 1);
                seen = true;
            }
            // 가는 획이 사라지면 작은 3의 왼쪽이 1과 구분되지 않음
            p.fill(v.saturating_sub(110));
        }
        rows += usize::from(seen);
    }
    // 가로획 하나인 미플레이 표시와 아예 그려지지 않은 칸
    if rows < 6 {
        return None;
    }
    // 칸 전체를 한 번만 흐리게 하고 자리마다 잘라 씀
    let ink = luma_feature(im.sub(Rect::new(0, 0, WIDTH as i32, CELL_H as i32)), WIDTH, CELL_H);
    // 게임은 숫자 간격을 원본 픽셀로 반올림해서 찍음
    let scale = cell.width as f32 / CELL_W as f32;
    let pitch = (W as f32 * scale).round() / scale;
    Some(Text { right: right as f32, pitch, ink })
}

impl Text {
    fn window(&self, x: usize, y: usize, dst: &mut [f32]) {
        let width = dst.len() / H;
        for (j, row) in dst.chunks_exact_mut(width).enumerate() {
            let i = (y + j) * WIDTH + x;
            row.copy_from_slice(&self.ink[i..i + width]);
        }
        normalize_luma(dst);
    }

    fn digit(&self, x: f32) -> Option<u32> {
        let mut scores = [0.0_f32; 10];
        let mut buf = [0.0; W * H];
        // 낮은 해상도에서 기준 위치보다 위아래로도 밀림
        for y in 2..=8 {
            for left in x.round() as i32 - 3..=x.round() as i32 + 3 {
                if !(0..=(WIDTH - W) as i32).contains(&left) {
                    continue;
                }
                self.window(left as usize, y, &mut buf);
                compare_digit(&mut scores, &buf);
            }
        }
        match_digit(scores, MIN_SCORE, MIN_GAP)
    }

    pub(super) fn score(&self) -> Option<u32> {
        // 444처럼 획이 붙는 숫자가 있어 글자 폭으로 자릿수를 셈
        let width = self.right - FIRST;
        let n = (width / self.pitch).round() as i32;
        if !(1..=7).contains(&n) {
            return None;
        }
        // 픽셀 반올림 오차가 마지막 자리에 쌓이지 않게 실제 글자 폭을 등분
        let advance = width / n as f32;
        let mut score = 0;
        for i in 0..n {
            score = score * 10 + self.digit(FIRST + advance * i as f32)?;
        }
        (score <= 1_000_000).then_some(score)
    }

    pub(super) fn rate(&self, perfect: bool) -> Option<u16> {
        // 만점은 소수점 없이 100% 뒤에 배지가 붙음
        if perfect {
            let mut buf = [0.0; PERFECT * H];
            for y in 2..=8 {
                for left in 39..=53 {
                    self.window(left, y, &mut buf);
                    if dot(&buf, &samples().perfect) >= 0.80 {
                        return Some(10_000);
                    }
                }
            }
            return None;
        }
        // 등급마다 폭이 달라 % 오른쪽 끝부터 거꾸로 읽음
        let hundredths = self.right - 28.5;
        let tenths = hundredths - self.pitch;
        // 소수점이 숫자 사이에 5px 차지
        let ones = tenths - self.pitch - 5.0;
        let tens = ones - self.pitch;
        let frac = self.digit(hundredths)? + 10 * self.digit(tenths)?;
        // 한 자리면 십의 자리 위치가 등급 뒤의 빗금과 겹침
        let high = if tens >= 38.5 { self.digit(tens)? } else { 0 };
        Some((frac + 100 * self.digit(ones)? + 1000 * high) as u16)
    }
}

pub(super) fn max_combo(cell: RgbView<'_>) -> Option<bool> {
    let x = (cell.width * 112 / CELL_W) as i32;
    let right = (cell.width * 158 / CELL_W) as i32;
    let badge = cell.sub(Rect::new(x, 0, right - x, cell.height as i32));
    max_badge(badge)
}

pub(crate) fn max_badge(badge: RgbView<'_>) -> Option<bool> {
    let (mut blue, mut white) = (0, 0);
    for y in 0..badge.height {
        for p in badge.row(y).chunks_exact(3) {
            blue += usize::from(p[2] > 180 && p[2].saturating_sub(p[0]) > 60);
            white += usize::from(p[0].min(p[1]).min(p[2]) > 180);
        }
    }
    // 채도가 낮아지면 배지의 파란 바탕보다 흰 글자가 오래 남음
    let present = |count: usize| count * 20 > badge.width * badge.height;
    let blue = present(blue);
    (blue == present(white)).then_some(blue)
}
