//! 앱 창의 분석: 등록한 기록을 0시부터 하루씩 모아 최근 14일의 개수와 고른 날에 많이 오른 채보를 보여 줌

use std::collections::{BTreeMap, HashMap};

use dmpicker_engine::result::versus::Judge;
use dmpicker_engine::SongId;
use dmpicker_search::Song;
use windows::core::Result;
use windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F;
use windows::Win32::Graphics::Direct2D::D2D1_ANTIALIAS_MODE_ALIASED;

use crate::anim::Tween;
use crate::auto_record::{self, Done};
use crate::day;
use crate::gfx::{self, alpha_step, rect, rounded, white, BEARING, FAINT, FILL_HOVER, SUB, TEXT};
use crate::popup::{self, lay, Paint, TIP_H};
use crate::recent_filter as filter;
use crate::side::{inside, List, Row, RowLook};
use crate::upload::{judge_code, Chart};
use crate::varchive::Record;

pub(crate) const DAYS: usize = 14;
/// 아래에 보이는 줄 수, 스크롤 없이 한 화면
pub(crate) const ROWS: usize = 6;

/// 아래 자리는 모두 제목 줄 아래에서 잼, 묶음 사이는 16이고 마지막 줄 아래는 목록 옆과 같은 8
const CHART_Y: f32 = lay::PAD + lay::ROW_H + lay::INSET;
const BASE_Y: f32 = CHART_Y + 112.0;
const DATE_H: f32 = 24.0;
const LABEL_Y: f32 = BASE_Y + DATE_H + lay::INSET + lay::PAD;
const LABEL_H: f32 = 16.0;
/// 목록 자리의 위쪽, 첫 줄은 여기서 8 아래
pub(crate) const LIST_Y: f32 = LABEL_Y + LABEL_H;
const BAR_W: f32 = 28.0;
const TALLEST: f32 = 92.0;
/// 하나만 등록한 날도 빈 날과 구별됨
const SHORTEST: f32 = 6.0;
const EMPTY_BAR: f32 = 2.0;
const BAR_R: f32 = 4.0;

/// 막대 밝기, 고른 날은 글자색
const OTHER: f32 = 0.2;
const LIT: f32 = 0.32;

/// 하루 동안 채보 하나에 생긴 일
struct Change {
    id: usize,
    chart: Chart,
    judge: Judge,
    /// 그날 처음 등록하기 전의 기록, 있었는데 값을 모를 수도 있음
    before: Option<Record>,
    fresh: bool,
    after: Record,
}

impl Change {
    fn risen(&self) -> u16 {
        self.before.as_ref().map_or(0, |old| self.after.rate().saturating_sub(old.rate()))
    }

    fn new_combo(&self) -> bool {
        self.after.max_combo && (self.fresh || self.before.as_ref().is_some_and(|old| !old.max_combo))
    }
}

#[derive(Clone, Copy, PartialEq)]
struct Made {
    serial: usize,
    member: Option<u64>,
    today: i32,
    day: Option<i32>,
}

pub(crate) struct Stats {
    made: Option<Made>,
    /// 고른 날, 없으면 오늘
    day: Option<i32>,
    today: i32,
    /// 옛날부터 오늘까지
    counts: [usize; DAYS],
    /// 고른 날의 신규 기록, 기록 갱신, 새 맥스 콤보
    sums: [usize; 3],
    label: &'static str,
    pub list: List,
    /// 등록한 기록이 하나라도 있음
    pub any: bool,
    /// 마우스가 올라간 날의 안내, 사라지는 동안에도 그 날
    tip: (usize, Tween),
}

impl Stats {
    pub fn new() -> Self {
        Self { made: None, day: None, today: 0, counts: [0; DAYS], sums: [0; 3], label: "", list: List::new(), any: false, tip: (0, Tween::new(0.0)) }
    }

    /// 곡 데이터가 바뀜, 회원이 바뀐 건 다음 `follow`에서도 알아야 해서 남김
    pub fn forget(&mut self) {
        if let Some(made) = &mut self.made {
            made.serial = usize::MAX;
        }
    }

    /// 보는 동안 등록 내역을 따라감, 다시 만들었으면 참, `done`은 최근 것부터
    pub fn follow<'a>(&mut self, done: impl Iterator<Item = &'a Done>, (serial, member, today): (usize, Option<u64>, i32), songs: &[Song], row_h: f32) -> bool {
        if self.made.is_some_and(|m| m.member != member) {
            self.day = None;
        }
        if self.made == Some(Made { serial, member, today, day: self.day }) {
            return false;
        }
        let first = today + 1 - DAYS as i32;
        let mut days: [Vec<Change>; DAYS] = Default::default();
        let mut places = BTreeMap::new();
        self.any = false;
        for d in done.filter(|d| d.failed.is_none()) {
            self.any = true;
            let Some(changes) = usize::try_from(d.day - first).ok().and_then(|i| days.get_mut(i)) else { continue };
            let e = &d.entry;
            let i = *places.entry((d.day, e.chart, judge_code(e.judge))).or_insert_with(|| {
                changes.push(Change { id: d.id, chart: e.chart, judge: e.judge, before: None, fresh: false, after: e.merged() });
                changes.len() - 1
            });
            // 뒤로 갈수록 먼저 등록한 것
            changes[i].before.clone_from(&e.previous);
            changes[i].fresh = !e.replaces;
        }
        self.today = today;
        self.counts = std::array::from_fn(|i| days[i].len());
        // 지운 날이나 14일이 지난 날에 남아 있지 않게 함
        self.day = self.day.filter(|&d| usize::try_from(d - first).is_ok_and(|i| self.counts.get(i).is_some_and(|&n| n > 0)));
        let changes = std::mem::take(&mut days[self.chosen()]);
        let count = |keep: fn(&Change) -> bool| changes.iter().filter(|c| keep(c)).count();
        self.sums = [count(|c| c.fresh), count(|c| !c.fresh), count(Change::new_combo)];
        let songs: HashMap<SongId, &Song> = songs.iter().map(|s| (s.id, s)).collect();
        let floor = |c: &Change| songs.get(&c.chart.song).and_then(|s| s.floor(c.chart.mode, c.chart.diff)).unwrap_or(0.0);
        let risen = changes.iter().any(|c| c.risen() > 0);
        self.label = if risen { "많이 오른 기록" } else if self.sums[0] > 0 { "신규 기록" } else { "기록 갱신" };
        let mut shown: Vec<_> = changes.into_iter().filter(|c| if risen { c.risen() > 0 } else { c.fresh || self.sums[0] == 0 }).collect();
        shown.sort_by(|a, b| if risen { b.risen().cmp(&a.risen()) } else { floor(b).total_cmp(&floor(a)) });
        shown.truncate(ROWS);
        let rows = shown.iter().map(|c| {
            let song = songs.get(&c.chart.song).copied();
            let (title, level, floor) = crate::client::about(c.chart, song);
            let mut look = RowLook::rise(c.chart, title, level, floor, c.before.as_ref(), &c.after);
            look.open = song.map(|_| c.chart);
            look.judge = auto_record::glow(c.judge);
            (c.id, Row::Review(c.chart), look)
        });
        let rows = rows.collect();
        self.list.renew();
        self.list.merge(rows, false, row_h);
        self.made = Some(Made { serial, member, today, day: self.day });
        true
    }

    /// 고른 날의 막대
    fn chosen(&self) -> usize {
        let back = self.day.map_or(0, |d| self.today - d);
        DAYS - 1 - back as usize
    }

    fn date(&self, i: usize) -> i32 {
        self.today - (DAYS - 1 - i) as i32
    }

    /// 다시 만드는 건 다음 `follow`에서
    pub fn choose(&mut self, i: usize) {
        self.day = Some(self.date(i)).filter(|&d| d != self.today);
    }

    /// 누를 수 있는 날, 빈 날은 오늘만
    pub fn at(&self, at: (f32, f32), area: D2D_RECT_F, s: f32) -> Option<usize> {
        (0..DAYS).find(|&i| self.any && (self.counts[i] > 0 || i == DAYS - 1) && inside(&column(area, i, s), at))
    }

    pub fn step(&mut self, over: Option<usize>) {
        // 옆 날로 옮기면 안내도 바로 따라감
        if let Some(i) = over {
            self.tip.0 = i;
        }
        filter::fade(&mut self.tip.1, over.is_some());
    }

    pub fn moving(&self) -> bool {
        !self.tip.1.done()
    }

    pub fn rest(&mut self) {
        self.tip.1.snap(0.0);
    }

    pub fn draw(&self, p: &Paint, area: D2D_RECT_F, over: Option<usize>) -> Result<()> {
        if !self.any {
            return Ok(());
        }
        let (g, f, chosen) = (p.g, p.f, self.chosen());
        let (left, right) = (area.left + p.px(lay::INSET), area.right - p.px(lay::INSET));
        let (text_b, sub_b, faint_b) = (g.brush(TEXT)?, g.brush(SUB)?, g.brush(FAINT)?);
        let total = format!("{}개", self.counts[chosen]);
        let end_w = p.measure(&total, &f.item_bold).max(p.measure("등록", &f.sub)).ceil();
        let [fresh, better, combo] = self.sums;
        let note = format!("신규 기록 {fresh}개, 기록 갱신 {better}개, 새 맥스 콤보 {combo}개");
        // 재킷이 없는 줄이라 글을 왼쪽 끝까지 당김
        let slot = popup::jacket_slot(p.s, 0.0, 0.0).rect.right + p.px(lay::JACKET_GAP);
        let bases = p.draw_row_text(left - BEARING - slot, area.top + p.px(lay::PAD), right - end_w - p.px(lay::PAD), (&full_date(self.date(chosen)), 0.0), &note, None, (&text_b, &sub_b))?;
        p.draw_row_end(right, end_w, bases, &total, Some("등록"), (&text_b, &faint_b))?;
        for i in 0..DAYS {
            let (r, on) = (self.bar(area, i, p.s), i == chosen);
            let fill = if on { TEXT.a } else if over == Some(i) { LIT } else if self.counts[i] > 0 { OTHER } else { FILL_HOVER };
            // 아래쪽은 바닥선에서 반듯하게 잘림
            let radius = p.px(BAR_R).min((r.bottom - r.top) / 2.0);
            unsafe {
                g.dc.PushAxisAlignedClip(&r, D2D1_ANTIALIAS_MODE_ALIASED);
                g.dc.FillRoundedRectangle(&rounded(D2D_RECT_F { bottom: r.bottom + radius, ..r }, radius), &g.brush(white(fill))?);
                g.dc.PopAxisAlignedClip();
            }
            let c = column(area, i, p.s);
            let date = format!("{}일", day::date(self.date(i)).2);
            popup::draw_centered(g, &f.small, rect(c.left, r.bottom, c.right, c.bottom), &date, if on { TEXT } else { FAINT })?;
            if on && self.counts[i] > 0 {
                popup::draw_centered(g, &f.small, rect(c.left, r.top - p.px(LABEL_H + 2.0), c.right, r.top - p.px(2.0)), &self.counts[i].to_string(), TEXT)?;
            }
        }
        if !self.list.items.is_empty() {
            p.text_line(self.label, &f.sub, (area.top + p.px(LABEL_Y), p.px(LABEL_H)), &sub_b, (left, right))?;
        }
        Ok(())
    }

    /// 막대 위에 뜨는 날짜와 개수
    pub fn draw_tip(&self, p: &Paint, area: D2D_RECT_F) -> Result<()> {
        let (i, shown) = (self.tip.0, alpha_step(self.tip.1.value()));
        if shown == 0.0 {
            return Ok(());
        }
        let (date, count, font) = (full_date(self.date(i)), format!("{}개 등록", self.counts[i]), &p.f.sub);
        let (pad, gap, date_w) = (p.px(lay::PAD), p.px(lay::CHIP_GAP), p.measure(&date, font).ceil());
        let w = date_w + gap + p.measure(&count, font).ceil() + pad * 2.0;
        let bar = self.bar(area, i, p.s);
        let (min, max) = (area.left + p.px(lay::INSET), area.right - p.px(lay::INSET) - w);
        let left = ((bar.left + bar.right - w) / 2.0).round().clamp(min, max);
        let bottom = bar.top - gap;
        let r = rect(left, bottom - p.px(TIP_H), left + w, bottom);
        gfx::faded(&p.g.dc, shown, None, || {
            p.draw_over(r, lay::BUTTON_R)?;
            let band = (r.top, r.bottom - r.top);
            p.text_line(&date, font, band, &p.g.brush(TEXT)?, (r.left + pad, r.right))?;
            p.text_line(&count, font, band, &p.g.brush(SUB)?, (r.left + pad + date_w + gap, r.right))
        })
    }

    fn bar(&self, area: D2D_RECT_F, i: usize, s: f32) -> D2D_RECT_F {
        let most = self.counts.into_iter().max().unwrap_or(0).max(1);
        let n = self.counts[i];
        let h = if n > 0 { (n as f32 / most as f32 * TALLEST).max(SHORTEST) } else { EMPTY_BAR };
        let (c, w, bottom) = (column(area, i, s), (BAR_W * s).round(), area.top + (BASE_Y * s).round());
        let left = ((c.left + c.right - w) / 2.0).round();
        rect(left, bottom - (h * s).round(), left + w, bottom)
    }
}

/// 하루의 자리, 막대 위 빈 데와 아래 날짜까지
fn column(area: D2D_RECT_F, i: usize, s: f32) -> D2D_RECT_F {
    let (px, inset) = (|v: f32| (v * s).round(), (lay::INSET * s).round());
    let at = |i: usize| area.left + inset + ((area.right - area.left - inset * 2.0) * i as f32 / DAYS as f32).round();
    rect(at(i), area.top + px(CHART_Y), at(i + 1), area.top + px(BASE_Y + DATE_H))
}

/// "12월 30일 수요일"
fn full_date(n: i32) -> String {
    let (_, m, d) = day::date(n);
    format!("{m}월 {d}일 {}요일", day::WEEKDAYS[day::weekday(n)])
}
