//! 설정의 자동 성과 등록 줄에 붙은 버튼과 거기서 뜨는 메뉴, 자동으로 등록할 종류를 여러 개 고름

use std::cell::Cell;

use windows::core::Result;
use windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F;

use crate::anim::Tween;
use crate::auto_record::Kind;
use crate::gfx::{alpha_step, rect, white, DISABLED, FAINT, FILL_HOVER, SUB, TEXT};
use crate::icons::Icon;
use crate::popup::{self, lay, Paint};
use crate::recent_filter::{fade, highlight, row_rect, EDGE, GAP, MENU_W, STEP};
use crate::side::inside;

const COUNT: usize = Kind::ALL.len();
const MENU_H: f32 = EDGE + STEP * COUNT as f32;
/// 버튼과 오른쪽 토글 사이
const TOGGLE_GAP: f32 = 12.0;
const ARROW: f32 = 14.0;
const ARROW_GAP: f32 = 5.0;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Part {
    Button,
    /// `Kind::ALL` 차례
    Kind(usize),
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
    /// 줄마다 체크가 나타난 정도
    marks: [Tween; COUNT],
    /// 고른 종류의 이름만큼 넓어져서 그릴 때 잼
    width: Cell<f32>,
}

impl Menu {
    pub fn new() -> Self {
        Self { open: false, fade: Tween::new(0.0), rested: true, marks: [Tween::new(1.0); COUNT], width: Cell::new(0.0) }
    }

    pub fn set_open(&mut self, open: bool) {
        self.open = open;
        fade(&mut self.fade, open);
    }

    /// 창을 숨기거나 다른 화면으로 가면 움직임 없이 닫음
    pub fn reset(&mut self) {
        self.open = false;
        self.fade.snap(0.0);
    }

    /// Esc, 닫을 게 없으면 거짓
    pub fn back(&mut self) -> bool {
        let open = self.open;
        self.set_open(false);
        open
    }

    pub fn mark(&mut self, kinds: [bool; COUNT]) {
        for (mark, on) in self.marks.iter_mut().zip(kinds) {
            let v = on as u8 as f32;
            if self.open { mark.go(v, popup::QUICK_SECS, popup::QUICK_EASE) } else { mark.snap(v) }
        }
    }

    fn done(&self) -> bool {
        self.fade.done() && self.marks.iter().all(Tween::done)
    }

    pub fn moving(&self) -> bool {
        !self.rested || !self.done()
    }

    pub fn step(&mut self) {
        self.rested = self.done();
    }

    /// `toggle`은 같은 줄의 토글 자리
    fn button(&self, toggle: D2D_RECT_F, s: f32) -> D2D_RECT_F {
        beside(toggle, self.width.get(), s)
    }

    fn menu(&self, toggle: D2D_RECT_F, s: f32) -> D2D_RECT_F {
        let button = self.button(toggle, s);
        let top = button.bottom + (GAP * s).round();
        rect(button.right - (MENU_W * s).round(), top, button.right, top + (MENU_H * s).round())
    }

    pub fn panel(&self, toggle: D2D_RECT_F, s: f32) -> Option<(D2D_RECT_F, f32)> {
        (self.open || !self.fade.done()).then(|| (self.menu(toggle, s), self.fade.value()))
    }

    pub fn hit(&self, at: (f32, f32), toggle: D2D_RECT_F, s: f32) -> Option<Part> {
        let menu = self.menu(toggle, s);
        if self.open && inside(&menu, at) {
            // 줄 사이도 가까운 줄로 침, 오갈 때 강조가 끊기지 않음
            let row = (at.1 - menu.top - EDGE / 2.0 * s) / (STEP * s);
            return Some(Part::Kind((row as usize).min(COUNT - 1)));
        }
        inside(&self.button(toggle, s), at).then_some(Part::Button)
    }

    /// `usable`은 토글이 켜진 정도, 꺼지면 버튼도 못 누름
    pub fn draw_button(&self, p: &Paint, toggle: D2D_RECT_F, kinds: [bool; COUNT], lit: bool, usable: f32) -> Result<()> {
        let (text, pad, arrow) = (label(kinds), p.px(lay::PAD), p.px(ARROW));
        self.width.set(p.measure(&text, &p.f.item).ceil() + p.px(ARROW_GAP) + arrow + pad * 2.0);
        let r = self.button(toggle, p.s);
        if lit || self.open {
            highlight(p, r, FILL_HOVER)?;
        }
        let on = if lit || self.open { TEXT.a } else { SUB.a };
        let ink = p.g.brush(white(DISABLED.a + (on - DISABLED.a) * alpha_step(usable)))?;
        p.text_line(&text, &p.f.item, (r.top, r.bottom - r.top), &ink, (r.left + pad, r.right - pad - arrow))?;
        // 메뉴가 떠 있는 동안 위를 봄
        p.g.fill_turned(Icon::Down, (r.right - pad - arrow / 2.0, (r.top + r.bottom) / 2.0), arrow, self.fade.value() / 2.0, &ink)
    }

    /// 판 왼쪽 위가 (0, 0)
    pub fn draw(&self, p: &Paint, over: Option<Part>) -> Result<()> {
        for (i, kind) in Kind::ALL.into_iter().enumerate() {
            let r = row_rect(EDGE + STEP * i as f32, p.s);
            let (left, right) = (r.left + p.px(lay::PAD), r.right - p.px(lay::PAD));
            if over == Some(Part::Kind(i)) {
                highlight(p, r, FILL_HOVER)?;
            }
            let on = alpha_step(self.marks[i].value());
            p.text_line(kind.name(), &p.f.item, (r.top, r.bottom - r.top), &p.g.brush(white(FAINT.a + (TEXT.a - FAINT.a) * on))?, (left, right))?;
            let size = p.px(16.0);
            p.g.fill_icon(Icon::Check, right - size / 2.0, (r.top + r.bottom) / 2.0, size, &p.g.brush(white(TEXT.a * on))?)?;
        }
        Ok(())
    }
}

fn label(kinds: [bool; COUNT]) -> String {
    let names: Vec<_> = Kind::ALL.into_iter().filter(|&kind| kinds[kind as usize]).map(Kind::name).collect();
    match names.len() {
        0 => "선택 안 함".into(),
        COUNT => "모든 종류".into(),
        _ => names.join(", "),
    }
}
