//! 버서스와 래더에서 제외할 곡을 고르는 화면 판독

use std::ops::Range;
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
/// 난이도 칸은 반투명해서 버튼마다 다른 무늬가 비침, 그 버튼의 무늬가 깔린 견본끼리 견줘야 글자로만 갈림
/// 색은 필터나 HDR에 따라 바뀌어서 안 봄
fn strip(frame: &Rgb, i: usize) -> Option<(u8, Difficulty)> {
    static SAMPLES: OnceLock<(Vec<Piece>, [Vec<Piece>; 4])> = OnceLock::new();
    let (buttons, levels) = SAMPLES.get_or_init(|| {
        let sheet = Rgb::decode(include_bytes!("../../assets/ban_strips.png")).expect("strips");
        // 버튼은 숫자부터 난이도 칸 앞까지, 난이도는 칸 테두리 안쪽
        (pieces(&sheet, 0, (0, 0), (25, 3)), std::array::from_fn(|mode| pieces(&sheet, 107 * mode as i32, (124, 11), (20, 1))))
    });
    let im = part(frame, column(i), 785, 228, 42)?;
    let at = shift(&im, buttons, (0..5, 0..5));
    let gain = gain(&im, levels, at);
    // 막 나타나는 카드는 무늬가 반올림에 묻혀서 다른 버튼처럼 보임, 화면 전체가 이만큼 어두울 때도 [`bans`]가 못 알아봄
    if gain < 0.06 {
        return None;
    }
    let mode = button(&im, buttons, at, gain)?;
    let levels = &levels[mode];
    // 카드마다 소수 자리가 달라서 한 칸까지는 다시 맞춤
    let at = shift(&im, levels, (at.0 - 1..at.0 + 2, at.1 - 1..at.1 + 2));
    Some((header::BUTTONS[mode], Difficulty::ALL[level(&im, levels, at, gain)?]))
}

/// 띠의 한 조각에서 본 네 견본
struct Piece {
    /// 사방 두 칸까지 밀어 보기 전의 왼쪽 위 자리
    at: Rect,
    looks: [Vec<f32>; 4],
    /// 글자가 제대로 들어온 견본은 30을 넘고 빈칸은 2 안팎
    depth: [f32; 4],
    /// 이만큼 닮으면 그 견본이라는 증거가 됨, 글자가 안 갈리는 조각은 닿지 않게 2
    proof: [f32; 4],
}

const PIECE: i32 = 19;
const SIDE: usize = PIECE as usize;
/// 커서 옆으로 조금만 보여도 쓸 수 있게 촘촘히 겹쳐 자름
const STEP: i32 = 4;

/// `skip`은 견본 그림에서 그 버튼의 난이도 칸까지 건너뛸 너비
fn pieces(sheet: &Rgb, skip: i32, (x, y): (i32, i32), (across, down): (i32, i32)) -> Vec<Piece> {
    (0..across * down).map(|k| {
        let at = Rect::new(x + k % across * STEP, y + k / across * PIECE / 2, PIECE, PIECE);
        let view = |i| sheet.sub(Rect { x: at.x + skip + 2, y: at.y + 2 + i as i32 * 42, ..at });
        let depth: [f32; 4] = std::array::from_fn(|i| depth(view(i)));
        // 커서의 까만 데도 빈칸 같아서, 빈칸은 다른 견본에 다 글자가 있는 자리에서 더 또렷이 닮아야 함
        let proof = std::array::from_fn(|i| match depth[i] {
            30.0.. => 0.8,
            _ if (0..4).all(|other| other == i || depth[other] >= 30.0) => 0.9,
            _ => 2.0,
        });
        Piece { at, looks: std::array::from_fn(|i| luma_feature(view(i), SIDE, SIDE)), depth, proof }
    }).collect()
}

/// 명암, 화소 밝기의 표준편차
fn depth(v: RgbView<'_>) -> f32 {
    let (mut sum, mut square) = (0u32, 0u32);
    for p in (0..v.height).flat_map(|y| v.row(y).chunks_exact(3)) {
        let l = p.iter().map(|&c| u32::from(c)).sum::<u32>();
        sum += l;
        square += l * l;
    }
    let count = (v.width * v.height) as f32;
    let mean = sum as f32 / count;
    (square as f32 / count - mean * mean).max(0.0).sqrt() / 3.0
}

/// 띠가 밀린 만큼, 어느 견본이든 가장 잘 맞는 자리
/// 견본마다 따로 찾으면 커서 조각이나 찢어진 화면이 엉뚱한 견본과 닮는 자리까지 찾아냄
fn shift(im: &Rgb, pieces: &[Piece], (dxs, dys): (Range<i32>, Range<i32>)) -> (i32, i32) {
    let inside = |r: Range<i32>| r.filter(|d| (0..5).contains(d)).collect::<Vec<i32>>();
    let (dxs, dys) = (inside(dxs), inside(dys));
    let mut fits = vec![[0.0f32; 4]; dxs.len() * dys.len()];
    // 안 겹치는 조각만 봐도 같은 자리가 나옴
    let first = pieces[0].at;
    for p in pieces.iter().filter(|p| (p.at.x - first.x) % (5 * STEP) == 0 && (p.at.y - first.y) % PIECE == 0) {
        let mut fits = fits.iter_mut();
        luma_shifts(im.view(), p.at, &dxs, &dys, (SIDE, SIDE), |_, ink| {
            fits.next().unwrap().iter_mut().zip(&p.looks).for_each(|(fit, look)| *fit += (dot(ink, look) - 0.5).max(0.0));
        });
    }
    let fit = |k: usize| fits[k].into_iter().fold(0.0, f32::max);
    let best = (0..fits.len()).max_by(|&a, &b| fit(a).total_cmp(&fit(b))).unwrap();
    (dxs[best / dys.len()], dys[best % dys.len()])
}

/// 카드가 보이는 진하기, 난이도 글자에서 가장 닮은 조각이 견본보다 흐린 만큼
/// 어두운 카드에 커서만 밝게 걸치기도 해서 띠의 가장 밝은 화소로는 못 정함
/// 글자가 덮이면 크게 빗나가기도 해서 너무 진한 조각과 거의 까만 카드를 거르는 데만 씀
fn gain(im: &Rgb, levels: &[Vec<Piece>; 4], at: (i32, i32)) -> f32 {
    let mut best = (0.0, 0.0);
    for k in 0..levels[0].len() {
        let r = levels[0][k].at;
        luma_shifts(im.view(), r, &[at.0], &[at.1], (SIDE, SIDE), |_, ink| {
            let seen = depth(im.sub(Rect { x: r.x + at.0, y: r.y + at.1, ..r }));
            for (look, &depth) in levels.iter().flat_map(|l| l[k].looks.iter().zip(&l[k].depth)) {
                let like = dot(ink, look);
                if depth >= 30.0 && like > best.0 {
                    best = (like, seen / depth);
                }
            }
        });
    }
    best.1
}

/// 견본마다 `floor`를 넘게 닮은 만큼 더한 점수와, `sure`가 닮은 정도와 다른 견본보다 앞선 정도를 보고 그 견본이라고 믿은 조각의 자리
/// 커서 가장자리는 획이나 무늬처럼 보여도 어중간하게만 닮아서, 닮은 만큼 점수를 더하면 또렷한 글자와 갈림
/// 명암을 맞춰 모양만 견주면 흐린 무늬가 커서 가장자리와도 닮아서, 그 카드의 견본보다 두 배 넘게 진하면 안 닮은 걸로 침
fn tally(im: &Rgb, pieces: &[Piece], at: (i32, i32), gain: f32, floor: f32, sure: impl Fn(f32, f32, f32) -> bool) -> [(f32, Vec<Rect>); 4] {
    let mut sum = [const { (0.0, Vec::new()) }; 4];
    for p in pieces {
        luma_shifts(im.view(), p.at, &[at.0], &[at.1], (SIDE, SIDE), |_, ink| {
            let like = p.looks.each_ref().map(|look| dot(ink, look));
            let seen = depth(im.sub(Rect { x: p.at.x + at.0, y: p.at.y + at.1, ..p.at }));
            for (i, (score, found)) in sum.iter_mut().enumerate() {
                if seen > p.depth[i] * 2.0 * gain + 0.3 {
                    continue;
                }
                *score += (like[i] - floor).max(0.0);
                let rival = (0..4).filter(|&other| other != i).map(|other| like[other]).fold(0.0, f32::max);
                if sure(like[i], like[i] - rival, p.proof[i]) {
                    found.push(p.at);
                }
            }
        });
    }
    sum
}

/// 겹친 조각은 커서 끝 한 곳에 함께 속아서, 안 겹치는 두 곳이 그 버튼만 닮아야 믿음
/// 커서가 카드를 거의 다 가리면 어느 버튼도 점수가 없다시피 해서, 그중 1등이라도 0.5점은 넘어야 함
fn button(im: &Rgb, pieces: &[Piece], at: (i32, i32), gain: f32) -> Option<usize> {
    let sum = tally(im, pieces, at, gain, 0.85, |like, lead, _| like >= 0.85 && lead >= 0.15);
    let apart = |found: &[Rect]| found.iter().any(|a| found.iter().any(|b| b.x - a.x >= PIECE || b.y - a.y >= PIECE));
    (0..4).find(|&i| apart(&sum[i].1) && sum[i].0 >= 0.5 && (0..4).all(|other| other == i || sum[i].0 > sum[other].0 * 1.5))
}

/// 커서가 글자를 다 덮으면 양옆 끝만으로도 점수가 차서, 글자가 갈리는 조각이 하나는 맞아야 함
fn level(im: &Rgb, pieces: &[Piece], at: (i32, i32), gain: f32) -> Option<usize> {
    let sum = tally(im, pieces, at, gain, 0.7, |like, lead, proof| like >= proof && lead >= 0.3);
    (0..4).find(|&i| !sum[i].1.is_empty() && sum[i].0 >= 1.0 && (0..4).all(|other| other == i || sum[i].0 > sum[other].0 * 2.0))
}

/// `i`번째 곡, 제외한 곡은 재킷을 X가 덮어서 대개 못 읽음
pub fn song(frame: &Rgb, refs: &RefSet, i: usize) -> Option<Pattern> {
    with_jacket(frame.sub(jacket_rect(frame.rect(), i)), refs, strip(frame, i)?)
}
