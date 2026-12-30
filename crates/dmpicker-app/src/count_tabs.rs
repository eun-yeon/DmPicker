//! 이름 옆에 수가 붙는 넓은 탭, 최근 플레이와 통계의 맨 위

use windows::core::Result;
use windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F;

use crate::anim::Spring;
use crate::gfx::{pt, SUB};
use crate::live_text::{self, Align, LiveText, Pen};
use crate::popup::{self, lay, Paint, SegThumb, PANEL_SPRING};

pub(crate) struct CountTabs<const N: usize> {
    names: [&'static str; N],
    pub thumb: SegThumb,
    /// 이름 옆의 수, 0이면 안 씀
    pub counts: [usize; N],
    /// 이름 뒤에 그 수가 차지하는 폭 (px), 자리수가 바뀌면 이름이 이어서 비켜남
    pub tails: [Spring; N],
    /// 그 폭을 마지막으로 잰 프레임 번호, 0이면 아직 안 잼
    laid: u64,
    /// 앞 프레임에도 보여서 바뀐 수가 이어서 움직임
    glides: bool,
}

impl<const N: usize> CountTabs<N> {
    pub fn new(names: [&'static str; N]) -> Self {
        Self { names, thumb: SegThumb::new(), counts: [0; N], tails: [Spring::new(0.0, PANEL_SPRING.0, PANEL_SPRING.1); N], laid: 0, glides: false }
    }

    /// 다음엔 수와 이름이 움직이지 않고 바로 제자리에 나옴
    pub fn forget(&mut self) {
        self.laid = 0;
    }

    /// 움직이던 것을 멈춤
    pub fn arrive(&mut self) {
        self.forget();
        self.thumb.snap(self.thumb.target());
        self.tails.iter_mut().for_each(|tail| tail.snap(tail.target));
    }

    pub fn step(&mut self, dt: f32) {
        self.thumb.step(dt);
        self.tails.iter_mut().for_each(|tail| tail.run(dt));
    }

    pub fn moving(&self) -> bool {
        !self.thumb.settled() || self.tails.iter().any(|tail| !tail.settled())
    }

    /// 그리기 전에 수의 폭을 재 둠, 바로 앞 프레임에 안 보였으면 이름이 움직이지 않고 제자리에 나옴
    pub fn lay(&mut self, p: &Paint, frame: u64) -> Result<()> {
        self.glides = self.laid > 0 && self.laid + 1 >= frame;
        self.laid = frame;
        for (tail, count) in self.tails.iter_mut().zip(self.counts) {
            let w = if count > 0 { p.px(lay::CHIP_GAP) + unsafe { live_text::width(p.g, &p.f.small, &count.to_string())? } } else { 0.0 };
            if self.glides { tail.target = w } else { tail.snap(w) }
        }
        Ok(())
    }

    pub fn draw(&self, p: &Paint, r: D2D_RECT_F, numbers: &mut [LiveText; N], frame: u64) -> Result<()> {
        let (g, f) = (p.g, p.f);
        popup::draw_segments_beside(g, f, r, &self.names, self.thumb.ends(), lay::SEG_R, p.s, &self.tails.map(|tail| tail.value))?;
        let cell = (r.right - r.left) / N as f32;
        for (i, live) in numbers.iter_mut().enumerate().filter(|&(i, _)| self.counts[i] > 0) {
            if !self.glides {
                live.still();
            }
            live.show(&self.counts[i].to_string(), false, 0, frame);
            let end = r.left + cell * (i as f32 + 0.5) + (p.measure(self.names[i], &f.item_bold) - self.tails[i].value) / 2.0;
            let pen = Pen { g, font: &f.small, scale: p.s, tones: &[SUB], width: cell, align: Align::Left };
            unsafe { live.draw(&pen, pt(end + p.px(lay::CHIP_GAP), (r.top + r.bottom - live_text::line_height(g, &f.small)?) / 2.0))? };
        }
        Ok(())
    }
}
