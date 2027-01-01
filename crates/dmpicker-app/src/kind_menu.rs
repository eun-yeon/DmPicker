//! 설정 줄의 토글 옆에 붙은 버튼과 거기서 뜨는 메뉴, 자동으로 등록할 종류나 사진에서 가릴 닉네임을 여러 개 고름

use std::cell::Cell;

use windows::core::Result;
use windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F;

use crate::anim::Tween;
use crate::auto_record::Kind;
use crate::gfx::{alpha_step, rect, white, DISABLED, FILL_HOVER, SUB, TEXT};
use crate::icons::Icon;
use crate::popup::{self, lay, Paint};
use crate::recent_filter::{beside_rect, draw_check, draw_more, fade, highlight, nth_row, row_at, rows_h, Flyouts, GAP, MENU_W, NARROW};
use crate::side::inside;

const COUNT: usize = Kind::ALL.len();
const VERSUS: usize = Kind::Versus as usize;
const JUDGES: [&str; 2] = ["노말 판정", "하드, 맥스 판정"];
const NAMES: [&str; 2] = ["내 닉네임", "상대 닉네임"];
/// 버튼과 오른쪽 토글 사이
const TOGGLE_GAP: f32 = 12.0;
const ARROW: f32 = 14.0;
const ARROW_GAP: f32 = 5.0;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Part {
    Button,
    Row(usize),
    /// `JUDGES` 차례
    Judge(usize),
    /// 사라지는 판이 뒤의 버튼을 막음
    Body,
}

/// 토글 왼쪽에 붙는 버튼 자리
pub fn beside(toggle: D2D_RECT_F, width: f32, s: f32) -> D2D_RECT_F {
    let (right, cy, half) = (toggle.left - (TOGGLE_GAP * s).round(), (toggle.top + toggle.bottom) / 2.0, (lay::BUTTON_H / 2.0 * s).round());
    rect(right - width, cy - half, right, cy + half)
}

pub struct Menu {
    pub open: bool,
    fade: Tween,
    /// 다 멈춘 모습까지 그림
    rested: bool,
    rows: Vec<&'static str>,
    /// 체크 대신 옆에 판정을 고르는 판이 뜨는 줄
    more: Option<usize>,
    side: Flyouts<usize>,
    /// 체크가 나타난 정도, 종류 메뉴에서 버서스 칸은 노말 판정이고 마지막 칸은 하드와 맥스 판정
    marks: Vec<Tween>,
    /// 고른 이름만큼 넓어져서 그릴 때 잼
    width: Cell<f32>,
}

impl Menu {
    /// 자동으로 등록할 종류
    pub fn kinds() -> Self {
        Self::new(Kind::ALL.map(Kind::name).to_vec(), Some(VERSUS))
    }

    /// 사진에서 가릴 닉네임
    pub fn names() -> Self {
        Self::new(NAMES.to_vec(), None)
    }

    fn new(rows: Vec<&'static str>, more: Option<usize>) -> Self {
        Self {
            open: false,
            fade: Tween::new(0.0),
            rested: true,
            marks: vec![Tween::new(1.0); rows.len() + more.is_some() as usize],
            rows,
            more,
            side: Flyouts::new(),
            width: Cell::new(0.0),
        }
    }

    pub fn set_open(&mut self, open: bool) {
        self.open = open;
        fade(&mut self.fade, open);
        if !open {
            self.side.show(None);
        }
    }

    /// 창을 숨기거나 다른 화면으로 가면 움직임 없이 닫음
    pub fn reset(&mut self) {
        self.open = false;
        self.fade.snap(0.0);
        self.side = Flyouts::new();
    }

    /// Esc, 닫을 게 없으면 거짓
    pub fn back(&mut self) -> bool {
        if !self.open {
            return false;
        }
        if self.side.current.is_some() {
            self.side.show(None);
        } else {
            self.set_open(false);
        }
        true
    }

    pub fn mark(&mut self, on: impl IntoIterator<Item = bool>) {
        for (mark, on) in self.marks.iter_mut().zip(on) {
            let v = on as u8 as f32;
            if self.open { mark.go(v, popup::QUICK_SECS, popup::QUICK_EASE) } else { mark.snap(v) }
        }
    }

    fn done(&self) -> bool {
        self.fade.done() && !self.side.moving() && self.marks.iter().all(Tween::done)
    }

    pub fn moving(&self) -> bool {
        !self.rested || !self.done()
    }

    pub fn step(&mut self) {
        self.rested = self.done();
        if let Some(to) = self.side.due() {
            self.side.show(to);
        }
    }

    /// `toggle`은 같은 줄의 토글 자리
    fn button(&self, toggle: D2D_RECT_F, s: f32) -> D2D_RECT_F {
        beside(toggle, self.width.get(), s)
    }

    fn menu(&self, toggle: D2D_RECT_F, s: f32) -> D2D_RECT_F {
        let button = self.button(toggle, s);
        let top = button.bottom + (GAP * s).round();
        rect(button.right - (MENU_W * s).round(), top, button.right, top + (rows_h(self.rows.len()) * s).round())
    }

    pub fn panel(&self, toggle: D2D_RECT_F, s: f32) -> Option<(D2D_RECT_F, f32)> {
        (self.open || !self.fade.done()).then(|| (self.menu(toggle, s), self.fade.value()))
    }

    fn judge_rect(&self, toggle: D2D_RECT_F, s: f32) -> D2D_RECT_F {
        beside_rect(self.menu(toggle, s), (NARROW, rows_h(JUDGES.len())), s)
    }

    pub fn judges(&self, toggle: D2D_RECT_F, s: f32) -> Option<(D2D_RECT_F, f32)> {
        self.side.seen().map(|(_, alpha)| (self.judge_rect(toggle, s), alpha))
    }

    pub fn hit(&self, at: (f32, f32), toggle: D2D_RECT_F, s: f32) -> Option<Part> {
        if let Some((r, _)) = self.judges(toggle, s).filter(|(r, _)| inside(r, at)) {
            return Some(if self.side.current.is_some() { Part::Judge(row_at(r, at.1, JUDGES.len(), s)) } else { Part::Body });
        }
        if let Some((r, _)) = self.panel(toggle, s).filter(|(r, _)| inside(r, at)) {
            return Some(if self.open { Part::Row(row_at(r, at.1, self.rows.len(), s)) } else { Part::Body });
        }
        inside(&self.button(toggle, s), at).then_some(Part::Button)
    }

    pub fn track(&mut self, at: (f32, f32), over: Option<Part>, toggle: D2D_RECT_F, s: f32) {
        let row = self.more.filter(|&i| over == Some(Part::Row(i)));
        let beside = self.side.current.map(|_| self.judge_rect(toggle, s));
        self.side.track(at, row, beside, s);
    }

    pub fn left(&mut self) {
        self.side.left();
    }

    /// 설정을 뒤집을 때만 그 칸 번호를 돌려줌
    pub fn press(&mut self, part: Part) -> Option<usize> {
        match part {
            Part::Button => self.set_open(!self.open),
            Part::Row(i) if self.more == Some(i) => { self.side.show(Some(i)); }
            Part::Row(i) => return Some(i),
            Part::Judge(i) => return Some(VERSUS + i),
            Part::Body => {}
        }
        None
    }

    /// `usable`은 토글이 켜진 정도, 꺼지면 버튼도 못 누름
    pub fn draw_button(&self, p: &Paint, toggle: D2D_RECT_F, text: &str, lit: bool, usable: f32) -> Result<()> {
        let (pad, arrow) = (p.px(lay::PAD), p.px(ARROW));
        self.width.set(p.measure(text, &p.f.item).ceil() + p.px(ARROW_GAP) + arrow + pad * 2.0);
        let r = self.button(toggle, p.s);
        if lit || self.open {
            highlight(p, r, FILL_HOVER)?;
        }
        let on = if lit || self.open { TEXT.a } else { SUB.a };
        let ink = p.g.brush(white(DISABLED.a + (on - DISABLED.a) * alpha_step(usable)))?;
        p.text_line(text, &p.f.item, (r.top, r.bottom - r.top), &ink, (r.left + pad, r.right - pad - arrow))?;
        // 메뉴가 떠 있는 동안 위를 봄
        p.g.fill_turned(Icon::Down, (r.right - pad - arrow / 2.0, (r.top + r.bottom) / 2.0), arrow, self.fade.value() / 2.0, &ink)
    }

    /// 판 왼쪽 위가 (0, 0)
    pub fn draw(&self, p: &Paint, over: Option<Part>) -> Result<()> {
        for (i, name) in self.rows.iter().enumerate() {
            let r = nth_row(i, MENU_W, p.s);
            let lit = over == Some(Part::Row(i));
            if self.more == Some(i) {
                draw_more(p, r, name, self.judge_label(), lit || self.side.holds(i))?;
            } else {
                draw_check(p, r, name, self.marks[i].value(), lit)?;
            }
        }
        Ok(())
    }

    fn judge_label(&self) -> &'static str {
        match (self.marks[VERSUS].target() > 0.0, self.marks[COUNT].target() > 0.0) {
            (true, true) => "모든 판정",
            (true, false) => JUDGES[0],
            (false, true) => JUDGES[1],
            (false, false) => "선택 안 함",
        }
    }

    pub fn draw_judges(&self, p: &Paint, over: Option<Part>) -> Result<()> {
        for (i, name) in JUDGES.into_iter().enumerate() {
            let r = nth_row(i, NARROW, p.s);
            draw_check(p, r, name, self.marks[VERSUS + i].value(), over == Some(Part::Judge(i)))?;
        }
        Ok(())
    }
}

pub fn label(kinds: [bool; COUNT], hard_max: bool) -> String {
    let enabled = Kind::enabled(kinds, hard_max);
    let names: Vec<_> = Kind::ALL.into_iter().filter(|&kind| enabled[kind as usize]).map(Kind::name).collect();
    match names.len() {
        0 => "선택 안 함".into(),
        COUNT => "모든 종류".into(),
        _ => names.join(", "),
    }
}

pub fn names_label(hidden: [bool; 2]) -> &'static str {
    match hidden {
        [true, true] => "모든 닉네임",
        [true, false] => NAMES[0],
        [false, true] => NAMES[1],
        [false, false] => "선택 안 함",
    }
}
