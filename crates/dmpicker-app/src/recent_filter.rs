//! 최근 등록 필터: 검색바 오른쪽 버튼 위로 판정 메뉴가 뜨고, 날짜 줄에서는 옆에 달력이 뜸

use std::collections::HashSet;
use std::time::{Duration, Instant};

use dmpicker_engine::result::versus::Judge;
use windows::core::Result;
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F;

use crate::anim::{Ease, Tween};
use crate::day;
use crate::gfx::{rect, rounded, white, DISABLED, FAINT, FILL_HOVER, FILL_STRONG, SUB, TEXT};
use crate::icons::Icon;
use crate::popup::{self, lay, Beads, IconSwap, Paint};
use crate::side::inside;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Filter {
    pub judge: Option<Judge>,
    /// 고른 날 (`day`), 없으면 오늘
    pub day: Option<i32>,
}

impl Filter {
    pub fn active(&self) -> bool {
        *self != Self::default()
    }

    fn icon(&self) -> Icon {
        if self.active() { Icon::FilterOn } else { Icon::Filter }
    }
}

const JUDGES: [(Option<Judge>, &str); 4] =
    [(None, "모든 판정"), (Some(Judge::Standard), "일반 판정"), (Some(Judge::Hard), "하드 판정"), (Some(Judge::Max), "맥스 판정")];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Part {
    Button,
    /// 메뉴 빈 곳, 눌러도 안 닫힘
    Body,
    Judge(usize),
    When,
    /// 다음 달이면 참
    Month(bool),
    Day(i32),
}

/// 줄 높이와 둘레는 계정 메뉴와 같음
const ROW: f32 = 28.0;
pub const EDGE: f32 = 4.0;
const INSET: f32 = 12.0;
pub const RADIUS: f32 = EDGE + lay::BUTTON_R;
pub const MENU_W: f32 = 192.0;
const MENU: (f32, f32) = (MENU_W, WHEN_Y + ROW + EDGE);
/// 판정 줄들의 아래 끝
const ROWS_H: f32 = STEP * JUDGES.len() as f32;
/// 날짜 줄, 구분선 위아래로 띄움
const WHEN_Y: f32 = ROWS_H + EDGE * 2.0 + 1.0;
/// 검색바와 메뉴, 메뉴와 달력 사이
pub const GAP: f32 = 8.0;
pub const STEP: f32 = ROW + EDGE;
/// 달력 제목 줄 높이, 칸만큼 높으면 제목이 요일 쪽으로 내려와 보임
const HEAD: f32 = 24.0;
const WEEK_Y: f32 = INSET + HEAD + lay::PAD;
/// 달력 제목의 왼쪽, 첫 열 두 자리 날짜의 글과 같은 세로선
const TITLE_X: f32 = INSET + 7.0;
const DAYS_Y: f32 = WEEK_Y + 16.0 + EDGE;
/// 달마다 줄 수가 달라도 크기가 안 바뀌게 늘 여섯 줄
const DATES: (f32, f32) = (STEP * 7.0 - EDGE + INSET * 2.0, DAYS_Y + STEP * 6.0 - EDGE + INSET);

/// 달력 쪽으로 비스듬히 가는 동안은 다른 줄을 지나도 이만큼 안 닫힘
const GRACE: Duration = Duration::from_millis(300);
/// 날짜 줄에 이만큼 머무르면 옆에 뜸, 판정 줄로 지나가는 길엔 안 뜸
const HOVER: Duration = Duration::from_millis(100);

pub struct Menu {
    pub filter: Filter,
    pub beads: Beads<1, bool>,
    /// 버튼 아이콘, 조건을 켜면 채운 깔때기로 번지며 바뀜
    pub icon: IconSwap,
    pub open: bool,
    /// 커서가 버튼이 나오는 자리에 있음
    near: bool,
    /// 메뉴나 켜 둔 조건 때문에 버튼을 내놓고 있음
    held: bool,
    /// 다 멈춘 모습까지 그림
    rested: bool,
    /// 기록이 있는 날, 달력에서 그날과 오늘만 누를 수 있음
    pub marks: HashSet<i32>,
    /// 메뉴와 달력의 불투명도
    fade: Tween,
    dates: bool,
    dates_shown: Tween,
    /// 날짜 줄 위에서 마지막으로 본 커서, 여기서 달력 양 끝까지의 세모 안이면 그쪽으로 가는 중
    anchor: Option<(f32, f32)>,
    leaving: Option<Instant>,
    entering: Option<Instant>,
    pub today: i32,
    /// 달력에 보이는 달의 1일
    month: i32,
}

impl Menu {
    pub fn new(place: popup::Place) -> Self {
        Self {
            filter: Filter::default(),
            beads: Beads::at(place),
            icon: IconSwap::new(Icon::Filter),
            open: false,
            near: false,
            held: false,
            rested: true,
            marks: HashSet::new(),
            fade: Tween::new(0.0),
            dates: false,
            dates_shown: Tween::new(0.0),
            anchor: None,
            leaving: None,
            entering: None,
            today: 0,
            month: 0,
        }
    }

    pub fn set_open(&mut self, open: bool) {
        if self.open == open {
            return;
        }
        self.open = open;
        fade(&mut self.fade, open);
        if !open {
            self.show_dates(false);
        }
    }

    /// 창을 숨기거나 다른 화면으로 가면 움직임 없이 닫음
    pub fn reset(&mut self) {
        *self = Self {
            filter: self.filter,
            icon: IconSwap::new(self.filter.icon()),
            today: self.today,
            marks: std::mem::take(&mut self.marks),
            ..Self::new(self.beads.place)
        };
        if self.filter.active() {
            self.beads.snap_out();
            self.held = true;
        }
    }

    fn show_dates(&mut self, on: bool) {
        (self.leaving, self.entering) = (None, None);
        if self.dates == on {
            return;
        }
        self.dates = on;
        fade(&mut self.dates_shown, on);
        if on {
            let (y, m, _) = day::date(self.filter.day.unwrap_or(self.today));
            self.month = day::number((y, m, 1));
        }
    }

    pub fn moving(&self) -> bool {
        !self.rested || !self.fade.done() || !self.dates_shown.done() || self.entering.is_some() || self.leaving.is_some() || self.beads.moving() || self.icon.moving()
    }

    pub fn step(&mut self, dt: f32, s: f32) {
        let now = Instant::now();
        self.rested = self.fade.done() && self.dates_shown.done();
        // 조건을 켠 채 버튼이 숨으면 기록이 사라진 것처럼 보임
        let hold = self.open || self.filter.active();
        // 붙잡은 동안 커서가 떠났으면 놓을 때부터 셈
        if std::mem::replace(&mut self.held, hold) && !hold && !self.near {
            self.beads.left();
        }
        self.beads.update(now, hold.then_some(true), false);
        self.beads.step_reveal(dt);
        self.beads.step(dt, self.open, s);
        self.beads.rest();
        self.icon.go(self.filter.icon());
        self.icon.step(dt);
        if self.leaving.is_some_and(|t| now - t >= GRACE) {
            self.show_dates(false);
        }
        if self.entering.is_some_and(|t| now - t >= HOVER) {
            self.show_dates(true);
        }
    }

    /// `bar`는 버튼이 들어가 있을 때의 검색바
    fn menu_rect(bar: D2D_RECT_F, s: f32) -> D2D_RECT_F {
        let px = |v: f32| (v * s).round();
        let bottom = bar.top - px(GAP);
        rect(bar.right - px(MENU.0), bottom - px(MENU.1), bar.right, bottom)
    }

    fn dates_rect(bar: D2D_RECT_F, s: f32) -> D2D_RECT_F {
        let px = |v: f32| (v * s).round();
        let menu = Self::menu_rect(bar, s);
        let right = menu.left - px(GAP);
        rect(right - px(DATES.0), menu.bottom - px(DATES.1), right, menu.bottom)
    }

    pub fn menu(&self, bar: D2D_RECT_F, s: f32) -> Option<(D2D_RECT_F, f32)> {
        (self.open || !self.fade.done()).then(|| (Self::menu_rect(bar, s), self.fade.value()))
    }

    pub fn calendar(&self, bar: D2D_RECT_F, s: f32) -> Option<(D2D_RECT_F, f32)> {
        (self.dates || !self.dates_shown.done()).then(|| (Self::dates_rect(bar, s), self.dates_shown.value()))
    }

    /// 판 왼쪽 위에서 본 줄 자리, `i`가 판정 수와 같으면 날짜 줄
    fn row(i: usize, s: f32) -> D2D_RECT_F {
        row_rect(if i < JUDGES.len() { EDGE + STEP * i as f32 } else { WHEN_Y }, s)
    }

    /// 앞뒤 달 버튼, 아래 금요일과 토요일 열의 칸과 같은 폭
    fn arrow(next: bool, s: f32) -> D2D_RECT_F {
        let px = |v: f32| (v * s).round();
        let x = px(INSET + STEP * if next { 6.0 } else { 5.0 });
        rect(x, px(INSET), x + px(ROW), px(INSET) + px(HEAD))
    }

    fn cell(at: usize, s: f32) -> D2D_RECT_F {
        let px = |v: f32| (v * s).round();
        let (x, y) = (px(INSET + STEP * (at % 7) as f32), px(DAYS_Y + STEP * (at / 7) as f32));
        rect(x, y, x + px(ROW), y + px(ROW))
    }

    fn next_month(&self, by: i32) -> i32 {
        let (y, m, _) = day::date(self.month);
        let n = y * 12 + m as i32 - 1 + by;
        day::number((n.div_euclid(12), n.rem_euclid(12) as u32 + 1, 1))
    }

    /// 앞뒤 달로 갈 수 있음, 이번 달과 첫 기록이 있는 달 사이만
    fn turns(&self, next: bool) -> bool {
        if next { self.next_month(1) <= self.today } else { self.marks.iter().any(|&n| n < self.month) }
    }

    fn opens(&self, n: i32) -> bool {
        (self.month..self.next_month(1)).contains(&n) && (n == self.today || self.marks.contains(&n))
    }

    /// 달력 칸과 날, 줄이 모자란 달은 아래가 비어 보여서 앞뒤 달의 날로 채움
    fn cells(&self) -> impl Iterator<Item = (usize, i32)> {
        let first = self.month - day::weekday(self.month) as i32;
        (0..42).map(move |i| (i, first + i as i32))
    }

    pub fn hit(&self, at: (f32, f32), bar: D2D_RECT_F, s: f32) -> Option<Part> {
        // 다 나온 자리로 봄, 버튼이 튀어나오며 커서 밑을 지나갔다 돌아와서 지금 자리로 보면 강조가 깜빡임
        let (x, y, r) = self.beads.circle(0, s);
        if self.beads.shown(0) > 0.0 && (at.0 - x).powi(2) + (at.1 - y).powi(2) <= r * r {
            return Some(Part::Button);
        }
        if !self.open {
            return None;
        }
        let local = |r: D2D_RECT_F| (at.0 - r.left, at.1 - r.top);
        let half = EDGE / 2.0 * s;
        // 줄 사이도 가까운 줄로 침, 오갈 때 강조가 끊기지 않음
        let near = |r: D2D_RECT_F, at| inside(&rect(r.left - half, r.top - half, r.right + half, r.bottom + half), at);
        let (menu, dates) = (Self::menu_rect(bar, s), Self::dates_rect(bar, s));
        if self.dates && inside(&dates, at) {
            let at = local(dates);
            if let Some(next) = [false, true].into_iter().find(|&next| near(Self::arrow(next, s), at)) {
                return Some(if self.turns(next) { Part::Month(next) } else { Part::Body });
            }
            return Some(self.cells().find(|&(i, n)| self.opens(n) && near(Self::cell(i, s), at)).map_or(Part::Body, |(_, n)| Part::Day(n)));
        }
        if !inside(&menu, at) {
            return None;
        }
        let at = local(menu);
        let row = (0..=JUDGES.len()).find(|&i| near(Self::row(i, s), at));
        Some(row.map_or(Part::Body, |i| if i < JUDGES.len() { Part::Judge(i) } else { Part::When }))
    }

    /// `bar`는 버튼이 들어가 있을 때의 검색바
    pub fn track(&mut self, at: (f32, f32), over: Option<Part>, bar: D2D_RECT_F, s: f32) {
        self.near = self.beads.zone(rect(bar.left, bar.top, bar.right - self.beads.bar_cut(s), bar.bottom), at, s);
        self.beads.track(self.near, self.open || self.held);
        self.beads.drag(at, s);
        if !self.open {
            return;
        }
        let dates = Self::dates_rect(bar, s);
        if over == Some(Part::When) {
            self.anchor = Some(at);
            self.leaving = None;
            if !self.dates {
                self.entering.get_or_insert_with(Instant::now);
            }
            return;
        }
        self.entering = None;
        if self.dates && inside(&dates, at) {
            self.leaving = None;
        } else if self.dates {
            let to = |y| (dates.right, y);
            let heading = self.anchor.is_some_and(|a| in_triangle(at, a, to(dates.top - GAP * s), to(dates.bottom + GAP * s)));
            if heading {
                self.leaving.get_or_insert_with(Instant::now);
            } else {
                self.show_dates(false);
            }
        }
    }

    pub fn left(&mut self) {
        self.near = false;
        self.entering = None;
        if !self.held {
            self.beads.left();
        }
        if self.dates {
            self.leaving.get_or_insert_with(Instant::now);
        }
    }

    /// 버튼을 누름, 떼면 여닫힘 (`press`)
    pub fn hold(&mut self, at: (f32, f32), hwnd: HWND) {
        self.beads.press(0, at, self.open, hwnd);
    }

    pub fn press(&mut self, part: Part) {
        match part {
            Part::Button => self.set_open(!self.open),
            Part::Body => {}
            Part::When => self.show_dates(true),
            Part::Month(next) => self.month = self.next_month(if next { 1 } else { -1 }),
            Part::Judge(i) => {
                self.filter.judge = JUDGES[i].0;
                self.set_open(false);
            }
            Part::Day(n) => {
                self.filter.day = Some(n).filter(|&n| n != self.today);
                self.set_open(false);
            }
        }
    }

    /// Esc, 달력부터 하나씩 닫음, 닫을 게 없으면 거짓
    pub fn back(&mut self) -> bool {
        if self.dates {
            self.show_dates(false);
        } else if self.open {
            self.set_open(false);
        } else {
            return false;
        }
        true
    }

    /// 판 왼쪽 위가 (0, 0), 달력도 같음
    pub fn draw_menu(&self, p: &Paint, over: Option<Part>) -> Result<()> {
        let (g, f) = (p.g, p.f);
        let right = |r: D2D_RECT_F| r.right - p.px(lay::PAD);
        let text = g.brush(TEXT)?;
        for (i, (judge, name)) in JUDGES.into_iter().enumerate() {
            let r = Self::row(i, p.s);
            if over == Some(Part::Judge(i)) {
                highlight(p, r, FILL_HOVER)?;
            }
            p.text_line(name, &f.item, (r.top, r.bottom - r.top), &text, (r.left + p.px(lay::PAD), right(r)))?;
            if self.filter.judge == judge {
                let size = p.px(16.0);
                g.fill_icon(Icon::Check, right(r) - size / 2.0, (r.top + r.bottom) / 2.0, size, &text)?;
            }
        }
        let r = Self::row(JUDGES.len(), p.s);
        let y = p.px(ROWS_H + EDGE);
        unsafe { g.dc.FillRectangle(&rect(p.px(INSET), y, p.px(MENU.0 - INSET), y + p.s.round().max(1.0)), &g.brush(white(FILL_HOVER))?) };
        if self.dates || over == Some(Part::When) {
            highlight(p, r, FILL_HOVER)?;
        }
        p.text_line("날짜", &f.item, (r.top, r.bottom - r.top), &text, (r.left + p.px(lay::PAD), right(r)))?;
        let (size, sub) = (p.px(14.0), g.brush(SUB)?);
        g.fill_icon(Icon::Forward, right(r) - size / 2.0 + p.px(3.0), (r.top + r.bottom) / 2.0, size, &sub)?;
        p.text_right(&day::name(self.filter.day.unwrap_or(self.today), self.today), &f.item, (r.top, r.bottom - r.top), &sub, right(r) - size)
    }

    pub fn draw_dates(&self, p: &Paint, over: Option<Part>) -> Result<()> {
        let (g, f, s) = (p.g, p.f, p.s);
        let (y, m, _) = day::date(self.month);
        let head = Self::arrow(false, s);
        p.text_line(&format!("{y}년 {m}월"), &f.item_bold, (head.top, head.bottom - head.top), &g.brush(TEXT)?, (p.px(TITLE_X), head.left))?;
        for (next, icon) in [(false, Icon::Back), (true, Icon::Forward)] {
            let r = Self::arrow(next, s);
            let ink = if !self.turns(next) {
                DISABLED
            } else if over == Some(Part::Month(next)) {
                highlight(p, r, FILL_HOVER)?;
                TEXT
            } else {
                SUB
            };
            g.fill_icon(icon, (r.left + r.right) / 2.0, (r.top + r.bottom) / 2.0, p.px(16.0), &g.brush(ink)?)?;
        }
        for (i, name) in day::WEEKDAYS.into_iter().enumerate() {
            let r = Self::cell(i, s);
            popup::draw_centered(g, &f.sub, rect(r.left, p.px(WEEK_Y), r.right, p.px(WEEK_Y + 16.0)), name, FAINT)?;
        }
        let picked = self.filter.day.unwrap_or(self.today);
        for (i, n) in self.cells() {
            let (r, opens) = (Self::cell(i, s), self.opens(n));
            if opens && n == picked {
                highlight(p, r, FILL_STRONG)?;
            } else if over == Some(Part::Day(n)) {
                highlight(p, r, FILL_HOVER)?;
            }
            popup::draw_centered(g, &f.item, r, &day::date(n).2.to_string(), if opens { TEXT } else { DISABLED })?;
        }
        Ok(())
    }
}

/// 판 왼쪽 위에서 본, 위쪽이 `top`인 메뉴 줄
pub fn row_rect(top: f32, s: f32) -> D2D_RECT_F {
    let px = |v: f32| (v * s).round();
    rect(px(EDGE), px(top), px(MENU_W - EDGE), px(top) + px(ROW))
}

pub fn highlight(p: &Paint, r: D2D_RECT_F, a: f32) -> Result<()> {
    unsafe { p.g.dc.FillRoundedRectangle(&rounded(r, p.px(lay::BUTTON_R)), &p.g.brush(white(a))?) };
    Ok(())
}

/// 검색창의 안내 카드처럼 제자리에서 페이드만
pub fn fade(t: &mut Tween, on: bool) {
    t.go(on as u8 as f32, if on { popup::SHEET_IN_SECS } else { popup::SHEET_OUT_SECS }, Ease::DECEL);
}

fn in_triangle(p: (f32, f32), a: (f32, f32), b: (f32, f32), c: (f32, f32)) -> bool {
    let side = |a: (f32, f32), b: (f32, f32)| (p.0 - b.0) * (a.1 - b.1) - (a.0 - b.0) * (p.1 - b.1);
    let d = [side(a, b), side(b, c), side(c, a)];
    !(d.iter().any(|&v| v < 0.0) && d.iter().any(|&v| v > 0.0))
}
