//! 앱 창의 검색바가 뜨고 사라지는 움직임, 뜰 때 세로 크기 말고는 검색창을 여닫을 때와 같은 값

use windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F;
use windows_numerics::Matrix3x2;

use crate::anim::{Ease, Spring, Tween, OPEN_FADE, OPEN_KICK};
use crate::gfx::{alpha_step, rect};
use crate::popup::{CLOSE_SCALE, CLOSE_SECS, OPEN_SPRING};

pub struct Rise {
    pub on: bool,
    open: Spring,
    /// 띄운 뒤 그린 시간 (초), 움직임 없이 나왔으면 없음
    /// 창을 끄는 동안엔 안 그려서, 지난 시간으로 재면 놓을 때 한 장 만에 진해짐
    at: Option<f32>,
    /// 닫는 동안 0에서 1로
    close: Tween,
}

impl Rise {
    pub fn new() -> Self {
        Self { on: false, open: OPEN_SPRING, at: None, close: Tween::new(1.0) }
    }

    /// `watched`가 아니면 움직임 없이, 안 보이던 바가 움직이며 뜨기 시작하면 참
    pub fn go(&mut self, on: bool, watched: bool) -> bool {
        if self.on == on {
            return false;
        }
        self.on = on;
        // 덜 사라졌을 때 다시 뜨면 처음부터 튀어나오지 않고 되돌아옴
        let fresh = on && watched && self.close.done();
        if fresh {
            self.close.snap(0.0);
            self.open = Spring { velocity: OPEN_KICK, target: 1.0, ..OPEN_SPRING };
            self.at = Some(0.0);
        } else {
            self.close.go(!on as u8 as f32, CLOSE_SECS, Ease::DECEL);
        }
        if !watched {
            self.rest();
        }
        fresh
    }

    /// 움직이던 중이면 바로 끝냄
    pub fn rest(&mut self) {
        self.at = None;
        self.open.snap(1.0);
        self.close.snap(self.close.target());
    }

    pub fn step(&mut self, dt: f32) {
        self.open.run(dt);
        self.at.iter_mut().for_each(|at| *at += dt);
    }

    pub fn moving(&self) -> bool {
        !self.open.settled() || !self.close.done()
    }

    /// 뜨기 시작한 지 `wait`초가 지남
    pub fn past(&self, wait: f32) -> bool {
        self.at.is_none_or(|at| at >= wait)
    }

    pub fn alpha(&self) -> f32 {
        let shown = self.at.map_or(1.0, |at| Ease::OUT.apply((at / OPEN_FADE).min(1.0)));
        alpha_step(shown * (1.0 - self.close.value()))
    }

    /// 다 떴을 때 `r`인 바의 지금 자리, 게임 위 창 (`open_scale`)보다 세로로 덜 납작하게 시작함
    pub fn place(&self, r: D2D_RECT_F) -> D2D_RECT_F {
        let (sx, sy) = (0.90 + 0.10 * self.open.value, 0.70 + 0.30 * self.open.value);
        let (cx, cy) = ((r.left + r.right) / 2.0, (r.top + r.bottom) / 2.0);
        let (w, h) = ((r.right - r.left) * sx / 2.0, (r.bottom - r.top) * sy / 2.0);
        rect(cx - w, cy - h, cx + w, cy + h)
    }

    /// 사라지며 (`x`, `y`) 쪽으로 줄어드는 변환
    pub fn shrink(&self, (x, y): (f32, f32)) -> Matrix3x2 {
        let k = 1.0 - (1.0 - CLOSE_SCALE) * self.close.value();
        Matrix3x2 { M11: k, M12: 0.0, M21: 0.0, M22: k, M31: x * (1.0 - k), M32: y * (1.0 - k) }
    }
}
