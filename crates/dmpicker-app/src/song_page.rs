//! 앱 창의 목록에서 여는 곡 화면
//! 난이도별 레벨과 층수, 내 기록, 고른 채보의 특성과 평면 채보 버튼, 난이도 줄을 우클릭하면 키워드와 메모를 고치는 판

use dmpicker_search::{Diff, Mode, Song};
use windows::core::Result;
use windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F;

use crate::anim::{Spring, Tween};
use crate::catalog::chart_text;
use crate::client::encode;
use crate::gfx::{alpha_step, rect, rounded, white, DISABLED, FAINT, FILL_HOVER, FILL_SELECTED, FILL_TRACK, SUB, TEXT};
use crate::icons::Icon;
use crate::popup::{self, lay, Fonts, Paint, SegThumb, Touch, QUICK_EASE, QUICK_SECS};
use crate::recent_filter::fade;
use crate::side::{inside, Pictures};
use crate::song_notes::{self, Notes};
use crate::traits;
use crate::upload::Chart;
use crate::varchive::SongRecords;

/// 아래 자리는 모두 제목 줄 아래에서 잼, 곡 줄은 목록의 첫 줄과 같은 자리
const TABS_Y: f32 = lay::PAD + lay::ROW_H + lay::PAD;
const LINES_Y: f32 = TABS_Y + lay::TAB_H + lay::PAD;
/// 난이도 줄 바탕과 줄 사이, 더하면 목록 줄과 같음
const LINE_H: f32 = 44.0;
const LINE_GAP: f32 = lay::ROW_H - LINE_H;
/// 줄 바탕 안의 글, 바탕이 없는 특성도 같은 세로선
const LINE_PAD: f32 = 10.0;
const RULE_Y: f32 = LINES_Y + lay::ROW_H * Diff::ALL.len() as f32 - LINE_GAP + lay::INSET;
/// 글자 위가 비어 있어서 선에서 13만 띄워야 눈에 16으로 보임
const TAGS_Y: f32 = RULE_Y + 14.0;
/// 메뉴를 접고 펴도 한 줄에 일곱, 칸 폭만 난이도 줄을 따라감
/// 폭에 맞춰 개수를 바꾸면 움직이는 도중에 아랫줄 특성이 윗줄로 건너뜀
const TAGS: usize = 7;
const TAG_GAP: f32 = 11.0;
const TAG_ROW: f32 = 34.0;
const TAG_H: f32 = 16.0;
/// 이름의 위 끝에서 막대까지, 크기는 밴픽 화면의 절반
const BAR_Y: f32 = 19.0;
const BAR_H: f32 = 5.0;
const BAR_GAP: f32 = 2.0;
const FLAT_W: f32 = 122.0;
const FLAT_ICON: f32 = 14.0;
const FLAT_GAP: f32 = 5.0;
/// 메모를 적은 난이도의 표시
const MEMO_ICON: f32 = 14.0;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Part {
    Mode(Mode),
    Diff(Diff),
    /// 평면 채보를 브라우저로 여는 버튼
    Flat,
    /// 난이도 줄의 메모 아이콘, 올리면 메모가 뜨고 누르면 그 줄을 고름
    Memo(Diff),
    /// 키워드와 메모를 고치는 판 안
    Note(song_notes::Part),
}

/// 버튼과 난이도마다 적어 둔 메모
type Memos = [[Option<String>; 4]; 4];

pub(crate) struct SongPage {
    /// 곡과 지금 고른 채보
    pub chart: Chart,
    song: Option<Song>,
    /// 검색 결과 아랫줄과 같은 팩 이름
    dlc: String,
    records: [SongRecords; 4],
    memos: Memos,
    pub notes: Notes,
    thumb: SegThumb,
    /// 고른 줄의 바탕이 있는 난이도
    line: Spring,
    /// 평면 채보 버튼을 누를 수 있는 정도
    flat: Tween,
    /// 고른 버튼에서 메모를 적은 난이도의 아이콘 자리
    icons: [Option<D2D_RECT_F>; 4],
    /// 메모를 보이는 난이도, 사라지는 동안에도 그대로
    tip: (Diff, Tween),
}

impl SongPage {
    pub fn new(chart: Chart) -> Self {
        let mut page = Self {
            chart,
            song: None,
            dlc: String::new(),
            records: Default::default(),
            memos: Default::default(),
            notes: Notes::new(),
            thumb: SegThumb::new(),
            line: popup::SEL_SPRING,
            flat: Tween::new(0.0),
            icons: [None; 4],
            tip: (chart.diff, Tween::new(0.0)),
        };
        page.thumb.snap(chart.mode.index() as f32);
        page.line.snap(chart.diff.index() as f32);
        page
    }

    /// 곡 데이터와 기록, 메모를 맞추고, 달라졌으면 참
    pub fn tell<'a>(&mut self, song: &Song, dlc: &str, records: [SongRecords; 4], memo: impl Fn(Mode, Diff) -> Option<&'a str>) -> bool {
        let memos = Mode::ALL.map(|mode| Diff::ALL.map(|diff| memo(mode, diff).map(str::to_owned)));
        if self.song.as_ref() == Some(song) && self.dlc == dlc && self.records == records && self.memos == memos {
            return false;
        }
        let old = self.song.replace(song.clone());
        let first = old.is_none();
        // 뒤에 더하기만 했으면 앞의 칩은 그 자리 그대로
        if old.is_some_and(|old| !song.user_keys.starts_with(&old.user_keys)) {
            self.notes.forget_chips();
        }
        (self.dlc, self.records, self.memos) = (dlc.to_owned(), records, memos);
        self.light_flat();
        if first {
            self.flat.snap(self.flat.target());
        }
        true
    }

    /// `over`는 커서가 올라간 메모 아이콘의 난이도
    pub fn step(&mut self, dt: f32, over: Option<Diff>) {
        // 옆 줄로 옮기면 바로 따라가고, 판을 열면 거기에도 메모가 있어서 거둠
        if let Some(diff) = over {
            self.tip.0 = diff;
        }
        fade(&mut self.tip.1, over.is_some() && !self.notes.open);
        self.thumb.step(dt);
        self.line.step(dt);
        self.notes.step(dt);
    }

    pub fn moving(&self) -> bool {
        !self.thumb.settled() || !self.line.settled_to(1e-3) || !self.flat.done() || !self.tip.1.done() || self.notes.moving()
    }

    /// 고른 채보에 적어 둔 메모
    pub fn memo(&self) -> &str {
        self.memos[self.chart.mode.index()][self.chart.diff.index()].as_deref().unwrap_or_default()
    }

    /// 움직이던 판과 안내를 다 움직인 모습으로
    pub fn settle(&mut self) {
        self.notes.settle();
        self.tip.1.snap(0.0);
    }

    /// 키워드와 메모를 고치는 판의 자리와 불투명도
    pub fn panel(&self, area: D2D_RECT_F, s: f32) -> Option<(D2D_RECT_F, f32)> {
        self.notes.panel(|at| line_rect(area, at, s), area.bottom - (lay::INSET * s).round(), s)
    }

    /// 그리기 전에 판의 칩과 메모 아이콘 자리를 잼, 달라졌으면 참
    pub fn lay(&mut self, p: &Paint, area: D2D_RECT_F) -> bool {
        let Some(song) = &self.song else { return false };
        let mode = self.chart.mode;
        let icons = Diff::ALL.map(|diff| {
            self.memos[mode.index()][diff.index()].as_ref().and(song.level(mode, diff))?;
            let (r, size) = (line_rect(area, diff.index() as f32, p.s), p.px(MEMO_ICON));
            let left = (line_head(p, r, song, mode, diff).2 + p.px(lay::CHIP_GAP)).round();
            let top = ((r.top + r.bottom - size) / 2.0).round();
            Some(rect(left, top, left + size, top + size))
        });
        let moved = self.icons != icons;
        self.icons = icons;
        self.notes.lay(p, &song.user_keys) || moved
    }

    fn choose(&mut self, chart: Chart) {
        self.chart = chart;
        self.thumb.go(chart.mode.index() as f32);
        self.line.target = chart.diff.index() as f32;
        self.light_flat();
    }

    fn light_flat(&mut self) {
        self.flat.go(self.flat_slug().is_some() as u8 as f32, QUICK_SECS, QUICK_EASE);
    }

    fn flat_slug(&self) -> Option<&str> {
        self.song.as_ref()?.flat_chart(self.chart.mode, self.chart.diff)
    }

    /// 누른 게 평면 채보 버튼이면 열 주소
    pub fn press(&mut self, part: Part) -> Option<String> {
        let Chart { mode, diff, .. } = self.chart;
        match part {
            Part::Mode(mode) => {
                // 보던 난이도가 없는 버튼이면 가장 높은 난이도
                let song = self.song.as_ref()?;
                let diff = [diff].into_iter().chain(Diff::ALL.into_iter().rev()).find(|&d| song.level(mode, d).is_some())?;
                self.choose(Chart { mode, diff, ..self.chart });
            }
            Part::Diff(diff) | Part::Memo(diff) => self.choose(Chart { diff, ..self.chart }),
            // 저장까지 해야 해서 앱 창이 함
            Part::Note(_) => {}
            Part::Flat => return Some(format!("https://ez2pattern.kr/djmax/chart/{}/{}/{}", encode(self.flat_slug()?), mode.label(), diff.label())),
        }
        None
    }

    pub fn hit(&self, at: (f32, f32), area: D2D_RECT_F, s: f32) -> Option<Part> {
        let song = self.song.as_ref()?;
        if let Some((r, _)) = self.panel(area, s).filter(|(r, _)| inside(r, at)) {
            return Some(Part::Note(self.notes.hit(at, r, s)));
        }
        let tabs = tabs_rect(area, s);
        if inside(&tabs, at) {
            return Some(Part::Mode(Mode::ALL[popup::segment_at(&tabs, at.0, Mode::ALL.len())]));
        }
        let icon = Diff::ALL.into_iter().find(|&diff| self.icons[diff.index()].is_some_and(|r| inside(&popup::info_zone(r, s), at)));
        if let Some(diff) = icon {
            return Some(Part::Memo(diff));
        }
        // 줄 사이 틈도 가까운 줄로 침
        let half = (LINE_GAP / 2.0 * s).round();
        let line = Diff::ALL.into_iter().filter(|&diff| song.level(self.chart.mode, diff).is_some()).find(|&diff| {
            let r = line_rect(area, diff.index() as f32, s);
            inside(&rect(r.left, r.top - half, r.right, r.bottom + half), at)
        });
        line.map(Part::Diff)
            .or_else(|| (self.flat_slug().is_some() && inside(&flat_rect(area, s), at)).then_some(Part::Flat))
    }

    /// `flat`은 평면 채보 버튼
    pub fn draw(&self, p: &Paint, area: D2D_RECT_F, pictures: Pictures, over: Option<Part>, flat: Touch) -> Result<()> {
        let Some(song) = &self.song else { return Ok(()) };
        self.draw_head(p, area, song, pictures)?;
        popup::draw_segments(p.g, p.f, tabs_rect(area, p.s), &Mode::ALL.map(Mode::label), self.thumb.ends(), lay::SEG_R, p.s)?;
        let line = line_rect(area, self.line.value, p.s);
        unsafe { p.g.dc.FillRoundedRectangle(&rounded(line, p.px(lay::SEG_R)), &p.g.brush(white(FILL_SELECTED))?) };
        for diff in Diff::ALL {
            self.draw_line(p, area, song, (diff, over), pictures)?;
        }
        let top = area.top + p.px(RULE_Y);
        unsafe { p.g.dc.FillRectangle(&rect(line.left, top, line.right, top + p.px(1.0)), &p.g.brush(white(FILL_HOVER))?) };
        self.draw_tags(p, (line.left + p.px(LINE_PAD), line.right - p.px(LINE_PAD)), area.top, song)?;
        self.draw_flat(p, flat_rect(area, p.s), flat)?;
        let (diff, tip) = &self.tip;
        let (Some(icon), Some(memo)) = (self.icons[diff.index()], &self.memos[self.chart.mode.index()][diff.index()]) else { return Ok(()) };
        // 첫 줄은 위에 띄우면 버튼 칸을 덮음
        p.draw_tip(memo, icon, *diff == Diff::NM, tip.value())
    }

    /// 판 왼쪽 위가 (0, 0)이고 크기가 `size`
    pub fn draw_notes(&self, p: &Paint, memo_fonts: &Fonts, size: (f32, f32), over: Option<Part>, caret: bool) -> Result<()> {
        let Some(song) = &self.song else { return Ok(()) };
        self.notes.draw(p, memo_fonts, size, (&song.user_keys, self.memo()), if let Some(Part::Note(part)) = over { Some(part) } else { None }, caret)
    }

    /// 목록 줄과 같은 자리에 곡, 오른쪽엔 채보마다 다르지 않은 것
    fn draw_head(&self, p: &Paint, area: D2D_RECT_F, song: &Song, (jacket, _): Pictures) -> Result<()> {
        let (g, f) = (p.g, p.f);
        let (left, right, y) = (area.left + p.px(lay::PAD), area.right - p.px(lay::INSET), area.top + p.px(lay::PAD));
        popup::draw_cover(g, jacket, &popup::jacket_slot(p.s, left, y), 1.0)?;
        let bpm = format!("{} BPM", song.bpm);
        let end_w = p.measure(&bpm, &f.item_bold).max(p.measure(&self.dlc, &f.sub)).ceil();
        let (text_b, sub_b, faint_b) = (g.brush(TEXT)?, g.brush(SUB)?, g.brush(FAINT)?);
        let bases = p.draw_row_text(left, y, right - end_w - p.px(lay::INSET), (&song.name, 0.0), &song.composer, None, (&text_b, &sub_b))?;
        p.draw_row_end(right, end_w, bases, &bpm, Some(&self.dlc), (&text_b, &faint_b))
    }

    fn draw_line(&self, p: &Paint, area: D2D_RECT_F, song: &Song, (diff, over): (Diff, Option<Part>), (_, badges): Pictures) -> Result<()> {
        let (g, f, mode) = (p.g, p.f, self.chart.mode);
        let r = line_rect(area, diff.index() as f32, p.s);
        let (x, right, band) = (r.left + p.px(LINE_PAD), r.right - p.px(LINE_PAD), (r.top, r.bottom - r.top));
        let (name, floor, _) = line_head(p, r, song, mode, diff);
        if song.level(mode, diff).is_none() {
            p.text_line(&name, &f.item_bold, band, &g.brush(DISABLED)?, (x, right))?;
            return popup::draw_right(g, &f.sub, band, right, "채보 없음", DISABLED);
        }
        // 줄 사이가 좁아 호버에 바탕을 깔면 고른 줄과 한 덩어리로 보임
        let near = if [Part::Diff(diff), Part::Memo(diff)].map(Some).contains(&over) { 1.0 } else { (1.0 - (self.line.value - diff.index() as f32).abs()).max(0.0) };
        let ink = white(alpha_step(mix(SUB.a, TEXT.a, near)));
        p.text_line(&name, &f.item_bold, band, &g.brush(ink)?, (x, right))?;
        if let Some((floor, x)) = floor {
            p.text_line(&floor, &f.small, band, &g.brush(FAINT)?, (x, right))?;
        }
        if let Some(r) = self.icons[diff.index()] {
            let ink = if over == Some(Part::Memo(diff)) { TEXT } else { FAINT };
            g.fill_icon(Icon::Memo, (r.left + r.right) / 2.0, (r.top + r.bottom) / 2.0, r.right - r.left, &g.brush(ink)?)?;
        }
        let Some(record) = &self.records[mode.index()][diff.index()] else {
            return popup::draw_right(g, &f.item_bold, band, right, "–", DISABLED);
        };
        let rate = record.rate_text();
        popup::draw_right(g, &f.item_bold, band, right, &rate, ink)?;
        if let (Some(badges), Some(badge)) = (badges, record.badge()) {
            let bottom = ((r.top + r.bottom + p.px(lay::RATE_BADGE)) / 2.0).round();
            popup::draw_badge_at(g, badges, badge, (right - p.measure(&rate, &f.item_bold)).round() - p.px(4.0), bottom, 1.0);
        }
        Ok(())
    }

    fn draw_tags(&self, p: &Paint, (left, right): (f32, f32), top: f32, song: &Song) -> Result<()> {
        let tags = traits::strongest(song.pattern_tags(self.chart.mode, self.chart.diff));
        let (gap, hues) = (p.px(TAG_GAP), traits::hues(self.chart.diff));
        let column = |i: usize| left + ((right - left + gap) * i as f32 / TAGS as f32).round();
        for (i, (name, level)) in tags.into_iter().enumerate() {
            let (x, end) = (column(i % TAGS), column(i % TAGS + 1));
            let y = top + p.px(TAGS_Y + TAG_ROW * (i / TAGS) as f32);
            p.text_line(name, &p.f.sub, (y, p.px(TAG_H)), &p.g.brush(traits::ink(SUB, level))?, (x, end))?;
            let bar = y + p.px(BAR_Y);
            traits::draw_bar(p.g, rect(x, bar, end - gap, bar + p.px(BAR_H)), p.px(BAR_GAP), level, hues, 1.0)?;
        }
        Ok(())
    }

    fn draw_flat(&self, p: &Paint, r: D2D_RECT_F, touch: Touch) -> Result<()> {
        let (g, on) = (p.g, self.flat.value());
        let fill = alpha_step(mix(FILL_TRACK, touch.fill(), on));
        unsafe { g.dc.FillRoundedRectangle(&rounded(r, p.px(lay::BUTTON_R)), &g.brush(white(fill))?) };
        let ink = g.brush(white(alpha_step(mix(DISABLED.a, TEXT.a, on))))?;
        let label = if self.flat_slug().is_some() { "평면 채보 보기" } else { "평면 채보 없음" };
        let (w, icon) = (p.measure(label, &p.f.item) + p.px(FLAT_GAP), p.px(FLAT_ICON));
        let x = ((r.left + r.right - w - icon) / 2.0).round();
        p.text_line(label, &p.f.item, (r.top, r.bottom - r.top), &ink, (x, r.right))?;
        g.fill_icon(Icon::External, x + w + icon / 2.0, (r.top + r.bottom) / 2.0, icon, &ink)
    }
}

fn mix(a: f32, b: f32, at: f32) -> f32 {
    a + (b - a) * at
}

fn tabs_rect(area: D2D_RECT_F, s: f32) -> D2D_RECT_F {
    let (inset, top) = ((lay::INSET * s).round(), area.top + (TABS_Y * s).round());
    rect(area.left + inset, top, area.right - inset, top + (lay::TAB_H * s).round())
}

fn line_rect(area: D2D_RECT_F, at: f32, s: f32) -> D2D_RECT_F {
    let (inset, top) = ((lay::INSET * s).round(), area.top + ((LINES_Y + lay::ROW_H * at) * s).round());
    rect(area.left + inset, top, area.right - inset, top + (LINE_H * s).round())
}

fn flat_rect(area: D2D_RECT_F, s: f32) -> D2D_RECT_F {
    let (right, bottom) = (area.right - (lay::INSET * s).round(), area.bottom - (lay::INSET * s).round());
    rect(right - (FLAT_W * s).round(), bottom - (lay::BUTTON_H * s).round(), right, bottom)
}

/// 난이도 줄 `r` 앞쪽의 이름과, 층수와 그 왼쪽, 둘 다의 오른쪽 끝
fn line_head(p: &Paint, r: D2D_RECT_F, song: &Song, mode: Mode, diff: Diff) -> (String, Option<(String, f32)>, f32) {
    let name = chart_text(None, diff, song.level(mode, diff));
    let end = r.left + p.px(LINE_PAD) + p.measure(&name, &p.f.item_bold);
    let Some(floor) = song.floor(mode, diff) else { return (name, None, end) };
    let (floor, x) = (format!("{floor:.1}층"), end + p.px(lay::CHIP_GAP));
    let end = x + p.measure(&floor, &p.f.small);
    (name, Some((floor, x)), end)
}
