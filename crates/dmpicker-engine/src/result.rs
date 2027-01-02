//! 프리스타일과 온라인 대전의 화면 구분, 패턴과 기록 판독

pub mod ban;
mod column;
mod header;
pub mod names;
pub mod team;
pub mod versus;

use std::sync::OnceLock;

use crate::features::dot;
use crate::img::{apply_rgb, luma_feature, luma_shifts, Op1d};
use crate::music_data::digits::{match_digit, read_near};
use crate::panel::{self, Difficulty};
use crate::proof::Place;
use crate::state::DESIGN_W;
use crate::{read, state, ListGeom, Rect, RefSet, Rgb, RgbView, ScreenKind, SongId, REF_H, SEL_ROW};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Record {
    pub score: u32,
    /// 0.01% 단위
    pub rate: u32,
    pub max_combo: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Pattern {
    pub song: SongId,
    pub button: u8,
    pub diff: Difficulty,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Screen {
    List,
    Result,
    Room,
    Match,
    /// 팀 매치 결과
    Team,
    Other,
}

fn scaled(frame: Rect, x: i32, y: i32, w: i32, h: i32) -> Rect {
    let s = frame.h as f32 / REF_H;
    let px = |v: i32| (v as f32 * s).round() as i32;
    let dx = ((frame.w as f32 - DESIGN_W * s) / 2.0).round() as i32;
    Rect::new(frame.x + dx + px(x), frame.y + px(y), px(w), px(h))
}

/// 1440p 자리를 1440p 크기로 맞춰 자름
/// 정수 픽셀로 자르면 810p에서 반 픽셀 어긋나 작은 숫자를 못 읽음
pub(crate) fn part(frame: &Rgb, x: i32, y: i32, w: i32, h: i32) -> Option<Rgb> {
    let s = frame.height as f64 / f64::from(REF_H);
    let left = (frame.width as f64 - f64::from(DESIGN_W) * s) / 2.0 + f64::from(x) * s;
    let top = f64::from(y) * s;
    let span = |at: f64, len: i32| (at.floor() as i32, (at + f64::from(len) * s).ceil() as i32);
    let ((x0, x1), (y0, y1)) = (span(left, w), span(top, h));
    let r = Rect::new(x0, y0, x1 - x0, y1 - y0);
    if r.intersect(&frame.rect()) != Some(r) {
        return None;
    }
    // 1440p도 창 너비가 홀수면 가운데가 반 픽셀 밀려 보간해야 함
    if s == 1.0 && left.fract() == 0.0 {
        return Some(frame.crop(r));
    }
    let op = |len: i32, at: f64, out: i32| Op1d::window(len as usize, at - at.floor(), s, out as usize, 0.0);
    let data = apply_rgb(frame.sub(r), &op(r.w, left, w), &op(r.h, top, h));
    Some(Rgb { width: w as usize, height: h as usize, data: data.iter().map(|v| v.round() as u8).collect() })
}

const PROBE: (i32, i32) = (165, 25);
const POWER: (i32, i32) = (280, 1264);

pub fn probe_rect(frame: Rect) -> Rect {
    scaled(frame, PROBE.0, PROBE.1, 240, 105)
}

// 견본 그림에서의 위쪽 끝과 크기
const LABELS: [(i32, i32, i32); 11] = [
    (0, 174, 34), (34, 151, 38), (72, 250, 34), (106, 231, 42),
    (148, 111, 24), (172, 144, 117), (289, 70, 24), (313, 70, 24),
    (337, 304, 117), (454, 270, 34), (488, 75, 29),
];
const FREESTYLE: usize = 0;
const BUTTON_TUNES: usize = 1;
const CONTINUE: usize = 2;
const OPEN_MATCH: usize = 3;
const DJ_POWER: usize = 4;
const MAX_COMBO: usize = 5;
const HARD_JUDGE: usize = 6;
const MAX_JUDGE: usize = 7;
const RESULT: usize = 8;
const REWIND: usize = 9;
const RATE: usize = 10;

/// 작은 창에선 글자가 한 픽셀까지 밀려 찍혀서 둘레도 봄
/// 플레이 중에도 도니까 제자리가 전혀 안 닮았으면 바로 끝냄
fn label(v: RgbView<'_>, at: Rect, name: usize, min: f32) -> bool {
    let look = |dx, dy| likeness(v.sub(Rect { x: at.x + dx, y: at.y + dy, ..at }), name);
    let here = look(0, 0);
    here >= min || here >= 0.45 && (-1..=1).any(|dy| (-1..=1).any(|dx| (dx, dy) != (0, 0) && look(dx, dy) >= min))
}

fn likeness(v: RgbView<'_>, name: usize) -> f32 {
    static SAMPLES: OnceLock<[Vec<f32>; LABELS.len()]> = OnceLock::new();
    // 띠 뒤로 비치는 배경의 밝기가 좌우로 달라서 열마다 평균을 뺌
    let feature = |v: RgbView<'_>, name: usize| {
        let width = LABELS[name].1 as usize / 3;
        let mut f = luma_feature(v, width, 14);
        for x in 0..width {
            let mean = f[x..].iter().step_by(width).sum::<f32>() / 14.0;
            f[x..].iter_mut().step_by(width).for_each(|p| *p -= mean);
        }
        crate::img::normalize_luma(&mut f);
        f
    };
    // 거의 한 색인 칸은 밝기를 맞추면 옅은 얼룩도 글자처럼 닮아 보임, 어두워지는 중인 글자도 밝기 폭이 20은 넘음
    let mut tones = (0..v.height).flat_map(|y| v.row(y).chunks_exact(3)).map(|p| p.iter().map(|&c| u32::from(c)).sum::<u32>() / 3);
    let Some(first) = tones.next() else { return 0.0 };
    let (mut low, mut high) = (first, first);
    if !tones.any(|t| {
        (low, high) = (low.min(t), high.max(t));
        high - low >= 12
    }) {
        return 0.0;
    }
    let samples = SAMPLES.get_or_init(|| {
        let sheet = Rgb::decode(include_bytes!("../assets/result_labels.png")).expect("labels");
        std::array::from_fn(|i| feature(sheet.sub(Rect::new(0, LABELS[i].0, LABELS[i].1, LABELS[i].2)), i))
    });
    dot(&feature(v, name), &samples[name])
}

/// 1440p 화면의 `x`, `y`에 있는 이름표가 `from`에서 잘라 온 조각의 어디에 있는지
/// 조각을 자를 때 한 번 반올림했으니 그만큼 빼야 두 번 반올림한 한 픽셀이 안 생김
fn spot(from: (i32, i32), frame: Rect, x: i32, y: i32, name: usize) -> Rect {
    let s = frame.h as f32 / REF_H;
    let px = |v: i32| (v as f32 * s).round() as i32;
    Rect::new(px(x) - px(from.0), px(y) - px(from.1), px(LABELS[name].1), px(LABELS[name].2))
}

fn title(frame: Rect, probe: RgbView<'_>, x: i32, y: i32, name: usize, min: f32) -> bool {
    label(probe, spot(PROBE, frame, x, y, name), name, min)
}

/// `frame`은 게임 화면의 크기, `probe`는 거기서 [`probe_rect`]만 잘라 온 조각
pub fn screen(frame: Rect, probe: RgbView<'_>) -> Screen {
    if probe.width < 80 || probe.height < 35 {
        return Screen::Other;
    }
    if title(frame, probe, 224, 30, FREESTYLE, 0.78) {
        Screen::List
    } else if title(frame, probe, 175, 55, BUTTON_TUNES, 0.78) {
        Screen::Result
    } else {
        Screen::Other
    }
}

/// 혼자일 때와 둘일 때의 DJ POWER 글자가 모두 들어오는 띠
pub fn power_rect(frame: Rect) -> Rect {
    scaled(frame, POWER.0, POWER.1, 1696, 32)
}

fn my_column(frame: Rect, strip: RgbView<'_>) -> Option<i32> {
    let mut hits = [283, 416, 1723, 1856].into_iter().filter(|&x| {
        let at = spot(POWER, frame, x, 1268, DJ_POWER);
        let tag = strip.sub(at);
        // 보상 창 뒤로 비치는 흰 글자는 밝기가 111 이하
        (0..tag.height).any(|y| tag.row(y).chunks_exact(3).any(|p| p.iter().all(|&v| v >= 130)))
            && label(strip, at, DJ_POWER, 0.86)
    });
    let x = hits.next()?;
    hits.next().is_none().then_some(x)
}

fn open_match(frame: Rect, probe: RgbView<'_>) -> bool {
    // 얇은 글자라 배경에 따라 진짜 방도 0.60까지 내려가고, 치는 중 음표가 지나면 다른 화면도 0.62까지 오름
    title(frame, probe, 171, 62, OPEN_MATCH, 0.70)
}

pub fn detect(frame: Rect, probe: RgbView<'_>, power: impl FnOnce() -> Option<Rgb>, edge: impl FnOnce() -> Option<Rgb>) -> Screen {
    match screen(frame, probe) {
        Screen::Other if open_match(frame, probe) => Screen::Room,
        Screen::Other if power().is_some_and(|strip| my_column(frame, strip.view()).is_some()) => Screen::Match,
        Screen::Other if edge().is_some_and(|strip| team::row(frame, strip.view()).is_some()) => Screen::Team,
        other => other,
    }
}

pub fn room(frame: &Rgb, refs: &RefSet) -> Option<(Pattern, ListGeom, Option<Record>)> {
    if !open_match(frame.rect(), frame.sub(probe_rect(frame.rect()))) {
        return None;
    }
    let (pattern, geom) = selected_for(frame, refs, ScreenKind::OnlineList)?;
    Some((pattern, geom, crate::best::room_record(frame)))
}

pub fn match_result(frame: &Rgb, refs: &RefSet) -> Option<(Pattern, Option<Record>)> {
    let (pattern, x) = match_played(frame, refs)?;
    Some((pattern, column::record(frame, x)))
}

pub fn team_result(frame: &Rgb, refs: &RefSet) -> Option<(Pattern, Option<Record>)> {
    let (pattern, y) = team_played(frame, refs)?;
    Some((pattern, team::record(frame, y)))
}

/// 팀 매치 결과에서 친 곡과 내 줄의 위 끝
pub fn team_played(frame: &Rgb, refs: &RefSet) -> Option<(Pattern, i32)> {
    let y = team::row(frame.rect(), frame.sub(team::edge_rect(frame.rect())))?;
    Some((with_jacket(frame.sub(jacket_place(frame.rect(), Screen::Team).0), refs, team::pattern(frame, y)?)?, y))
}

/// 프리 매치 결과에서 친 곡과 내 칸이 시작하는 자리
pub fn match_played(frame: &Rgb, refs: &RefSet) -> Option<(Pattern, i32)> {
    // 작은 조각을 본 뒤 화면이 바뀔 수 있어 점수와 같은 장에서 내 칸을 찾음
    let x = my_column(frame.rect(), frame.sub(power_rect(frame.rect())))?;
    Some((with_jacket(frame.sub(jacket_place(frame.rect(), Screen::Match).0), refs, header::band(frame, x)?)?, x))
}

pub fn selected(frame: &Rgb, refs: &RefSet) -> Option<(Pattern, ListGeom)> {
    selected_for(frame, refs, ScreenKind::FreestyleList)
}

fn selected_for(frame: &Rgb, refs: &RefSet, kind: ScreenKind) -> Option<(Pattern, ListGeom)> {
    let info = state::analyze(frame);
    let geom = match info.list {
        Some(geom) if info.kind == kind && info.at_rest && geom.on_grid() => geom,
        Some(_) => return None,
        // 배경이 밝고 줄 막대도 하야면 목록을 못 찾음, 화면 종류는 이미 알아서 정해진 자리로 봄
        None => state::nominal_lists(frame.width as u32, frame.height as u32).into_iter().find(|(k, _)| *k == kind)?.1,
    };
    let button = panel::button_mode(frame, kind, &geom)?;
    let slots = info.slot_states.or_else(|| Some(panel::slot_states(frame, &panel::slots_for(kind, &geom)?)))?;
    let diff = panel::selected_difficulty(&slots)?;
    let pattern = with_jacket(frame.sub(geom.jacket_box(SEL_ROW)), refs, (button, diff))?;
    Some((pattern, geom))
}

fn tone(p: &[u8]) -> u32 {
    u32::from(p[0].min(p[1]).min(p[2]))
}

/// 밝기 합
fn sum(v: RgbView<'_>) -> u32 {
    (0..v.height).flat_map(|y| v.row(y)).map(|&c| u32::from(c)).sum()
}

/// 완료창 점수 글자의 밝기, 나가느라 까맣게 어두워지는 중에도 기록은 읽힘
/// 프리스타일과 프리 매치 점수가 겹치는 높이나 팀 매치의 점수 열만 봐서 다른 데 뜬 커서는 안 셈
pub fn glow(frame: &Rgb, screen: Screen) -> Option<f32> {
    let (x, y, w, h) = if screen == Screen::Team { (2060, team::TOP, 230, team::STEP * team::ROWS) } else { (40, 1004, 2480, 60) };
    Some(part(frame, x, y, w, h)?.data.chunks_exact(3).map(tone).max()? as f32 / 255.0)
}

/// 등급 글자가 나타났는지, 배경은 흐린 그림이라 또렷한 윤곽이 거의 없음
/// 팀 매치는 글자가 작아서 안 봄
pub fn letter(frame: &Rgb, screen: Screen) -> Option<bool> {
    const N: usize = 48;
    let area = frame.rect();
    let (x, y) = match screen {
        Screen::Result => (1170, 437),
        Screen::Match => (my_column(area, frame.sub(power_rect(area)))? + 100, 543),
        _ => return None,
    };
    let im = frame.sub(scaled(area, x, y, 220, 220)).resize(N, N);
    let sharp = (0..N * N).filter(|i| {
        let (x, y) = (i % N, i / N);
        x + 1 < N && im.pixel(x, y).iter().zip(im.pixel(x + 1, y)).any(|(&a, b)| a.abs_diff(b) > 16)
    });
    // 글자가 없으면 2.7 %까지, 나타나고 0.7초 동안은 필터로 어두워도 5.6 %부터임
    Some(sharp.count() * 100 > N * N * 4)
}

/// 상세정보가 덮거나 화면이 넘어가는 중이라 내 점수나 이름표가 `first`보다 어두운지
pub fn dimmed(first: &Rgb, later: &Rgb, screen: Screen) -> Option<bool> {
    let area = first.rect();
    if later.rect() != area {
        return None;
    }
    let score = match screen {
        Screen::Team => {
            let y = team::row(area, first.sub(team::edge_rect(area)))?;
            if team::name_dimmed(first, later, y) {
                return Some(true);
            }
            scaled(area, 2014, y + 22, 278, 60)
        }
        Screen::Match => scaled(area, my_column(area, first.sub(power_rect(area)))?, 1004, 422, 90),
        _ => scaled(area, 1000, 950, 560, 114),
    };
    let peak = |frame: &Rgb| {
        let v = frame.sub(score);
        (0..v.height).flat_map(|y| v.row(y).chunks_exact(3)).map(tone).max()
    };
    Some(peak(later)? + 5 < peak(first)?)
}

fn white(frame: &Rgb, x: i32, y: i32, w: i32, h: i32) -> Option<Rgb> {
    let mut im = part(frame, x, y, w, h)?;
    // 필터를 켠 화면은 흰 글자도 150쯤이라 칸에서 가장 밝은 값을 흰색으로 봄
    let peak = im.data.chunks_exact(3).map(tone).max()?.max(120);
    for p in im.data.chunks_exact_mut(3) {
        let v = (tone(p) * 255 / peak).saturating_sub(100) as u8;
        p.fill(v);
    }
    Some(im)
}

fn edges(im: &Rgb) -> Option<(i32, i32)> {
    let ink = |&x: &usize| (0..im.height).any(|y| im.pixel(x, y)[0] > 80);
    let left = (0..im.width).find(ink)? as i32;
    let right = (0..im.width).rfind(ink)? as i32 + 1;
    Some((left, right))
}

fn width(im: &Rgb) -> Option<i32> {
    let (left, right) = edges(im)?;
    ((left + right - im.width as i32).abs() <= 14).then_some(right - left)
}

fn score(frame: &Rgb) -> Option<u32> {
    score_digits(&white(frame, 1000, 950, 560, 114)?, 77)
}

/// 위아래로 두 줄씩 더 잘라 온 칸
fn score_digits(im: &Rgb, step: i32) -> Option<u32> {
    score_digits_in(im.view(), step, width(im)?, 0.86)
}

fn score_digits_in(im: RgbView<'_>, step: i32, span: i32, min: f32) -> Option<u32> {
    static DIGITS: OnceLock<[Vec<f32>; 10]> = OnceLock::new();
    let samples = DIGITS.get_or_init(|| {
        let im = Rgb::decode(include_bytes!("../assets/result_score.png")).expect("score");
        std::array::from_fn(|i| luma_feature(im.sub(Rect::new(i as i32 * 38, 0, 38, 55)), 24, 34))
    });
    // 가운데 정렬, 한 자리 폭은 프리스타일 77px, 프리 매치 60px
    let n = (span + step / 2) / step;
    if !(1..=7).contains(&n) {
        return None;
    }
    let mut value = 0;
    let left = im.width as i32 / 2 - n * step / 2;
    for i in 0..n {
        // 작은 창에선 글자 간격이 정수 픽셀이라 가운데에서 먼 숫자일수록 밀림
        let mut scores = [0.0f32; 10];
        let cell = Rect::new(left + i * step, 0, step, im.height as i32 - 4);
        luma_shifts(im, cell, &[-6, -4, -2, 0, 2, 4, 6], &[0, 2, 4], (24, 34), |_, ink| {
            scores.iter_mut().zip(samples).for_each(|(v, sample)| *v = v.max(dot(ink, sample)));
        });
        let d = match_digit(scores, min, 0.06)?;
        if i == 0 && d == 0 && n > 1 {
            return None;
        }
        value = value * 10 + d;
    }
    (value <= 1_000_000).then_some(value)
}

/// 작은 창은 글자 간격 반올림으로 옆으로, 16:10 모니터는 아래로 두 픽셀까지 밀림
fn near(im: &Rgb, r: Rect) -> Option<u32> {
    read_near(im.view(), r, 3, 0.80, 0.04)
}

/// 점수에서 나올 레이트가 그 자리에 떠 있는지, 배지가 % 기호를 가려도 됨
/// 점수가 올라가는 동안에도 레이트는 먼저 끝나 있어서 덜 올라간 점수는 안 맞음
fn rate_fits(im: &Rgb, score: u32) -> bool {
    // 숫자 25px, 소수점 10px, 퍼센트 기호 34px
    let n = (score / 100).max(100).ilog10() as i32 + 1;
    let start = 103 - (25 * n + 44) / 2;
    (0..n).all(|i| {
        let x = start + i * 25 + if i >= n - 2 { 10 } else { 0 };
        near(im, Rect::new(x, 3, 25, 42)) == Some(score / 100 / 10u32.pow((n - 1 - i) as u32) % 10)
    })
}

// 숫자는 빨강 성분이 가장 강함, 배경이 붉을 땐 빨강의 밝기로 봐야 갈림
const TONES: [fn(&[u8]) -> u8; 2] = [|p| p[0].saturating_sub(p[1].min(p[2])), |p| p[0]];

/// 배경을 바닥으로 내리고 글자만 밝게, 숫자가 차지하는 넓이는 절반이 안 됨
pub(crate) fn lift(im: &Rgb, tone: fn(&[u8]) -> u8) -> Rgb {
    let tones: Vec<u8> = im.data.chunks_exact(3).map(tone).collect();
    let mut sorted = tones.clone();
    sorted.sort_unstable();
    let floor = sorted[sorted.len() * 2 / 5];
    let span = u32::from(sorted[sorted.len() - 1] - floor).max(1);
    let mut out = Rgb::new(im.width, im.height);
    for (p, t) in out.data.chunks_exact_mut(3).zip(tones) {
        p.fill((u32::from(t.saturating_sub(floor)) * 255 / span) as u8);
    }
    out
}

/// 작은 창에선 옆 숫자가 칸 오른쪽 가장자리로 번져서 거긴 빈칸 판정에서 뺌
fn blank_digit(cell: RgbView<'_>) -> bool {
    (0..cell.height).all(|y| (0..cell.width * 5 / 6).all(|x| cell.pixel(x, y)[0] <= 110))
}

/// 오른쪽 끝이 `last` 칸에 맞춰진 숫자
/// 왼쪽으로 빛줄기가 지나가서 오른쪽부터 빈칸이 나올 때까지 읽음
fn count(im: &Rgb, last: Rect) -> Option<u32> {
    TONES.iter().find_map(|&tone| {
        let im = lift(im, tone);
        let mut value = 0;
        for j in 0..6 {
            let r = Rect { x: last.x - j * last.w, ..last };
            if j > 0 && blank_digit(im.sub(r)) {
                return Some(value);
            }
            value += near(&im, r)? * 10u32.pow(j as u32);
        }
        None
    })
}

fn judgements(frame: &Rgb) -> Option<[u32; 12]> {
    let im = part(frame, 432, 376, 136, 480)?;
    let mut counts = [0; 12];
    for (i, n) in counts.iter_mut().enumerate() {
        *n = count(&im.crop(Rect::new(0, i as i32 * 40, 136, 40)), Rect::new(108, 2, 20, 35))?;
    }
    Some(counts)
}

// 여러 번 써도 한 번만 깎임
const CONTINUED: u64 = 10_000;
const REWOUND: u64 = 100_000;

/// 일시정지했다가 이어서 치거나 되감으면 오른쪽 위에 뜨는 칸의 감점, 두 칸은 같은 자리에 뜸
fn penalty(frame: &Rgb) -> Option<u64> {
    let im = part(frame, 1980, 299, 278, 42)?;
    let near = |name: usize| {
        let at = |i: i32| Rect::new(3 + i % 3, 3 + i / 3, LABELS[name].1, LABELS[name].2);
        (0..9).map(|i| likeness(im.sub(at(i)), name)).fold(0.0, f32::max)
    };
    // 칸이 없으면 0.3 아래, 두 이름은 서로 0.79까지 닮아서 더 닮은 쪽으로 봄
    let (continued, rewound) = (near(CONTINUE), near(REWIND));
    Some(if continued.max(rewound) < 0.6 {
        0
    } else if continued > rewound {
        CONTINUED
    } else {
        REWOUND
    })
}

fn verified(counts: &[u32; 12], score: u32, penalty: u64) -> Option<Record> {
    let weights = [100, 90, 80, 70, 60, 50, 40, 30, 20, 10, 1, 0];
    let total: u64 = counts.iter().copied().map(u64::from).sum();
    let sum: u64 = counts.iter().zip(weights).map(|(&n, w)| u64::from(n) * w).sum();
    // 소수점 이하는 버리고 표시값과 정확히 맞는 경우만 채택
    let lost = (10_000 * sum).checked_div(total)?.checked_sub(u64::from(score))?;
    // 이어서 친 판은 MAX COMBO가 되지만 되감은 판은 BREAK가 0이어도 안 됨
    let max_combo = counts[11] == 0 && penalty != REWOUND;
    (lost == penalty).then_some(Record { score, rate: score / 100, max_combo })
}

/// 결과 화면 `screen`의 재킷 칸과 그 안에서 재킷이 놓인 자리
pub fn jacket_place(frame: Rect, screen: Screen) -> (Rect, Place) {
    let (x, y, size) = if screen == Screen::Team { (1600, 107, 120) } else { (940, 19, 80) };
    let s = frame.h as f32 / REF_H;
    let r = scaled(frame, x, y, size, size);
    let left = frame.x as f32 + (frame.w as f32 - DESIGN_W * s) / 2.0 + x as f32 * s;
    (r, Place { width: r.w as usize, size: size as f32 * s, left: left - r.x as f32 })
}

/// 완료창에서 친 곡, 점수가 다 올라가기 전에도 보임
pub fn played(frame: &Rgb, refs: &RefSet) -> Option<Pattern> {
    with_jacket(frame.sub(jacket_place(frame.rect(), Screen::Result).0), refs, header::pattern(frame)?)
}

fn with_jacket(crop: RgbView<'_>, refs: &RefSet, (button, diff): (u8, Difficulty)) -> Option<Pattern> {
    let jacket = read::read_crop(crop, refs);
    if !jacket.sure || jacket.is_random {
        return None;
    }
    Some(Pattern { song: jacket.top_id()?, button, diff })
}

pub fn read_result(frame: &Rgb) -> Option<Record> {
    let score = score(frame)?;
    if !rate_fits(&white(frame, 1176, 808, 208, 48)?, score) {
        return None;
    }
    verified(&judgements(frame)?, score, penalty(frame)?)
}

