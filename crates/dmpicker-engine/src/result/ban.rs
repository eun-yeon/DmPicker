//! 버서스와 래더에서 제외할 곡을 고르는 화면 판독

use std::sync::OnceLock;

use super::{header, label, part, scaled, spot, with_jacket, Pattern, RATE};
use crate::features::dot;
use crate::img::{luma_feature, luma_shifts};
use crate::panel::Difficulty;
use crate::proof::Place;
use crate::state::DESIGN_W;
use crate::{Rect, RefSet, Rgb, RgbView, REF_H};

/// 1440p에서의 곡 칸 폭
const WIDTH: i32 = 241;

/// `i`번째 곡 칸의 가운데, 화면을 여섯으로 나눈 선
fn center(i: usize) -> f32 {
    (i as f32 + 1.0) * DESIGN_W / 6.0
}

/// 그 칸의 왼쪽 끝
fn column(i: usize) -> i32 {
    (center(i) - WIDTH as f32 / 2.0).round() as i32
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

/// 한 번에 찍어 두면 되는 자리, [`probe_rect`]·[`edge_rect`]·[`cross_rect`]가 모두 들어옴
pub fn area_rect(frame: Rect) -> Rect {
    probe_rect(frame).union(&edge_rect(frame)).union(&cross_rect(frame))
}

/// `i`번째 곡의 재킷
pub fn jacket_rect(frame: Rect, i: usize) -> Rect {
    scaled(frame, column(i), 545, WIDTH, 240)
}

/// 다시 맞춰 볼 `i`번째 재킷의 정사각형 칸과 그 안에서 재킷이 놓인 자리
/// 재킷은 칸보다 1 좁은 240이고 칸 가운데에 놓임
pub fn jacket_place(frame: Rect, i: usize) -> (Rect, Place) {
    let s = frame.h as f32 / REF_H;
    let r = jacket_rect(frame, i);
    let side = r.w.min(r.h);
    let left = frame.x as f32 + (frame.w as f32 - DESIGN_W * s) / 2.0 + (center(i) - 120.0) * s;
    (Rect::new(r.x, r.y, side, side), Place { width: side as usize, size: 240.0 * s, left: left - r.x as f32 })
}

/// 노란 테두리가 있는 곡
/// 구경하러 들어가도 첫 곡에 0.2초쯤 떴다 사라져서 [`choosing`]일 때만 믿을 것
/// 커서 그림이 가려도 테두리는 절반 넘게 남음
pub fn picked(frame: Rect, edge: RgbView<'_>) -> Option<usize> {
    let yellow = |p: &&[u8]| p[0].min(p[1]) > 130 && p[2] < p[0].min(p[1]) / 2;
    (0..5).find(|&i| {
        let jacket = jacket_rect(frame, i);
        let card = edge.sub(Rect::new(jacket.x - edge_rect(frame).x, 0, jacket.w, edge.height as i32));
        (0..card.height).flat_map(|y| card.row(y).chunks_exact(3)).filter(yellow).count() > card.width * card.height / 3
    })
}

/// 제외할 곡을 고르는 사람에게만 나오는 SELECT / OK 안내 줄의 위 끝과 바로 위의 판
pub fn guide_rect(frame: Rect) -> Rect {
    scaled(frame, 40, 978, 2480, 32)
}

/// 안내 줄이 있어서 내가 고르는 화면, 테두리보다 0.1초 넘게 먼저 나오고 구경할 땐 없음
/// 줄은 뒤의 판을 0.22배로 어둡게 하고 대비를 낮춘 화면에서도 0.75배 밑임, 글과 색은 언어나 필터에 따라 달라서 안 봄
/// 화면 밖이거나 대비를 높여서 둘 다 새까마면 알 수 없어서 있는 걸로 침
pub fn choosing(guide: RgbView<'_>) -> bool {
    let (w, h) = (guide.width as i32 / 8, guide.height as i32);
    let tone = |i: i32, y: i32, h: i32| mean(guide.sub(Rect::new(i * w, y, w, h)));
    // 커서나 배경 무늬가 걸친 조각이 있어도 됨
    (0..8).filter(|&i| tone(i, h * 11 / 16, h * 5 / 16) <= tone(i, 0, h / 2) * 0.75).count() > 4
}

fn mean(v: RgbView<'_>) -> f32 {
    let sum: u32 = (0..v.height).flat_map(|y| v.row(y)).map(|&c| u32::from(c)).sum();
    sum as f32 / (v.width * v.height * 3) as f32
}

/// 곡마다 제외됐는지, 커서가 가렸거나 걸친 칸은 None, 절반 넘게 안 보이면 다른 화면
/// 제외한 곡은 꼬리표까지 절반 밝기로 어두워짐
pub fn bans(frame: Rect, probe: RgbView<'_>) -> Option<[Option<bool>; 5]> {
    let tones: [Option<[f32; 4]>; 5] = std::array::from_fn(|i| {
        let at = spot(STRIP, frame, column(i), 917, RATE);
        let (w, h) = (at.w / 2, at.h / 2);
        label(probe, at, RATE, 0.8).then(|| std::array::from_fn(|q| mean(probe.sub(Rect::new(at.x + q as i32 % 2 * w, at.y + q as i32 / 2 * h, w, h)))))
    });
    let mut seen: Vec<[f32; 4]> = tones.into_iter().flatten().collect();
    if seen.len() < 3 {
        return None;
    }
    // 흰 캐릭터 커서가 걸친 꼬리표는 더 밝아서, 두 번째로 밝은 것과 견줌
    let bright: [f32; 4] = std::array::from_fn(|q| {
        seen.sort_by(|a, b| b[q].total_cmp(&a[q]));
        seen[1][q]
    });
    // 제외하면 네 조각이 다 0.65배 밑으로 어두워지고, 까만 커서가 걸쳐도 덜 가린 조각은 0.85배가 넘음
    Some(tones.map(|t| match t?.iter().zip(bright).filter(|&(t, bright)| *t < bright * 0.75).count() {
        0 => Some(false),
        4 => Some(true),
        _ => None,
    }))
}

/// 다섯 재킷의 제외 표시 X가 뾰족한 끝만 빼고 모두 들어오는 띠
pub fn cross_rect(frame: Rect) -> Rect {
    scaled(frame, 366, 613, 1828, 104)
}

/// 곡마다 재킷에 제외 표시 X가 있는지, `bans`는 [`bans`]로 읽은 꼬리표
/// 막 제외한 곡은 커서가 X 위에 남아 있어서, 꼬리표까지 어두워졌으면 절반만 보여도 됨
/// 꼬리표는 카드가 뒤늦게 나타날 때도 어두워서 그것만으론 모름
pub fn crosses(frame: Rect, strip: RgbView<'_>, bans: [Option<bool>; 5]) -> [bool; 5] {
    let (s, at) = (frame.h as f32 / REF_H, cross_rect(frame));
    if (strip.width, strip.height) != (at.w as usize, at.h as usize) {
        return [false; 5];
    }
    // 띠 안에서 화면 왼쪽 끝과 X 가운데 높이
    let left = (frame.x - at.x) as f32 + (frame.w as f32 - DESIGN_W * s) / 2.0;
    let middle = (frame.y - at.y) as f32 + 665.0 * s;
    std::array::from_fn(|i| {
        let center = left + center(i) * s;
        // 팔의 붉기와, 팔 사이에서 가장 붉은 데
        let (mut arms, mut gap) = (Vec::new(), -255);
        for y in 0..strip.height {
            let down = (y as f32 + 0.5 - middle).abs() / s;
            for (x, p) in strip.row(y).chunks_exact(3).enumerate().skip((center - 60.0 * s) as usize).take((120.0 * s) as usize) {
                // 팔의 가운데 선은 45도 선에서 2만큼 안쪽에 있음
                let off = ((x as f32 + 0.5 - center).abs() / s - down + 2.0).abs();
                let tone = i32::from(p[0]) - i32::from(p[1]);
                if off <= 3.0 {
                    arms.push(tone);
                } else if off >= 26.0 {
                    gap = gap.max(tone);
                }
            }
        }
        // 화면이 어두워지거나 필터를 켜면 X도 옅어져서 색을 정해 두지 않고 팔끼리 견줌
        // X는 고르게 붉고, 제외돼서 어두워진 재킷은 X의 0.6배까지만 붉음
        let Some(&top) = arms.iter().max() else { return false };
        let red = |tone: i32| tone * 5 >= top * 4;
        // X가 없는 재킷은 팔 자리가 많아야 0.15, 밀리거나 커서가 걸쳐도 0.38만 붉고, 손 모양 커서가 가린 X는 0.61부터 붉음
        let need = if bans[i] == Some(true) { 10 } else { 17 };
        !red(gap) && arms.iter().filter(|&&tone| red(tone)).count() * 20 >= arms.len() * need
    })
}

/// 재킷 아래 띠의 버튼 수와 난이도, 견본 그림의 줄마다 [`header::BUTTONS`]와 [`Difficulty::ALL`]의 차례
/// 글자만 보면 커서가 걸친 8이 6으로 읽혀서 둘레의 무늬까지 조각으로 나눠 봄
/// 색은 필터나 HDR에 따라 바뀌어서 안 봄
fn strip(frame: &Rgb, i: usize) -> Option<(u8, Difficulty)> {
    static SAMPLES: OnceLock<[Vec<Piece>; 2]> = OnceLock::new();
    let [buttons, levels] = SAMPLES.get_or_init(|| {
        let sheet = Rgb::decode(include_bytes!("../../assets/ban_strips.png")).expect("strips");
        // 버튼은 숫자부터 난이도 칸 앞까지, 난이도는 칸 테두리 안쪽
        [pieces(&sheet, 0, 0, 6, 2), pieces(&sheet, 124, 11, 5, 1)]
    });
    let im = part(frame, column(i), 785, 228, 42)?;
    let mode = elect(&im, buttons, header::small_digit(&im.crop(Rect::new(10, 6, 25, 31))))?;
    let diff = elect(&im, levels, header::small_text(&im.crop(Rect::new(120, 11, 107, 23))))?;
    Some((header::BUTTONS[mode], Difficulty::ALL[diff]))
}

/// 띠의 한 조각에서 본 네 견본
struct Piece {
    /// 사방 두 칸까지 밀어 보기 전의 왼쪽 위 자리
    at: Rect,
    looks: [Vec<f32>; 4],
}

const PIECE: i32 = 19;
const SIDE: usize = PIECE as usize;

fn pieces(sheet: &Rgb, x: i32, y: i32, across: i32, down: i32) -> Vec<Piece> {
    (0..across * down).map(|k| {
        let at = Rect::new(x + k % across * PIECE, y + k / across * PIECE, PIECE, PIECE);
        let look = |i| luma_feature(sheet.sub(Rect { x: at.x + 2, y: at.y + 2 + i as i32 * 42, ..at }), SIDE, SIDE);
        Piece { at, looks: std::array::from_fn(look) }
    }).collect()
}

/// 견본 하나만 뚜렷이 닮은 조각마다 한 표, 글자 전체를 읽은 것 (`whole`)도 한 표
/// 커서의 가장자리도 한 조각쯤은 다른 견본과 닮아서 두 표부터, 2위의 두 배를 넘어야 믿음
fn elect(im: &Rgb, pieces: &[Piece], whole: Option<usize>) -> Option<usize> {
    let seen: Vec<Vec<[f32; 4]>> = pieces.iter().map(|p| {
        let mut seen = Vec::new();
        luma_shifts(im.view(), p.at, &[0, 1, 2, 3, 4], &[0, 1, 2, 3, 4], (SIDE, SIDE), |_, ink| seen.push(p.looks.each_ref().map(|look| dot(ink, look))));
        seen
    }).collect();
    // 띠가 밀린 만큼은 조각마다 같아서 견본마다 한 자리로 정함
    let place: [usize; 4] = std::array::from_fn(|i| {
        let fit = |k: usize| seen.iter().map(|s| (s[k][i] - 0.5).max(0.0)).sum::<f32>();
        (0..seen[0].len()).max_by(|&a, &b| fit(a).total_cmp(&fit(b))).unwrap()
    });
    let clear = |s: &Vec<[f32; 4]>| {
        let like: [f32; 4] = std::array::from_fn(|i| s[place[i]][i]);
        (0..4).find(|&i| like[i] >= 0.85 && (0..4).all(|other| other == i || like[i] - like[other] >= 0.15))
    };
    let mut votes = [0; 4];
    whole.into_iter().chain(seen.iter().filter_map(clear)).for_each(|i| votes[i] += 1);
    (0..4).find(|&i| votes[i] >= 2 && (0..4).all(|other| other == i || votes[i] > votes[other] * 2))
}

/// `i`번째 곡, 제외한 곡은 재킷을 X가 덮어서 대개 못 읽음
pub fn song(frame: &Rgb, refs: &RefSet, i: usize) -> Option<Pattern> {
    with_jacket(frame.sub(jacket_rect(frame.rect(), i)), refs, strip(frame, i)?)
}
