//! 게임 위에 뜨는 상태 알림 캡슐, 포커스를 안 가져가고 클릭은 통과함
//! 검색창처럼 제자리에서 열고 닫힘, 살짝 작은 크기에서 튀어 오르듯 커짐

use std::cell::Cell;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use dmpicker_engine::Rect;
use windows::core::{w, Interface, Result};
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::UI::WindowsAndMessaging::*;

use windows::core::HSTRING;
use windows::UI::Composition::{CompositionObject, CompositionPropertySet, CompositionStrokeCap, ShapeVisual};
use windows_numerics::{Vector2, Vector3};

use crate::anim::{open_scale, Ease, Spring, Tween, OPEN, OPEN_FADE, OPEN_KICK};
use crate::beam::{self, Beam, Glow, Kind};
use crate::gfx::{self, alpha_step, circle, rect, white, with_alpha, Gfx, BEARING, MARGIN, SUB, TEXT};
use crate::live_text::{self, Align, LiveText, Pen, Shine, SWAP, SWAP_LIT};
use crate::popup::{self, badge_bitmaps, draw_jacket, glass_level, load_jacket, Badges, Handoff, Popup, GLASS_SECS, ICON_SWAP_BLUR, ICON_SWAP_WAIT};
use crate::scene::Scene;
use crate::{sys, varchive};

/// 글 앞의 배지: 없음, 진행률 (0..1)만큼 차는 링, 끝난 결과
/// 끝나면 링이 초록 원으로 튀며 체크가 그려지거나 (Done) 빨간 원에 X가 그려짐 (Failed)
/// 끝까지 갔지만 빠진 게 있으면 주황 원에서 느낌표가 갸웃거림 (Warning)
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Badge {
    None,
    Progress(f32),
    Done,
    Warning,
    Failed,
}

impl Badge {
    pub(crate) fn progress(n: usize, total: usize) -> Self {
        Self::Progress(n as f32 / total.max(n).max(1) as f32)
    }

    fn is_end(self) -> bool {
        self.is_finish() || self == Badge::Failed
    }

    /// 하던 일이 끝까지 감, 진행 고리를 다 채운 뒤에 바뀜
    fn is_finish(self) -> bool {
        matches!(self, Badge::Done | Badge::Warning)
    }

    /// 끝 배지로 바뀌는 움직임이 멈추는 때 (ms)
    fn morph_ms(self) -> f32 {
        if self == Badge::Warning { SWAY_MS } else { MORPH_MS }
    }
}

/// 진행 고리가 차오르고 끝 배지 (체크·X)로 바뀌는 움직임, 알림과 성과 등록 머리 줄이 같이 씀
pub(crate) struct BadgeMotion {
    pub badge: Badge,
    pub ring: Fill,
    pub end_at: Option<Instant>, // 끝 배지로 바뀌기 시작한 때
    /// 앞 알림과 섞이며 나타나는 끝 배지, 고리부터 그리면 색이 바뀌는 사이에 빈 고리가 보여서 처음부터 찬 원
    solid: bool,
    light: WaitLight,
    /// 빠지는 배지만 그때 모습으로 남기고 지금 배지는 고리와 표시를 계속 움직임
    /// 지금 배지는 `None`
    handoff: Handoff<Option<BadgeFace>>,
}

#[derive(Clone, Copy)]
struct BadgeFace {
    badge: Badge,
    ms: Option<f32>,
    solid: bool,
    arc: (f32, f32, f32),
}

impl BadgeFace {
    fn look(self) -> (f32, f32, f32, f32, f32, f32) {
        let look = self.ms.map_or((1.0, 1.0, 0.0, 1.0, 0.0, 0.0), morph);
        if self.solid && self.ms.is_some() { (0.0, 0.0, 1.0, look.3, look.4, look.5) } else { look }
    }
}

/// 진행 고리의 채움, 값이 드문드문 와도 다음 값이 올 때까지 이어서 흐름
/// 지금 자리와 빠르기에서 출발해 `secs` 뒤 `goal`에서 부드럽게 멈추는 3차 곡선
#[derive(Clone, Copy)]
pub(crate) struct Fill {
    from: f32,
    goal: f32,
    /// 출발할 때의 빠르기 (바퀴/초)
    speed: f32,
    at: Instant,
    secs: f32,
    /// 진행률이 늘어나는 간격 (초)과 마지막으로 잰 때, 첫 값까지 준비하던 시간은 안 셈
    gap: f32,
    beat: Option<Instant>,
}

impl Fill {
    fn new(v: f32, now: Instant) -> Self {
        Self { from: v, goal: v, speed: 0.0, at: now, secs: 0.0, gap: 0.0, beat: (v > 0.0).then_some(now) }
    }

    /// `now`의 자리와 빠르기
    fn look(&self, now: Instant) -> (f32, f32) {
        let t = (now - self.at).as_secs_f32();
        if t >= self.secs {
            return (self.goal, 0.0);
        }
        let (k, far) = (t / self.secs, self.goal - self.from);
        let rest = 1.0 - k;
        let value = self.from + far * smooth(k) + self.speed * self.secs * k * rest * rest;
        (value, 6.0 * far * k * rest / self.secs + self.speed * rest * (1.0 - 3.0 * k))
    }

    pub fn value(&self) -> f32 {
        self.look(Instant::now()).0
    }

    fn moving(&self) -> bool {
        self.at.elapsed().as_secs_f32() < self.secs
    }

    /// 새 진행률을 따라감, 다시 0이 되면 빨리 비움, 천천히 줄면 오르는 숫자와 거꾸로 감
    fn follow(&mut self, goal: f32, now: Instant) {
        if goal == self.goal {
            return;
        }
        if goal <= 0.0 {
            (self.gap, self.beat) = (0.0, None);
        } else if goal > self.goal {
            self.listen(now);
        }
        let secs = if goal > self.look(now).0 { FLOW_MIN.max(FLOW_GAPS * self.gap) } else { WAIT_BACK };
        self.aim(goal, secs, now);
    }

    fn listen(&mut self, now: Instant) {
        let gap = self.beat.map(|at| (now - at).as_secs_f32());
        // 한 묶음이 몇 번에 나뉘어 와도 한 번으로 셈
        if gap.is_some_and(|g| g < GAPS.0) {
            return;
        }
        self.beat = Some(now);
        if let Some(gap) = gap.map(|g| g.min(GAPS.1)) {
            self.gap = if self.gap > 0.0 { (self.gap + gap) / 2.0 } else { gap };
        }
    }

    /// 하던 빠르기 그대로 이어서 `secs` 뒤 `goal`에 멈춤
    fn aim(&mut self, goal: f32, secs: f32, now: Instant) {
        let (from, speed) = self.look(now);
        let far = goal - from;
        let speed = if speed * far > 0.0 { speed } else { 0.0 };
        // 이보다 길면 목표를 지나쳤다 돌아옴
        let secs = if speed == 0.0 { secs } else { secs.min(3.0 * far / speed) };
        *self = Self { from, goal, speed, at: now, secs, ..*self };
    }

    /// 남은 시간 (초)과 곡선, 가운데 두 점의 가로가 1/3과 2/3이면 베지어가 3차 곡선과 같음
    fn rest(&self, now: Instant) -> Option<(f32, Ease)> {
        let ((value, speed), left) = (self.look(now), self.secs - (now - self.at).as_secs_f32());
        let far = self.goal - value;
        // 합성기는 1 ms보다 짧은 움직임을 안 받음
        (left > 0.002 && far != 0.0).then(|| (left, Ease(1.0 / 3.0, (speed * left / far / 3.0).clamp(0.0, 1.0), 2.0 / 3.0, 1.0)))
    }
}

/// 진행률이 0인 동안 고리 대신 도는 짧은 빛, 알림에선 테두리를 도는 빛의 심과 나란히 돎
/// 진행률이 나오면 느려지며 12시에 멈추고, 그동안 길이가 진행률로 이어짐
/// 고리를 비우고 다시 0이 되면 지금 자리에서 테두리 빛을 따라잡음
struct WaitLight {
    /// 나란히 도는 자리 (바퀴)와 그걸 잰 때
    lap: (f32, Instant),
    len: Tween,
    alpha: Tween,
    ride: Ride,
}

/// 멈출 12시나 나란한 자리까지 `left` 바퀴를 좁혀 가는 움직임
#[derive(Clone, Copy)]
struct Ride {
    at: Instant,
    left: f32,
    /// 출발할 때 좁혀지는 빠르기, 하던 빠르기 그대로 이어 감
    slope: f32,
    /// 12시에 멈추러 감, 아니면 나란히 돌러 감
    land: bool,
}

impl Ride {
    fn new(left: f32, slope: f32, land: bool) -> Self {
        Self { at: Instant::now(), left, slope, land }
    }

    /// 도는 빠르기에서 고르게 느려져 `left` 바퀴 뒤에 멈추는 시간 (초)
    fn secs(&self) -> f32 {
        2.0 * self.left * beam::SPIN_SECS
    }

    fn done(&self) -> f32 {
        if self.left > 0.0 { (self.at.elapsed().as_secs_f32() / self.secs()).min(1.0) } else { 1.0 }
    }

    /// 아직 남은 바퀴와 좁혀지는 빠르기, 합성기 식 (`RIDE_LEFT`)과 같은 계산
    fn now(&self) -> (f32, f32) {
        let k = self.done();
        let left = 1.0 - smooth(k) - self.slope * k * (1.0 - k) * (1.0 - k);
        (self.left * left, 6.0 * k * (1.0 - k) + self.slope * (1.0 - k) * (1.0 - 3.0 * k))
    }
}

impl WaitLight {
    /// 고리로 다 이어진 모습
    fn new() -> Self {
        Self { lap: (WAIT_TAIL, Instant::now()), len: Tween::new(WAIT_LEN), alpha: Tween::new(WAIT_ALPHA), ride: Ride::new(0.0, 0.0, true) }
    }

    /// 테두리를 도는 빛이 돈 바퀴에 맞춤
    fn keep_beat(&mut self, laps: f32) {
        self.lap = (WAIT_TAIL + laps, Instant::now());
    }

    fn beside(&self) -> f32 {
        self.lap.0 + self.lap.1.elapsed().as_secs_f32() / beam::SPIN_SECS
    }

    /// 고리로 이어진 모습의 비율, 시간 대신 간 거리로 섞어야 앞끝이 뒤로 안 감
    fn blend(&self, left: f32) -> f32 {
        let gone = if self.ride.left > 0.0 { 1.0 - left / self.ride.left } else { 1.0 };
        if self.ride.land { smooth(gone) } else { 0.0 }
    }

    /// 고리로 가는 시간이 지난 정도 (0..1)
    fn landed(&self) -> f32 {
        if self.ride.land { self.ride.done() } else { 0.0 }
    }

    /// 꼬리가 있는 자리 (바퀴)와 빠르기 (도는 빠르기가 1)
    fn tail(&self) -> (f32, f32) {
        self.tail_at(self.ride.now())
    }

    fn tail_at(&self, (left, speed): (f32, f32)) -> (f32, f32) {
        if self.ride.land { (-left, speed / 2.0) } else { (self.beside() + left, 1.0 - speed / 2.0) }
    }

    fn turn(&mut self) {
        self.len.snap(WAIT_LEN);
        // 합성기 그림은 판보다 한 프레임 먼저 보일 때가 있어서 서서히 밝힘
        self.alpha.snap(0.0);
        self.alpha.go(WAIT_ALPHA, WAIT_BACK, SMOOTH);
        self.ride = Ride::new(0.0, 0.0, false);
    }

    /// 고리였거나 고리로 가던 모습에서 다시 돌기 시작함
    fn turn_from(&mut self) {
        let ((from, speed), (_, len, alpha)) = (self.tail(), self.arc(0.0));
        for (t, now, to) in [(&mut self.len, len, WAIT_LEN), (&mut self.alpha, alpha, WAIT_ALPHA)] {
            t.snap(now);
            t.go(to, WAIT_BACK, SMOOTH);
        }
        self.ride = Ride::new(lap_left(self.beside() - from, WAIT_NEAR), 2.0 * (1.0 - speed), false);
    }

    fn land(&mut self) {
        let (from, speed) = self.tail();
        self.ride = Ride::new(lap_left(from, LAND_NEAR), 2.0 * speed, true);
    }

    fn rest(&mut self) {
        self.ride = Ride::new(0.0, 0.0, true);
    }

    /// 가던 자리에 바로 도착함
    fn settle(&mut self) {
        self.ride = Ride::new(0.0, 0.0, self.ride.land);
    }

    /// 고리 채움이 `ring`일 때 호가 시작하는 자리와 길이 (바퀴), 진하기, 합성기 식 (`WAIT_*_EXPR`)과 같은 계산
    fn arc(&self, ring: f32) -> (f32, f32, f32) {
        let ride = self.ride.now();
        let (w, dim) = (self.blend(ride.0), self.alpha.value());
        (self.tail_at(ride).0, ring + (1.0 - ring) * self.len.value() * (1.0 - w), dim + (1.0 - dim) * w)
    }
}

fn smooth(k: f32) -> f32 {
    k * k * (3.0 - 2.0 * k)
}

/// `at`에서 12시까지 남은 바퀴, `near`보다 가까우면 한 바퀴 더, 안 그러면 한순간에 멈춤
fn lap_left(at: f32, near: f32) -> f32 {
    let left = 1.0 - at.rem_euclid(1.0);
    if left < near { left + 1.0 } else { left }
}

impl BadgeMotion {
    pub fn new() -> Self {
        Self { badge: Badge::None, ring: Fill::new(0.0, Instant::now()), end_at: None, solid: false, light: WaitLight::new(), handoff: Handoff::new(None) }
    }

    /// `snap`이면 고리를 바로 맞춤 (띄울 때, 진행이 아니던 배지에서)
    /// 진행 중에 끝나면 고리가 다 찬 걸 보여 준 뒤 체크로 (`step`)
    pub fn set(&mut self, badge: Badge, snap: bool) {
        let now = Instant::now();
        match (badge, self.light.ride.land) {
            // 차오르는 중에 같은 완료가 또 와도 가던 빛을 안 끊음
            _ if badge == self.badge => {}
            (Badge::Progress(p), _) if p <= 0.0 && snap => self.light.turn(),
            (Badge::Progress(p), true) if p <= 0.0 => self.light.turn_from(),
            (Badge::Progress(p), false) if p <= 0.0 => {}
            (Badge::Progress(_) | Badge::Done | Badge::Warning, _) if snap => self.light.rest(),
            (Badge::Progress(_) | Badge::Done | Badge::Warning, false) => self.light.land(),
            _ => {}
        }
        match badge {
            Badge::Progress(p) if snap => self.ring = Fill::new(p, now),
            Badge::Progress(p) => self.ring.follow(p, now),
            Badge::Done | Badge::Warning if self.badge != badge => {
                self.end_at = if !snap && self.ring.value() < FULL { None } else { Some(now) };
                self.ring.aim(1.0, SAID_SECS, now);
            }
            Badge::Failed if self.badge != badge => self.end_at = Some(Instant::now()),
            _ => {}
        }
        if !badge.is_end() {
            self.end_at = None;
        }
        self.badge = badge;
    }

    /// 이미 본 결과를 다시 띄울 땐 바뀌는 움직임 없이 끝 모습
    pub fn rest(&mut self) {
        if let Some(at) = &mut self.end_at {
            *at = at.checked_sub(std::time::Duration::from_millis(self.badge.morph_ms() as u64)).unwrap_or(*at);
        }
    }

    pub fn swap(&mut self) {
        *self.handoff.current_mut() = Some(self.face());
        self.handoff.push(None, ICON_SWAP_WAIT);
    }

    /// `ready`가 될 때까지는 고리가 다 차도 끝 배지로 안 넘어감
    pub fn step(&mut self, dt: f32, ready: bool) {
        self.handoff.step(dt);
        if ready && self.filling() && self.ring.value() >= FULL {
            self.end_at = Some(Instant::now());
        }
    }

    /// `shown`에 띄운 배지를 다 보여 줬는지 재는 기준: 끝 배지는 바뀌기 시작한 때, 고리가 아직 차는 동안은 None
    pub fn since(&self, shown: Instant) -> Option<Instant> {
        if self.badge.is_end() { self.end_at } else { Some(shown) }
    }

    /// 끝났는데 고리가 아직 덜 참, 0.99에서 멈춘 고리도 끝까지
    pub fn filling(&self) -> bool {
        self.badge.is_finish() && self.end_at.is_none()
    }

    /// 짧은 빛이 돌거나 고리로 이어지는 중, 합성기가 그리지 않으면 프레임마다 그려야 함
    pub fn waiting(&self) -> bool {
        matches!(self.badge, Badge::Progress(_)) && self.light.landed() < 1.0
    }

    /// 다시 그려야 하는 움직임, `arc_live`면 차오르는 고리는 합성기가 그림
    pub fn needs_draw(&self, arc_live: bool) -> bool {
        let morphing = self.end_at.is_some_and(|t| t.elapsed().as_secs_f32() * 1000.0 < self.badge.morph_ms());
        self.handoff.moving() || morphing || (!arc_live && self.flowing())
    }

    /// 고리가 아직 차오르는 중, 끝 배지로 바뀌면 고리는 사라짐
    fn flowing(&self) -> bool {
        self.end_at.is_none() && (self.ring.moving() || self.filling())
    }

    fn face(&self) -> BadgeFace {
        let ms = self.end_at.map(|t| t.elapsed().as_secs_f32() * 1000.0);
        BadgeFace { badge: self.badge, ms, solid: self.solid, arc: self.light.arc(self.ring.value()) }
    }

    fn faces(&self) -> impl Iterator<Item = (BadgeFace, f32, f32)> + '_ {
        let now = self.face();
        self.handoff.parts().filter_map(move |(old, k, a, _)| {
            let face = old.unwrap_or(now);
            (face.badge != Badge::None).then_some((face, k, a))
        })
    }

    /// `c`를 중심으로 배지를 그림 (`ride`가 창 좌표로 바꾸는 판 좌표), 배율 `s`
    /// `arc_live`면 차오르는 호는 합성기가 그려서 트랙만 그림
    pub fn draw(&self, g: &Gfx, c: (f32, f32), s: f32, ride: &windows_numerics::Matrix3x2, arc_live: bool) -> Result<()> {
        for (face, k, a) in self.faces() {
            if a < 1.0 {
                unsafe { g.dc.PushLayer(&gfx::layer(a, None), None) };
            }
            let drawn = face.draw(g, c, s * k, ride, arc_live);
            if a < 1.0 {
                unsafe { g.dc.PopLayer() };
            }
            drawn?;
        }
        Ok(())
    }
}

impl BadgeFace {
    fn draw(self, g: &Gfx, c: (f32, f32), s: f32, ride: &windows_numerics::Matrix3x2, arc_live: bool) -> Result<()> {
        let dc = &g.dc;
        let (track_a, ring_a, disc_a, scale, hop, check) = self.look();
        // 배지 중심 기준으로 커지고 뛰어오른 뒤 판을 따라감
        let local = windows_numerics::Matrix3x2 {
            M11: scale,
            M12: 0.0,
            M21: 0.0,
            M22: scale,
            M31: c.0 * (1.0 - scale),
            M32: c.1 * (1.0 - scale) + hop * s,
        };
        unsafe {
            dc.SetTransform(&(local * *ride));
            if track_a > 0.0 {
                dc.DrawEllipse(&circle(c.0, c.1, RING_R * s), &g.brush(white(alpha_step(TRACK * track_a)))?, TRACK_STROKE * s, None);
            }
            let round = || {
                g.factory.CreateStrokeStyle(
                    &D2D1_STROKE_STYLE_PROPERTIES1 {
                        startCap: D2D1_CAP_STYLE_ROUND,
                        endCap: D2D1_CAP_STYLE_ROUND,
                        lineJoin: D2D1_LINE_JOIN_ROUND,
                        ..Default::default()
                    },
                    None,
                )
            };
            let (from, fill, ink_a) = self.arc;
            if ring_a > 0.0 && fill > 0.0 && !arc_live {
                let round = round()?;
                // 같은 반지름이 이어지는 겹은 한 경로로 그림
                let mut last: Option<(f32, ID2D1PathGeometry1)> = None;
                for (rgb, out, width, a) in RING {
                    let r = (RING_R + out) * s;
                    let ink = g.brush(gfx::color(rgb[0] / 255.0, rgb[1] / 255.0, rgb[2] / 255.0, a * alpha_step(ring_a * ink_a)))?;
                    if fill > 0.998 {
                        dc.DrawEllipse(&circle(c.0, c.1, r), &ink, width * s, None);
                        continue;
                    }
                    let path = match &last {
                        Some((at, path)) if *at == r => path.clone(),
                        _ => {
                            // 12시 방향부터 시계 방향, 길이가 없으면 둥근 끝도 안 그려짐
                            let [a0, a1] = [from, from + fill.max(0.002)].map(|v| v * std::f32::consts::TAU);
                            let at = |a: f32| gfx::pt(c.0 + r * a.sin(), c.1 - r * a.cos());
                            let path = g.factory.CreatePathGeometry()?;
                            let sink = path.Open()?;
                            sink.BeginFigure(at(a0), D2D1_FIGURE_BEGIN_HOLLOW);
                            sink.AddArc(&D2D1_ARC_SEGMENT {
                                point: at(a1),
                                size: D2D_SIZE_F { width: r, height: r },
                                rotationAngle: 0.0,
                                sweepDirection: D2D1_SWEEP_DIRECTION_CLOCKWISE,
                                arcSize: if fill > 0.5 { D2D1_ARC_SIZE_LARGE } else { D2D1_ARC_SIZE_SMALL },
                            });
                            sink.EndFigure(D2D1_FIGURE_END_OPEN);
                            sink.Close()?;
                            last.insert((r, path)).1.clone()
                        }
                    };
                    dc.DrawGeometry(&path, &ink, width * s, &round);
                }
            }
            if disc_a > 0.0 {
                let disc = match self.badge {
                    Badge::Failed => RED,
                    Badge::Warning => ORANGE,
                    _ => GREEN,
                };
                dc.FillEllipse(&circle(c.0, c.1, (BADGE / 2.0 + 1.0) * s), &g.brush(with_alpha(disc, alpha_step(disc_a)))?);
            }
            if let (Badge::Warning, Some(ms)) = (self.badge, self.ms) {
                let (alpha, size, lean) = sway(ms);
                let (top, bottom, dot, wide, r) = BANG;
                let on = |y: f32| gfx::pt(c.0, c.1 + y * s);
                let turn = windows_numerics::Matrix3x2::rotation_around(lean, on(dot));
                dc.SetTransform(&(windows_numerics::Matrix3x2::scale_around(size, size, on(0.0)) * turn * local * *ride));
                let ink = g.brush(white(alpha))?;
                let half = wide / 2.0 * s;
                // 끝이 둥근 선으로 그으면 살짝 기울 때 끝이 뜯겨 보임
                dc.FillRoundedRectangle(&gfx::rrect(c.0 - half, on(top).Y - half, c.0 + half, on(bottom).Y + half, half), &ink);
                dc.FillEllipse(&circle(c.0, c.1 + dot * s, r * s), &ink);
            } else if check > 0.0 {
                // 글리프 길이의 앞 `check`만큼, 획 순서대로
                let at = |(x, y): (f32, f32)| gfx::pt(c.0 + (x - BADGE / 2.0) * s, c.1 + (y - BADGE / 2.0) * s);
                let strokes: Vec<Vec<windows_numerics::Vector2>> = if self.badge == Badge::Failed {
                    CROSS.iter().map(|st| st.iter().map(|&p| at(p)).collect()).collect()
                } else {
                    vec![CHECK.iter().map(|&p| at(p)).collect()]
                };
                let seg = |a: windows_numerics::Vector2, b: windows_numerics::Vector2| ((b.X - a.X).powi(2) + (b.Y - a.Y).powi(2)).sqrt();
                let total: f32 = strokes.iter().flat_map(|st| st.windows(2).map(|w| seg(w[0], w[1]))).sum();
                let mut left = check * total;
                let path = g.factory.CreatePathGeometry()?;
                let sink = path.Open()?;
                for st in &strokes {
                    if left <= 0.0 {
                        break;
                    }
                    sink.BeginFigure(st[0], D2D1_FIGURE_BEGIN_HOLLOW);
                    for w in st.windows(2) {
                        let l = seg(w[0], w[1]);
                        let k = (left / l).min(1.0);
                        sink.AddLine(gfx::pt(w[0].X + (w[1].X - w[0].X) * k, w[0].Y + (w[1].Y - w[0].Y) * k));
                        left -= l;
                        if left <= 0.0 {
                            break;
                        }
                    }
                    sink.EndFigure(D2D1_FIGURE_END_OPEN);
                }
                sink.Close()?;
                dc.DrawGeometry(&path, &g.brush(white(1.0))?, 2.0 * s, &round()?);
            }
            dc.SetTransform(ride);
        }
        Ok(())
    }
}

/// 기록 알림에 곁들이는 것: 친 곡의 재킷, 레이트에 붙는 배지, 하드·맥스 판정 색
#[derive(Clone, PartialEq)]
pub struct Art {
    pub jackets: std::path::PathBuf,
    pub song: u32,
    /// 아랫줄의 이전 레이트와 새 레이트에 붙는 배지
    pub marks: [Option<varchive::Badge>; 2],
    pub judge: Option<Glow>,
}

impl Art {
    fn marked(&self) -> bool {
        self.marks != [None; 2]
    }
}

/// 캡슐과 중심이 같은 둥근 재킷
const JACKET: f32 = 44.0;
const JACKET_X: f32 = 10.0;
const JACKET_TEXT_X: f32 = 66.0;
/// 재킷 오른쪽 아래에 걸치는 작은 표시의 가운데와 배율
const MARK: (f32, f32) = (48.0, 48.0);
const MARK_SCALE: f32 = 0.7;
/// 재킷과 아래로 걸친 표시가 다 들어가는 높이, 열릴 땐 캡슐이 더 납작해서 내용을 여기에 맞춰 줄임
const ART_H: f32 = 54.0;
/// 레이트 뒤에 붙는 배지 한 변
const RATE_BADGE: f32 = 15.0;

/// 레이트와 판정 글까지 한꺼번에 빠진 뒤 새 글이 들어옴
struct Words {
    last: Option<ID2D1Image>,
    old: Option<(ID2D1Image, f32)>,
    /// 새 글이 들어오기 전에는 음수
    time: f32,
}

impl Words {
    fn new() -> Self {
        Self { last: None, old: None, time: SWAP.secs }
    }

    fn change(&mut self) {
        // 아직 안 보인 글은 건너뛰고 빠지는 글과 남은 기다림을 이어감
        if self.time <= 0.0 {
            return;
        }
        // 배율이 바뀌어 앞 그림을 버렸으면 섞지 않고 바로 보임
        if let Some(last) = self.last.take() {
            self.old = Some((last, self.levels().1));
            self.time = -SWAP.wait;
        }
    }

    fn step(&mut self, dt: f32) {
        self.time = (self.time + dt).min(SWAP.secs);
        if self.time >= 0.0 {
            self.old = None;
        }
    }

    fn moving(&self) -> bool {
        self.time < SWAP.secs
    }

    fn levels(&self) -> (f32, f32) {
        if let Some((_, from)) = &self.old {
            let gone = Ease::STANDARD.apply((SWAP.wait + self.time) / SWAP.secs);
            (from * (1.0 - gone), 0.0)
        } else if self.time <= 0.0 {
            (0.0, 0.0)
        } else {
            (0.0, Ease::STANDARD.apply(self.time / SWAP.secs))
        }
    }
}

pub struct Toast {
    hwnd: HWND,
    art: Option<Art>,
    /// 재킷과 레이트에 붙는 배지 그림, gfx와 같이 버림
    picture: Option<ID2D1Bitmap1>,
    badges: Option<Badges>,
    random: bool,
    width: Spring,
    glass: bool,        // 검색창의 유리 효과 설정 (`follow`)
    glass_ok: bool,     // 윈도우 11이라 켤 수 있음
    glass_paused: bool, // 띄울 때 읽은 `sys::glass_paused`
    glass_fade: Tween,  // 유리 효과가 보이는 정도, 떠 있을 때 설정을 바꾸면 검색창과 같이 바뀜
    drawn_glass: f32,   // 마지막으로 그린 유리 효과 정도, 다르면 다시 그림
    gfx: Option<Gfx>,
    fonts: Option<[IDWriteTextFormat; 2]>, // 윗줄·아랫줄 글자, gfx와 같이 만들고 버림
    plate_fx: Option<gfx::PlateFx>,        // 캡슐 그림자와 판, gfx와 같이 만들고 버림
    /// 다 열려 멈춘 캡슐과 그림자를 그려 둔 그림, 숫자가 구르는 동안 글만 다시 그림 (자리와 유리 효과 정도가 같을 때만 씀)
    still: Option<([f32; 5], ID2D1Bitmap1)>,
    /// 합성기에 올렸으면 진행 링의 호와 빛 (gfx와 같이 만들고 버림)
    lights: Option<Lights>,
    /// 결과 빛을 띄운 끝 배지의 `end_at`과 빛 색, 같은 결과에 두 번 안 띄움
    glowed: Option<(Instant, Glow)>,
    placement: Option<(i32, i32, i32, i32)>,
    /// 게임 아래쪽에 띄우는 설정과, 지금 떠 있는 알림이 아래쪽인지
    /// 떠 있을 때 설정을 바꿔도 튀지 않게 그 자리에서 마저 닫히고 다음 알림부터 옮김
    low: (bool, bool),
    scale: f32,
    text: String,
    /// 윗줄과 아랫줄, 숫자는 굴리고 글은 겹쳐 바꿈
    lines: [LiveText; 2],
    /// 진행 중에 온 완료 글 (윗줄, 아랫줄), 고리가 다 차고 마지막 진행 글을 보여 준 뒤 배지와 같이 바뀜
    late: Option<(String, String)>,
    /// 윗줄을 마지막으로 바꾼 때 (`late`가 기다리는 기준)
    said: Instant,
    /// 윗줄 뒤에 붙는 판정 이름, 색 글자 위로 빛 띠가 지나감
    tag: LiveText,
    /// 두 줄짜리 메시지
    two: bool,
    motion: BadgeMotion,
    words: Words,
    /// 글이 빠지는 동안에도 재킷과 배지는 각자 가운데를 지키며 바뀜
    /// 그림과 그 가운데, 그림 없는 알림은 `None`
    pictures: Handoff<Option<(ID2D1Image, Vector2)>>,
    /// 지금 메시지를 띄운 때와 자동으로 숨기기까지 (`since`부터 잼)
    shown_at: Instant,
    hold: Option<Duration>,
    /// 고리를 다 채우고 체크로 바뀐 뒤부터 잼 (`show_done`)
    after_fill: bool,
    /// 도는 빛을 막 켜서 아직 안 돌기 시작함
    kindled: bool,
    open: Spring, // 0 숨김, 1 표시 (가는 길에 살짝 넘침)
    opened_at: Instant, // 페이드 인 시작, 검색창처럼 스프링과 따로 감
    fade_from: f32,     // 페이드 인 시작 불투명도 (닫히던 알림을 다시 열 때)
    shown: bool,  // 창이 보이는지, 닫히는 중에도 true
    last: Instant,
}

/// 캡슐 (양 끝이 반원)
pub(crate) const W: f32 = 384.0;
/// 곡 이름에 맞춰 늘어나는 한도, 지금 가장 긴 이름은 422쯤
const MAX_W: f32 = 480.0;
pub(crate) const H: f32 = 64.0;
/// 게임 화면 가장자리에서 띄우는 거리
pub(crate) const EDGE: f32 = 24.0;
/// 글을 둥근 끝에서 띄움
const INSET: f32 = 24.0;
/// 닫는 스프링, 열 땐 검색창처럼 살짝 튀고 (`OPEN`) 닫을 땐 안 튐
pub(crate) const CLOSE: (f32, f32) = (520.0, 46.0);
pub(crate) const CLOSED: f32 = 0.02;
/// 새 메시지가 지금 것을 바꿀 때 스프링에 주는 반동
const BUMP: f32 = -0.8;

pub(crate) fn anchor() -> (RECT, f32) {
    let game = sys::game_rect();
    let anchor = game.unwrap_or_else(sys::cursor_work_area);
    let scale = sys::ui_scale(&anchor, game.is_some());
    (anchor, scale)
}

/// 아래쪽에 뜬 캡슐의 화면 자리
static LOW_AT: Mutex<Option<Rect>> = Mutex::new(None);

/// 화면의 `rect`를 아래쪽 알림이 덮음, 화면을 읽는 스레드에서 부름
/// 창이 작은데 윈도우 배율이 크면 캡슐이 온라인 결과의 DJ POWER 줄까지 올라옴
pub(crate) fn covers(rect: Rect) -> bool {
    LOW_AT.lock().unwrap().is_some_and(|at| at.intersect(&rect).is_some())
}

/// 알림 창의 위 끝, 캡슐이 게임 위나 아래에서 24
/// 창은 여백만큼 게임 밖으로 나감 (클릭이 통과해서 괜찮음)
pub(crate) fn window_top(anchor: &RECT, scale: f32, low: bool) -> i32 {
    let out = ((MARGIN - EDGE) * scale).ceil() as i32;
    if low {
        sys::seen_bottom(anchor) + out - ((H + 2.0 * MARGIN) * scale) as i32
    } else {
        anchor.top - out
    }
}

/// 배지: 지름 24 DIP 원, 중심이 캡슐 안쪽으로 이만큼, 글은 그 뒤에
const BADGE: f32 = 24.0;
const BADGE_X: f32 = 32.0;
const BADGE_TEXT_X: f32 = 56.0;
/// 진행 링이 체크로 바뀌는 모션의 곡선과 시간
pub(crate) const MORPH_MS: f32 = 900.0;
/// 원이 찬 뒤 표시가 나오기 시작하는 때
const MARK_FROM: f32 = 230.0;
/// 느낌표가 갸웃거리다 멈추는 때, 거의 잦아든 뒤 다섯 번째로 똑바로 서는 순간
const SWAY_MS: f32 = 1417.0;
const EASE: Ease = Ease(0.25, 0.1, 0.25, 1.0);
const SOFT: Ease = Ease(0.34, 1.35, 0.64, 1.0);
const POP: Ease = Ease(0.34, 1.96, 0.94, 1.0);
const LAND: Ease = Ease(0.14, 2.56, 0.94, 1.0);
/// 24 DIP 배지 박스 안의 체크 (획 2, 둥근 끝)
const CHECK: [(f32, f32); 3] = [(8.0, 12.5), (10.8, 15.5), (16.4, 9.5)];
/// 실패 때 같은 박스에 그리는 X, 한 획씩: 오른쪽 위에서 왼쪽 아래, 다음은 왼쪽 위에서 오른쪽 아래
const CROSS: [[(f32, f32); 2]; 2] = [[(15.5, 8.5), (8.5, 15.5)], [(8.5, 8.5), (15.5, 15.5)]];
/// 느낌표: 배지 가운데에서 잰 획 위끝, 아래끝, 점의 자리와 획 굵기, 점 반지름
/// 획이 하나라 체크와 X의 굵기 2로는 가늘어 보임
const BANG: (f32, f32, f32, f32, f32) = (-4.7, 0.45, 4.55, 2.2, 1.25);
/// 끝 배지 원: 차가운 초록, 주황, 빨강, 모두 캡슐과도 위의 흰 표시와도 3:1 이상
const GREEN: D2D1_COLOR_F = D2D1_COLOR_F { r: 0.075, g: 0.627, b: 0.396, a: 1.0 }; // #13A065
const ORANGE: D2D1_COLOR_F = D2D1_COLOR_F { r: 0.89, g: 0.424, b: 0.039, a: 1.0 }; // #E36C0A
const RED: D2D1_COLOR_F = D2D1_COLOR_F { r: 0.941, g: 0.267, b: 0.322, a: 1.0 }; // #F04452
/// 진행 링 반지름 (DIP), 앱이 그리는 링과 합성기가 그리는 링이 같이 씀
const RING_R: f32 = 10.75;
/// 링 밑에 깔리는 트랙의 굵기 (DIP)와 진하기
const TRACK_STROKE: f32 = 2.5;
const TRACK: f32 = 0.22;
/// 번지는 진행 링 (색, 바깥으로 비킨 거리, 굵기, 진하기), 거리와 굵기는 DIP, 앞에 있는 게 아래에 깔림
/// 흐림 효과는 프레임마다 비싸서 굵기를 줄여 가며 겹침, 바깥으로 주황 안쪽으로 파랑이 샘
const RING: [([f32; 3], f32, f32, f32); 16] = [
    ([226.0, 224.0, 230.0], 0.0, 15.0, 0.022),
    ([226.0, 224.0, 230.0], 0.0, 11.5, 0.028),
    ([226.0, 224.0, 230.0], 0.0, 8.5, 0.036),
    ([226.0, 224.0, 230.0], 0.0, 6.2, 0.045),
    ([255.0, 140.0, 62.0], 0.55, 4.3, 0.10),
    ([72.0, 150.0, 255.0], -0.55, 4.3, 0.12),
    ([255.0, 150.0, 76.0], 0.52, 3.6, 0.17),
    ([80.0, 160.0, 255.0], -0.52, 3.6, 0.19),
    ([255.0, 164.0, 98.0], 0.48, 3.0, 0.26),
    ([98.0, 172.0, 255.0], -0.48, 3.0, 0.28),
    ([255.0, 184.0, 130.0], 0.42, 2.5, 0.36),
    ([130.0, 190.0, 255.0], -0.42, 2.5, 0.38),
    ([255.0, 255.0, 255.0], 0.0, 2.7, 0.24),
    ([255.0, 255.0, 255.0], 0.0, 2.2, 0.40),
    ([255.0, 255.0, 255.0], 0.0, 1.7, 0.62),
    ([255.0, 255.0, 255.0], 0.0, 1.2, 0.85),
];
/// 기다리는 짧은 빛의 길이 (바퀴)와 진하기, 꼬리 자리는 가운데가 테두리를 도는 빛의 심에 오게 잡음
const WAIT_LEN: f32 = 0.2;
const WAIT_ALPHA: f32 = 0.9;
const WAIT_TAIL: f32 = beam::SPIN_PEAK - WAIT_LEN / 2.0;
/// 나란한 자리까지 이보다 덜 남았으면 한 바퀴 더 돌며 따라잡음 (바퀴)
const WAIT_NEAR: f32 = 0.1;
/// 12시에 멈출 땐 짧아지는 길이의 1.5배는 가야 앞끝이 뒤로 안 감 ([`smooth`]의 가장 가파른 기울기)
const LAND_NEAR: f32 = 1.5 * WAIT_LEN;
/// 짧은 빛이 나타나거나, 다시 돌기 시작할 때 고리가 짧은 빛 길이로 바뀌는 시간 (초)
const WAIT_BACK: f32 = 0.25;
/// [`smooth`]와 같은 곡선
const SMOOTH: Ease = Ease(1.0 / 3.0, 0.0, 2.0 / 3.0, 1.0);
/// 합성기 식: 간 정도 ([`smooth`]), 아직 남은 바퀴 ([`Ride::now`]), 화면의 각도와 앱이 잰 자리의 차이, 호의 길이와 진하기 ([`WaitLight::arc`])
/// 합성기는 앱보다 조금 늦게 돌기 시작함, 차이를 안 더하면 출발할 때 몇 도씩 튐
const RIDE_GONE: &str = "(p.k * p.k * (3 - 2 * p.k))";
const RIDE_WENT: &str = "({gone} + p.slope * p.k * (1 - p.k) * (1 - p.k))";
const RIDE_LEFT: &str = "(p.left * (1 - {went}))";
const RIDE_OFF: &str = "((Mod(this.StartingValue / 360 {beside} + 8.5, 1) - 0.5) * (1 - {gone}))";
const RIDE_BLEND: &str = "(p.land * {went} * {went} * (3 - 2 * {went}))";
const WAIT_LEN_EXPR: &str = "p.ring + (1 - p.ring) * p.len * (1 - {blend})";
const WAIT_ALPHA_EXPR: &str = "p.alpha * Lerp(p.dim, 1, {blend})";
/// 고리가 새 진행률까지 가는 시간, 값이 오는 간격의 배수, 기록 읽기는 서른 곡쯤씩 묶여 1.2초마다 옴
/// 한 배면 값마다 멈췄다 가고, 길수록 고르지만 숫자보다 늦음
const FLOW_GAPS: f32 = 2.0;
/// 자주 오는 값도 이만큼은 이어 감 (초), 목록 인식은 0.3초마다 오다가 흐린 줄에서 1초 넘게 걸림
const FLOW_MIN: f32 = 1.5;
/// 간격으로 치는 범위 (초)
const GAPS: (f32, f32) = (0.15, 2.5);
/// 완료로 넘어가기 전에 마지막 진행 글을 보여 주는 시간 (초), 숫자가 구르는 시간과 같아서 100 %가 멈추면 바로 넘어감
/// 남은 고리도 이 동안 채움
const SAID_SECS: f32 = 0.5;
/// 진행 링이 다 찬 것으로 보는 채움, 완료면 여기서 체크로 바뀜
const FULL: f32 = 0.995;

fn ride_text(text: &str) -> String {
    text.replace("{blend}", RIDE_BLEND).replace("{went}", RIDE_WENT).replace("{gone}", RIDE_GONE)
}

/// 모션이 `t` ms 지났을 때 (트랙 링, 진행 링, 원) 불투명도, 배지 배율,
/// 뛰어오른 높이 (DIP, 위가 음수), 체크가 그려진 비율
fn morph(t: f32) -> (f32, f32, f32, f32, f32, f32) {
    let at = |ms: f32| (t / ms).clamp(0.0, 1.0);
    let hop = if t < 250.0 {
        -3.0 * SOFT.apply(at(250.0))
    } else {
        -3.0 * (1.0 - LAND.apply(((t - 250.0) / 300.0).clamp(0.0, 1.0)))
    };
    // 시작 전엔 안 그림, 길이 0인 획도 둥근 끝이 점으로 찍힘
    let check = if t <= MARK_FROM { 0.0 } else { Ease::OUT.apply(((t - MARK_FROM) / 600.0).min(1.0)) };
    let disc = SOFT.apply(at(350.0)).clamp(0.0, 1.0);
    (1.0 - EASE.apply(at(245.0)), 1.0 - EASE.apply(at(175.0)), disc, 1.0 + 0.09 * POP.apply(at(350.0)), hop, check)
}

/// 모션이 `t` ms 지났을 때 느낌표의 (불투명도, 배율, 기운 각도 (도))
/// 작게 나와 통통 커지고, 점을 축으로 좌우로 갸웃거리다 잦아듦
fn sway(t: f32) -> (f32, f32, f32) {
    let u = ((t - MARK_FROM) / 1000.0).max(0.0);
    // 세기 340, 감쇠 18인 스프링이 0에서 1로 가는 자리
    let (rub, wave) = (9.0, 16.093);
    let grown = 1.0 - (-rub * u).exp() * ((wave * u).cos() + rub / wave * (wave * u).sin());
    // 처음 0.12초는 서서히 기울기 시작함
    let v = (u - 0.1).max(0.0);
    let lean = 20.6 * (v * 2.3 * std::f32::consts::TAU).sin() * (-v / 0.27).exp() * smooth((v / 0.12).min(1.0));
    (smooth((u / 0.08).min(1.0)), 0.5 + 0.5 * grown, lean)
}

/// 합성기에 올린 알림의 빛: 차오르는 진행 링의 호, 인식 중 테두리를 도는 빛, 결과 빛
/// 호는 진행률이 바뀔 때마다 [`Fill`]과 같은 곡선으로 합성기가 그림, 그동안 앱은 안 그림
struct Lights {
    arc: ShapeVisual,
    /// 고리 채움 (ring), 짧은 빛의 길이 (len)와 진하기 (dim), 알림 페이드 (alpha), [`Ride`]의 간 정도 (k)와 나머지
    props: CompositionPropertySet,
    /// 마지막으로 맞춘 [`Ride`]가 시작된 때
    ridden: Cell<Option<Instant>>,
    /// 마지막으로 맞춘 [`Fill`]이 출발한 때
    filled: Cell<Option<Instant>>,
    size: f32,
    run: Beam,
    /// 결과 빛, [`Glow`] 순서
    ends: [Beam; 5],
    /// 진행 중인 윗줄을 지나가는 빛 띠, 못 만들면 앱이 그림
    shine: Option<Shine>,
}

impl Lights {
    /// `window`는 창 크기 (px)
    fn new(scene: &Scene, s: f32, window: (f32, f32)) -> Result<Self> {
        let c = &scene.compositor;
        // 가장 넓은 번짐까지 들어가는 크기
        let size = (BADGE + 20.0) * s;
        let center = Vector2 { X: size / 2.0, Y: size / 2.0 };
        let geo = c.CreateEllipseGeometry()?;
        geo.SetCenter(center)?;
        geo.SetRadius(Vector2 { X: RING_R * s, Y: RING_R * s })?;
        let arc = c.CreateShapeVisual()?;
        arc.SetSize(Vector2 { X: size, Y: size })?;
        for (rgb, out, width, a) in RING {
            // 한 도형을 같이 써서 길이를 한 번만 움직임, 반지름은 배율로 맞추고 굵기는 그만큼 되돌림
            let k = (RING_R + out) / RING_R;
            let shape = c.CreateSpriteShapeWithGeometry(&geo)?;
            shape.SetCenterPoint(center)?;
            shape.SetScale(Vector2 { X: k, Y: k })?;
            shape.SetStrokeBrush(&c.CreateColorBrushWithColor(beam::rgb(rgb, a))?)?;
            shape.SetStrokeThickness(width * s / k)?;
            shape.SetStrokeStartCap(CompositionStrokeCap::Round)?;
            shape.SetStrokeEndCap(CompositionStrokeCap::Round)?;
            arc.Shapes()?.Append(&shape)?;
        }
        // 타원 둘레가 12시에서 시계 방향으로 시작해서 안 돌림, 가운데는 배율 기준
        arc.SetCenterPoint(Vector3 { X: size / 2.0, Y: size / 2.0, Z: 0.0 })?;
        let props = c.CreatePropertySet()?;
        for (name, v) in [("alpha", 1.0), ("ring", 0.0), ("len", WAIT_LEN), ("dim", WAIT_ALPHA), ("k", 1.0), ("left", 0.0), ("slope", 0.0), ("land", 1.0)] {
            props.InsertScalar(&HSTRING::from(name), v)?;
        }
        let follow = |on: &CompositionObject, name: &str, text: &str| -> Result<()> {
            let e = c.CreateExpressionAnimationWithExpression(&HSTRING::from(ride_text(text)))?;
            e.SetReferenceParameter(&HSTRING::from("p"), &props)?;
            on.StartAnimation(&HSTRING::from(name), &e)
        };
        follow(&geo.cast()?, "TrimEnd", WAIT_LEN_EXPR)?;
        follow(&arc.cast()?, "Opacity", WAIT_ALPHA_EXPR)?;
        arc.SetIsVisible(false)?;
        scene.over.Children()?.InsertAtTop(&arc)?;
        let (w, h) = (W * s, H * s);
        let end = |glow| Beam::new(scene, Kind::Glow(glow), w, h, beam::CAPSULE, s);
        Ok(Self {
            arc,
            props,
            ridden: Cell::new(None),
            filled: Cell::new(None),
            size,
            run: Beam::new(scene, Kind::Spin, w, h, beam::CAPSULE, s)?,
            ends: [end(Glow::Done)?, end(Glow::Warning)?, end(Glow::Failed)?, end(Glow::Hard)?, end(Glow::Max)?],
            shine: Shine::new(scene, window).inspect_err(|e| eprintln!("toast shine: {e:?}")).ok(),
        })
    }

    /// 움직이던 속성을 멈추고 `value`로 바로 맞춤
    fn put(&self, name: &str, value: f32) -> Result<()> {
        self.props.StopAnimation(&HSTRING::from(name))?;
        self.props.InsertScalar(&HSTRING::from(name), value)
    }

    /// 속성을 `t`의 지금 값에서 끝까지 이어 움직임
    fn glide(&self, name: &str, t: &Tween) -> Result<()> {
        self.put(name, t.value())?;
        if t.done() { Ok(()) } else { self.glide_to(name, t.target(), t.left(), t.ease()) }
    }

    /// 화면에 보이던 값에서 `to`까지 움직임
    fn glide_to(&self, name: &str, to: f32, secs: f32, Ease(x1, y1, x2, y2): Ease) -> Result<()> {
        let c = self.props.Compositor()?;
        let a = c.CreateScalarKeyFrameAnimation()?;
        a.InsertKeyFrameWithEasingFunction(1.0, to, &c.CreateCubicBezierEasingFunction(Vector2 { X: x1, Y: y1 }, Vector2 { X: x2, Y: y2 })?)?;
        a.SetDuration(beam::ts(secs))?;
        self.props.StartAnimation(&HSTRING::from(name), &a)
    }

    /// 짧은 빛이 돌기 시작하거나 멈추러 갈 때만 다시 맞춤, 그 사이 진행률은 고리 채움만 바꿈
    fn ride(&self, light: &WaitLight) -> Result<()> {
        let ride = light.ride;
        if self.ridden.replace(Some(ride.at)) == Some(ride.at) {
            return Ok(());
        }
        for (name, v) in [("left", ride.left), ("slope", ride.slope), ("land", ride.land as u8 as f32)] {
            self.put(name, v)?;
        }
        self.put("k", ride.done())?;
        if ride.left > 0.0 {
            let c = self.props.Compositor()?;
            let a = c.CreateScalarKeyFrameAnimation()?;
            a.InsertKeyFrameWithEasingFunction(1.0, 1.0, &c.CreateLinearEasingFunction()?)?;
            a.SetDuration(beam::ts(ride.secs() * (1.0 - ride.done())))?;
            self.props.StartAnimation(&HSTRING::from("k"), &a)?;
        }
        let turn = HSTRING::from("RotationAngleInDegrees");
        self.arc.StopAnimation(&turn)?;
        let beside = format!("{} + {WAIT_TAIL}", beam::LAPS);
        let text = if ride.land {
            if ride.left == 0.0 {
                return self.arc.SetRotationAngleInDegrees(0.0);
            }
            format!("360 * ({} - {RIDE_LEFT})", RIDE_OFF.replace("{beside}", "+ p.left"))
        } else {
            self.glide("len", &light.len)?;
            self.glide("dim", &light.alpha)?;
            if ride.left == 0.0 {
                format!("360 * ({beside})")
            } else {
                // 출발할 때의 나란한 자리는 그 뒤 돈 만큼을 뺀 값
                format!("360 * ({beside} + {} + {RIDE_LEFT})", RIDE_OFF.replace("{beside}", &format!("- ({beside}) - p.left + 2 * p.left * p.k")))
            }
        };
        let e = self.run.expression(&ride_text(&text))?;
        e.SetReferenceParameter(&HSTRING::from("p"), &self.props)?;
        self.arc.StartAnimation(&turn, &e)
    }

    /// 고리 채움을 새 곡선으로 이어 감, 앱이 잰 값으로 덮으면 합성기와 어긋난 만큼 튐
    /// 합성기 스프링은 주기를 다르게 받아들여서 앱보다 여섯 배쯤 느림
    fn fill(&self, ring: &Fill) -> Result<()> {
        let before = self.filled.replace(Some(ring.at));
        if before == Some(ring.at) {
            return Ok(());
        }
        let now = Instant::now();
        let Some((secs, ease)) = ring.rest(now) else { return self.put("ring", ring.goal) };
        if before.is_none() {
            self.put("ring", ring.look(now).0)?;
        }
        self.glide_to("ring", ring.goal, secs, ease)
    }

    /// 새 메시지의 배지를 따라감: 진행 링, 인식 중 도는 빛, 끝 배지가 아니면 지난 결과 빛은 사라짐
    fn follow(&self, motion: &BadgeMotion, snap: bool) -> Result<()> {
        let badge = motion.badge;
        if !matches!(badge, Badge::None | Badge::Failed) {
            self.fill(&motion.ring)?;
            self.ride(&motion.light)?;
        }
        if !badge.is_end() {
            self.ends.iter().try_for_each(Beam::fade_out)?;
        }
        // 진행에서 이어진 결과면 배지가 바뀌기 시작할 때 `ended`가 돌던 빛을 이어받음
        // 다른 알림이면 물들며 잦아들던 빛도 거둠
        let turning = matches!(badge, Badge::Progress(_)) || (badge.is_end() && !snap);
        if turning { self.run.set(true) } else { self.run.fade_out() }
    }

    /// 결과 배지 모션이 시작될 때, 돌던 빛이 있으면 그 빛이 결과 색으로 물들고 없으면 결과 빛을 한 번 보여 줌
    fn ended(&self, tone: Glow) -> Result<()> {
        let turned = self.run.finish(tone)?;
        if !turned {
            self.run.fade_out()?;
        }
        for (i, b) in self.ends.iter().enumerate() {
            if i == tone as usize && !turned { b.play()? } else { b.fade_out()? }
        }
        Ok(())
    }

    /// 캡슐 (`at`, 창 px)과 불투명도, 배지 가운데와 배율에 맞춰 놓음, `arc`는 호의 불투명도, None이면 앱이 그려서 [`Lights::hide_arc`]로 숨김
    fn place(&self, at: D2D_RECT_F, alpha: f32, badge: (f32, f32), scale: f32, arc: Option<f32>) -> Result<()> {
        for b in self.ends.iter().chain([&self.run]) {
            b.place(at, alpha)?;
        }
        if arc.is_some() {
            self.arc.SetIsVisible(true)?;
        }
        self.arc.SetOffset(Vector3 { X: badge.0 - self.size / 2.0, Y: badge.1 - self.size / 2.0, Z: 0.0 })?;
        self.arc.SetScale(Vector3 { X: scale, Y: scale, Z: 1.0 })?;
        arc.map_or(Ok(()), |a| self.props.InsertScalar(&HSTRING::from("alpha"), a))
    }

    /// 앱이 그린 고리를 화면에 올린 뒤에 부름, 먼저 숨기면 한 프레임 동안 고리가 비어 보임
    fn hide_arc(&self) {
        let _ = self.arc.SetIsVisible(false);
    }

    fn settle(&self) {
        for b in self.ends.iter().chain([&self.run]) {
            b.settle();
        }
    }

    /// 알림을 숨길 때 바로 다 숨김
    fn stop(&self) {
        for b in self.ends.iter().chain([&self.run]) {
            b.stop();
        }
        let _ = self.arc.SetIsVisible(false);
        if let Some(s) = &self.shine {
            let _ = s.stop();
        }
    }
}

impl Toast {
    pub fn new(wndproc: WNDPROC) -> Result<Self> {
        let hwnd = sys::create_overlay(w!("DmPickerToast"), &format!("{} status", crate::APP_NAME), wndproc)?;
        Ok(Self {
            hwnd,
            art: None,
            picture: None,
            badges: None,
            random: false,
            width: Spring::new(W, popup::PANEL_SPRING.0, popup::PANEL_SPRING.1),
            glass: true,
            glass_ok: sys::glass_supported(),
            glass_paused: false,
            glass_fade: Tween::new(0.0),
            drawn_glass: 0.0,
            gfx: None,
            fonts: None,
            plate_fx: None,
            still: None,
            lights: None,
            glowed: None,
            placement: None,
            low: (false, false),
            scale: 1.0,
            text: String::new(),
            lines: [LiveText::new(SWAP_LIT), LiveText::new(SWAP_LIT)],
            late: None,
            said: Instant::now(),
            tag: LiveText::new(SWAP_LIT),
            two: false,
            motion: BadgeMotion::new(),
            words: Words::new(),
            pictures: Handoff::new(None),
            shown_at: Instant::now(),
            hold: None,
            after_fill: false,
            kindled: false,
            open: Spring::new(0.0, OPEN.0, OPEN.1),
            opened_at: Instant::now(),
            fade_from: 0.0,
            shown: false,
            last: Instant::now(),
        })
    }

    fn glass_now(&self) -> bool {
        self.glass_ok && self.glass && !self.glass_paused
    }

    /// 유리 효과와 띄우는 자리는 앱 설정을 따름
    pub fn follow(&mut self, popup: &Popup) {
        self.glass = popup.glass;
        self.low.0 = popup.low_toast;
        self.follow_glass();
    }

    fn pick_side(&mut self) {
        if !self.shown {
            self.low.1 = self.low.0;
        }
    }

    /// 숨어 있으면 바로, 떠 있으면 검색창과 같은 시간에 바뀜
    fn follow_glass(&mut self) {
        let to = self.glass_now() as u8 as f32;
        if self.shown {
            self.glass_fade.go(to, GLASS_SECS, Ease::STANDARD);
        } else {
            self.glass_fade.snap(to);
        }
    }

    /// 판 뒤 흐림이 보이는 정도 (0..1), 흐림 층을 못 만들었으면 0
    fn glass_mix(&self) -> f32 {
        glass_level(self.gfx.as_ref(), &self.glass_fade)
    }

    /// `badge` 뒤에 `text` 표시, `secs` 뒤 자동으로 숨김 (None이면 계속 표시)
    pub fn show(&mut self, text: &str, badge: Badge, secs: Option<f32>) {
        self.show_with(text, badge, secs, None, false);
    }

    /// 배지 자리에 재킷을 두고 배지는 그 귀퉁이에 작게
    pub fn show_record(&mut self, text: &str, badge: Badge, secs: f32, art: Art) {
        self.show_with(text, badge, Some(secs), Some(art), false);
    }

    pub fn show_random(&mut self, popup: &Popup, song: u32, name: &str) {
        if !popup.random_toast {
            return;
        }
        let art = Art { jackets: popup.jacket_dir().to_owned(), song, marks: [None; 2], judge: None };
        self.show_with(&format!("무작위로 고른 곡\n{name}"), Badge::None, Some(2.0), Some(art), true);
    }

    fn show_with(&mut self, text: &str, badge: Badge, secs: Option<f32>, art: Option<Art>, random: bool) {
        self.resume();
        let opening = !self.shown || self.open.target < 1.0;
        // 쉬는 상태 (투명 효과 끔 등)는 검색창처럼 띄울 때만 읽음, 진행률이 바뀔 때마다 읽지 않음
        if opening {
            self.glass_paused = sys::glass_paused().is_some();
        }
        self.follow_glass();
        // 다 닫힌 뒤엔 같은 결과라도 새 알림, 앞 배지가 남으면 튀어 오르는 움직임과 결과 빛이 빠짐
        if !self.shown {
            self.motion = BadgeMotion::new();
        }
        self.pick_side();
        let ringing = matches!(self.motion.badge, Badge::Progress(_)) || self.motion.filling();
        // 진행을 잇지 않는 알림이면 합성기가 그리던 고리도 앞 그림과 같이 빠짐
        let fresh = ringing && (art.is_some() || badge == Badge::None);
        let was_progress = !fresh && matches!(self.motion.badge, Badge::Progress(_));
        let snap = opening || !was_progress;
        let (line1, line2) = text.split_once('\n').map_or((text, None), |(a, b)| (a, Some(b)));
        let same_song = art.as_ref().map(|a| (a.song, &a.jackets)) == self.art.as_ref().map(|a| (a.song, &a.jackets));
        let marks = |a: &Option<Art>| a.as_ref().map_or([None; 2], |a| a.marks);
        let same_text = text == self.text && marks(&art) == marks(&self.art) && art.as_ref().and_then(|a| a.judge) == self.judge();
        let lead = self.lead();
        // 줄 수가 바뀌면 윗줄 자리가 달라져서 숫자를 굴리지 않음
        let moved = opening || !same_song || self.random != random || line2.is_some() != self.two;
        // 진행 중인 일의 윗줄엔 빛 띠가 지나감
        let lit = matches!(badge, Badge::Progress(_));
        let bump = !opening && badge == Badge::None && text != self.text;
        // 똑같은 실패가 또 오면 달라지는 게 없어서 표시를 다시 그림
        let again = self.shown && matches!(badge, Badge::Warning | Badge::Failed) && badge == self.motion.badge && text == self.text;
        let changed = again || fresh || badge != self.motion.badge;
        // 진행을 잇는 동안은 숫자와 고리가 가던 대로 움직임
        let swap = self.shown && (fresh || !ringing);
        let new_picture = !same_song || (self.picture.is_none() && badge != self.motion.badge);
        // 합성기가 그리는 고리와 빛나는 글은 기록한 그림에 없어서, 앱이 그린 한 장을 옛 그림으로 씀
        // 막 끝난 진행 글도 다 빠질 때까지는 합성기가 비춤
        if swap && (fresh || (!same_text && (self.judge().is_some() || self.lines[0].changing()))) {
            let lights = self.lights.take();
            let shone = lights.as_ref().is_some_and(|l| l.shine.is_some());
            self.lines[0].set_shone(false);
            self.tag.set_shone(false);
            if let Some(l) = lights.as_ref().filter(|_| shone && self.judge().is_none()) {
                self.lines[0].set_band(l.run.beat_now());
            }
            self.render(false);
            self.lines[0].set_shone(shone);
            self.tag.set_shone(shone);
            self.lights = lights;
        }
        if swap && new_picture {
            // 그림이 없던 자리에는 앞 글이 다 빠진 뒤에 들어옴
            let wait = if self.pictures.parts().any(|(part, ..)| part.is_some()) { ICON_SWAP_WAIT } else { SWAP.wait };
            self.pictures.push(None, wait);
            if fresh {
                self.motion = BadgeMotion::new();
            } else {
                self.motion.handoff = Handoff::new(None);
            }
        } else if swap && changed {
            self.motion.swap();
        }
        if changed {
            self.motion.solid = swap;
        }
        if !same_song {
            self.picture = None;
        }
        self.art = art;
        let bottom = line2.unwrap_or_default();
        let finishing = !moved && was_progress && badge.is_finish();
        self.late = finishing.then(|| (line1.to_owned(), bottom.to_owned()));
        if !finishing {
            self.said = Instant::now();
        }
        self.two = line2.is_some();
        self.keep_beat();
        self.motion.set(badge, snap);
        if !self.told() {
            self.motion.end_at = None;
        }
        if again {
            self.motion.end_at = Some(Instant::now());
        }
        if !badge.is_end() {
            self.glowed = None;
        }
        self.text = text.to_string();
        self.shown_at = Instant::now();
        self.hold = secs.map(Duration::from_secs_f32);
        self.after_fill = finishing;
        let (anchor, scale) = anchor();
        // 조금 다르면 그대로 둠, 창과 swapchain이 늘 같은 배율로 만들어짐
        if (scale - self.scale).abs() > 0.01 || self.gfx.as_ref().is_some_and(Gfx::lost) {
            self.scale = scale;
            self.drop_gfx();
        }
        let scale = self.scale;
        let w = ((W + 2.0 * MARGIN) * scale) as i32 + 2 * self.spare();
        let h = ((H + 2.0 * MARGIN) * scale) as i32;
        let x = (anchor.left + anchor.right) / 2 - w / 2;
        let y = window_top(&anchor, scale, self.low.1);
        // 같은 진행 알림을 갱신할 때 창을 매번 맨 앞으로 옮기지 않음
        let placement = (x, y, w, h);
        let progress = lit && !snap && !moved && self.placement == Some(placement) && self.gfx.is_some();
        if !progress {
            let placed = unsafe { SetWindowPos(self.hwnd, Some(HWND_TOPMOST), x, y, w, h, SWP_NOACTIVATE | SWP_SHOWWINDOW) };
            self.placement = placed.ok().map(|_| placement);
        }
        match &self.gfx {
            None => {
                self.gfx = Gfx::new(self.hwnd, w as u32, h as u32, gfx::TOAST_MAX_FPS, Some((h as u32, self.glass_ok))).ok();
                self.fonts = self.gfx.as_ref().and_then(|g| {
                    let f = |size: f32| g.ui_format(size * scale, DWRITE_FONT_WEIGHT_MEDIUM).ok();
                    Some([f(14.0)?, f(11.0)?])
                });
                self.plate_fx = self.gfx.as_ref().and_then(|g| gfx::PlateFx::new(g, scale).ok());
                if self.fonts.is_none() || self.plate_fx.is_none() {
                    self.drop_gfx(); // 글꼴이나 판을 못 만들면 다음 알림에서 처음부터 다시
                }
                // 빛을 못 만들면 링은 앱이 그리고 빛은 없음
                let scene = self.gfx.as_ref().and_then(|g| g.scene());
                self.lights = scene.and_then(|sc| Lights::new(sc, scale, (w as f32, h as f32)).inspect_err(|e| eprintln!("toast lights: {e:?}")).ok());
                // 새로 만든 빛은 가던 자리를 못 이어 감
                self.motion.light.settle();
                let shone = self.lights.as_ref().is_some_and(|l| l.shine.is_some());
                self.lines[0].set_shone(shone);
                self.tag.set_shone(shone);
            }
            Some(g) if opening => g.retune(self.hwnd),
            Some(_) => {}
        }
        if let (Some(g), Some(art)) = (&self.gfx, &self.art) {
            if self.picture.is_none() {
                self.picture = load_jacket(g, &art.jackets, art.song);
            }
            if self.badges.is_none() && art.marked() {
                self.badges = badge_bitmaps(g, RATE_BADGE, scale);
            }
        }
        let same_place = lead == self.lead();
        let change_words = swap && !(same_text && same_place);
        let relay = self.shown && self.random && random && same_place;
        if self.random != random {
            self.lines[1] = LiveText::new(if random { SWAP } else { SWAP_LIT });
            self.random = random;
        }
        if relay {
            // 앞 알림이 아직 빠지는 중이면 안 보인 곡 이름은 건너뜀
            if self.words.time <= 0.0 {
                self.lines[1].snap(bottom, false, 0);
            } else {
                self.lines[1].replace(bottom);
            }
        } else if moved || change_words || (swap && lit) {
            if change_words {
                self.words.change();
            }
            let judge = self.judge().map_or("", Glow::judge_name);
            self.tag.snap(judge, !judge.is_empty(), 0);
            self.lines[0].snap(line1, lit, 0);
            // 배지가 붙은 레이트는 조각을 나눠 따로 그림 (`draw_rates`)
            self.lines[1].snap(if self.marked() { "" } else { bottom }, false, 0);
        } else if !swap && !finishing {
            self.lines[0].set(line1, lit, 0);
            self.lines[1].set(bottom, false, 0);
        }
        let width = if random { self.song_width(bottom) } else { W };
        // 닫히는 중에도 앞 알림이 보여서 그 폭과 속도에서 이어감
        if self.shown { self.width.target = width } else { self.width.snap(width) }
        if !progress {
            self.follow_low();
        }
        let judge = self.judge();
        if let Some(s) = self.lights.as_ref().and_then(|l| l.shine.as_ref()) {
            let _ = s.tone(judge.map(Glow::judge_text));
        }
        if opening {
            // 빈 상태나 닫히던 알림이 아직 보이던 상태에서 시작
            self.fade_from = if self.shown { self.open.value.clamp(0.0, 1.0) } else { 0.0 };
            // 그래픽을 준비한 시간은 열리는 움직임과 배지에서 뺌
            self.opened_at = Instant::now();
            self.last = self.opened_at;
            if changed {
                self.motion.end_at = self.motion.end_at.map(|_| self.opened_at);
                if badge.is_finish() {
                    self.motion.ring.at = self.opened_at;
                }
            }
            if !self.shown {
                self.open.snap(0.0);
                self.open.velocity = OPEN_KICK;
            }
            self.open.tune(OPEN);
            self.open.target = 1.0;
        } else if bump {
            self.open.velocity = BUMP;
        }
        self.kindled = self.lights.as_ref().is_some_and(|l| !l.run.turning());
        if let Some(Err(e)) = self.lights.as_ref().map(|l| l.follow(&self.motion, snap)) {
            eprintln!("toast lights: {e:?}");
        }
        // 빛을 새로 만들었으면 방금 돌기 시작함
        self.keep_beat();
        self.shown = true;
        // 연달아 들어온 진행률은 다음 프레임에 한 번만 그림
        // 글이 그대로고 링만 움직이면 합성기가 이미 새 목표를 받아서 안 그려도 됨
        if !progress {
            self.render(true);
        }
    }

    /// 양옆에 같은 정수 픽셀을 더해야 보통 알림이 반 픽셀도 밀리지 않음
    fn spare(&self) -> i32 {
        ((MAX_W - W) * self.scale / 2.0).ceil() as i32
    }

    fn lead(&self) -> f32 {
        match (&self.picture, self.motion.badge) {
            (Some(_), _) => JACKET_TEXT_X,
            (None, Badge::None) => INSET,
            (None, _) => BADGE_TEXT_X,
        }
    }

    fn song_width(&self, name: &str) -> f32 {
        let (Some(g), Some([_, font])) = (&self.gfx, &self.fonts) else { return W };
        let width = unsafe { live_text::width(g, font, name) }.unwrap_or_default();
        let side = ((self.lead() + INSET - W) * self.scale + width) / 2.0;
        W + 2.0 * side.ceil().clamp(0.0, self.spare() as f32) / self.scale
    }

    fn follow_low(&self) {
        if !self.low.1 {
            return;
        }
        *LOW_AT.lock().unwrap() = self.placement.map(|(x, y, w, h)| {
            let m = (MARGIN * self.scale) as i32;
            let side = m + self.spare() - ((self.width.value - W) * self.scale / 2.0).round() as i32;
            Rect::new(x + side, y + m, w - 2 * side, h - 2 * m)
        });
    }

    fn keep_beat(&mut self) {
        if let Some(l) = &self.lights {
            self.motion.light.keep_beat(l.run.laps());
        }
    }

    fn marked(&self) -> bool {
        self.art.as_ref().is_some_and(Art::marked)
    }

    fn judge(&self) -> Option<Glow> {
        self.art.as_ref().and_then(|a| a.judge)
    }

    fn drop_gfx(&mut self) {
        self.picture = None;
        self.badges = None;
        self.end_swap();
        self.lights = None;
        self.lines.iter_mut().chain([&mut self.tag]).for_each(LiveText::unbind);
        self.gfx = None;
        self.fonts = None;
        self.plate_fx = None;
        self.still = None;
        // 자원이 없으면 `glass_mix`가 0, 옛 값이 남으면 `needs_draw`가 끝없이 참
        self.drawn_glass = 0.0;
    }

    /// 앞 알림 그림을 버리고 지금 내용만 남김
    fn end_swap(&mut self) {
        self.words = Words::new();
        self.pictures = Handoff::new(None);
        self.motion.handoff = Handoff::new(None);
    }

    /// 다 사라진 빛의 움직임을 멈춤 (주기 타이머에서 부름)
    pub fn settle(&self) {
        if let Some(l) = &self.lights {
            l.settle();
        }
    }

    /// 링이 차오르는 걸 합성기가 그리는 중 (끝 배지 모션 전까지)
    fn arc_live(&self) -> bool {
        self.lights.is_some() && self.motion.end_at.is_none() && (matches!(self.motion.badge, Badge::Progress(_)) || self.motion.badge.is_finish())
    }

    /// 앱이 다시 그려야 하는 움직임: 열고 닫기, 페이드 인, 끝 배지 모션, 달라진 글줄, 합성기 없이 차오르는 링
    fn needs_draw(&self) -> bool {
        let fading = self.opened_at.elapsed().as_secs_f32() < OPEN_FADE;
        let glass = self.glass_mix() != self.drawn_glass;
        !self.open.settled() || !self.width.settled() || fading || glass || self.words.moving() || self.pictures.moving()
            || self.motion.needs_draw(self.arc_live()) || self.any_line(LiveText::stale)
            || (self.gfx.is_some() && !self.arc_live() && self.motion.waiting())
    }

    /// 장치를 잃어 못 그리는 동안엔 글줄 때문에 루프를 돌리지 않음
    /// 판정이 없는 알림은 `tag`를 안 그려서, 같이 보면 늘 안 그린 글로 남아 계속 다시 그림
    fn any_line(&self, is: impl Fn(&LiveText) -> bool) -> bool {
        self.gfx.is_some() && self.lines.iter().chain(self.judge().map(|_| &self.tag)).any(is)
    }

    /// 쉬던 움직임을 시작하기 전에 부름, 쉰 시간은 빼고 지금부터 잼
    /// 이미 움직이는 중이면 그대로 둠, 진행 알림이 자주 와도 느려지지 않음
    fn resume(&mut self) {
        if !self.animating() {
            self.last = Instant::now();
        }
    }

    /// 다시 줄어들며 닫히기 시작
    pub fn hide(&mut self) {
        self.hold = None;
        if self.shown {
            self.resume();
            self.open.tune(CLOSE);
            self.open.target = 0.0;
        }
    }

    /// 프레임마다 볼 게 있음, 끝난 고리는 합성기가 그려도 배지로 넘어갈 때를 알려고 지켜봄
    pub fn animating(&self) -> bool {
        self.shown && (self.needs_draw() || self.motion.filling() || self.any_line(LiveText::animating))
    }

    /// 애니메이션 한 프레임 ([`Toast::animating`] 동안 UI 루프에서 부름)
    pub fn frame(&mut self) {
        let now = Instant::now();
        let dt = (now - self.last).as_secs_f32();
        // 합성기는 첫 그림이 화면에 나갈 때부터 돌림, 앱이 재는 자리도 그때부터 셈
        if std::mem::take(&mut self.kindled) {
            if let Some(l) = &self.lights {
                l.run.turn_from_now();
            }
            self.keep_beat();
        }
        let was_moving = !self.open.settled();
        self.open.step(dt);
        let resizing = !self.width.settled();
        if resizing {
            self.width.run(dt);
            self.follow_low();
        }
        let swapping = self.words.moving() || self.pictures.moving() || self.motion.handoff.moving();
        self.words.step(dt);
        self.pictures.step(dt);
        self.motion.step(dt, self.told());
        if self.motion.end_at.is_some() {
            if let Some((line1, line2)) = self.late.take() {
                self.lines[0].set(&line1, false, 0);
                self.lines[1].set(&line2, false, 0);
            }
        }
        self.lines.iter_mut().chain([&mut self.tag]).for_each(|l| l.step(dt));
        self.last = now;
        if self.open.target == 0.0 && self.open.value < CLOSED {
            self.shown = false;
            *LOW_AT.lock().unwrap() = None;
            self.end_swap();
            if let Some(l) = &self.lights {
                l.stop();
            }
            unsafe {
                let _ = ShowWindow(self.hwnd, SW_HIDE);
            }
            return;
        }
        // 링만 차오르는 동안엔 합성기가 그려서 앱은 안 그림
        // 멈춘 순간도 한 번 그림, 정수 px에 맞춘 캡슐로 끝나야 테두리가 선명함
        if resizing || swapping || self.needs_draw() || (was_moving && self.open.settled()) {
            self.render(true);
        }
    }

    /// 완료로 넘어가도 됨: 기다리는 완료 글이 없거나, 마지막 진행 글 (100 %)이 다 바뀌어 읽을 만큼 보임
    fn told(&self) -> bool {
        self.late.is_none() || (self.said.elapsed().as_secs_f32() >= SAID_SECS && !self.lines[0].changing())
    }

    /// 진행 고리를 다 채우고 체크로 바뀐 뒤 `secs` 동안 보이는 완료 알림
    /// 진행 고리를 어림한 첫 성과 읽기는 덜 찬 채 끝나서 고리를 채우는 동안 체크가 그려지다 닫히지 않게
    pub fn show_done(&mut self, text: &str, secs: f32) {
        self.show(text, Badge::Done, Some(secs));
        self.after_fill = true;
    }

    pub fn is_shown(&self) -> bool {
        self.shown
    }

    /// 자동으로 숨길 시간을 재는 기준 (`hold_start`)
    pub fn since(&self) -> Option<Instant> {
        hold_start(self.after_fill, &self.motion, self.shown_at)
    }

    /// 주기 타이머에서 부름
    pub fn tick(&mut self) {
        if self.hold.is_some_and(|hold| self.since().is_some_and(|at| at.elapsed() >= hold)) {
            self.hide();
        }
    }

    /// 한 프레임 그림, 그래픽 장치가 사라졌으면 (`gfx::device_lost`) 버림, 다음 `show`가 새로 만듦
    /// `present`가 아니면 다음 알림과 섞을 그림만 남김, 화면에 내면 합성기가 그리던 고리와 한 프레임 겹쳐 보임
    fn render(&mut self, present: bool) {
        let r = self.draw_frame(present);
        if let Err(e) = r {
            eprintln!("toast render: {e:?}");
            if gfx::device_lost(&e) {
                self.drop_gfx();
            }
        }
    }

    fn draw_frame(&mut self, present: bool) -> Result<()> {
        let arc_live = self.arc_live();
        let (Some(g), Some([f1, f2]), Some(plate_fx)) = (&self.gfx, &self.fonts, &self.plate_fx) else { return Ok(()) };
        let glass = self.glass_mix();
        let s = self.scale;
        // 멈추면 딱 맞는 크기로, 조금 모자란 채 두면 숫자가 구를 때마다 글자 자리가 미세하게 달라짐
        let o = if self.open.settled() { self.open.target } else { self.open.value };
        // 검색창처럼 가운데 기준으로 커지며 (`open_scale`) 빠르게 페이드 인
        let (sx, sy) = open_scale(o);
        let pad = self.spare() as f32;
        let (cx, cy) = ((W / 2.0 + MARGIN) * s + pad, (H / 2.0 + MARGIN) * s);
        let (w, h) = (self.width.value * s * sx, H * s * sy);
        let mut edge = [cx - w / 2.0, cy - h / 2.0, cx + w / 2.0, cy + h / 2.0];
        // 멈춰 있으면 정수 px에 맞춤, 1 px 테두리가 두 줄로 나뉘어 흐려지지 않음
        // 움직이는 동안엔 안 맞춤, 맞추면 1 px씩 계단처럼 튐
        let settled = self.open.settled() && self.width.settled();
        if settled && self.open.target > 0.0 {
            edge = edge.map(f32::round);
        }
        let [l, t, r, b] = edge;
        let identity = windows_numerics::Matrix3x2::identity();
        let plates = [gfx::Plate { rect: rect(l, t, r, b), radius: (b - t) / 2.0, xf: identity, alpha: 1.0, sheet: false }];
        let shape = plates[0].shape();
        let alpha = if self.open.target > 0.0 {
            let t = Ease::OUT.apply((self.opened_at.elapsed().as_secs_f32() / OPEN_FADE).min(1.0));
            self.fade_from + (1.0 - self.fade_from) * t
        } else {
            o.clamp(0.0, 1.0)
        };
        // 내용은 같은 중심으로 캡슐 너비만큼 커짐
        // 재킷 알림이 더 줄어드는 만큼은 내용을 기록할 때 넣음, 겹쳐 바뀌는 앞 알림까지 같이 줄면 튐
        let k = if self.picture.is_some() { sx.min(sy * H / ART_H) } else { sx };
        let scaled = |k: f32| windows_numerics::Matrix3x2 { M11: k, M12: 0.0, M21: 0.0, M22: k, M31: cx * (1.0 - k), M32: cy * (1.0 - k) };
        // 앞 그림과 새 그림이 함께 왼쪽 끝을 따라감
        let shift = (self.width.value - W) * s * sx / 2.0;
        let (mut page_xf, fit, mut ride) = (scaled(sx), scaled(k / sx), scaled(k));
        page_xf.M31 -= shift;
        ride.M31 -= shift;
        // 폭이 줄어도 빠지는 곡 이름은 도중에 말줄임하지 않음
        let cw = if self.random { MAX_W } else { W } * s;
        let (left, top, ch) = (MARGIN * s + pad, MARGIN * s, H * s);
        let lead = self.lead();
        let (x0, tw) = (left + lead * s - BEARING, cw - (lead + INSET) * s);
        let pen = |font, tones| Pen { g, font, scale: s, tones, width: tw, align: Align::Left };
        let (pen1, pen2) = (pen(f1, &[TEXT]), pen(f2, &[SUB]));
        unsafe {
            let dc = &g.dc;
            // 한 줄이면 캡슐 가운데, 두 줄이면 정해진 자리
            let y1 = if self.two { top + (15.5 * s).round() } else { top + (ch - live_text::line_height(g, f1)?) / 2.0 };
            let (at1, at2) = (gfx::pt(x0, y1), gfx::pt(x0, top + (36.0 * s).round()));
            let tone = self.judge().map(|j| [j.judge_text()]);
            let pen3 = tone.as_ref().map(|t| pen(f2, t));
            // 띄어쓰기 한 칸만큼 띄움
            let at3 = match &pen3 {
                Some(_) => {
                    let mut m = DWRITE_TEXT_METRICS::default();
                    g.layout(self.text.split('\n').next().unwrap_or_default(), f1, tw, ch)?.GetMetrics(&mut m)?;
                    // 대문자는 한글보다 키가 작아 줄 가운데에 맞춤
                    let drop = (live_text::line_height(g, f1)? - live_text::line_height(g, f2)?) / 2.0;
                    gfx::pt(x0 + (m.width + 7.0 * s).round(), y1 + drop.round())
                }
                None => at1,
            };
            for l in self.lines.iter().chain([&self.tag]) {
                l.prepare(g)?;
            }
            let still = [l, t, r, b, glass];
            let resting = settled && alpha >= 1.0 && self.glass_fade.done();
            if !resting || self.still.as_ref().is_none_or(|(key, _)| *key != still) {
                plate_fx.cast(g, &plates, None, &identity)?;
                if resting {
                    self.still = g.cache_bitmap(g.size, || gfx::draw_plates(g, plate_fx, &plates, None, &identity, glass))?
                        .map(|bmp| (still, bmp));
                }
            }
            let (jl, jt) = (left + JACKET_X * s, top + (H - JACKET) / 2.0 * s);
            let slot = gfx::rounded(rect(jl, jt, jl + JACKET * s, jt + JACKET * s), JACKET / 2.0 * s);
            let words = || -> Result<()> {
                dc.SetTransform(&fit);
                self.lines[0].draw(&pen1, at1)?;
                self.lines[1].draw(&pen2, at2)?;
                if let Some(art) = self.art.as_ref().filter(|a| a.marked()) {
                    let ink = g.brush(SUB)?;
                    popup::draw_rates(g, f2, (self.text.split('\n').nth(1).unwrap_or_default(), art.marks), self.badges.as_ref(), (at2.X, at2.Y), s, (&ink, &ink, 1.0))?;
                }
                if let Some(pen3) = &pen3 {
                    self.tag.draw(pen3, at3)?;
                }
                Ok(())
            };
            let picture = || -> Result<()> {
                dc.SetTransform(&fit);
                if let Some(jacket) = &self.picture {
                    let c = (left + MARK.0 * s, top + MARK.1 * s);
                    // 표시 둘레의 재킷을 비움, 판이 비쳐서 색을 칠해 띄우면 테두리로 보임
                    // 빠지는 표시와 들어오는 표시의 둘레를 각각 비워야 겹친 자리도 뚫림
                    let mut holes = 0;
                    for (face, zoom, a) in self.motion.faces() {
                        let (_, _, shown, grow, hop, _) = face.look();
                        // 진하기까지 곱해야 다 빠질 때 구멍도 0이 됨
                        let r = ((BADGE / 2.0 + 1.0) * MARK_SCALE * grow + 2.0) * s * shown * zoom * a;
                        // 재킷과 같은 자리에서 자르면 둥근 가장자리가 두 번 옅어짐
                        let all = g.factory.CreateRectangleGeometry(&rect(jl - s, jt - s, slot.rect.right + s, slot.rect.bottom + s))?.cast()?;
                        let hole = g.factory.CreateEllipseGeometry(&circle(c.0, c.1 + hop * MARK_SCALE * s * zoom, r))?.cast()?;
                        let rest: ID2D1Geometry = g.factory.CreateGeometryGroup(D2D1_FILL_MODE_ALTERNATE, &[Some(all), Some(hole)])?.cast()?;
                        dc.PushLayer(&gfx::layer(1.0, Some(&rest)), None);
                        holes += 1;
                    }
                    draw_jacket(g, jacket, &slot, 1.0)?;
                    for _ in 0..holes {
                        dc.PopLayer();
                    }
                    self.motion.draw(g, c, s * MARK_SCALE, &fit, arc_live)?;
                } else {
                    self.motion.draw(g, (left + BADGE_X * s, top + ch / 2.0), s, &fit, arc_live)?;
                }
                Ok(())
            };
            // 판을 따라가는 변환은 그릴 때 씀, 빠지는 그림도 지금 판과 같이 커지고 작아짐
            {
                let _home = gfx::Retarget(dc, dc.GetTarget()?);
                self.words.last = Some(gfx::record(dc, words)?.cast()?);
                if self.picture.is_some() || self.motion.badge != Badge::None {
                    // 재킷과 큰 배지의 가운데는 같고 재킷이 열릴 때만 배율이 다름
                    let at = gfx::pt((left + BADGE_X * s) * fit.M11 + fit.M31, cy);
                    *self.pictures.current_mut() = Some((gfx::record(dc, picture)?.cast()?, at));
                }
            }
            if !present {
                return Ok(());
            }
            let (fading, level) = self.words.levels();
            let (text, opacity) = match &self.words.old {
                Some((old, _)) => (old, fading),
                None => (self.words.last.as_ref().unwrap(), level),
            };
            let text = popup::soften_image(g, text, (1.0 - opacity) * SWAP.blur * s)?;
            let content = || -> Result<()> {
                let put = |image: &ID2D1Image, a: f32| {
                    if a < 1.0 {
                        dc.PushLayer(&gfx::layer(a, None), None);
                    }
                    dc.DrawImage(image, None, None, D2D1_INTERPOLATION_MODE_LINEAR, D2D1_COMPOSITE_MODE_SOURCE_OVER);
                    if a < 1.0 {
                        dc.PopLayer();
                    }
                };
                dc.SetTransform(&page_xf);
                put(&text, opacity);
                for (part, zoom, a, blur) in self.pictures.parts() {
                    let Some((image, at)) = part else { continue };
                    let image = popup::soften_image(g, image, ICON_SWAP_BLUR * s * blur / zoom)?;
                    dc.SetTransform(&(windows_numerics::Matrix3x2::scale_around(zoom, zoom, *at) * page_xf));
                    put(&image, a);
                }
                dc.SetTransform(&identity);
                Ok(())
            };
            let d = gfx::Drawing::begin(dc, &identity);
            let plate = self.still.as_ref().filter(|_| resting).map(|(_, bmp)| bmp);
            g.begin_content(plate);
            if plate.is_some() {
                // 글은 캡슐 밖으로 안 나가서 자르지 않아도 같은 그림
                content()?;
            } else {
                // 그림자도 판과 같은 레이어 안이라 같이 페이드
                dc.PushLayer(&gfx::layer(alpha, None), None);
                gfx::draw_plates(g, plate_fx, &plates, None, &identity, glass)?;
                let clip: ID2D1Geometry = g.factory.CreateRoundedRectangleGeometry(&shape)?.cast()?;
                dc.PushLayer(&gfx::layer(1.0, Some(&clip)), None);
                content()?;
                dc.PopLayer();
                dc.PopLayer();
            }
            g.end_content();
            // 빛 띠를 비출 글, 판과 같은 변환과 페이드
            let lit = match &pen3 {
                Some(pen3) => self.tag.paint_shine(pen3, at3, &ride, alpha * level)?,
                None => self.lines[0].paint_shine(&pen1, at1, &ride, alpha * level)?,
            };
            // 빛나는 윗줄은 진행 글뿐, 끝나서 빠지는 동안에도 도는 빛과 박자를 맞춤
            let follow = |l: &Lights| l.shine.as_ref().map(|s| s.follow(lit, &ride, pen3.is_none().then_some(&l.run)));
            if let Some(Err(e)) = self.lights.as_ref().and_then(follow) {
                eprintln!("toast shine: {e:?}");
            }
            // 유리 효과 마스크: 판과 같은 캡슐, 같은 페이드
            g.paint_mask(&[l, t, r, b, alpha], alpha, || {
                dc.FillRoundedRectangle(&shape, &g.brush(white(1.0))?);
                Ok(())
            })?;
            d.end()?;
        }
        self.drawn_glass = glass;
        if let Some(Err(e)) = g.scene().map(|sc| sc.set_glass(glass)) {
            eprintln!("toast glass: {e:?}");
        }
        // 빛이 안 돼도 알림은 띄움
        if let Some(l) = &self.lights {
            // 결과 배지 모션이 시작되거나 이어진 결과의 판정이 다를 때 결과 빛을 한 번
            let tone = match self.motion.badge {
                Badge::Failed => Glow::Failed,
                Badge::Warning => Glow::Warning,
                _ => self.judge().unwrap_or(Glow::Done),
            };
            let end = self.motion.end_at.map(|at| (at, tone));
            if end.is_some() && self.glowed != end {
                self.glowed = end;
                if let Err(e) = l.ended(tone) {
                    eprintln!("toast lights: {e:?}");
                }
            }
            let at = rect(shape.rect.left - 0.5, shape.rect.top - 0.5, shape.rect.right + 0.5, shape.rect.bottom + 0.5);
            // 배지 가운데를 캡슐과 같이 키움 (`ride`)
            let (bx, by) = (left + BADGE_X * s, top + ch / 2.0);
            let (zoom, a, _) = self.pictures.look();
            if let Err(e) = l.place(at, alpha, (cx + (bx - cx) * k - shift, cy + (by - cy) * k), k * zoom, arc_live.then_some(alpha * a)) {
                eprintln!("toast lights: {e:?}");
            }
        }
        self.gfx.as_ref().unwrap().present()?;
        if let Some(l) = self.lights.as_ref().filter(|_| !arc_live) {
            l.hide_arc();
        }
        Ok(())
    }
}

/// `shown`에 띄운 메시지의 유지 시간을 재는 기준, 보통은 띄운 때
/// `after_fill`이면 체크로 바뀌기 시작한 때 (`BadgeMotion::since`), 같은 끝 배지가 이어 와도 이번 메시지보다 앞서진 않음
fn hold_start(after_fill: bool, motion: &BadgeMotion, shown: Instant) -> Option<Instant> {
    if after_fill { motion.since(shown).map(|at| at.max(shown)) } else { Some(shown) }
}
