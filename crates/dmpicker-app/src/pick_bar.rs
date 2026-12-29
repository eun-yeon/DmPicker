//! 최근 등록에서 줄을 고르는 동안 필터 버튼 왼쪽에 서는 막대: 고른 수, 삭제, 전체 선택
//! 검색창의 버튼처럼 검색바 끝에서 방울로 떨어져 나오며 넓어지고, 다 풀면 거꾸로 들어감

use std::time::Instant;

use windows::core::Result;
use windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F;

use crate::anim::Spring;
use crate::blob::Shape;
use crate::gfx::{alpha_step, pt, rect, rounded, white, with_alpha, BEARING, FILL_HOVER, SUB, TEXT};
use crate::live_text::{self, Align, LiveText, Pen};
use crate::popup::{self, lay, Beads, Paint, Place, PANEL_SPRING};
use crate::recent_filter::EDGE;
use crate::side::{inside, EXCLUDE_ALL, SELECT_ALL};

/// 버튼 글 양옆, 둥근 끝에서 글까지가 왼쪽 고른 수와 같아짐
const BUTTON_PAD: f32 = lay::INSET - EDGE;
const DELETE: &str = "삭제";

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Part {
    /// 버튼이 아닌 자리, 눌러도 아무 일 없음
    Body,
    Delete,
    All,
}

const BUTTONS: [Part; 2] = [Part::Delete, Part::All];

pub struct Bar {
    /// 검색바 끝에서 나오는 방울, 자리는 막대까지 덮는 검색바의 오른쪽 끝에서 잼
    bead: Beads<1, ()>,
    /// 방울이 막대 폭으로 넓어진 정도
    open: Spring,
    /// 고른 수, 들어가는 동안엔 마지막 수
    count: usize,
    /// 다 골라서 버튼이 해제로 바뀜
    pub all: bool,
    /// 고른 수의 폭 (px), 자리수가 바뀌면 막대가 따라 넓어짐, 아직 안 쟀으면 0
    count_w: Spring,
    /// `BUTTONS`의 폭 (px)
    widths: [f32; BUTTONS.len()],
}

impl Bar {
    /// `h`는 검색바 높이
    pub fn new(h: f32) -> Self {
        Self {
            bead: Beads::at(Place { right: 0.0, top: 0.0, h, icon: 0.0 }),
            open: Spring::new(0.0, PANEL_SPRING.0, PANEL_SPRING.1),
            count: 0,
            all: false,
            count_w: Spring::new(0.0, PANEL_SPRING.0, PANEL_SPRING.1),
            widths: [0.0; BUTTONS.len()],
        }
    }

    /// 창을 숨기거나 화면을 바꿀 때 움직임 없이
    pub fn snap(&mut self, on: bool) {
        self.bead.reset();
        if on {
            self.bead.snap_out();
        }
        self.open.snap(on as u8 as f32);
        self.count_w.snap(0.0);
    }

    pub fn step(&mut self, dt: f32, picked: usize, all: bool, s: f32) {
        let on = picked > 0;
        if on {
            (self.count, self.all) = (picked, all);
        } else if self.open.target > 0.0 {
            // 풀 때 넓어지던 기세가 남으면 안 보이던 글이 잠깐 비침
            self.open.velocity = self.open.velocity.min(0.0);
        }
        if !self.shown() {
            self.count_w.snap(0.0);
        }
        // 방울이 먼저 나온 뒤 넓어지고, 들어갈 땐 좁아진 뒤 방울이 들어감, 같이 움직이면 납작한 꼬리로 보임
        self.bead.update(Instant::now(), Some(on || self.alpha() > 0.0), false);
        self.bead.step_reveal(dt);
        self.bead.step(dt, (), s);
        self.bead.rest();
        self.open.target = (on && self.bead.shown(0) > 0.0) as u8 as f32;
        self.open.step(dt);
        // 막대 폭만큼 곱해지는 값이라 조금만 남아도 멈출 때 튐
        if self.open.settled_to(1e-3) {
            self.open.snap(self.open.target);
        }
        self.count_w.run(dt);
    }

    fn shown(&self) -> bool {
        self.open.value > 0.0
    }

    pub fn moving(&self) -> bool {
        self.bead.moving() || self.open.value != self.open.target || self.shown() && self.count_w.value != self.count_w.target
    }

    /// 자리를 정하기 전에 글 폭을 재 둠
    pub fn lay(&mut self, p: &Paint) -> Result<()> {
        if !self.shown() {
            return Ok(());
        }
        let wide = |label: &str| p.measure(label, &p.f.item).ceil() + p.px(BUTTON_PAD) * 2.0;
        self.widths = [wide(DELETE), wide(SELECT_ALL).max(wide(EXCLUDE_ALL))];
        self.count_w.target = unsafe { live_text::width(p.g, &p.f.item, &self.label())? }.ceil();
        if self.count_w.value == 0.0 {
            self.count_w.snap(self.count_w.target);
        }
        Ok(())
    }

    fn label(&self) -> String {
        format!("{}개", self.count)
    }

    /// 다 나온 막대의 폭 (px)
    fn width(&self, s: f32) -> f32 {
        let px = |v: f32| (v * s).round();
        px(lay::INSET) * 2.0 + self.count_w.value + self.widths.iter().map(|w| w + px(EDGE)).sum::<f32>()
    }

    /// 방울에서 더 넓어진 폭 (px)
    fn wider(&self, s: f32) -> f32 {
        (self.width(s) - (self.bead.place.h * s).round()) * self.open.value
    }

    /// 검색바가 막대에 내준 폭 (px), 다시 붙으며 튀면 음수
    pub fn cut(&self, s: f32) -> f32 {
        self.bead.bar_cut(s) + self.wider(s)
    }

    /// 막대나 검색바 끝이 제자리보다 오른쪽으로 튀어나온 거리 (DIP), 필터 버튼이 이만큼 밀림
    pub fn push(&self, s: f32) -> f32 {
        let (x, _, rx, _) = self.bead.shape(0, false, s);
        (x + rx).max(-self.cut(s)).max(0.0) / s
    }

    /// 지금 자리, `field`는 막대까지 덮는 검색바 자리
    /// 방울 왼쪽으로 넓어져서 검색바 끝과의 사이는 검색창의 버튼과 같음
    fn plate(&self, field: D2D_RECT_F, s: f32) -> Option<D2D_RECT_F> {
        let (x, _, rx, ry) = self.bead.shape(0, false, s);
        let (x, cy) = (field.right + x, (field.top + field.bottom) / 2.0);
        self.bead.drawn(0).then(|| rect(x - rx - self.wider(s), cy - ry, x + rx, cy + ry))
    }

    /// 검색바와 녹여 붙일 모양
    pub fn shape(&self, field: D2D_RECT_F, s: f32) -> Option<Shape> {
        let r = self.plate(field, s)?;
        let half = |a: f32, b: f32| f64::from(b - a) / 2.0;
        let (hw, hh) = (half(r.left, r.right), half(r.top, r.bottom));
        Some(Shape::Bar { cx: f64::from(r.left) + hw, hw, hh, r: hh })
    }

    /// 내용의 불투명도, 자리가 거의 다 나야 보이고 눌림, 0이면 안 그림
    pub fn alpha(&self) -> f32 {
        popup::emerged(self.open.value)
    }

    /// 버튼은 막대가 넓어져도 안 움직이게 오른쪽 끝부터 거꾸로 놓음
    fn buttons(&self, field: D2D_RECT_F, s: f32) -> [D2D_RECT_F; BUTTONS.len()] {
        let edge = (EDGE * s).round();
        let [delete, all] = self.widths;
        let right = field.right - edge;
        let left = right - all;
        [(left - edge - delete, left - edge), (left, right)].map(|(l, r)| rect(l, field.top + edge, r, field.bottom - edge))
    }

    pub fn hit(&self, at: (f32, f32), field: D2D_RECT_F, s: f32) -> Option<Part> {
        let seen = self.open.target > 0.0 && self.alpha() > 0.0;
        self.plate(field, s).filter(|r| seen && inside(r, at))?;
        let button = self.buttons(field, s).iter().position(|b| inside(b, at));
        Some(button.map_or(Part::Body, |i| BUTTONS[i]))
    }

    /// `count`는 고른 수를 그릴 글과 프레임 번호
    pub fn draw(&self, p: &Paint, field: D2D_RECT_F, over: Option<Part>, (count, frame): (&mut LiveText, u64)) -> Result<()> {
        let Some(plate) = self.plate(field, p.s) else { return Ok(()) };
        // 막대가 튀면 글도 같이 밀림, 누르는 자리는 그대로
        let field = rect(field.left, field.top, plate.right, field.bottom);
        let (g, f, width) = (p.g, p.f, self.width(p.s));
        let labels = [DELETE, if self.all { EXCLUDE_ALL } else { SELECT_ALL }];
        for ((part, r), label) in BUTTONS.into_iter().zip(self.buttons(field, p.s)).zip(labels) {
            let lit = over == Some(part);
            if lit {
                unsafe { g.dc.FillRoundedRectangle(&rounded(r, (r.bottom - r.top) / 2.0), &g.brush(white(FILL_HOVER))?) };
            }
            popup::draw_centered(g, &f.item, r, label, if lit { TEXT } else { SUB })?;
        }
        count.show(&self.label(), false, 0, frame);
        // 왼쪽 끝이 아직 글에 걸쳐 있으면 잘려 보여서 지나간 뒤에 나타남
        let left = field.right - width;
        let covered = (plate.left - left) / p.px(lay::INSET);
        let ink = with_alpha(TEXT, alpha_step(1.0 - covered));
        // 막대 폭이 따라오는 동안 말줄임이 안 생기게 폭은 넉넉히
        let pen = Pen { g, font: &f.item, scale: p.s, tones: &[ink], width, align: Align::Left };
        let top = (field.top + field.bottom - unsafe { live_text::line_height(g, &f.item)? }) / 2.0;
        unsafe { count.draw(&pen, pt(left + p.px(lay::INSET) - BEARING, top)) }
    }
}
