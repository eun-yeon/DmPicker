//! 최근 등록에서 곡을 누르면 열리는 화면: 난이도마다 레벨, 층수, 내 기록, 그 아래에 고른 채보의 특성과 평면 채보 버튼

use dmpicker_search::{Diff, Mode, Song};
use windows::core::Result;
use windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F;

use crate::anim::{Ease, Spring, Tween};
use crate::catalog::chart_text;
use crate::client::{encode, Panel};
use crate::gfx::{alpha_step, rect, rounded, white, DISABLED, FAINT, FILL_HOVER, FILL_SELECTED, FILL_STRONG, FILL_TRACK, SUB, TEXT};
use crate::icons::Icon;
use crate::popup::{self, lay, Paint, SegThumb, QUICK_EASE, QUICK_SECS};
use crate::side::{inside, Pictures};
use crate::traits;
use crate::upload::Chart;
use crate::varchive::SongRecords;

/// 목록은 왼쪽, 곡 화면은 오른쪽으로 비켜나는 거리와 그때 흐려지는 정도
const AWAY: f32 = 8.0;
const BLUR: f32 = 3.0;
const TURN_SECS: f32 = 0.25;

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

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Part {
    Mode(Mode),
    Diff(Diff),
    /// 평면 채보를 브라우저로 여는 버튼
    Flat,
}

pub(crate) struct SongPage {
    /// 곡과 지금 고른 채보
    pub chart: Chart,
    song: Option<Song>,
    /// 검색 결과 아랫줄과 같은 팩 이름
    dlc: String,
    records: [SongRecords; 4],
    shown: Tween,
    thumb: SegThumb,
    /// 고른 줄의 바탕이 있는 난이도
    line: Spring,
    /// 평면 채보 버튼을 누를 수 있는 정도
    flat: Tween,
}

impl SongPage {
    fn new(chart: Chart) -> Self {
        let mut page = Self {
            chart,
            song: None,
            dlc: String::new(),
            records: Default::default(),
            shown: Tween::new(0.0),
            thumb: SegThumb::new(),
            line: popup::SEL_SPRING,
            flat: Tween::new(0.0),
        };
        page.thumb.snap(chart.mode.index() as f32);
        page.line.snap(chart.diff.index() as f32);
        page
    }

    /// 곡 데이터와 기록을 맞추고, 달라졌으면 참
    pub fn tell(&mut self, song: &Song, dlc: &str, records: [SongRecords; 4]) -> bool {
        if self.song.as_ref() == Some(song) && self.dlc == dlc && self.records == records {
            return false;
        }
        let first = self.song.replace(song.clone()).is_none();
        (self.dlc, self.records) = (dlc.to_owned(), records);
        self.light_flat();
        if first {
            self.flat.snap(self.flat.target());
        }
        true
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
            Part::Diff(diff) => self.choose(Chart { diff, ..self.chart }),
            Part::Flat => return Some(format!("https://ez2pattern.kr/djmax/chart/{}/{}/{}", encode(self.flat_slug()?), mode.label(), diff.label())),
        }
        None
    }

    pub fn hit(&self, at: (f32, f32), area: D2D_RECT_F, s: f32) -> Option<Part> {
        let song = self.song.as_ref()?;
        let tabs = tabs_rect(area, s);
        if inside(&tabs, at) {
            return Some(Part::Mode(Mode::ALL[popup::segment_at(&tabs, at.0, Mode::ALL.len())]));
        }
        // 줄 사이 틈도 가까운 줄로 침
        let half = (LINE_GAP / 2.0 * s).round();
        let line = Diff::ALL.into_iter().filter(|&diff| song.level(self.chart.mode, diff).is_some()).find(|&diff| {
            let r = line_rect(area, diff.index() as f32, s);
            inside(&rect(r.left, r.top - half, r.right, r.bottom + half), at)
        });
        line.map(Part::Diff).or_else(|| (self.flat_slug().is_some() && inside(&flat_rect(area, s), at)).then_some(Part::Flat))
    }

    pub fn draw(&self, p: &Paint, area: D2D_RECT_F, pictures: Pictures, over: Option<Part>) -> Result<()> {
        let Some(song) = &self.song else { return Ok(()) };
        self.draw_head(p, area, song, pictures)?;
        popup::draw_segments(p.g, p.f, tabs_rect(area, p.s), &Mode::ALL.map(Mode::label), self.thumb.ends(), lay::SEG_R, p.s)?;
        let line = line_rect(area, self.line.value, p.s);
        unsafe { p.g.dc.FillRoundedRectangle(&rounded(line, p.px(lay::SEG_R)), &p.g.brush(white(FILL_SELECTED))?) };
        for diff in Diff::ALL {
            self.draw_line(p, area, song, (diff, over == Some(Part::Diff(diff))), pictures)?;
        }
        let top = area.top + p.px(RULE_Y);
        unsafe { p.g.dc.FillRectangle(&rect(line.left, top, line.right, top + p.px(1.0)), &p.g.brush(white(FILL_HOVER))?) };
        self.draw_tags(p, (line.left + p.px(LINE_PAD), line.right - p.px(LINE_PAD)), area.top, song)?;
        self.draw_flat(p, flat_rect(area, p.s), over == Some(Part::Flat))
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

    fn draw_line(&self, p: &Paint, area: D2D_RECT_F, song: &Song, (diff, over): (Diff, bool), (_, badges): Pictures) -> Result<()> {
        let (g, f, mode) = (p.g, p.f, self.chart.mode);
        let r = line_rect(area, diff.index() as f32, p.s);
        let (x, right, band) = (r.left + p.px(LINE_PAD), r.right - p.px(LINE_PAD), (r.top, r.bottom - r.top));
        let level = song.level(mode, diff);
        let name = chart_text(None, diff, level);
        if level.is_none() {
            p.text_line(&name, &f.item_bold, band, &g.brush(DISABLED)?, (x, right))?;
            return popup::draw_right(g, &f.sub, band, right, "채보 없음", DISABLED);
        }
        // 줄 사이가 좁아 호버에 바탕을 깔면 고른 줄과 한 덩어리로 보임
        let near = if over { 1.0 } else { (1.0 - (self.line.value - diff.index() as f32).abs()).max(0.0) };
        let ink = white(alpha_step(mix(SUB.a, TEXT.a, near)));
        p.text_line(&name, &f.item_bold, band, &g.brush(ink)?, (x, right))?;
        if let Some(floor) = song.floor(mode, diff) {
            let x = x + p.measure(&name, &f.item_bold) + p.px(lay::CHIP_GAP);
            p.text_line(&format!("{floor:.1}층"), &f.small, band, &g.brush(FAINT)?, (x, right))?;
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

    fn draw_flat(&self, p: &Paint, r: D2D_RECT_F, over: bool) -> Result<()> {
        let (g, on) = (p.g, self.flat.value());
        let fill = alpha_step(mix(FILL_TRACK, if over { FILL_STRONG } else { FILL_SELECTED }, on));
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

/// 목록과 곡 화면이 옆으로 비켜나며 바뀜
/// 도중에 되돌리면 지금 모습에서 이어지고, 나가던 곡은 다 흐려질 때까지 남음
pub(crate) struct Songs {
    pages: Vec<SongPage>,
    list: Tween,
    /// 눌러서 곡 화면을 연 줄과 그 줄이 밝은 정도, 목록이 사라지는 동안 누른 모습 그대로
    pressed: (usize, Tween),
}

impl Songs {
    pub fn new() -> Self {
        Self { pages: Vec::new(), list: Tween::new(1.0), pressed: (0, Tween::new(0.0)) }
    }

    pub fn open(&self) -> Option<&SongPage> {
        self.pages.iter().find(|page| page.shown.target() == 1.0)
    }

    pub fn open_mut(&mut self) -> Option<&mut SongPage> {
        self.pages.iter_mut().find(|page| page.shown.target() == 1.0)
    }

    pub fn press_row(&mut self, id: usize) {
        self.pressed = (id, Tween::new(1.0));
    }

    pub fn row_light(&self, id: usize) -> f32 {
        if self.pressed.0 == id { self.pressed.1.value() } else { 0.0 }
    }

    /// 곡 화면이나 (None이면) 목록으로, `slide`가 아니면 바로 바뀜
    pub fn show(&mut self, to: Option<Chart>, slide: bool) {
        let turn = |shown: &mut Tween, on: bool| {
            if slide { shown.go(on as u8 as f32, TURN_SECS, Ease::OUT) } else { shown.snap(on as u8 as f32) }
        };
        turn(&mut self.list, to.is_none());
        let same = |page: &SongPage| to.is_some_and(|chart| chart.song == page.chart.song);
        if let Some(chart) = to.filter(|_| !self.pages.iter().any(same)) {
            self.pages.push(SongPage::new(chart));
        }
        for page in &mut self.pages {
            let on = same(page);
            turn(&mut page.shown, on);
        }
        if let (Some(page), Some(chart)) = (self.open_mut(), to) {
            page.choose(chart);
        } else {
            self.pressed.1.go(0.0, QUICK_SECS, QUICK_EASE);
        }
    }

    pub fn step(&mut self, dt: f32) {
        self.pages.retain(|page| page.shown.target() == 1.0 || !page.shown.done());
        for page in &mut self.pages {
            page.thumb.step(dt);
            page.line.step(dt);
        }
        if !self.listed() {
            self.pressed.1.snap(0.0);
        }
    }

    pub fn moving(&self) -> bool {
        !self.list.done() || !self.pressed.1.done()
            || self.pages.iter().any(|page| !page.shown.done() || !page.thumb.settled() || !page.line.settled_to(1e-3) || !page.flat.done())
    }

    /// 목록이 조금이라도 보임
    pub fn listed(&self) -> bool {
        self.list.target() == 1.0 || !self.list.done()
    }

    /// 새 화면이 반 넘게 보임, 그 전엔 옛 화면이 더 진해서 새 화면을 누르게 하지 않음
    pub fn fresh(&self) -> bool {
        self.open().map_or(&self.list, |page| &page.shown).value() >= 0.5
    }

    pub fn ids(&self) -> impl Iterator<Item = u32> + '_ {
        self.pages.iter().map(|page| page.chart.song)
    }

    /// 보이는 목록과 곡 화면을 비켜난 만큼 흐리게, 뒤에 있는 것부터, 창에 그리기 전에 부름
    pub unsafe fn sheets(&self, p: &Paint, list: Option<impl FnOnce() -> Result<()>>, song: impl Fn(&SongPage) -> Result<()>) -> Result<Vec<Sheet>> {
        let mut sheets = Vec::new();
        if let Some(list) = list {
            sheets.push(sheet(p, &self.list, -AWAY, list)?);
        }
        for page in &self.pages {
            sheets.push(sheet(p, &page.shown, AWAY, || song(page))?);
        }
        Ok(sheets)
    }
}

/// 그림과 불투명도, 옆으로 비켜난 거리
pub(crate) type Sheet = (Panel, f32);

unsafe fn sheet(p: &Paint, shown: &Tween, away: f32, draw: impl FnOnce() -> Result<()>) -> Result<Sheet> {
    // 곡선 끝값은 1에 아주 조금 못 미쳐서 다 들어와도 살짝 번짐
    let at = if shown.done() { shown.target() } else { shown.value() };
    let left = (1.0 - at) * p.s;
    Ok(((popup::soften(p.g, BLUR * left, draw)?, at), away * left))
}
