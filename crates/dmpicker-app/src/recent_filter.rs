//! 최근 등록 필터: 검색바 오른쪽 버튼 위로 메뉴가 뜨고, 줄마다 옆에 고르는 판이 뜸

use std::collections::HashSet;
use std::time::{Duration, Instant};

use dmpicker_engine::result::versus::Judge;
use dmpicker_search::Mode;
use windows::core::Result;
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F;

use crate::anim::{Ease, Tween};
use crate::day;
use crate::gfx::{alpha_step, pt, rect, rounded, white, DISABLED, FAINT, FILL_HOVER, FILL_STRONG, SUB, TEXT};
use crate::icons::Icon;
use crate::live_text::{self, Align, LiveText, Pen};
use crate::popup::{self, draw_right, lay, Beads, Paint};
use crate::side::inside;
use crate::varchive::upload::Entry;

const MODES: usize = Mode::ALL.len();
pub(crate) const JUDGES: [(Judge, &str); 3] = [(Judge::Standard, "노말 판정"), (Judge::Hard, "하드 판정"), (Judge::Max, "맥스 판정")];

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Filter {
    /// 끈 판정, `JUDGES` 차례
    pub judges_off: [bool; JUDGES.len()],
    /// 끈 모드, `Mode::ALL` 차례
    pub modes_off: [bool; MODES],
    /// 고른 날 (`day`), 없으면 오늘
    pub day: Option<i32>,
}

impl Filter {
    pub fn active(&self) -> bool {
        *self != Self::default()
    }

    /// 날짜는 달력에 표시할 다른 날도 세야 해서 따로 봄
    pub fn keeps(&self, e: &Entry) -> bool {
        !JUDGES.iter().zip(self.judges_off).any(|(j, off)| off && j.0 == e.judge) && !self.modes_off[e.chart.mode.index()]
    }

    /// 메뉴 줄에 적는 켠 판정, 줄 이름이 판정이라 뒷말은 뺌
    fn judges(&self) -> String {
        names(JUDGES.map(|j| j.1.trim_end_matches(" 판정")), self.judges_off)
    }

    fn modes(&self) -> String {
        names(Mode::ALL.map(Mode::label), self.modes_off)
    }
}

/// 다 끄면 볼 게 없어서 하나 남은 줄은 못 끔
fn turns(off: &[bool], i: usize) -> bool {
    off[i] || off.iter().filter(|&&off| !off).count() > 1
}

/// 메뉴 줄에 적는 켠 것들
fn names<const N: usize>(all: [&str; N], off: [bool; N]) -> String {
    let on: Vec<_> = all.into_iter().zip(off).filter(|(_, off)| !off).map(|(name, _)| name).collect();
    if on.len() == N { "전체".into() } else { on.join(", ") }
}

/// 메뉴 줄에 머무르면 옆에 뜨는 판
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Flyout {
    Judges,
    Modes,
    Dates,
}

impl Flyout {
    const ALL: [Self; 3] = [Self::Judges, Self::Modes, Self::Dates];

    fn size(self) -> (f32, f32) {
        match self {
            Self::Judges => (NARROW, rows_h(JUDGES.len())),
            Self::Modes => (MODES_W, rows_h(MODES)),
            Self::Dates => DATES,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Part {
    Button,
    /// 메뉴 빈 곳, 눌러도 안 닫힘
    Body,
    /// 옆에 판이 뜨는 줄
    More(Flyout),
    Judge(usize),
    Mode(usize),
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
const MENU: (f32, f32) = (MENU_W, MORE_Y + STEP * Flyout::ALL.len() as f32);
/// 옆에 판이 뜨는 줄, 위 구분선 위아래로 `EDGE`씩 띄움, 맨 위는 등록한 수
const MORE_Y: f32 = rows_h(1) + 1.0 + EDGE;
const MODES_W: f32 = 96.0;
/// 글이 짧은 옆 판의 폭
pub const NARROW: f32 = 136.0;
/// 검색바와 메뉴, 메뉴와 옆 판 사이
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

/// 옆 판 쪽으로 비스듬히 가는 동안은 다른 줄을 지나도 이만큼 안 닫힘
const GRACE: Duration = Duration::from_millis(300);
/// 줄에 이만큼 머무르면 옆 판이 뜨거나 바뀌거나 닫힘, 스쳐 지나가는 줄엔 그대로
const HOVER: Duration = Duration::from_millis(100);

/// 메뉴 옆에 뜨는 판 하나, 줄을 옮기면 다음 판으로 바로 바뀜
/// 줄마다 따로 띄우면 앞 판이 지고 새 판이 뜨는 사이 뒤가 비쳐서 깜빡임
pub struct Flyouts<T> {
    pub current: Option<T>,
    /// 판에 보이는 것, 사라지는 동안에도 남음
    seen: Option<T>,
    fade: Tween,
    /// 마지막으로 본 커서
    cursor: (f32, f32),
    /// 판을 띄운 줄 위에서 마지막으로 본 커서, 여기서 판 양 끝까지의 세모 안이면 그쪽으로 가는 중
    anchor: (f32, f32),
    /// 바꾸려고 재기 시작한 때와 기다릴 시간, 바꿀 판, 판이 없으면 닫음
    next: Option<(Instant, Duration, Option<T>)>,
}

impl<T: Copy + Eq> Flyouts<T> {
    pub fn new() -> Self {
        Self { current: None, seen: None, fade: Tween::new(0.0), cursor: (0.0, 0.0), anchor: (0.0, 0.0), next: None }
    }

    pub fn show(&mut self, to: Option<T>) -> bool {
        self.next = None;
        if self.current == to {
            return false;
        }
        // 가만히 있는 커서 밑에서 바뀌면 그 자리가 새 판으로 가는 출발점
        (self.current, self.seen, self.anchor) = (to, to.or(self.seen), self.cursor);
        fade(&mut self.fade, to.is_some());
        true
    }

    /// 조금이라도 보이는 판과 불투명도
    pub fn seen(&self) -> Option<(T, f32)> {
        self.seen.filter(|_| self.current.is_some() || !self.fade.done()).map(|row| (row, self.fade.value()))
    }

    pub fn moving(&self) -> bool {
        self.next.is_some() || !self.fade.done()
    }

    pub fn due(&self) -> Option<Option<T>> {
        self.next.filter(|n| n.0.elapsed() >= n.1).map(|n| n.2)
    }

    /// 판을 띄운 줄은 커서가 판에 있는 동안에도 밝음, 다른 줄이나 밖으로 나가면 판보다 먼저 꺼짐
    pub fn holds(&self, row: T) -> bool {
        self.current == Some(row) && self.next.is_none()
    }

    /// 커서가 움직일 때마다 불러도 처음 잰 때부터 셈
    fn plan(&mut self, to: Option<T>, wait: Duration) {
        let since = self.next.filter(|n| n.2 == to).map_or_else(Instant::now, |n| n.0);
        self.next = Some((since, wait, to));
    }

    /// `row`는 커서가 있는 줄에서 뜨는 판, `beside`는 떠 있는 판의 자리, 커서가 거기 있거나 그쪽으로 가는 중이면 참
    pub fn track(&mut self, at: (f32, f32), row: Option<T>, beside: Option<D2D_RECT_F>, s: f32) -> bool {
        self.cursor = at;
        if row.is_some() && row == self.current {
            self.anchor = at;
        }
        let gap = GAP * s;
        // 메뉴와 판 사이 틈이나 판 위아래로 조금 벗어난 데서 멈춰도 안 닫힘
        let within = beside.is_some_and(|r| inside(&rect(r.left, r.top - gap, r.right + gap, r.bottom + gap), at));
        if within || row == self.current {
            self.next = None;
            return within;
        }
        let heading = beside.is_some_and(|r| in_triangle(at, self.anchor, (r.right, r.top - gap), (r.right, r.bottom + gap)));
        self.plan(row, if heading { GRACE } else { HOVER });
        heading
    }

    /// 여기서 뜬 판에 커서가 있는 동안 그대로 둠
    pub fn stay(&mut self, at: (f32, f32)) {
        (self.cursor, self.next) = (at, None);
    }

    pub fn left(&mut self) {
        self.next = None;
        if self.current.is_some() {
            self.plan(None, GRACE);
        }
    }
}

pub fn beside_rect(menu: D2D_RECT_F, (w, h): (f32, f32), s: f32) -> D2D_RECT_F {
    let right = menu.left - (GAP * s).round();
    rect(right - (w * s).round(), menu.bottom - (h * s).round(), right, menu.bottom)
}

/// 검색바 오른쪽의 필터 버튼과 그 위로 뜨는 메뉴의 여닫힘
pub struct Opener {
    pub beads: Beads<1, bool>,
    pub open: bool,
    /// 다 멈춘 모습까지 그림
    rested: bool,
    /// 메뉴의 불투명도
    fade: Tween,
}

impl Opener {
    pub fn new(place: popup::Place) -> Self {
        let mut beads = Beads::at(place);
        beads.snap_out();
        Self { beads, open: false, rested: true, fade: Tween::new(0.0) }
    }

    /// 움직임 없이 닫음, `lit`은 켜 둔 조건이 있음
    pub fn reset(&mut self, lit: bool) {
        *self = Self::new(self.beads.place);
        self.beads.snap_fill([lit]);
    }

    /// 바뀌었으면 참
    pub fn set_open(&mut self, open: bool) -> bool {
        let turned = self.open != open;
        if turned {
            self.open = open;
            fade(&mut self.fade, open);
        }
        turned
    }

    pub fn moving(&self) -> bool {
        !self.rested || !self.fade.done() || self.beads.moving()
    }

    /// 곡 검색 바처럼 열려 있거나 조건을 켜 두면 채움, `settled`는 메뉴 안의 다른 움직임이 끝남
    pub fn step(&mut self, dt: f32, lit: bool, settled: bool, s: f32) {
        self.beads.fill([self.open || lit]);
        self.rested = settled && self.fade.done() && self.beads.filled();
        self.beads.step(dt, self.open, s);
        self.beads.rest();
    }

    /// 조금이라도 보이는 메뉴의 불투명도
    pub fn shown(&self) -> Option<f32> {
        (self.open || !self.fade.done()).then(|| self.fade.value())
    }

    /// 버튼을 누름, 떼면 여닫힘
    pub fn hold(&mut self, at: (f32, f32), hwnd: HWND) {
        self.beads.press(0, at, self.open, hwnd);
    }
}

/// 높이가 `h`인 메뉴 자리, `bar`는 버튼까지 덮는 검색바
pub fn above(bar: D2D_RECT_F, h: f32, s: f32) -> D2D_RECT_F {
    let px = |v: f32| (v * s).round();
    let bottom = bar.top - px(GAP);
    rect(bar.right - px(MENU_W), bottom - px(h), bar.right, bottom)
}

pub struct Menu {
    pub filter: Filter,
    pub button: Opener,
    /// 기록이 있는 날, 달력에서 그날과 오늘만 누를 수 있음
    pub marks: HashSet<i32>,
    /// 고른 조건으로 등록한 수, 못 보낸 기록은 뺌
    pub count: usize,
    /// 줄마다 켜진 정도
    judges: [Tween; JUDGES.len()],
    modes: [Tween; MODES],
    side: Flyouts<Flyout>,
    pub today: i32,
    /// 달력에 보이는 달의 1일
    month: i32,
}

impl Menu {
    pub fn new(place: popup::Place) -> Self {
        Self {
            filter: Filter::default(),
            button: Opener::new(place),
            marks: HashSet::new(),
            count: 0,
            judges: [Tween::new(1.0); JUDGES.len()],
            modes: [Tween::new(1.0); MODES],
            side: Flyouts::new(),
            today: 0,
            month: 0,
        }
    }

    pub fn set_open(&mut self, open: bool) {
        if self.button.set_open(open) && !open {
            self.show(None);
        }
    }

    /// 창을 숨기거나 다른 화면으로 가면 움직임 없이 닫음
    pub fn reset(&mut self) {
        self.button.reset(self.filter.active());
        self.judges = self.filter.judges_off.map(|off| Tween::new(!off as u8 as f32));
        self.modes = self.filter.modes_off.map(|off| Tween::new(!off as u8 as f32));
        self.side = Flyouts::new();
    }

    fn show(&mut self, to: Option<Flyout>) {
        if self.side.show(to) && to == Some(Flyout::Dates) {
            let (y, m, _) = day::date(self.filter.day.unwrap_or(self.today));
            self.month = day::number((y, m, 1));
        }
    }

    fn settled(&self) -> bool {
        self.judges.iter().chain(&self.modes).all(Tween::done) && !self.side.moving()
    }

    pub fn moving(&self) -> bool {
        self.button.moving() || !self.settled()
    }

    pub fn step(&mut self, dt: f32, s: f32) {
        let judges = self.judges.iter_mut().zip(self.filter.judges_off);
        for (mark, off) in judges.chain(self.modes.iter_mut().zip(self.filter.modes_off)) {
            mark.go(!off as u8 as f32, popup::QUICK_SECS, popup::QUICK_EASE);
        }
        self.button.step(dt, self.filter.active(), self.settled(), s);
        if let Some(to) = self.side.due() {
            self.show(to);
        }
    }

    /// `bar`는 버튼까지 덮는 자리
    fn menu_rect(bar: D2D_RECT_F, s: f32) -> D2D_RECT_F {
        above(bar, MENU.1, s)
    }

    fn flyout_rect(f: Flyout, bar: D2D_RECT_F, s: f32) -> D2D_RECT_F {
        beside_rect(Self::menu_rect(bar, s), f.size(), s)
    }

    pub fn menu(&self, bar: D2D_RECT_F, s: f32) -> Option<(D2D_RECT_F, f32)> {
        self.button.shown().map(|alpha| (Self::menu_rect(bar, s), alpha))
    }

    pub fn beside(&self, bar: D2D_RECT_F, s: f32) -> Option<(Flyout, (D2D_RECT_F, f32))> {
        self.side.seen().map(|(f, alpha)| (f, (Self::flyout_rect(f, bar, s), alpha)))
    }

    /// 메뉴 왼쪽 위에서 본 줄 자리
    fn more(f: Flyout, s: f32) -> D2D_RECT_F {
        row_rect(MORE_Y + STEP * f as usize as f32, MENU_W, s)
    }

    /// 옆 판 왼쪽 위에서 본 줄 자리
    fn judge(i: usize, s: f32) -> D2D_RECT_F {
        nth_row(i, NARROW, s)
    }

    fn mode(i: usize, s: f32) -> D2D_RECT_F {
        nth_row(i, MODES_W, s)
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
        if self.button.beads.hit(at, s).is_some() {
            return Some(Part::Button);
        }
        // 사라지는 판도 다 사라질 때까지 뒤를 막음, 그동안 우클릭하면 가려진 줄이 골라짐
        let beside = self.beside(bar, s).filter(|(_, (r, _))| inside(r, at));
        if beside.is_none() && !self.menu(bar, s).is_some_and(|(r, _)| inside(&r, at)) {
            return None;
        }
        if !self.button.open || beside.is_some() && self.side.current.is_none() {
            return Some(Part::Body);
        }
        let local = |r: D2D_RECT_F| (at.0 - r.left, at.1 - r.top);
        let half = EDGE / 2.0 * s;
        // 줄 사이도 가까운 줄로 침, 오갈 때 강조가 끊기지 않음
        let near = |r: D2D_RECT_F, at| inside(&rect(r.left - half, r.top - half, r.right + half, r.bottom + half), at);
        if let Some((f, (r, _))) = beside {
            let at = local(r);
            match f {
                Flyout::Judges => return Some((0..JUDGES.len()).find(|&i| turns(&self.filter.judges_off, i) && near(Self::judge(i, s), at)).map_or(Part::Body, Part::Judge)),
                Flyout::Modes => return Some((0..MODES).find(|&i| turns(&self.filter.modes_off, i) && near(Self::mode(i, s), at)).map_or(Part::Body, Part::Mode)),
                Flyout::Dates => {}
            }
            if let Some(next) = [false, true].into_iter().find(|&next| near(Self::arrow(next, s), at)) {
                return Some(if self.turns(next) { Part::Month(next) } else { Part::Body });
            }
            return Some(self.cells().find(|&(i, n)| self.opens(n) && near(Self::cell(i, s), at)).map_or(Part::Body, |(_, n)| Part::Day(n)));
        }
        let (_, y) = local(Self::menu_rect(bar, s));
        let on = |f: &Flyout| {
            let r = Self::more(*f, s);
            (r.top - half..r.bottom + half).contains(&y)
        };
        Some(Flyout::ALL.into_iter().find(on).map_or(Part::Body, Part::More))
    }

    /// `bar`는 버튼까지 덮는 자리
    pub fn track(&mut self, at: (f32, f32), over: Option<Part>, bar: D2D_RECT_F, s: f32) {
        self.button.beads.drag(at, s);
        if !self.button.open {
            return;
        }
        let row = if let Some(Part::More(f)) = over { Some(f) } else { None };
        self.side.track(at, row, self.side.current.map(|f| Self::flyout_rect(f, bar, s)), s);
    }

    pub fn left(&mut self) {
        self.side.left();
    }

    pub fn press(&mut self, part: Part) {
        match part {
            Part::Button => self.set_open(!self.button.open),
            Part::Body => {}
            Part::More(f) => self.show(Some(f)),
            Part::Month(next) => self.month = self.next_month(if next { 1 } else { -1 }),
            Part::Judge(i) => self.filter.judges_off[i] = !self.filter.judges_off[i],
            Part::Mode(i) => self.filter.modes_off[i] = !self.filter.modes_off[i],
            Part::Day(n) => {
                self.filter.day = Some(n).filter(|&n| n != self.today);
                self.set_open(false);
            }
        }
    }

    /// Esc, 옆 판부터 하나씩 닫음, 닫을 게 없으면 거짓
    pub fn back(&mut self) -> bool {
        if self.side.current.is_some() {
            self.show(None);
        } else if self.button.open {
            self.set_open(false);
        } else {
            return false;
        }
        true
    }

    /// 판 왼쪽 위가 (0, 0), 옆 판도 같음, `count`는 등록한 수를 그릴 글과 프레임 번호
    pub fn draw_menu(&self, p: &Paint, over: Option<Part>, (count, frame): (&mut LiveText, u64)) -> Result<()> {
        let (g, f) = (p.g, p.f);
        let right = |r: D2D_RECT_F| r.right - p.px(lay::PAD);
        let sub = g.brush(SUB)?;
        let r = row_rect(EDGE, MENU_W, p.s);
        let left = r.left + p.px(lay::PAD);
        p.text_line("등록한 성과", &f.item, (r.top, r.bottom - r.top), &sub, (left, right(r)))?;
        count.show(&format!("{}개", self.count), false, 0, frame);
        let pen = Pen { g, font: &f.item, scale: p.s, tones: &[SUB], width: right(r) - left, align: Align::Right };
        unsafe { count.draw(&pen, pt(left, r.top + (r.bottom - r.top - live_text::line_height(g, &f.item)?) / 2.0))? };
        draw_line(p, MORE_Y, MENU.0)?;
        for more in Flyout::ALL {
            let (name, value) = match more {
                Flyout::Judges => ("판정", self.filter.judges()),
                Flyout::Modes => ("버튼", self.filter.modes()),
                Flyout::Dates => ("날짜", day::name(self.filter.day.unwrap_or(self.today), self.today)),
            };
            draw_more(p, Self::more(more, p.s), name, &value, over == Some(Part::More(more)) || self.side.holds(more))?;
        }
        Ok(())
    }

    pub fn draw_beside(&self, f: Flyout, p: &Paint, over: Option<Part>) -> Result<()> {
        match f {
            Flyout::Judges => JUDGES.into_iter().enumerate().try_for_each(|(i, (_, name))| {
                draw_check(p, Self::judge(i, p.s), name, self.judges[i].value(), over == Some(Part::Judge(i)))
            }),
            Flyout::Modes => Mode::ALL.into_iter().enumerate().try_for_each(|(i, mode)| {
                draw_check(p, Self::mode(i, p.s), mode.label(), self.modes[i].value(), over == Some(Part::Mode(i)))
            }),
            Flyout::Dates => self.draw_dates(p, over),
        }
    }

    fn draw_dates(&self, p: &Paint, over: Option<Part>) -> Result<()> {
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

/// 판 왼쪽 위에서 본, 위쪽이 `top`인 메뉴 줄, `width`는 판 폭
pub fn row_rect(top: f32, width: f32, s: f32) -> D2D_RECT_F {
    let px = |v: f32| (v * s).round();
    rect(px(EDGE), px(top), px(width - EDGE), px(top) + px(ROW))
}

/// 줄만 있는 판의 `i`번째 줄
pub fn nth_row(i: usize, width: f32, s: f32) -> D2D_RECT_F {
    row_rect(rows_h(i), width, s)
}

/// 줄만 `rows`개 있는 판의 높이 (DIP)
pub const fn rows_h(rows: usize) -> f32 {
    EDGE + STEP * rows as f32
}

/// 줄만 `rows`개 있는 판에서 높이 `y`에 가까운 줄, 줄 사이도 쳐서 오갈 때 강조가 끊기지 않음
pub fn row_at(menu: D2D_RECT_F, y: f32, rows: usize, s: f32) -> usize {
    (((y - menu.top - EDGE / 2.0 * s) / (STEP * s)) as usize).min(rows - 1)
}

/// 폭이 `width`인 메뉴에서 위쪽이 `top`인 줄 위의 구분선
pub fn draw_line(p: &Paint, top: f32, width: f32) -> Result<()> {
    let y = p.px(top - EDGE - 1.0);
    unsafe { p.g.dc.FillRectangle(&rect(p.px(INSET), y, p.px(width - INSET), y + p.s.round().max(1.0)), &p.g.brush(white(FILL_HOVER))?) };
    Ok(())
}

/// 하나만 고르는 메뉴 줄, 고른 줄에만 체크
pub fn draw_choice(p: &Paint, r: D2D_RECT_F, name: &str, on: bool, lit: bool) -> Result<()> {
    draw_row(p, r, name, 1.0, on as u8 as f32, lit)
}

/// 따로따로 켜고 끄는 메뉴 줄, `on`은 켜진 정도
pub fn draw_check(p: &Paint, r: D2D_RECT_F, name: &str, on: f32, lit: bool) -> Result<()> {
    draw_row(p, r, name, on, on, lit)
}

/// 줄 바탕과 이름, `bright`는 글이 밝은 정도
fn draw_name(p: &Paint, r: D2D_RECT_F, name: &str, bright: f32, lit: bool) -> Result<()> {
    if lit {
        highlight(p, r, FILL_HOVER)?;
    }
    let (left, right) = (r.left + p.px(lay::PAD), r.right - p.px(lay::PAD));
    let ink = p.g.brush(white(FAINT.a + (TEXT.a - FAINT.a) * alpha_step(bright)))?;
    p.text_line(name, &p.f.item, (r.top, r.bottom - r.top), &ink, (left, right))
}

/// 오른쪽에 체크가 있는 줄, `check`는 체크가 보이는 정도
pub fn draw_row(p: &Paint, r: D2D_RECT_F, name: &str, bright: f32, check: f32, lit: bool) -> Result<()> {
    draw_name(p, r, name, bright, lit)?;
    let size = p.px(16.0);
    p.g.fill_icon(Icon::Check, r.right - p.px(lay::PAD) - size / 2.0, (r.top + r.bottom) / 2.0, size, &p.g.brush(white(TEXT.a * alpha_step(check)))?)
}

/// 옆에 판이 뜨는 메뉴 줄
pub fn draw_more(p: &Paint, r: D2D_RECT_F, name: &str, value: &str, lit: bool) -> Result<()> {
    draw_name(p, r, name, 1.0, lit)?;
    let (right, size) = (r.right - p.px(lay::PAD), p.px(14.0));
    p.g.fill_icon(Icon::Forward, right - size / 2.0 + p.px(3.0), (r.top + r.bottom) / 2.0, size, &p.g.brush(SUB)?)?;
    draw_right(p.g, &p.f.item, (r.top, r.bottom - r.top), right - size, value, SUB)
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
