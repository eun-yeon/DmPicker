//! 완료창 띠의 버튼 수와 난이도 판독

use std::sync::OnceLock;

use super::{lift, part};
use crate::features::dot;
use crate::geom::value;
use crate::img::{luma_feature, luma_shifts, Rect, Rgb, RgbView};
use crate::panel::Difficulty;

/// 견본 차례대로의 버튼 수
pub(super) const BUTTONS: [u8; 4] = [4, 5, 6, 8];

fn sheet() -> Rgb {
    Rgb::decode(include_bytes!("../../assets/result_header.png")).expect("header")
}

fn samples() -> &'static [[Vec<f32>; 4]; 2] {
    // 완료창 1440p 자리 그대로 놓은 견본, 숫자가 몇 픽셀만 어긋나도 900p에서 8이 기준에 못 미침
    static SAMPLES: OnceLock<[[Vec<f32>; 4]; 2]> = OnceLock::new();
    SAMPLES.get_or_init(|| {
        let sheet = sheet();
        let row = |y, w, h| {
            std::array::from_fn(|i| {
                let crop = sheet.sub(Rect::new(i as i32 * 120, y, w, h));
                luma_feature(crop, w as usize / 2, h as usize / 2)
            })
        };
        [row(0, 68, 88), row(88, 120, 22)]
    })
}

pub(super) fn pattern(frame: &Rgb) -> Option<(u8, Difficulty)> {
    let [buttons, levels] = samples();
    let read = |x, y, w: i32, h: i32, samples: &[Vec<f32>; 4]| {
        let im = part(frame, x - 2, y - 2, w + 4, h + 4)?;
        only(around(im.view(), Rect::new(0, 0, w, h), (w as usize / 2, h as usize / 2), samples), 0.82)
    };
    // 난이도 배지 테두리와 별을 빼고 안쪽 글자만 비교
    let mode = read(104, 38, 68, 88, buttons)?;
    let diff = read(945, 116, 120, 22, levels)?;
    if !tinted(part(frame, 80, 0, 8, 128)?.data.chunks_exact(3), mode) {
        return None;
    }
    Some((BUTTONS[mode], Difficulty::ALL[diff]))
}

pub(super) fn band(frame: &Rgb, x: i32) -> Option<(u8, Difficulty)> {
    // 난이도마다 글자 둘레 4px까지의 견본 칸과 띠에서의 왼쪽 끝, 바깥 띠 색이 섞이면 SC가 기준에 못 미침
    const TEXT: [(i32, i32, i32, i32); 4] = [(10, 102, 288, 113), (27, 68, 322, 75), (0, 120, 268, 133), (44, 34, 351, 38)];
    static LEVELS: OnceLock<[Vec<f32>; 4]> = OnceLock::new();
    let bright = |mut im: Rgb| {
        for p in im.data.chunks_exact_mut(3) {
            let v = value(p);
            p.fill(v);
        }
        im
    };
    let levels = LEVELS.get_or_init(|| {
        let sheet = sheet();
        std::array::from_fn(|i| {
            let (left, w, _, wide) = TEXT[i];
            let text = bright(sheet.sub(Rect::new(i as i32 * 120 + left, 88, w, 22)).resize(wide as usize, 24));
            luma_feature(text.view(), wide as usize / 2, 12)
        })
    });
    let digits = super::white(frame, x + 12, 1114, 31, 39)?;
    let mode = only(around(digits.view(), Rect::new(0, 0, 27, 35), (34, 44), &samples()[0]), 0.86)?;
    let words = bright(part(frame, x - 2, 1120, 424, 28)?);
    let diffs = std::array::from_fn(|i| {
        let (_, _, left, w) = TEXT[i];
        around(words.view(), Rect::new(left, 0, w, 24), (w as usize / 2, 12), std::slice::from_ref(&levels[i]))[0]
    });
    Some((BUTTONS[mode], Difficulty::ALL[only(diffs, 0.70)?]))
}

/// 재킷 아래나 라운드 판의 작은 띠, 견본 칸보다 사방 두 칸씩 크게 자른 버튼 숫자와 난이도 글자
pub(super) fn small(digit: &Rgb, text: &Rgb) -> Option<(u8, Difficulty)> {
    Some((BUTTONS[small_digit(digit)?], Difficulty::ALL[small_text(text)?]))
}

fn small_digit(im: &Rgb) -> Option<usize> {
    inner(lift(im, |p| p[0].min(p[1]).min(p[2])), (34, 44), &samples()[0], 0.82)
}

fn small_text(im: &Rgb) -> Option<usize> {
    inner(lift(im, value), (60, 11), &samples()[1], 0.78)
}

/// 버튼 수가 색으로 칠해진 칸
pub(super) fn colored(digit: &Rgb, text: &Rgb) -> Option<(u8, Difficulty)> {
    let button = inner(lift(digit, value), (34, 44), &samples()[0], 0.82)?;
    // 캐릭터 커서에 덮인 HARD가 SC와 0.83까지 닮음, 멀쩡한 글자는 0.88 이상
    let diff = inner(lift(text, value), (60, 11), &samples()[1], 0.86)?;
    if !tinted(strokes(digit, button), button) {
        return None;
    }
    Some((BUTTONS[button], Difficulty::ALL[diff]))
}

fn inner(im: Rgb, size: (usize, usize), samples: &[Vec<f32>; 4], floor: f32) -> Option<usize> {
    only(around(im.view(), Rect::new(0, 0, im.width as i32 - 4, im.height as i32 - 4), size, samples), floor)
}

/// 720p의 한 픽셀인 두 칸씩 사방으로 더 잘라 온 조각에서 자리마다 본 가장 닮은 값
fn around(im: RgbView<'_>, r: Rect, size: (usize, usize), samples: &[Vec<f32>]) -> [f32; 4] {
    let mut best = [0.0f32; 4];
    luma_shifts(im, r, &[0, 1, 2, 3, 4], &[0, 2, 4], size, |_, ink| {
        best.iter_mut().zip(samples).for_each(|(b, sample)| *b = b.max(dot(ink, sample)));
    });
    best
}

fn only(scores: [f32; 4], floor: f32) -> Option<usize> {
    let mut hits = (0..4).filter(|&i| scores[i] >= floor);
    let index = hits.next()?;
    hits.next().is_none().then_some(index)
}

/// 커서가 숫자를 가리면 6과 다른 버튼이 헷갈리는데, 게임이 칠하는 색은 6만 주황이라 빨강이 파랑보다 셈
/// 커서 색도 조금 섞이니 반대 색이 절반 넘게 많을 때만 잘못 읽은 것으로 침
fn tinted<'a>(ink: impl Iterator<Item = &'a [u8]>, mode: usize) -> bool {
    let (mut all, mut orange) = (0, 0);
    for p in ink {
        let (r, b) = (i32::from(p[0]), i32::from(p[2]));
        all += 1;
        // 따뜻한 필터에 살짝 물든 초록과 보라는 주황으로 안 침
        if (r - b).abs() * 4 > i32::from(value(p)) {
            orange += (r - b).signum();
        }
    }
    let off = if BUTTONS[mode] == 6 { -orange } else { orange };
    off * 2 <= all
}

/// 숫자 획이 놓인 자리의 점, 둘레에는 곡 그림이 비쳐서 색을 못 믿음
fn strokes(digit: &Rgb, button: usize) -> impl Iterator<Item = &[u8]> {
    let sample = &samples()[0][button];
    let full = sample.iter().copied().fold(0.0, f32::max);
    let at = |i: usize, cells: usize, len: usize| 2 + i * (len - 4) / cells;
    sample.iter().enumerate().filter(move |(_, &v)| v > full * 0.9).map(move |(i, _)| {
        let (x, y) = (at(i % 34, 34, digit.width), at(i / 34, 44, digit.height));
        &digit.data[(y * digit.width + x) * 3..][..3]
    })
}
