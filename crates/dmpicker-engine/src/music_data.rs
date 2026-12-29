//! MUSIC DATA 한 곡의 4B·5B·6B·8B 기록

pub(crate) mod digits;
mod ink;

pub use ink::{CellInk, Ink, StoredInk};

use std::sync::OnceLock;

use crate::features::{dot, jacket_feature};
use crate::img::{luma_feature, Rect, Rgb, RgbView};
use crate::proof::Place;
use crate::read::{read_crop, RowRead, SURE_MARGIN};
use crate::{Feature, RefSet, SongId, RANDOM_ID, REF_H};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cell {
    Empty,
    Verified {
        score: u32,
        max_combo: bool,
    },
    /// rate는 0.01% 단위, 읽지 못한 값은 None
    Review {
        score: Option<u32>,
        rate: Option<u16>,
        max_combo: bool,
    },
}

/// [버튼 모드][난이도], 난이도는 NM·HD·MX·SC 순
pub type Table = [[Cell; 4]; 4];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    Up,
    Down,
}

// MUSIC DATA에는 랜덤 항목이 없어서 곡 번호로 쓸 수 없는 이 값으로 빈자리를 구분
pub const UNKNOWN: SongId = RANDOM_ID;

#[derive(Clone)]
pub struct Selection {
    pub id: SongId,
    pub jacket: Rect,
    pub feature: Box<Feature>,
}

/// 기록 영역의 폭과 그 안에서 재킷 왼쪽 끝 (1440p)
const AREA_W: f32 = 1690.0;
const JACKET_X: i32 = 1190;

/// 2560×1440에서 (790, 340)부터 1690×910px, 가로가 긴 창은 가운데 16:9 기준
/// 나머지 좌표는 모두 이 영역 왼쪽 위 기준
pub fn area_rect(frame: Rect) -> Rect {
    let s = frame.h as f32 / REF_H;
    let left = (frame.w as f32 / 2.0 - 490.0 * s).floor() as i32;
    Rect::new(frame.x + left, frame.y + (340.0 * s).round() as i32, (AREA_W * s).round() as i32, (910.0 * s).round() as i32)
}

/// 포인터가 들어오면 게임이 그린 커서가 표나 목록을 가리는 자리
/// 커서 그림은 1440p에서 포인터 오른쪽 아래로 80×114px이고 화면 크기에 비례함
pub fn pointer_rect(frame: Rect) -> Rect {
    right_of(frame, FIRST_COLUMN - CURSOR[0], CURSOR[1])
}

// 1440p에서 커서 그림 80×114px에 여유를 둔 크기
const CURSOR: [i32; 2] = [90, 130];

/// 포인터가 `(x, y)`에 있을 때 게임이 그린 커서가 덮는 자리, `height`는 게임 화면 높이
pub fn cursor_rect(height: i32, x: i32, y: i32) -> Rect {
    let [w, h] = CURSOR.map(|v| (v as f32 * height as f32 / REF_H).round() as i32);
    Rect::new(x, y, w, h)
}

/// 마우스를 올리기만 해도 곡이 바뀌는 오른쪽 목록
/// 1440p에서 잰 범위는 (1195, 90)부터 (1655, 880)까지, 사방으로 조금 넉넉하게 잡음
pub fn list_rect(frame: Rect) -> Rect {
    right_of(frame, 1165, 0)
}

/// 기록 영역에서 `left`부터 오른쪽 끝까지, 위로 `up`만큼 더
fn right_of(frame: Rect, left: i32, up: i32) -> Rect {
    let area = area_rect(frame);
    let [left, up] = [left, up].map(|v| (v as f32 * frame.h as f32 / REF_H).round() as i32);
    Rect::new(area.x + left, area.y - up, area.w - left, area.h + up)
}

pub fn area(frame: &Rgb) -> Option<RgbView<'_>> {
    let r = area_rect(frame.rect());
    (r.intersect(&frame.rect()) == Some(r)).then(|| frame.sub(r))
}

fn scale(area: RgbView<'_>) -> f32 {
    area.width as f32 / AREA_W
}

fn scaled(area: RgbView<'_>, x: i32, y: i32, w: i32, h: i32) -> Rect {
    let px = |v: i32| (v as f32 * scale(area)).round() as i32;
    Rect::new(px(x), px(y), px(w), px(h))
}

// 점수, 레이트, 콤보 표 사이의 세로 간격과 한 칸 크기
const SECTION: i32 = 160;
const FIRST_COLUMN: i32 = 449;
const FIELD_W: i32 = 160;
const FIELD_H: i32 = 29;
const FIELD_PITCH: i32 = 32;
// 보조 숫자는 플레이 수·콤보·DJ POWER, 콤보 칸은 오른쪽 MAX 배지 앞까지라 160px 중 100px만 봄
const COUNT_SECTIONS: [i32; 3] = [-1, 2, 3];
const COUNT_W: i32 = 100;

/// 한 패턴의 점수부터 콤보까지, 확인할 때 원본을 잘라 쓸 영역
pub fn cell_rect(area: RgbView<'_>, mode: usize, diff: usize) -> Rect {
    let [x, y] = cell_origin(mode, diff);
    scaled(area, x, y, FIELD_W, 2 * SECTION + FIELD_H)
}

// 4B NORMAL 점수 칸 (449, 294), 모드마다 오른쪽 166px, 난이도마다 아래로 32px
fn cell_origin(mode: usize, diff: usize) -> [i32; 2] {
    [FIRST_COLUMN + 166 * mode as i32, 294 + FIELD_PITCH * diff as i32]
}

fn field_rects(area: RgbView<'_>, mode: usize, diff: usize) -> [Rect; 3] {
    let r = cell_rect(area, mode, diff);
    std::array::from_fn(|section| {
        let dy = ((SECTION * section as i32) as f32 * scale(area)).round() as i32;
        Rect::new(r.x, r.y + dy, r.w, (FIELD_H as f32 * scale(area)).round() as i32)
    })
}

pub fn read_table(area: RgbView<'_>) -> Table {
    std::array::from_fn(|mode| {
        std::array::from_fn(|diff| {
            let [score, rate, combo] = field_rects(area, mode, diff).map(|r| area.sub(r));
            let high = digits::text(score);
            let rate = digits::text(rate);
            if high.is_none() && rate.is_none() {
                return Cell::Empty;
            }
            let score = high.and_then(|t| t.score());
            let rate = rate.and_then(|t| t.rate(score == Some(1_000_000)));
            let max_combo = digits::max_combo(combo);
            match (score, rate, max_combo) {
                (Some(score), Some(r), Some(max_combo)) if score / 100 == r as u32 => Cell::Verified { score, max_combo },
                _ => Cell::Review { score, rate, max_combo: max_combo.unwrap_or(false) },
            }
        })
    })
}

/// 판독할 숫자가 없는 표에서도 같은 패턴의 점수와 레이트에 미플레이 표시가 남음
pub fn has_empty_marks(area: RgbView<'_>) -> bool {
    let dash = |r: Rect| {
        // 1440p에서 가로획 중심은 칸 왼쪽에서 20px, 위에서 15px
        let mark = area.sub(r).sub(scaled(area, 13, 9, 15, 12));
        (0..mark.height).any(|y| mark.row(y).windows(6).step_by(3).any(|pair| pair.iter().all(|&c| c > 180)))
    };
    (0..4).any(|m| (0..4).any(|d| {
        let [score, rate, _] = field_rects(area, m, d);
        dash(score) && dash(rate)
    }))
}

/// 같은 레이트라도 원점수는 다를 수 있음, 판독 실패는 갱신 근거에서 뺌
pub fn table_changed(prev: &Table, now: &Table) -> bool {
    use Cell::*;
    prev.iter().flatten().zip(now.iter().flatten()).any(|(a, b)| match (a, b) {
        (Verified { score: x, .. }, Verified { score: y, .. }) => x != y,
        (Empty, Verified { .. }) | (Verified { .. }, Empty) => true,
        _ => false,
    })
}

/// 점수 말고도 곡마다 다른 숫자들, 모든 패턴의 플레이 수와 콤보와 DJ POWER
/// 만점이 많으면 이웃한 두 곡의 점수가 모두 같기도 해서 이걸로 가름
pub fn counts(area: RgbView<'_>) -> Vec<u8> {
    let mut out = Vec::new();
    for i in 0..16 {
        let r = cell_rect(area, i / 4, i % 4);
        for section in COUNT_SECTIONS {
            let v = area.sub(Rect {
                y: r.y + ((SECTION * section) as f32 * scale(area)).round() as i32,
                w: r.w * COUNT_W / FIELD_W,
                h: (FIELD_H as f32 * scale(area)).round() as i32,
                ..r
            });
            for y in 0..v.height {
                out.extend(v.row(y).chunks_exact(3).map(|p| p[0].min(p[1]).min(p[2])));
            }
        }
    }
    out
}

/// 배경이 움직여도 어두운 채라 흰 획이 생기거나 없어진 픽셀만 셈
/// 숫자 하나만 달라도 720p에서 4픽셀은 바뀜
pub fn counts_changed(prev: &[u8], now: &[u8]) -> bool {
    prev.len() == now.len() && prev.iter().zip(now).filter(|(a, b)| a.abs_diff(**b) > 100).nth(3).is_some()
}

/// 커서 하나로는 같이 못 가리는 두 칸에서 보조 숫자가 바뀌었는지
/// 표 위를 지나는 게임 커서는 1440p에서 76×104px 안만 바꿈, 곡이 바뀌면 표 곳곳이 같이 바뀜
pub fn counts_spread(prev: &[u8], now: &[u8]) -> bool {
    let blocks = 16 * COUNT_SECTIONS.len();
    if prev.len() != now.len() || prev.is_empty() || prev.len() % blocks != 0 {
        return false;
    }
    let size = prev.len() / blocks;
    let changed: Vec<[i32; 2]> = prev
        .chunks_exact(size)
        .zip(now.chunks_exact(size))
        .enumerate()
        .filter(|(_, (a, b))| counts_changed(a, b))
        .map(|(k, _)| {
            let cell = k / COUNT_SECTIONS.len();
            let [x, y] = cell_origin(cell / 4, cell % 4);
            [x, y + SECTION * COUNT_SECTIONS[k % COUNT_SECTIONS.len()]]
        })
        .collect();
    changed.iter().any(|a| {
        changed.iter().any(|b| (a[0] - b[0]).abs() - COUNT_W >= CURSOR[0] || (a[1] - b[1]).abs() - FIELD_H >= CURSOR[1])
    })
}

struct Label {
    image: &'static [u8],
    feature: OnceLock<(i32, i32, Vec<f32>)>,
}

impl Label {
    const fn new(image: &'static [u8]) -> Self {
        Self { image, feature: OnceLock::new() }
    }

    fn matches(&self, area: RgbView<'_>, x: i32, y: i32, threshold: f32) -> bool {
        self.compare(area, x, y, threshold, |v| luma_feature(v, 24, 14))
    }

    fn compare(&self, area: RgbView<'_>, x: i32, y: i32, threshold: f32, extract: fn(RgbView<'_>) -> Vec<f32>) -> bool {
        let (w, h, sample) = self.feature.get_or_init(|| {
            let im = Rgb::decode(self.image).expect("label");
            (im.width as i32, im.height as i32, extract(im.view()))
        });
        let r = scaled(area, x, y, *w, *h);
        for dy in [0, -1, 1] {
            for dx in [0, -1, 1] {
                let v = area.sub(Rect::new(r.x + dx, r.y + dy, r.w, r.h));
                if !v.is_empty() && dot(&extract(v), sample) >= threshold {
                    return true;
                }
            }
        }
        false
    }
}

/// 보이는 머리글 수와 전환 키가 보이는지
fn markers(area: RgbView<'_>) -> (usize, bool) {
    static BUTTON: Label = Label::new(include_bytes!("../assets/music_button.png"));
    static SPACE: Label = Label::new(include_bytes!("../assets/music_space.png"));
    let headers = (0..3).filter(|i| BUTTON.matches(area, 459, 266 + i * SECTION, 0.80)).count();
    (headers, SPACE.matches(area, 1179, 62, 0.80))
}

pub fn is_music_data(area: RgbView<'_>) -> bool {
    // 단축키를 누를 때는 마우스가 머리글 하나나 전환 키를 가릴 수 있음
    let (headers, space) = markers(area);
    headers + usize::from(space) >= 3
}

pub fn can_scan(area: RgbView<'_>) -> bool {
    // 키 입력 전엔 포인터를 비운 상태라 네 곳 모두 확인 가능, 전환 키는 넘친 곡명이 덮기도 함
    let (headers, space) = markers(area);
    headers == 3 && (space || title_spills(area))
}

/// 긴 곡명이 칸에서 잘리지 않고 전환 키와 탭 이름까지 덮었는지
/// 창 크기를 바꾼 뒤 가끔 나오고 다른 곡으로 옮길 때까지 그대로임
pub fn title_spills(area: RgbView<'_>) -> bool {
    // 곡명 칸과 전환 키 사이, 평소엔 흰 글자가 없음
    let gap = area.sub(scaled(area, 1102, 40, 74, 32));
    let white = (0..gap.height).flat_map(|y| gap.row(y).chunks_exact(3)).filter(|p| p.iter().all(|&c| c > 170)).count();
    white * 50 > gap.width * gap.height
}

fn play_markers(frame: &Rgb) -> usize {
    static MOST: Label = Label::new(include_bytes!("../assets/music_most_played.png"));
    static CLASS: Label = Label::new(include_bytes!("../assets/music_dj_class.png"));
    let Some(v) = area(frame) else { return 0 };

    // PLAY DATA가 선택됐을 때만 왼쪽까지 노란 밑줄이 이어짐
    // 커서가 일부를 가려도 남는 길이로 확인
    let s = frame.height as f32 / REF_H;
    let left = (frame.width as f32 * 0.5 - 1080.0 * s).round() as i32;
    let line = frame.sub(Rect::new(left, (336.0 * s).round() as i32, (440.0 * s).round() as i32, 1));
    if line.is_empty() || line.row(0).chunks_exact(3).filter(|p| p[0] > 215 && p[1] > 155 && p[2] < 85).count() <= line.width / 2 {
        return 0;
    }

    usize::from(MOST.matches(v, 1154, 19, 0.80)) + usize::from(CLASS.matches(v, 544, 75, 0.80))
}

pub fn is_play_data(frame: &Rgb) -> bool {
    play_markers(frame) >= 1
}

pub fn can_switch(frame: &Rgb) -> bool {
    play_markers(frame) == 2
}

const FILTER_X: i32 = 1247;
const FILTER_Y: i32 = 64;

/// 탭을 넘긴 뒤 글자가 멈췄는지 볼 앞부분, 다음 탭 이름은 제외
pub fn filter_label(area: RgbView<'_>) -> Vec<f32> {
    luma_feature(area.sub(scaled(area, FILTER_X, FILTER_Y, 60, 32)), 30, 16)
}

const NAME_W: usize = 66;
const NAME_H: usize = 8;
pub type FilterName = [u8; NAME_W * NAME_H];

// 이름 앞부분만 보면 숫자 하나가 다른 탭이 겹쳐서 끝까지 4px 간격으로 기억
pub fn filter_name(area: RgbView<'_>) -> FilterName {
    let v = area.sub(scaled(area, FILTER_X, FILTER_Y, 264, 32));
    std::array::from_fn(|i| v.pixel(i % NAME_W * v.width / NAME_W, i / NAME_W * v.height / NAME_H)[0])
}

// 빨강 채널의 최대 차이가 같은 탭은 16 이하, 서로 다른 탭은 152 이상
pub fn same_filter(a: &FilterName, b: &FilterName) -> bool {
    a.iter().zip(b).all(|(x, y)| x.abs_diff(*y) < 100)
}

pub fn is_all(area: RgbView<'_>) -> bool {
    static ALL: Label = Label::new(include_bytes!("../assets/music_all.png"));
    // 긴 곡명의 흰 획이 필터 위에 겹쳐도 노란 글자만 비교
    // 겹친 ALL은 0.91, 다른 탭은 최대 0.84
    ALL.compare(area, FILTER_X, FILTER_Y, 0.90, |v| {
        let mut ink = v.to_rgb();
        for p in ink.data.chunks_exact_mut(3) {
            let yellow = p[0].saturating_sub(p[2]);
            p.fill(yellow);
        }
        luma_feature(ink.view(), 24, 14)
    })
}

// 재킷 위쪽 모서리 사이 간격, 줄마다 반올림하면 아래로 갈수록 밀림
const PITCH: f32 = 82.8;
const FIRST_TOP: f32 = 135.0;
const STRIPE_X: f32 = 1272.0;

// 위로 스크롤한 뒤에도 첫 자리에 선택이 올 수 있어 위로 잘린 줄까지 확인
pub fn steps_to_first(area: RgbView<'_>, selection: &Selection) -> Option<usize> {
    no_stripe(area, 105.0).then(|| row_index(selection.jacket.y as f32 / scale(area)) as usize)
}

pub fn is_first_row(area: RgbView<'_>, selection: &Selection) -> bool {
    steps_to_first(area, selection) == Some(0)
}

pub fn is_last_row(area: RgbView<'_>, selection: &Selection) -> bool {
    // 맨 아래에서도 다음 줄의 색 띠가 y 872부터 조금 보임
    no_stripe(area, (selection.jacket.y as f32 / scale(area) + PITCH + 4.0).min(872.0))
}

fn no_stripe(area: RgbView<'_>, top: f32) -> bool {
    // 아래로 잘린 띠 좌우 7px에서 같은 채널 차이는 56 이상, 빈 바탕은 2 이하
    let s = scale(area);
    let x = (STRIPE_X * s).round() as i32;
    let y = (top * s).round() as i32;
    let strip = area.sub(Rect::new(x - 7, y, 15, (13.0 * s).round() as i32));
    (0..strip.height).all(|i| {
        let row = strip.row(i);
        (0..3).all(|c| {
            let values = row[c..].iter().copied().step_by(3);
            values.clone().max().unwrap() - values.min().unwrap() < 24
        })
    })
}

// 위로 복귀한 뒤에는 선택 줄 아래에 아직 표를 읽지 않은 곡이 보임
pub fn at_scroll_row(selection: &Selection, height: i32) -> bool {
    row_index(selection.jacket.y as f32 * REF_H / height as f32) == 8.0
}

fn row_index(top: f32) -> f32 {
    ((top - FIRST_TOP) / PITCH).round()
}

// 스크롤 방향과 양 끝에서 줄 격자가 달라짐, 재킷 오른쪽 색 띠에서 첫 온전한 줄을 찾음
fn first_row(area: RgbView<'_>) -> Option<f32> {
    let s = scale(area);
    // 재킷 오른쪽 띠 가운데, 필터를 피해 y 90부터 확인
    let x = (STRIPE_X * s).round() as usize;
    let mut start = None;
    let mut tops = Vec::new();
    for y in (90.0 * s) as usize..area.height {
        if area.value(x, y) > 150 {
            start.get_or_insert(y);
        } else if let Some(t) = start.take() {
            let len = (y - t) as f32 / s;
            // 80px 띠에서 위아래가 잘린 줄 제외
            if (70.0..86.0).contains(&len) {
                let top = t as f32 / s;
                // 스크롤 중에도 첫 줄 윗변은 135px 근처
                tops.push(top - row_index(top) * PITCH);
            }
        }
    }
    tops.sort_unstable_by(f32::total_cmp);
    tops.get(tops.len() / 2).copied()
}

// 펼쳐지기 시작한 왼쪽 40px부터 확인
// 검은 배너는 배경과 채널 차이가 2뿐일 때가 있어 가운데 색이 들어간 부분도 봄
fn banner(area: RgbView<'_>, y: usize) -> bool {
    let s = scale(area);
    [1278, 1440].into_iter().any(|left| {
        let mut edge = 0;
        for x in (left..left + 40).step_by(2) {
            let x = (x as f32 * s).round() as usize;
            let a = area.pixel(x, y - 2);
            let b = area.pixel(x, y + 3);
            if (0..3).any(|i| a[i].abs_diff(b[i]) >= 4) {
                edge += 1;
            }
        }
        edge >= 10
    })
}

pub fn jacket_rows(area: RgbView<'_>) -> impl Iterator<Item = Rect> + '_ {
    let s = scale(area);
    let first = first_row(area);
    (0..9).map_while(move |k| {
        // 재킷은 한 변 80px, 세로 위치만 스크롤에 따라 달라짐
        let mut r = scaled(area, JACKET_X, 0, 80, 80);
        r.y = ((first? + PITCH * k as f32) * s).round() as i32;
        (r.y + r.h <= area.height as i32).then_some(r)
    })
}

/// 다시 대조할 때 쓰는 재킷 자리, [`jacket_rows`]의 칸 기준
pub fn jacket_place(frame: Rect) -> Place {
    let s = frame.h as f32 / REF_H;
    let area = area_rect(Rect::new(0, 0, frame.w, frame.h));
    let scale = area.w as f32 / AREA_W;
    // 재킷 왼쪽 끝은 화면 가운데에서 오른쪽으로 700px
    let left = frame.w as f32 / 2.0 + 700.0 * s + 0.25;
    Place { width: (80.0 * scale).round() as usize, size: 80.0 * s, left: left - (area.x as f32 + (JACKET_X as f32 * scale).round()) }
}

fn sure_id(read: &RowRead) -> Option<SongId> {
    read.top_id().filter(|&id| read.sure && id != RANDOM_ID)
}

// 어두운 재킷 4,776개의 보정 전 최저 0.6668
// 약한 후보가 반 픽셀 이동만으로 확정되지 않게 원본 점수도 확인
pub fn read_dark_jacket(area: RgbView<'_>, r: Rect, refs: &RefSet) -> RowRead {
    let read = read_crop(area.sub(r), refs);
    if read.sure || read.margin() < SURE_MARGIN
        || read.top().is_none_or(|c| c.score < 0.66)
    {
        return read;
    }
    let padded = area.sub(Rect::new(r.x, r.y - 1, r.w, r.h + 2));
    let large = padded.resize(padded.width * 2, padded.height * 2);
    for dy in [-1, 1] {
        let shifted = read_crop(large.sub(Rect::new(0, 2 + dy, r.w * 2, r.h * 2)), refs);
        if shifted.sure && shifted.top_id() == read.top_id() {
            return shifted;
        }
    }
    read
}

pub const TAIL_ROWS: usize = 6;

/// 아래쪽에서 온전히 보이는 줄만 사용, 멈췄을 때는 실제 선택 줄까지
pub fn tail(area: RgbView<'_>, refs: &RefSet, end: Option<&Selection>) -> Option<Vec<SongId>> {
    let rows = tail_slots(area, refs, end);
    (!rows.contains(&UNKNOWN)).then_some(rows)
}

/// [`tail`]이 읽는 줄들의 재킷 칸
pub fn tail_rows(area: RgbView<'_>, end: Option<&Selection>) -> Vec<Rect> {
    // 표보다 네 곡 늦었다가 한 번에 따라와도 직전 끝 줄이 하나 겹쳐야 함
    let mut rows: Vec<_> = jacket_rows(area)
        .take_while(|r| match end {
            Some(sel) => r.y <= sel.jacket.y,
            // 첫 스크롤 전에는 아홉째 재킷이 y 874까지 내려옴
            None => r.y + r.h <= (874.0 * scale(area)).round() as i32,
        })
        .collect();
    rows.drain(..rows.len().saturating_sub(TAIL_ROWS));
    rows
}

/// 번호가 없는 줄은 구간을 되짚을 때만 한 자리로 셈
pub fn tail_slots(area: RgbView<'_>, refs: &RefSet, end: Option<&Selection>) -> Vec<SongId> {
    tail_rows(area, end).into_iter().map(|r| {
        if let Some(sel) = end.filter(|sel| sel.jacket == r) {
            return sel.id;
        }
        sure_id(&read_dark_jacket(area, r, refs)).unwrap_or(UNKNOWN)
    }).collect()
}

pub fn selected(area: RgbView<'_>, refs: &RefSet) -> Option<Selection> {
    selected_row(area, refs).filter(|s| s.id != UNKNOWN)
}

/// 곡 번호가 없어도 실제 선택 표시와 이웃 재킷은 확인할 수 있음
pub fn selected_row(area: RgbView<'_>, refs: &RefSet) -> Option<Selection> {
    let mut best = 0;
    let mut chosen = None;
    // 테두리가 밝기 판정에 섞이지 않게 사방 6px 제외
    let edge = (6.0 * scale(area)).round() as i32;
    for r in jacket_rows(area) {
        let inner = area.sub(Rect::new(r.x + edge, r.y + edge, r.w - 2 * edge, r.h - 2 * edge));
        let (mut lo, mut red, mut bright) = (255, 255, 0);
        for y in 0..inner.height {
            for rgb in inner.row(y).chunks_exact(3) {
                red = red.min(rgb[0]);
                for &c in rgb {
                    lo = lo.min(c);
                    bright += i32::from(c > 170);
                }
            }
        }
        // 흐린 줄은 최대 164, 한 픽셀의 세 채널만 튄 건 제외
        // 노란 배경 위에선 흐린 줄도 파랑이 0까지 내려감
        // 이때 빨강 최솟값은 60 이상, 실제 선택된 어두운 재킷은 33 이하
        let rank = if bright >= 4 { 2 } else if lo <= 3 && red <= 40 { 1 } else { 0 };
        if rank > best {
            best = rank;
            chosen = Some(r);
        } else if rank == best {
            chosen = None;
        }
    }
    let jacket = chosen.filter(|r| banner(area, r.y as usize))?;
    Some(selection(area, jacket, refs))
}

/// 선택된 줄만 원본만큼 뚜렷하고 나머지는 흐리게 깔림, 원본과의 명암 비로 찾은 선택 줄
/// 밝은 곳도 검은 곳도 없는 재킷은 [`selected_row`]가 못 찾음, `art`는 곡의 원본 재킷
/// 실측으로 선택된 줄은 0.84 이상, 나머지는 0.67 이하
pub fn vivid_row(area: RgbView<'_>, refs: &RefSet, art: impl Fn(SongId) -> Option<Rgb>) -> Option<Selection> {
    let mut rows = jacket_rows(area).filter_map(|r| {
        let found = selection(area, r, refs);
        let original = contrast(art(found.id)?.view());
        // 거의 한 가지 색인 재킷은 뒤에 비친 배경이 더 뚜렷함
        (original >= 12.0 && contrast(area.sub(r)) >= original * 0.75).then_some(found)
    });
    rows.next().filter(|_| rows.next().is_none())
}

/// 재킷 안쪽 밝기의 표준편차, 크기가 달라도 견줄 수 있게 잘게 줄여서 잼
fn contrast(jacket: RgbView<'_>) -> f32 {
    let edge = jacket.width as i32 / 12;
    let inner = Rect::new(edge, edge, jacket.width as i32 - 2 * edge, jacket.height as i32 - 2 * edge);
    let small = jacket.sub(inner).resize(16, 16);
    let luma: Vec<f32> = small.data.chunks_exact(3).map(|p| 0.299 * p[0] as f32 + 0.587 * p[1] as f32 + 0.114 * p[2] as f32).collect();
    let mean = luma.iter().sum::<f32>() / luma.len() as f32;
    (luma.iter().map(|v| (v - mean).powi(2)).sum::<f32>() / luma.len() as f32).sqrt()
}

fn selection(area: RgbView<'_>, jacket: Rect, refs: &RefSet) -> Selection {
    let read = read_crop(area.sub(jacket), refs);
    Selection { id: sure_id(&read).unwrap_or(UNKNOWN), jacket, feature: read.feature }
}

pub fn same_jacket(prev: &Selection, now: &Selection) -> bool {
    prev.id == now.id && (prev.id != UNKNOWN || dot(prev.feature.as_ref(), now.feature.as_ref()) >= crate::read::SURE_SCORE)
}

pub fn movement(area: RgbView<'_>, prev: &Selection, now: &Selection, dir: Direction) -> Option<usize> {
    if same_jacket(prev, now) {
        return Some(0);
    }
    let sign = if dir == Direction::Down { -1.0 } else { 1.0 };
    // 어두운 줄은 720p에서 같은 재킷도 0.54까지 떨어짐
    // 한 칸과 두 칸을 같이 보고 차이가 클 때만 이동으로 침
    let similarity = |step: f32| {
        let mut r = now.jacket;
        r.y += (sign * PITCH * scale(area) * step).round() as i32;
        let crop = area.sub(r);
        if crop.height != r.h as usize {
            return 0.0;
        }
        dot(&jacket_feature(crop), prev.feature.as_ref())
    };
    let one = similarity(1.0);
    let two = similarity(2.0);
    if one.max(two) < 0.50 || (one - two).abs() < crate::read::SURE_MARGIN {
        return None;
    }
    Some(if one > two { 1 } else { 2 })
}
