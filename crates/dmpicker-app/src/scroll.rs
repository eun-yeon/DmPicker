//! 넘치는 목록과 시트의 스크롤: 휠, 스프링, 오른쪽 막대

use std::ops::{Deref, DerefMut};
use std::time::{Duration, Instant};

use windows::core::Result;
use windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F;

use crate::anim::{Ease, Spring, Tween};
use crate::gfx::{alpha_step, rect, rounded, white, Gfx, FAINT};
use crate::popup::{self, lay};
use crate::recent_filter;

/// 판 끝과 줄 강조 사이 8의 가운데, 올리거나 잡으면 양옆으로 `GROW`씩 굵어짐
/// 1.5배에서 올림하면 판 테두리 선에 닿아서 버림
const WIDTH: f32 = 4.0;
const EDGE: f32 = 2.0;
const GROW: f32 = 1.0;
/// 줄이 아무리 많아도 잡을 수 있는 길이
const SHORTEST: f32 = 32.0;
/// 굴린 뒤 막대가 남아 있는 시간
/// 그동안은 안 그려서 메시지 루프가 다음에 깨는 때 (250 ms마다) 사라지기 시작함
const HOLD: Duration = Duration::from_millis(900);
/// 막대 자리를 지나가기만 할 땐 안 나옴
const DWELL: f32 = 0.1;

/// 스크롤되는 자리
#[derive(Clone, Copy, Default, PartialEq)]
pub(crate) struct Span {
    /// 줄이 보이는 자리, 오른쪽은 판 끝까지
    pub area: D2D_RECT_F,
    /// 막대가 위아래에서 비키는 거리
    inset: (f32, f32),
    /// 전체 높이
    full: f32,
    scale: f32,
}

impl Span {
    pub fn new(area: D2D_RECT_F, full: f32, scale: f32) -> Self {
        Self { area, inset: (0.0, 0.0), full, scale }
    }

    /// 판 위아래 끝이 `top`과 `bottom`이면 둥근 모서리 밖으로 안 나가게 그만큼 비킴
    pub fn in_plate(self, top: f32, bottom: f32) -> Self {
        let clear = |gap: f32| (lay::PANEL_R * self.scale - gap).max(0.0);
        Self { inset: (clear(self.area.top - top), clear(bottom - self.area.bottom)), ..self }
    }

    pub fn view(&self) -> f32 {
        self.area.bottom - self.area.top
    }

    /// 끝까지 내린 자리, 다 보이면 0
    pub fn end(&self) -> f32 {
        (self.full - self.view()).max(0.0).round()
    }

    /// 막대가 다니는 자리의 위쪽, 움직일 수 있는 거리, 막대 길이
    fn track(&self) -> (f32, f32, f32) {
        let room = (self.view() - self.inset.0 - self.inset.1).max(0.0);
        let len = (room * self.view() / self.full.max(1.0)).max(SHORTEST * self.scale).min(room);
        (self.area.top + self.inset.0, room - len, len)
    }
}

/// 잡은 막대, 끄는 동안 줄 수나 보이는 높이가 바뀌어도 손에 붙어 있게 잡은 때의 자리로 셈
#[derive(Clone, Copy)]
struct Held {
    /// 막대 위쪽에서 잡은 곳까지
    grip: f32,
    /// 0 맨 위 .. 1 맨 아래
    at: f32,
    span: Span,
    /// 끄는 동안 맨 아래로 치는 자리
    /// 고른 곡의 코멘트 길이에 따라 보이는 줄 수가 달라져서, 그때마다 새로 재면 목록이 한 줄씩 오감
    end: f32,
}

pub(crate) struct Scroll {
    /// 올린 px, 멈추면 정수
    at: Spring,
    /// 아직 칸으로 안 바꾼 휠 값 (정밀 휠, 터치패드)
    pub wheel: i32,
    span: Span,
    /// 지금 굴릴 수 있음, 아니면 막대는 있던 자리에서 사라짐
    live: bool,
    held: Option<Held>,
    over: bool,
    until: Option<Instant>,
    shown: Tween,
    wide: Spring,
    /// 그린 막대의 위쪽과 길이
    bar: [f32; 2],
    /// 줄 수나 보이는 높이가 바뀌어 막대가 튈 만큼, 판과 같은 스프링으로 없어짐
    slack: [Spring; 2],
}

impl Deref for Scroll {
    type Target = Spring;

    fn deref(&self) -> &Spring {
        &self.at
    }
}

impl DerefMut for Scroll {
    fn deref_mut(&mut self) -> &mut Spring {
        &mut self.at
    }
}

impl Scroll {
    pub fn new() -> Self {
        Self {
            at: Spring::new(0.0, popup::SCROLL_SPRING.0, popup::SCROLL_SPRING.1),
            wheel: 0,
            span: Span::default(),
            live: false,
            held: None,
            over: false,
            until: None,
            shown: Tween::new(0.0),
            wide: popup::SEL_SPRING,
            bar: [0.0; 2],
            slack: [Spring::new(0.0, popup::PANEL_SPRING.0, popup::PANEL_SPRING.1); 2],
        }
    }

    pub fn snap(&mut self, to: f32) {
        self.at.snap(to);
    }

    /// 그릴 때 올린 px, 글이 정수 픽셀에 붙어서 같이 가는 재킷과 버튼도 맞춤
    pub fn drawn(&self) -> f32 {
        self.at.value.round()
    }

    /// 새 목록은 맨 위부터, 막대도 옛 목록과 같이 사라지고 잡은 막대만 손에 남음
    pub fn reset(&mut self) {
        *self = Self { held: self.held, ..Self::new() };
    }

    /// 휠 값을 칸 수로, 아래가 양수
    pub fn steps(&mut self, delta: i32) -> i32 {
        -popup::wheel_steps(&mut self.wheel, delta)
    }

    /// 정수 px에서 멈춰야 글자가 선명함
    pub fn go(&mut self, to: f32, end: f32) {
        let to = to.round().clamp(0.0, end);
        // 막대를 잡은 동안 휠로 옮기면 손을 움직일 때 되돌아와서 튐
        if self.at.target != to && self.held.is_none() {
            self.at.tune(popup::SCROLL_SPRING);
            self.at.target = to;
            self.until = Some(Instant::now() + HOLD);
        }
    }

    fn lingering(&self) -> bool {
        self.until.is_some_and(|t| Instant::now() < t)
    }

    /// `top`..`bottom`이 다 보일 만큼만, 가려져 있었으면 `pad`만큼 여유를 둠
    pub fn reveal(&mut self, (top, bottom): (f32, f32), pad: f32, view: f32, end: f32) {
        if top < self.at.target {
            self.go(top - pad, end);
        } else if bottom > self.at.target + view {
            self.go(bottom + pad - view, end);
        }
    }

    // ---------------------------------------------------------------- 막대

    /// 마우스가 막대 자리에 들어오거나 나가면 참, 그때부터 그려야 막대가 나타나거나 사라짐
    pub fn enter(&mut self, over: bool) -> bool {
        std::mem::replace(&mut self.over, over) != over
    }

    /// 막대 자리 위, 여기선 줄을 안 받음
    pub fn over(&self, (x, y): (f32, f32)) -> bool {
        let a = self.span.area;
        self.live && self.span.end() > 0.0 && x >= a.right - lay::PAD * self.span.scale && x < a.right && y >= a.top && y < a.bottom
    }

    /// 목록 자리가 바뀌는 중, 잡은 막대는 언제든 다시 움직임
    pub fn rolling(&self) -> bool {
        self.held() || !self.at.settled()
    }

    pub fn held(&self) -> bool {
        self.held.is_some()
    }

    /// 막대를 잡음, 빈 곳이면 안 잡고 한 화면 넘길 쪽 (위 -1, 아래 1)
    pub fn press(&mut self, y: f32) -> i32 {
        let [top, len] = self.bar;
        if y < top {
            return -1;
        }
        if y >= top + len {
            return 1;
        }
        // 구르던 중에 잡으면 그 자리에서 멈춤
        self.at.snap(self.at.value.round());
        let (start, room, _) = self.span.track();
        self.held = Some(Held { grip: y - top, at: ((top - start) / room.max(1.0)).clamp(0.0, 1.0), span: self.span, end: self.span.end() });
        0
    }

    /// 잡은 막대를 `y`까지 끎, 줄은 스프링 없이 손을 바로 따라감
    pub fn drag(&mut self, y: f32) -> bool {
        let Some(held) = &mut self.held else { return false };
        let (top, room, _) = held.span.track();
        let at = ((y - held.grip - top) / room.max(1.0)).clamp(0.0, 1.0);
        // 옆으로만 움직이면 그대로
        if std::mem::replace(&mut held.at, at) != at && self.live {
            self.at.snap((at * held.end).round());
        }
        true
    }

    /// 놓으면 휠처럼 `row` 단위로 멈추는 자리까지 마저 감
    pub fn release(&mut self, row: f32) -> bool {
        self.release_to((self.at.value / row).round() * row, self.span.full)
    }

    /// 놓으면 가장 가까운 칸 `whole`까지 마저 감, `full`은 벌어지고 접히던 줄까지 다 멈췄을 때 전체 높이
    pub fn release_to(&mut self, whole: f32, full: f32) -> bool {
        let Some(held) = self.held.take() else { return false };
        self.span.full = full;
        let (at, end) = (self.at.value, self.span.end());
        // 끄는 사이 다 들어가게 됐어도 맨 위로 보내야 첫 줄이 안 잘림
        if self.live || end == 0.0 {
            // 끝은 줄 단위가 아닐 수 있음
            self.go(if held.at == 1.0 || (end - at).abs() < (whole - at).abs() { end } else { whole }, end);
            self.keep_bar();
        }
        self.until = Some(Instant::now() + HOLD);
        true
    }

    fn place(&self) -> [f32; 2] {
        let end = self.span.end();
        let part = if end > 0.0 { (self.at.value / end).clamp(0.0, 1.0) } else { 0.0 };
        let (span, part) = self.held.map_or((self.span, part), |h| (h.span, h.at));
        let (top, room, len) = span.track();
        [top + room * part, len]
    }

    /// 보이던 막대가 그 자리에서 이어지게
    fn keep_bar(&mut self) {
        let now = self.place();
        for (i, slack) in self.slack.iter_mut().enumerate() {
            slack.value = if self.shown.value() > 0.0 { self.bar[i] - now[i] } else { 0.0 };
        }
    }

    /// `step` 전에 프레임마다 부름, 굴릴 수 없으면 None, `over`는 마우스가 막대 자리에 있음
    /// 잡은 채 줄 수가 바뀌거나 끝을 넘으면 막대가 가리키는 자리로 맞추고 참, 옛 자리에 두면 손을 움직이는 순간 튐
    pub fn lay(&mut self, span: Option<Span>, over: bool) -> bool {
        (self.live, self.over) = (span.is_some_and(|s| s.end() > 0.0), over);
        let Some(span) = span.filter(|&s| s != self.span) else { return false };
        let was = std::mem::replace(&mut self.span, span);
        let (mut moved, refilled) = (false, was.full != span.full);
        // 고른 줄이 바뀌어 잠깐 다 들어간 거면 놓을 때 맞춤, 여기서 맨 위로 보내면 끌어도 제자리임
        if let Some(held) = self.held.as_mut().filter(|_| refilled || self.live) {
            held.end = if refilled { span.end() } else { held.end.min(span.end()) };
            moved = refilled || self.at.value > span.end();
            if moved {
                self.at.snap((held.at * held.end).round());
            }
        }
        self.keep_bar();
        moved
    }

    /// 움직이는 중이었으면 참
    pub fn step(&mut self, dt: f32) -> bool {
        let moving = !self.at.settled();
        self.at.run(dt);
        self.slack.iter_mut().for_each(|s| s.run(dt));
        let grip = self.live && (self.over || self.held());
        self.wide.target = grip as u8 as f32;
        self.wide.run(dt);
        let rolled = self.lingering();
        if self.live && (grip || rolled) {
            if self.shown.target() == 0.0 {
                self.keep_bar();
            }
            self.shown.go_delayed(1.0, if rolled || self.held() { 0.0 } else { DWELL }, popup::SHEET_IN_SECS, Ease::DECEL);
        } else {
            recent_filter::fade(&mut self.shown, false);
        }
        // 사라지는 동안엔 마지막 자리 그대로
        if self.shown.target() > 0.0 || self.shown.done() {
            let place = self.place();
            self.bar = if self.held() { place } else { [place[0] + self.slack[0].value, place[1] + self.slack[1].value] };
        }
        moving
    }

    pub fn moving(&self) -> bool {
        !self.at.settled() || !self.shown.done() || !self.wide.settled() || self.slack.iter().any(|s| !s.settled())
            // 이제 사라질 때
            || self.shown.target() > 0.0 && !self.over && !self.held() && !self.lingering()
    }

    pub fn draw(&self, g: &Gfx) -> Result<()> {
        let alpha = alpha_step(self.shown.value());
        if alpha <= 0.0 {
            return Ok(());
        }
        let ([top, len], s, wide) = (self.bar, self.span.scale, self.wide.value);
        let (right, grow) = (self.span.area.right - (EDGE * s).round(), (GROW * s).floor() * wide);
        let r = rect(right - (WIDTH * s).round() - grow, top, right + grow, top + len);
        let ink = white(FAINT.a * alpha);
        unsafe { g.dc.FillRoundedRectangle(&rounded(r, (r.right - r.left) / 2.0), &g.brush(ink)?) };
        Ok(())
    }
}
