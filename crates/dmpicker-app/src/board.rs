//! 앱 창의 성과표: 고른 버튼의 채보를 층마다 두 칸으로 늘어놓음, 거르는 메뉴는 `board_filter`

use std::collections::BTreeMap;
use std::ops::Range;

use dmpicker_engine::SongId;
use dmpicker_search::{Diff, Mode, Song};
use windows::core::{Interface, Result};
use windows::Win32::Graphics::Direct2D::Common::{D2D1_GRADIENT_STOP, D2D_RECT_F};
use windows::Win32::Graphics::Direct2D::{ID2D1Bitmap1, ID2D1Brush};

use crate::board_filter::{Menu, Part};
use crate::catalog::chart_text;
use crate::client::Find;
use crate::gfx::{color, pt, rect, with_alpha, FAINT, SUB, TEXT};
use crate::live_text;
use crate::popup::{self, lay, Badges, Paint, Popup, SegThumb};
use crate::scroll::Scroll;
use crate::side::inside;
use crate::upload::Chart;
use crate::varchive::{feat::floor_text, Badge, Record};

/// 층 이름은 줄 하나 높이의 아래쪽에 붙음, 높이가 같아야 어디까지 굴려도 줄이 반쯤 걸치지 않음
const HEAD_Y: f32 = 20.0;
const HEAD_H: f32 = lay::ROW_H - HEAD_Y;
/// 기록 없는 채보의 재킷
const UNPLAYED: f32 = 0.4;

type Records = BTreeMap<(u32, Diff), Record>;

struct Cell {
    chart: Chart,
    title: String,
    composer: String,
    /// 없으면 안 친 채보
    rate: Option<(String, Option<Badge>)>,
    level: String,
}

enum Line {
    /// 층과 그 옆 글
    Head(String, String),
    /// 나란히 놓이는 칸 하나나 둘
    Cells(Range<usize>),
}

#[derive(Clone, Copy, PartialEq)]
struct Made {
    mode: Mode,
    filter_rev: u32,
    find_rev: u32,
    memo_rev: u32,
}

pub(crate) struct Board {
    pub mode: Mode,
    pub tabs: SegThumb,
    pub menu: Menu,
    pub find: Find,
    pub scroll: Scroll,
    /// 버튼마다 굴려 둔 줄 수
    places: [f32; 4],
    made: Option<Made>,
    records: Option<Records>,
    cells: Vec<Cell>,
    lines: Vec<Line>,
    /// 곡 데이터가 있음
    pub any: bool,
    /// 곡 데이터가 바뀜
    pub stale: bool,
}

impl Board {
    pub fn new(place: popup::Place) -> Self {
        Self {
            mode: Mode::B4,
            tabs: SegThumb::new(),
            menu: Menu::new(place),
            find: Find::default(),
            scroll: Scroll::new(),
            places: [0.0; 4],
            made: None,
            records: None,
            cells: Vec::new(),
            lines: Vec::new(),
            any: false,
            stale: false,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.lines.is_empty()
    }

    pub fn choose(&mut self, mode: Mode, row_h: f32) {
        if self.mode != mode {
            self.places[self.mode.index()] = self.scroll.target / row_h;
            self.mode = mode;
            self.tabs.go(mode.index() as f32);
        }
    }

    /// 필터 메뉴를 누름, 다른 목록이 되면 네 버튼 모두 처음부터
    pub fn press(&mut self, part: Part) {
        let rev = self.menu.rev;
        self.menu.press(part);
        if self.menu.rev != rev {
            self.places = [0.0; 4];
        }
    }

    pub fn step(&mut self, dt: f32, s: f32) {
        self.scroll.step(dt);
        self.tabs.step(dt);
        self.menu.step(dt, s);
    }

    pub fn moving(&self) -> bool {
        self.scroll.moving() || !self.tabs.settled() || self.menu.moving()
    }

    /// 창을 숨김
    pub fn rewind(&mut self) {
        self.places = [0.0; 4];
        self.scroll.reset();
    }

    /// 보는 동안 기록, 메모, 키워드를 따라감, 다시 만들었으면 참, `rows`는 한 화면에 보이는 줄 수
    pub fn follow(&mut self, popup: &Popup, rows: usize, row_h: f32) -> bool {
        let made = Made { mode: self.mode, filter_rev: self.menu.rev, find_rev: popup.find_rev, memo_rev: popup.library().memo_rev };
        let records = popup.records.modes[self.mode.index()].as_ref().map(|s| &s.records);
        let (refind, stale) = (std::mem::take(&mut self.find.refind), std::mem::take(&mut self.stale));
        if !refind && !stale && self.made == Some(made) && self.records.as_ref() == records {
            return false;
        }
        if refind {
            self.places = [0.0; 4];
        }
        if stale || self.made.is_none() {
            self.menu.load(popup.all_packs());
        }
        self.find.search.run(popup, self.mode, popup.songs().iter().map(|s| s.id));
        let (search, keeps) = (&self.find.search, self.menu.keeper(popup.library()));
        (self.lines, self.cells) = lay_out(popup.songs(), self.mode, records, |chart, song, level| keeps(chart, song, level) && search.keeps(chart));
        self.records = records.cloned();
        self.any = !popup.songs().is_empty();
        let end = self.end(rows, row_h);
        let other = refind || self.made.is_none_or(|was| (was.mode, was.filter_rev) != (made.mode, made.filter_rev));
        if other {
            self.scroll.reset();
            self.scroll.snap((self.places[self.mode.index()] * row_h).round().min(end));
        } else if self.scroll.target > end {
            self.scroll.snap(end);
        }
        self.made = Some(made);
        true
    }

    /// 끝까지 내린 자리
    pub fn end(&self, rows: usize, row_h: f32) -> f32 {
        self.lines.len().saturating_sub(rows) as f32 * row_h
    }

    pub fn full(&self, row_h: f32) -> f32 {
        self.lines.len() as f32 * row_h
    }

    pub fn empty_text(&self) -> &'static str {
        match (self.find.search.found(), self.menu.only_note()) {
            (false, Some(0)) => ["4B에 적은 메모 없음", "5B에 적은 메모 없음", "6B에 적은 메모 없음", "8B에 적은 메모 없음"][self.mode.index()],
            (false, Some(_)) => "적은 키워드 없음",
            _ => popup::NO_MATCH,
        }
    }

    /// 줄을 올려 그리는 거리 (px)
    /// 맨 위에선 첫 층 이름의 위 여백이 양옆과 같게 더 올려 두고, 한 줄 내리는 동안 제자리로 돌아옴
    fn lift(&self, s: f32) -> f32 {
        let (at, row_h) = (self.scroll.value, (lay::ROW_H * s).round());
        (at + (HEAD_Y * s).round() * (1.0 - at / row_h).clamp(0.0, 1.0)).round()
    }

    /// 조금이라도 보이는 줄의 번호와 위쪽, `top`은 첫 줄 자리
    pub fn seen(&self, area: D2D_RECT_F, top: f32, s: f32) -> impl Iterator<Item = (usize, f32)> {
        let (top, row_h) = (top - self.lift(s), (lay::ROW_H * s).round());
        let first = ((area.top - top) / row_h).floor().max(0.0) as usize;
        (first..self.lines.len()).map(move |i| (i, top + row_h * i as f32)).take_while(move |&(_, y)| y < area.bottom)
    }

    pub fn charts(&self, line: usize) -> impl Iterator<Item = Chart> + '_ {
        let cells = if let Line::Cells(cells) = &self.lines[line] { cells.clone() } else { 0..0 };
        self.cells[cells].iter().map(|cell| cell.chart)
    }

    /// 다 보이는 줄 `rows` 안에서만
    pub fn at(&self, at: (f32, f32), rows: D2D_RECT_F, s: f32) -> Option<Chart> {
        if !inside(&rows, at) {
            return None;
        }
        let row_h = (lay::ROW_H * s).round();
        let (line, _) = self.seen(rows, rows.top, s).find(|&(_, y)| (y..y + row_h).contains(&at.1) && y + row_h <= rows.bottom)?;
        let half = (0..2).find(|&i| inside(&cell_rect((rows.left, rows.right), i, (at.1, at.1 + 1.0), s), at))?;
        self.charts(line).nth(half)
    }

    pub fn draw_line<'a>(&self, p: &Paint, i: usize, (left, right): (f32, f32), y: f32, jacket: impl Fn(SongId) -> Option<&'a ID2D1Bitmap1>, badges: Option<&Badges>) -> Result<()> {
        let cells = match &self.lines[i] {
            Line::Head(name, note) => {
                let (f, x, band) = (p.f, left + p.px(lay::INSET), (y + p.px(HEAD_Y), p.px(HEAD_H)));
                p.text_line(name, &f.item_bold, band, &p.g.brush(TEXT)?, (x, right))?;
                return p.text_line(note, &f.sub, band, &p.g.brush(FAINT)?, (x + p.measure(name, &f.item_bold).ceil() + p.px(lay::CHIP_GAP), right));
            }
            Line::Cells(cells) => cells.clone(),
        };
        for (half, cell) in self.cells[cells].iter().enumerate() {
            let r = cell_rect((left, right), half, (y, y + p.px(lay::ROW_H)), p.s);
            draw_cell(p, cell, r, jacket(cell.chart.song), badges)?;
        }
        Ok(())
    }

    /// 위쪽이 `y`인 줄에 있는 퍼펙트 레이트의 오른쪽 끝과 기준선
    pub fn perfects(&self, p: &Paint, i: usize, (left, right): (f32, f32), y: f32) -> Result<Vec<(f32, f32)>> {
        let Line::Cells(cells) = &self.lines[i] else { return Ok(Vec::new()) };
        let lit = self.cells[cells.clone()].iter().enumerate().filter(|(_, cell)| cell.perfect());
        lit.map(|(half, cell)| {
            let title = p.g.layout(&cell.title, &p.f.title, p.px(lay::W), p.px(19.0))?;
            Ok((cell_rect((left, right), half, (y, y), p.s).right - p.px(lay::PAD), y + p.px(lay::TITLE_Y) + popup::baseline(&title)))
        }).collect()
    }
}

impl Cell {
    fn perfect(&self) -> bool {
        self.rate.as_ref().is_some_and(|(_, badge)| *badge == Some(Badge::Perfect))
    }
}

/// 두 칸 가운데 `half`번째, 강조가 깔리는 자리
pub(crate) fn cell_rect((left, right): (f32, f32), half: usize, (top, bottom): (f32, f32), s: f32) -> D2D_RECT_F {
    let pad = (lay::PAD * s).round();
    // 폭이 홀수면 남는 1 px은 두 칸 사이에 둠
    let w = ((right - left) / 2.0 - pad).floor();
    let left = if half == 0 { left + pad } else { right - pad - w };
    rect(left, top, left + w, bottom)
}

/// 퍼펙트 레이트의 글과 색, 색은 글 왼쪽 위에서 오른쪽 아래로 이어짐
const PERFECT: &str = "100.00%";
const PERFECT_INKS: [(f32, [f32; 3]); 3] = [(0.0, [255.0, 182.0, 221.0]), (0.5, [212.0, 165.0, 255.0]), (1.0, [182.0, 212.0, 255.0])];

/// 자리는 폭이 `w`인 글의 오른쪽 끝과 기준선
fn perfect_ink(p: &Paint, (right, base): (f32, f32), w: f32) -> Result<ID2D1Brush> {
    let h = unsafe { p.f.item_bold.GetFontSize() };
    let stops = PERFECT_INKS.map(|(position, [r, g, b])| D2D1_GRADIENT_STOP { position, color: color(r / 255.0, g / 255.0, b / 255.0, TEXT.a) });
    // 45도로 기울어 글 상자의 두 모서리에서 끝남
    let (x, y, d) = (right - w / 2.0, base - h * popup::CAP_H / 2.0, (w + h) / 4.0);
    p.g.dc.gradient(&stops, pt(x - d, y - d), pt(x + d, y + d))?.cast()
}

/// 빛 띠가 지나가는 퍼펙트 레이트, `t`는 `band_brush`와 같음
pub(crate) fn draw_perfect(p: &Paint, at: (f32, f32), t: f32) -> Result<()> {
    let w = p.measure(PERFECT, &p.f.item_bold);
    let write = |ink: &ID2D1Brush| p.draw_row_end(at.0, w.ceil(), (at.1, 0.0), PERFECT, None, (ink, ink));
    write(&perfect_ink(p, at, w)?)?;
    if live_text::band_seen(t) {
        write(&live_text::band_brush(p.g, (at.0 - w, w), with_alpha(TEXT, 0.0), t)?)?;
    }
    Ok(())
}

fn draw_cell(p: &Paint, cell: &Cell, r: D2D_RECT_F, jacket: Option<&ID2D1Bitmap1>, badges: Option<&Badges>) -> Result<()> {
    let (g, f, right) = (p.g, p.f, r.right - p.px(lay::PAD));
    let (played, slot) = (cell.rate.is_some(), popup::jacket_slot(p.s, r.left, r.top));
    popup::draw_cover(g, jacket, &slot, if played { 1.0 } else { UNPLAYED })?;
    let (rate, badge) = cell.rate.as_ref().map_or(("–", None), |(rate, badge)| (rate, *badge));
    if let Some((badge, badges)) = badge.zip(badges) {
        popup::draw_row_badge(g, badges, badge, &slot, p.s, 1.0);
    }
    let end_w = p.measure(rate, &f.item_bold).max(p.measure(&cell.level, &f.sub)).ceil();
    let (ink, faint, sub) = (g.brush(if played { TEXT } else { FAINT })?, g.brush(FAINT)?, g.brush(SUB)?);
    let bases = p.draw_row_text(r.left, r.top, right - end_w - p.px(lay::PAD), (&cell.title, 0.0), &cell.composer, None, (&ink, &sub))?;
    // 퍼펙트는 빛이 지나가서 따로 그림
    p.draw_row_end(right, end_w, bases, if cell.perfect() { "" } else { rate }, Some(&cell.level), (&ink, &faint))
}

/// 층이 높은 차례, 같은 층은 레이트가 높은 차례, 층수가 없는 쉬운 채보는 레벨이 높은 차례로 맨 끝
fn lay_out(songs: &[Song], mode: Mode, records: Option<&Records>, keep: impl Fn(Chart, &Song, u8) -> bool) -> (Vec<Line>, Vec<Cell>) {
    let mut found = Vec::new();
    for (song, diff) in songs.iter().flat_map(|song| Diff::ALL.map(|diff| (song, diff))) {
        let chart = Chart { song: song.id, mode, diff };
        let Some(level) = song.level(mode, diff) else { continue };
        if !keep(chart, song, level) {
            continue;
        }
        let floor = song.floor(mode, diff).map(|f| (f * 10.0).round() as u16);
        let record = records.and_then(|r| r.get(&(song.id, diff)));
        found.push(((floor, if floor.is_none() { level } else { 0 }, record.map(Record::rate)), chart, song, level, record));
    }
    found.sort_by(|a, b| b.0.cmp(&a.0));
    let (mut lines, mut cells) = (Vec::new(), Vec::with_capacity(found.len()));
    for group in found.chunk_by(|a, b| a.0.0 == b.0.0) {
        let (all, played) = (group.len(), group.iter().filter(|(.., record)| record.is_some()).count());
        // 연결 전이나 받기 전에 0개라고 하면 기록이 없는 것으로 읽힘
        let note = if records.is_some() { format!("{all}개 중 {played}개 기록") } else { format!("{all}개") };
        lines.push(Line::Head(group[0].0.0.map_or_else(|| "층수 없음".into(), floor_text), note));
        for pair in group.chunks(2) {
            let first = cells.len();
            cells.extend(pair.iter().map(|(_, chart, song, level, record)| Cell {
                chart: *chart,
                title: song.name.clone(),
                composer: song.composer.clone(),
                rate: record.map(|r| (r.rate_text(), r.badge())),
                level: chart_text(None, chart.diff, Some(*level)),
            }));
            lines.push(Line::Cells(first..cells.len()));
        }
    }
    (lines, cells)
}
