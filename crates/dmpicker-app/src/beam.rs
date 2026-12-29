//! 판에 얹는 빛, 움직임은 합성기가 화면 주사율로 그리고 앱은 켜고 끄고 자리만 알려 줌
//! - `Kind::Spin`: 꼬리를 남기며 테두리를 도는 빛 (곡 목록 인식 중 알림)
//! - 아래 테두리에 스미는 은은한 빛 하나를 자리마다 다르게 움직임 ([`pose`])
//!   `Kind::Rise`는 한 번 피어오름 (검색창을 열 때)
//!   `Kind::Flow`는 버튼 쪽으로 흐르고 `Kind::Touch`는 그 빛이 닿은 버튼 (목록 인식 카드)
//!   `Kind::Glow`는 결과 색으로 피어올랐다 사라짐 (알림, 완료는 초록, 실패는 빨강, 하드·맥스는 그 판정 색)
//! - `Kind::Line`: 여러 색 빛이 아래 테두리를 좌우로 오감 (무작위로 고르기 줄)
//! - `Kind::Sweep`: 비스듬한 틈으로 판 전체를 훑는 색 빛 (성과 등록 중 가운데 창)
//!
//! 빛 조각 (타원 그라데이션)의 자리·크기는 속성 집합 값을 따라가는 식으로 묶임
//! 오가는 빛과 훑는 빛은 조각을 한 칸에 모아 그린 뒤 테두리 고리·가장자리 띠 마스크로 가림

use std::cell::{Cell, RefCell};
use std::time::{Duration, Instant};

use windows::core::{implement, Interface, Result, GUID, HSTRING, PCWSTR};
use windows::Foundation::{IPropertyValue, PropertyValue, Size, TimeSpan};
use windows::Graphics::DirectX::{DirectXAlphaMode, DirectXPixelFormat};
use windows::Graphics::Effects::{IGraphicsEffect, IGraphicsEffect_Impl, IGraphicsEffectSource, IGraphicsEffectSource_Impl};
use windows::UI::Color;
use windows::UI::Composition::*;
use windows::Win32::Foundation::{E_INVALIDARG, POINT};
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::System::WinRT::Composition::ICompositionDrawingSurfaceInterop;
use windows::Win32::System::WinRT::Graphics::Direct2D::{
    IGraphicsEffectD2D1Interop, IGraphicsEffectD2D1Interop_Impl, GRAPHICS_EFFECT_PROPERTY_MAPPING, GRAPHICS_EFFECT_PROPERTY_MAPPING_DIRECT,
};
use windows_numerics::{Matrix3x2, Vector2, Vector3};

use crate::anim::Ease;
use crate::gfx::{self, rect, rounded};
use crate::scene::Scene;

/// 나타나는 시간, 사라지는 시간 (초)
const FADE_IN: f32 = 0.6;
const FADE_OUT: f32 = 0.5;
/// 시작 카드의 빛은 다른 시트로 겹쳐 바뀌는 카드보다 늦게 남지 않게
const CARD_FADE_OUT: f32 = 0.1;
/// 한 번 보여 주던 빛을 다시 켤 때 지금 모습에서 새 움직임으로 넘어가는 시간
const CARRY: f32 = 0.4;
/// 도는 빛 한 바퀴 (초)
pub const SPIN_SECS: f32 = 1.96;
/// 도는 빛이 돈 바퀴, 합성기 식에 넣는 글 ([`Beam::expression`])
pub const LAPS: &str = "((b.angle + b.coast) / 360)";
/// 지금 판 크기 (px), `Beam::place`가 넣음
const PLATE: &str = "Vector2(p.cw, p.ch)";
/// 훑는 빛 한 바퀴 (초)와 틈 가운데가 가는 곡선, 처음엔 빠르고 끝에서 천천히
pub const SWEEP_SECS: f32 = 3.0;
pub const SWEEP_EASE: Ease = Ease(0.0, 0.0, 0.58, 1.0);
/// 틈 가운데 (x + y)가 한 바퀴에 지나는 범위, 판 가로 + 세로에 곱함
/// 양 끝은 틈 꼬리까지 판 밖이라 바퀴가 바뀌어도 안 보임
const SWEEP_PATH: (f32, f32) = (-0.65, 1.65);
/// 틈 길이 단위 z, 판 가로 + 세로에 곱함
pub const SWEEP_REACH: f32 = 0.728;

/// 결과 빛의 색
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Glow {
    Done,
    Warning,
    Failed,
    Hard,
    Max,
}

impl Glow {
    /// 게임이 쓰는 판정 이름, 판정 색이 아니면 빈 글
    pub fn judge_name(self) -> &'static str {
        match self {
            Glow::Hard => "HARD JUDGEMENT",
            Glow::Max => "MAX JUDGEMENT",
            Glow::Done | Glow::Warning | Glow::Failed => "",
        }
    }

    /// 레이트 옆에 붙이는 짧은 이름
    pub fn judge_tag(self) -> &'static str {
        self.judge_name().trim_end_matches(" JUDGEMENT")
    }

    /// 판정 이름의 글자색, 등록 알림과 최근 등록이 같음
    pub fn judge_text(self) -> D2D1_COLOR_F {
        if self == Glow::Max { D2D1_COLOR_F { r: 0.86, g: 0.55, b: 1.0, a: 0.96 } } else { D2D1_COLOR_F { r: 1.0, g: 0.42, b: 0.56, a: 0.96 } }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Spin,
    Rise,
    Flow,
    Touch,
    Glow(Glow),
    Line,
    Sweep,
}

/// 은은한 빛의 한 순간
#[derive(Clone, Copy, PartialEq, Debug)]
struct Pose {
    /// 가운데 자리, 판 너비가 1
    x: f32,
    /// 가로로 퍼진 정도, 표준편차 DIP
    spread: f32,
    /// 세기 0..1
    level: f32,
}

impl Pose {
    fn mix(self, to: Pose, k: f32) -> Pose {
        let at = |a: f32, b: f32| a + (b - a) * k;
        Pose { x: at(self.x, to.x), spread: at(self.spread, to.spread), level: at(self.level, to.level) }
    }
}

/// `a`에서 `b`까지 부드럽게 0에서 1로
fn ramp(a: f32, b: f32, v: f32) -> f32 {
    let t = ((v - a) / (b - a)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// 시작 카드에 빛이 흐르는 주기와 첫 빛까지 쉬는 시간, 열 때 바에 피어오른 빛이 잦아들 때
const FLOW_SECS: f32 = 3.8;
const FLOW_WAIT: f32 = 1.0;
/// 흐르는 빛이 가는 곡선과 멈추는 자리 (DIP, 카드 오른쪽 끝에서), 버튼 가운데
const FLOW_EASE: Ease = Ease(0.35, 0.0, 0.25, 1.0);
const FLOW_END: f32 = 72.0;
/// 결과 빛이 숨 쉬듯 오가는 주기, 밝기는 가장 밝을 때의 64 %까지만 내려감
const BREATH_SECS: f32 = 2.13;
/// 결과 빛은 돌던 빛이 잦아든 뒤에 피어오름
const GLOW_WAIT: f32 = 0.15;

/// 은은한 빛의 움직임 길이 (초)와 되풀이하는지
fn lap(kind: Kind) -> (f32, bool) {
    match kind {
        Kind::Flow | Kind::Touch => (FLOW_SECS, true),
        Kind::Rise => (1.2, false),
        _ => (GLOW_WAIT + 2.2, false),
    }
}

/// 켜고 `t`초 뒤 은은한 빛, `w`는 판 너비 (DIP), 되풀이하는 빛은 한 바퀴 안의 시각
fn pose(kind: Kind, t: f32, w: f32) -> Pose {
    // 가운데에 머무는 빛은 밝기가 반인 폭이 판의 절반쯤
    let wide = w * 0.2166;
    match kind {
        Kind::Rise => {
            let u = t - 0.1;
            Pose { x: 0.5, spread: wide * (1.0 + 0.1 * ramp(0.3, 1.1, u)), level: 0.62 * ramp(0.0, 0.27, u) * (1.0 - ramp(0.35, 1.1, u)) }
        }
        Kind::Flow => {
            let x = 36.0 + (w - FLOW_END - 36.0) * FLOW_EASE.apply((t / 2.05).min(1.0));
            Pose { x: x / w, spread: 46.0 + 14.0 * ramp(0.4, 1.9, t), level: 0.6 * ramp(0.0, 0.5, t) * (1.0 - ramp(1.6, 2.5, t)) }
        }
        Kind::Touch => Pose { x: 0.5, spread: 40.0, level: 0.4 * ramp(1.25, 2.0, t) * (1.0 - ramp(2.35, 3.5, t)) },
        _ => {
            let u = t - GLOW_WAIT;
            let (up, out) = (ramp(0.0, 0.32, u), ramp(1.1, 2.2, u));
            let breath = 0.82 + 0.18 * (std::f32::consts::TAU * (u - 0.32) / BREATH_SECS).cos();
            Pose { x: 0.5, spread: wide * (0.92 + 0.08 * up + 0.1 * out), level: 0.52 * up * breath * (1.0 - out) }
        }
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum State {
    Off,
    On,
    /// 이 시각부터 사라짐 (끔, 또는 한 번 보여 주기가 끝남), 다 사라지면 `settle`이 움직임을 멈춤
    Fading(Instant),
}

/// 빛 하나: 창의 위 층 (판 밖으로 번지는 빛은 아래 층에도)에 붙은 비주얼과 그 움직임
pub struct Beam {
    kind: Kind,
    /// 만든 판 너비 (DIP)
    width: f32,
    /// 한 번 보여 주는 빛을 켠 때, 그때 이미 보이고 있었으면 그 모습
    played: Cell<Option<(Instant, Option<Pose>)>>,
    compositor: Compositor,
    over: ContainerVisual,
    under: Option<ContainerVisual>,
    parents: (ContainerVisual, ContainerVisual),
    props: CompositionPropertySet,
    /// 켤 때 다시 거는 움직임 (대상, 속성 이름, 애니메이션)
    motion: Vec<(CompositionObject, HSTRING, CompositionAnimation)>,
    /// 도는 빛이 끝날 때만 보이는 결과 색 층, 그렇게 끝나기 시작한 때와 방식
    ends: Vec<ContainerVisual>,
    ending: Cell<Option<(Instant, &'static Finish)>>,
    /// 앞서 미끄러진 각도 (도), 다시 돌 때 멈춘 자리에서 이어 가려고 더함
    slid: Cell<f32>,
    /// 도는 각도 (도): 마지막으로 멈춘 값과, 돌고 있으면 그때부터 돌기 시작한 때
    lap: Cell<(f32, Option<Instant>)>,
    /// 만든 크기 (px), 아래 층은 이 크기에서 늘려서 맞춤
    size: (f32, f32),
    /// 지금 판 크기 (px), 위 층 모양은 늘리지 않고 이 크기로 다시 잡음 (속성 `cw`·`ch`)
    now: Cell<(f32, f32)>,
    state: Cell<State>,
    alpha: Cell<f32>,
}

impl Drop for Beam {
    fn drop(&mut self) {
        let _ = self.parents.0.Children().and_then(|c| c.Remove(&self.over));
        if let Some(u) = &self.under {
            let _ = self.parents.1.Children().and_then(|c| c.Remove(u));
        }
    }
}

impl Beam {
    /// `w`×`h` (px) 모서리 `radius`인 판에 씌울 빛, `s`는 DIP당 px
    pub fn new(scene: &Scene, kind: Kind, w: f32, h: f32, radius: f32, s: f32) -> Result<Self> {
        let c = &scene.compositor;
        let props = c.CreatePropertySet()?;
        props.InsertScalar(&HSTRING::from("fade"), 0.0)?;
        props.InsertScalar(&HSTRING::from("alpha"), 1.0)?;
        props.InsertScalar(&HSTRING::from("cw"), w)?;
        props.InsertScalar(&HSTRING::from("ch"), h)?;
        let m = Make { c, graphics: &scene.graphics, props: &props, w, h, s, motion: RefCell::new(Vec::new()) };
        let over = c.CreateContainerVisual()?;
        over.SetSize(Vector2 { X: w, Y: h })?;
        let mut ends = Vec::new();
        let under = match kind {
            Kind::Line => {
                m.line(&over, radius)?;
                None
            }
            Kind::Sweep => {
                m.sweep(&over, radius)?;
                None
            }
            // 버튼은 카드 안에 있어서 판 아래로 번질 데가 없음
            Kind::Touch => {
                m.soft(&over, None, radius, kind)?;
                None
            }
            _ => {
                let under = c.CreateContainerVisual()?;
                under.SetSize(Vector2 { X: w, Y: h })?;
                if kind == Kind::Spin { ends = m.spin(&over, &under, radius)? } else { m.soft(&over, Some(&under), radius, kind)? }
                Some(under)
            }
        };
        over.SetIsVisible(false)?;
        scene.over.Children()?.InsertAtTop(&over)?;
        if let Some(u) = &under {
            u.SetIsVisible(false)?;
            scene.under.Children()?.InsertAtTop(u)?;
        }
        let motion = m.motion.into_inner();
        Ok(Self {
            kind,
            width: w / s,
            played: Cell::new(None),
            compositor: c.clone(),
            over,
            under,
            parents: (scene.over.clone(), scene.under.clone()),
            props,
            motion,
            ends,
            ending: Cell::new(None),
            slid: Cell::new(0.0),
            lap: Cell::new((0.0, None)),
            size: (w, h),
            now: Cell::new((w, h)),
            state: Cell::new(State::Off),
            alpha: Cell::new(1.0),
        })
    }

    /// 판이 지금 있는 자리 (창 좌표 px), `alpha`는 판의 불투명도 (열고 닫을 때의 페이드)
    /// 판이 커지고 줄면 위 층은 그 크기로 모양을 다시 잡음, 늘리면 둥근 모서리가 판과 어긋남
    pub fn place(&self, at: D2D_RECT_F, alpha: f32) -> Result<()> {
        let (w, h) = (at.right - at.left, at.bottom - at.top);
        let offset = Vector3 { X: at.left, Y: at.top, Z: 0.0 };
        self.over.SetOffset(offset)?;
        // 아래 층은 넓게 흐린 빛뿐이라 늘려도 티가 안 남
        if let Some(u) = &self.under {
            u.SetOffset(offset)?;
            u.SetScale(Vector3 { X: w / self.size.0, Y: h / self.size.1, Z: 1.0 })?;
        }
        if self.now.get() != (w, h) {
            self.now.set((w, h));
            self.props.InsertScalar(&HSTRING::from("cw"), w)?;
            self.props.InsertScalar(&HSTRING::from("ch"), h)?;
        }
        if (alpha - self.alpha.get()).abs() > 1.0 / 256.0 {
            self.alpha.set(alpha);
            self.props.InsertScalar(&HSTRING::from("alpha"), alpha)?;
        }
        Ok(())
    }

    /// 켜고 끔, 켜는 동안 계속 움직임
    pub fn set(&self, on: bool) -> Result<()> {
        match (on, self.state.get()) {
            (true, State::On) | (false, State::Off) | (false, State::Fading(_)) => Ok(()),
            // 지금 밝기에서 이어감 (사라지는 중에 다시 켜도 튀지 않게)
            (true, _) => {
                self.start()?;
                if let Some((at, end)) = self.ending.take() {
                    self.turn_again(end.coast(at.elapsed().as_secs_f32()))?;
                }
                self.fade(&[(1.0, 1.0)], FADE_IN)?;
                self.state.set(State::On);
                Ok(())
            }
            (false, State::On) => self.fade_out(),
        }
    }

    /// 지금 밝기에서 사라짐, 한 번 보여 주던 빛 (`play`)도 남은 시간을 안 채움
    /// 이미 사라지는 중이면 그대로 둠, 자주 불러도 끝이 안 밀림
    pub fn fade_out(&self) -> Result<()> {
        match self.state.get() {
            State::Off => return Ok(()),
            State::Fading(at) if at <= Instant::now() => return Ok(()),
            _ => {}
        }
        self.fade(&[(1.0, 0.0)], self.fade_out_secs())?;
        self.state.set(State::Fading(Instant::now()));
        Ok(())
    }

    /// 서서히 나타나지 않고 바로 다 보이게 켬, 스스로 밝아지며 시작하는 빛이라 튀지 않음
    pub fn show(&self) -> Result<()> {
        self.start()?;
        let fade = HSTRING::from("fade");
        self.props.StopAnimation(&fade)?;
        self.props.InsertScalar(&fade, 1.0)?;
        self.state.set(State::On);
        Ok(())
    }

    /// 처음부터 한 번 보여 줌, 아직 보이던 중이면 지금 모습에서 이어짐
    pub fn play(&self) -> Result<()> {
        let now = Instant::now();
        let from = self.played.get().filter(|_| !self.gone()).map(|(at, from)| self.posed(from, (now - at).as_secs_f32()));
        let (secs, _) = lap(self.kind);
        let (c, linear) = (&self.compositor, self.compositor.CreateLinearEasingFunction()?);
        for (name, pick) in POSE {
            let keys = samples(secs, |t| pick(self.posed(from, t)));
            if still(&keys) {
                continue;
            }
            let a = c.CreateScalarKeyFrameAnimation()?;
            for (at, v) in keys {
                a.InsertKeyFrameWithEasingFunction(at, v, &linear)?;
            }
            a.SetDuration(ts(secs))?;
            self.props.StartAnimation(&HSTRING::from(name), &a)?;
        }
        if from.is_some() {
            self.fade(&[(1.0, 1.0)], CARRY)?;
            self.start()?;
        } else {
            self.show()?;
        }
        self.played.set(Some((now, from)));
        self.state.set(State::Fading(now + Duration::from_secs_f32(secs - FADE_OUT)));
        Ok(())
    }

    /// 돌던 빛을 결과 빛으로 끝냄: 달리던 빠르기에서 느려지며 결과 색으로 물들고 사라짐
    /// 돌고 있지 않았거나 물들일 색이 없는 결과면 아무것도 안 하고 false
    pub fn finish(&self, tone: Glow) -> Result<bool> {
        let Some(end) = FINISH.iter().find(|f| f.tone == tone).filter(|_| self.kind == Kind::Spin && self.state.get() == State::On) else {
            return Ok(false);
        };
        // 멈춘 각도에 미끄러지는 각도를 더함, 도는 움직임은 멈춰도 지금 값이 남음
        self.props.StopAnimation(&HSTRING::from("angle"))?;
        self.turn(false);
        let secs = end.secs();
        let (c, linear) = (&self.compositor, self.compositor.CreateLinearEasingFunction()?);
        let slide = c.CreateScalarKeyFrameAnimation()?;
        for (at, v) in samples(secs, |t| self.slid.get() + end.coast(t)) {
            slide.InsertKeyFrameWithEasingFunction(at, v, &linear)?;
        }
        slide.SetDuration(ts(secs))?;
        self.props.StartAnimation(&HSTRING::from("coast"), &slide)?;
        self.glide(end.name, &[(end.tint, 1.0)])?;
        if end.even {
            self.glide("even", &[(0.05, 0.0), (1.1, 1.0)])?;
        }
        self.glide("fade", end.fade)?;
        for v in &self.ends {
            v.SetIsVisible(true)?;
        }
        let now = Instant::now();
        self.ending.set(Some((now, end)));
        self.state.set(State::Fading(now + Duration::from_secs_f32(secs - FADE_OUT)));
        Ok(true)
    }

    /// `by`도 미끄러진 자리에서 다시 돌고 결과 색을 거둠
    fn turn_again(&self, by: f32) -> Result<()> {
        let coast = HSTRING::from("coast");
        self.slid.set((self.slid.get() + by) % 360.0);
        self.props.StopAnimation(&coast)?;
        self.props.InsertScalar(&coast, self.slid.get())?;
        self.turn(true);
        for (obj, name, anim) in &self.motion {
            obj.StartAnimation(name, anim)?;
        }
        for name in FINISH.iter().map(|f| f.name).chain(["even"]) {
            self.glide(name, &[(CARRY, 0.0)])?;
        }
        Ok(())
    }

    /// 속성 집합의 `name`을 지금 값에서 `keys` (초, 값)대로, 구간마다 부드럽게 출발하고 멈춤 (`ramp`와 같은 곡선)
    fn glide(&self, name: &str, keys: &[(f32, f32)]) -> Result<()> {
        let c = &self.compositor;
        let a = c.CreateScalarKeyFrameAnimation()?;
        let ease = c.CreateCubicBezierEasingFunction(Vector2 { X: 1.0 / 3.0, Y: 0.0 }, Vector2 { X: 2.0 / 3.0, Y: 1.0 })?;
        let secs = keys[keys.len() - 1].0;
        for &(at, v) in keys {
            a.InsertKeyFrameWithEasingFunction(at / secs, v, &ease)?;
        }
        a.SetDuration(ts(secs))?;
        self.props.StartAnimation(&HSTRING::from(name), &a)
    }

    /// `from`에서 이어 켠 빛의 `t`초 뒤 모습
    fn posed(&self, from: Option<Pose>, t: f32) -> Pose {
        let to = pose(self.kind, t, self.width);
        from.map_or(to, |from| from.mix(to, ramp(0.0, CARRY, t)))
    }

    /// 도는 빛에 박자를 맞춘 빛 띠의 진행 (0..1), 빛이 아래 가운데를 지날 때 띠가 글 가운데를 지남
    /// 위쪽 테두리를 지나는 동안엔 띠가 글 밖에 있어서 둘이 겹쳐 보이지 않음
    pub fn beat(&self) -> Result<ExpressionAnimation> {
        self.expression(&format!("Mod({LAPS} + {SPIN_PEAK}, 1)"))
    }

    /// 이 빛의 속성을 `b`로 읽는 식, 돈 바퀴는 [`LAPS`]
    pub fn expression(&self, text: &str) -> Result<ExpressionAnimation> {
        let e = self.compositor.CreateExpressionAnimationWithExpression(&HSTRING::from(text))?;
        e.SetReferenceParameter(&HSTRING::from("b"), &self.props)?;
        Ok(e)
    }

    /// [`Beam::beat`]의 지금 값, 앱이 띠를 직접 그릴 때 씀
    pub fn beat_now(&self) -> f32 {
        (self.laps() + SPIN_PEAK).fract()
    }

    /// [`LAPS`]의 지금 값
    pub fn laps(&self) -> f32 {
        let coast = self.ending.get().map_or(0.0, |(at, end)| end.coast(at.elapsed().as_secs_f32()));
        (self.turned() + self.slid.get() + coast) / 360.0
    }

    fn turned(&self) -> f32 {
        let (from, since) = self.lap.get();
        (from + since.map_or(0.0, |at| at.elapsed().as_secs_f32() / SPIN_SECS * 360.0)) % 360.0
    }

    /// 돌기 시작하거나 멈춘 때를 적어 둠
    fn turn(&self, on: bool) {
        self.lap.set((self.turned(), on.then(Instant::now)));
    }

    pub fn turning(&self) -> bool {
        self.lap.get().1.is_some()
    }

    /// 지금까지 돈 시간을 빼고 다시 잼
    pub fn turn_from_now(&self) {
        let (from, since) = self.lap.get();
        self.lap.set((from, since.map(|_| Instant::now())));
    }

    fn fade_out_secs(&self) -> f32 {
        if matches!(self.kind, Kind::Flow | Kind::Touch) { CARD_FADE_OUT } else { FADE_OUT }
    }

    /// 꺼졌거나 다 사라져서 안 보임
    pub fn gone(&self) -> bool {
        match self.state.get() {
            State::Off => true,
            State::Fading(at) => at.elapsed().as_secs_f32() >= self.fade_out_secs(),
            State::On => false,
        }
    }

    /// 다 사라진 빛의 움직임을 멈춤, 주기 타이머에서 부름
    /// 안 멈추면 안 보이는 빛도 합성기가 계속 돌림
    pub fn settle(&self) {
        if self.gone() {
            self.stop();
        }
    }

    /// 바로 숨기고 움직임을 멈춤 (창을 숨길 때)
    pub fn stop(&self) {
        if self.state.get() == State::Off {
            return;
        }
        self.state.set(State::Off);
        self.turn(false);
        if self.played.take().is_some() {
            for (name, _) in POSE {
                let _ = self.props.StopAnimation(&HSTRING::from(name));
            }
        }
        for (obj, name, _) in &self.motion {
            let _ = obj.StopAnimation(name);
        }
        let _ = self.props.StopAnimation(&HSTRING::from("fade"));
        let _ = self.props.InsertScalar(&HSTRING::from("fade"), 0.0);
        self.slid.set(0.0);
        if !self.ends.is_empty() {
            self.ending.set(None);
            for name in FINISH.iter().map(|f| f.name).chain(["even", "coast"]).map(HSTRING::from) {
                let _ = self.props.StopAnimation(&name);
                let _ = self.props.InsertScalar(&name, 0.0);
            }
        }
        for v in &self.ends {
            let _ = v.SetIsVisible(false);
        }
        for v in std::iter::once(&self.over).chain(&self.under) {
            let _ = v.SetIsVisible(false);
        }
    }

    fn start(&self) -> Result<()> {
        if self.state.get() == State::Off {
            self.turn(true);
            for (obj, name, anim) in &self.motion {
                obj.StartAnimation(name, anim)?;
            }
        }
        for v in std::iter::once(&self.over).chain(&self.under) {
            v.SetIsVisible(true)?;
        }
        Ok(())
    }

    /// 나타남 정도 (0..1)를 지금 값에서 `keys` (진행, 값)대로, 구간마다 ease 곡선 (0.25, 0.1, 0.25, 1)
    fn fade(&self, keys: &[(f32, f32)], secs: f32) -> Result<()> {
        let c = &self.compositor;
        let a = c.CreateScalarKeyFrameAnimation()?;
        let ease = c.CreateCubicBezierEasingFunction(Vector2 { X: 0.25, Y: 0.1 }, Vector2 { X: 0.25, Y: 1.0 })?;
        for &(at, v) in keys {
            a.InsertKeyFrameWithEasingFunction(at, v, &ease)?;
        }
        a.SetDuration(ts(secs))?;
        self.props.StartAnimation(&HSTRING::from("fade"), &a)
    }
}

/// 속성 집합에 넣는 은은한 빛의 값
type Pick = (&'static str, fn(Pose) -> f32);
const POSE: [Pick; 3] = [("x", |p| p.x), ("spread", |p| p.spread), ("level", |p| p.level)];

/// `f`를 60분의 1초마다 재서 (진행, 값)으로, 사이는 직선으로 이어도 눈에 안 띔
fn samples(secs: f32, f: impl Fn(f32) -> f32) -> Vec<(f32, f32)> {
    let n = (secs * 60.0).ceil() as usize;
    (0..=n).map(|i| i as f32 / n as f32).map(|at| (at, f(at * secs))).collect()
}

/// 처음부터 끝까지 같은 값, 합성기가 매 화면 계산하지 않게 움직임을 안 검
fn still(keys: &[(f32, f32)]) -> bool {
    keys.iter().all(|k| k.1 == keys[0].1)
}

/// 키프레임 사이 곡선: 직선, ease-in-out, 앱도 같은 값을 계산하는 곡선
#[derive(Clone, Copy)]
enum Curve {
    Linear,
    InOut,
    Bezier(Ease),
}

/// 훑는 빛을 켜고 `secs`초 뒤 틈 가운데의 (x + y), 판 왼쪽 위 기준 px, 판은 `w`×`h` px
pub fn sweep_gap(secs: f32, w: f32, h: f32) -> f32 {
    let t = SWEEP_EASE.apply((secs / SWEEP_SECS).fract());
    (w + h) * (SWEEP_PATH.0 + (SWEEP_PATH.1 - SWEEP_PATH.0) * t)
}

/// 초를 합성기 시간 (100 ns 단위)으로
pub fn ts(secs: f32) -> TimeSpan {
    TimeSpan { Duration: (secs * 10_000_000.0) as i64 }
}

/// 숫자를 식에 더하기·빼기로 붙임 (" + 2", " - 2")
fn plus(v: f32) -> String {
    if v >= 0.0 {
        format!(" + {v}")
    } else {
        format!(" - {}", -v)
    }
}

/// 색 (0..255)과 불투명도 (0..1)를 합성기 색으로
pub fn rgb(c: [f32; 3], a: f32) -> Color {
    let b = |v: f32| (v.clamp(0.0, 255.0)).round() as u8;
    Color { A: (a.clamp(0.0, 1.0) * 255.0).round() as u8, R: b(c[0]), G: b(c[1]), B: b(c[2]) }
}

/// 효과에 넘기는 속성 값
pub(crate) enum Prop {
    F32(f32),
    U32(u32),
}

/// 합성기가 프레임마다 적용하는 Direct2D 효과 (흐림, 색 회전, 채도)
/// 이름 붙인 속성 (`named`)은 합성기 애니메이션으로 움직임
#[implement(IGraphicsEffect, IGraphicsEffectSource, IGraphicsEffectD2D1Interop)]
pub(crate) struct Fx {
    name: RefCell<HSTRING>,
    id: GUID,
    props: Vec<Prop>,
    named: Vec<(&'static str, u32)>,
    sources: Vec<IGraphicsEffectSource>,
}

impl Fx {
    pub(crate) fn make(name: &str, id: GUID, props: Vec<Prop>, named: Vec<(&'static str, u32)>, sources: Vec<IGraphicsEffectSource>) -> IGraphicsEffect {
        Fx { name: RefCell::new(HSTRING::from(name)), id, props, named, sources }.into()
    }
}

impl IGraphicsEffect_Impl for Fx_Impl {
    fn Name(&self) -> Result<HSTRING> {
        Ok(self.name.borrow().clone())
    }
    fn SetName(&self, name: &HSTRING) -> Result<()> {
        *self.name.borrow_mut() = name.clone();
        Ok(())
    }
}

impl IGraphicsEffectSource_Impl for Fx_Impl {}

impl IGraphicsEffectD2D1Interop_Impl for Fx_Impl {
    fn GetEffectId(&self) -> Result<GUID> {
        Ok(self.id)
    }
    fn GetNamedPropertyMapping(&self, name: &PCWSTR, index: *mut u32, mapping: *mut GRAPHICS_EFFECT_PROPERTY_MAPPING) -> Result<()> {
        let name = unsafe { name.to_string() }.unwrap_or_default();
        let Some(&(_, i)) = self.named.iter().find(|(n, _)| *n == name) else { return Err(E_INVALIDARG.into()) };
        unsafe {
            *index = i;
            *mapping = GRAPHICS_EFFECT_PROPERTY_MAPPING_DIRECT;
        }
        Ok(())
    }
    fn GetPropertyCount(&self) -> Result<u32> {
        Ok(self.props.len() as u32)
    }
    fn GetProperty(&self, index: u32) -> Result<IPropertyValue> {
        match self.props.get(index as usize) {
            Some(Prop::F32(v)) => PropertyValue::CreateSingle(*v)?.cast(),
            Some(Prop::U32(v)) => PropertyValue::CreateUInt32(*v)?.cast(),
            None => Err(E_INVALIDARG.into()),
        }
    }
    fn GetSource(&self, index: u32) -> Result<IGraphicsEffectSource> {
        self.sources.get(index as usize).cloned().ok_or_else(|| E_INVALIDARG.into())
    }
    fn GetSourceCount(&self) -> Result<u32> {
        Ok(self.sources.len() as u32)
    }
}

/// 타원 그라데이션 조각: 멈춤점 (위치, 색), 가운데·반지름·불투명도는 속성 집합 `p`를 따라가는 식
struct Spot {
    stops: Vec<(f32, Color)>,
    center: String,
    radius: String,
    opacity: Option<String>,
}

/// 빛 조립용, `w`·`h`는 판 크기 (px), `s`는 DIP당 px
struct Make<'a> {
    c: &'a Compositor,
    graphics: &'a CompositionGraphicsDevice,
    props: &'a CompositionPropertySet,
    w: f32,
    h: f32,
    s: f32,
    motion: RefCell<Vec<(CompositionObject, HSTRING, CompositionAnimation)>>,
}

impl Make<'_> {
    fn sprite(&self, w: f32, h: f32, brush: &CompositionBrush) -> Result<SpriteVisual> {
        let v = self.c.CreateSpriteVisual()?;
        v.SetSize(Vector2 { X: w, Y: h })?;
        v.SetBrush(brush)?;
        Ok(v)
    }

    fn holder(&self, w: f32, h: f32) -> Result<ContainerVisual> {
        let v = self.c.CreateContainerVisual()?;
        v.SetSize(Vector2 { X: w, Y: h })?;
        Ok(v)
    }

    /// 지금 판 크기를 따라가는 스프라이트
    fn plate_sprite(&self, brush: &CompositionBrush) -> Result<SpriteVisual> {
        let v = self.c.CreateSpriteVisual()?;
        v.SetBrush(brush)?;
        self.bind(&v.cast()?, "Size", PLATE)?;
        Ok(v)
    }

    fn plate_holder(&self) -> Result<ContainerVisual> {
        let v = self.c.CreateContainerVisual()?;
        self.bind(&v.cast()?, "Size", PLATE)?;
        Ok(v)
    }

    /// 비주얼 묶음을 지금 판 크기만큼 한 장의 표면으로 (겹 마스크·효과를 한 번에 씌우려고)
    fn plate_surface(&self, v: &ContainerVisual) -> Result<CompositionBrush> {
        let vs = self.c.CreateVisualSurface()?;
        vs.SetSourceVisual(v)?;
        self.bind(&vs.cast()?, "SourceSize", PLATE)?;
        self.c.CreateSurfaceBrushWithSurface(&vs)?.cast()
    }

    fn masked(&self, source: &CompositionBrush, mask: &CompositionBrush) -> Result<CompositionBrush> {
        let m = self.c.CreateMaskBrush()?;
        m.SetSource(source)?;
        m.SetMask(mask)?;
        m.cast()
    }

    /// 두 마스크를 곱한 마스크 (표면으로)
    fn both(&self, a: &CompositionBrush, b: &CompositionBrush) -> Result<CompositionBrush> {
        let hold = self.plate_holder()?;
        hold.Children()?.InsertAtTop(&self.plate_sprite(&self.masked(a, b)?)?)?;
        self.plate_surface(&hold)
    }

    /// 한 번 그려 두는 모양 (px), Direct2D로 그림
    fn drawn(&self, w: f32, h: f32, paint: impl FnOnce(&ID2D1DeviceContext) -> Result<()>) -> Result<CompositionBrush> {
        let surface = self.graphics.CreateDrawingSurface(
            Size { Width: w.ceil(), Height: h.ceil() },
            DirectXPixelFormat::B8G8R8A8UIntNormalized,
            DirectXAlphaMode::Premultiplied,
        )?;
        unsafe {
            let interop: ICompositionDrawingSurfaceInterop = surface.cast()?;
            let mut at = POINT::default();
            let dc: ID2D1DeviceContext = interop.BeginDraw(None, &mut at)?;
            dc.SetTransform(&Matrix3x2 { M11: 1.0, M12: 0.0, M21: 0.0, M22: 1.0, M31: at.x as f32, M32: at.y as f32 });
            dc.Clear(Some(&gfx::color(0.0, 0.0, 0.0, 0.0)));
            let r = paint(&dc);
            interop.EndDraw()?;
            r?;
        }
        // 표면은 정수 크기라 늘이지 않고 왼쪽 위에 맞춤
        let b = self.c.CreateSurfaceBrushWithSurface(&surface)?;
        b.SetStretch(CompositionStretch::None)?;
        b.SetHorizontalAlignmentRatio(0.0)?;
        b.SetVerticalAlignmentRatio(0.0)?;
        b.cast()
    }

    /// 판 크기로 그려 두고 판이 커지고 줄면 같이 늘어나는 그림, 흐린 모양에만 씀
    fn stretched(&self, paint: impl FnOnce(&ID2D1DeviceContext) -> Result<()>) -> Result<CompositionBrush> {
        let b = self.drawn(self.w, self.h, paint)?;
        self.bind(&b.cast()?, "Scale", &format!("Vector2(p.cw / {}, p.ch / {})", self.w, self.h))?;
        Ok(b)
    }

    /// 속성 집합 `p`를 따라가는 식
    fn expr(&self, text: &str) -> Result<ExpressionAnimation> {
        let e = self.c.CreateExpressionAnimationWithExpression(&HSTRING::from(text))?;
        e.SetReferenceParameter(&HSTRING::from("p"), self.props)?;
        Ok(e)
    }

    fn bind(&self, obj: &CompositionObject, prop: &str, text: &str) -> Result<()> {
        obj.StartAnimation(&HSTRING::from(prop), &self.expr(text)?)
    }

    fn ease(&self, curve: Curve) -> Result<CompositionEasingFunction> {
        let bezier = |a: f32, b: f32| self.c.CreateCubicBezierEasingFunction(Vector2 { X: a, Y: 0.0 }, Vector2 { X: b, Y: 1.0 })?.cast();
        match curve {
            Curve::Linear => self.c.CreateLinearEasingFunction()?.cast(),
            Curve::InOut => bezier(0.42, 0.58),
            Curve::Bezier(Ease(a, b, c, d)) => self.c.CreateCubicBezierEasingFunction(Vector2 { X: a, Y: b }, Vector2 { X: c, Y: d })?.cast(),
        }
    }

    /// 켤 때마다 다시 거는 반복 움직임 (속성 집합의 `name`을 `keys`대로, 구간마다 `curve`)
    fn motion(&self, name: &str, secs: f32, keys: &[(f32, f32)], curve: Curve, delay: f32) -> Result<()> {
        self.props.InsertScalar(&HSTRING::from(name), keys[0].1)?;
        let a = self.c.CreateScalarKeyFrameAnimation()?;
        let ease = self.ease(curve)?;
        for &(at, v) in keys {
            a.InsertKeyFrameWithEasingFunction(at, v, &ease)?;
        }
        a.SetDuration(ts(secs))?;
        a.SetIterationBehavior(AnimationIterationBehavior::Forever)?;
        if delay > 0.0 {
            a.SetDelayTime(ts(delay))?;
            a.SetDelayBehavior(AnimationDelayBehavior::SetInitialValueBeforeDelay)?;
        }
        self.motion.borrow_mut().push((self.props.cast()?, HSTRING::from(name), a.cast()?));
        Ok(())
    }

    /// 조각의 그라데이션 붓
    fn radial(&self, spot: &Spot) -> Result<CompositionBrush> {
        let b = self.c.CreateRadialGradientBrush()?;
        b.SetMappingMode(CompositionMappingMode::Absolute)?;
        for &(o, color) in &spot.stops {
            b.ColorStops()?.Append(&self.c.CreateColorGradientStopWithOffsetAndColor(o, color)?)?;
        }
        let bo: CompositionObject = b.cast()?;
        self.bind(&bo, "EllipseCenter", &spot.center)?;
        self.bind(&bo, "EllipseRadius", &spot.radius)?;
        b.cast()
    }

    /// 조각들을 한 칸에 모음, `size`가 없으면 지금 판 크기, `extra`는 맨 위에 덮는 그림
    fn group(&self, spots: &[Spot], size: Option<(f32, f32)>, extra: Option<&CompositionBrush>) -> Result<ContainerVisual> {
        let sprite = |b: &CompositionBrush| match size {
            Some((w, h)) => self.sprite(w, h, b),
            None => self.plate_sprite(b),
        };
        let hold = match size {
            Some((w, h)) => self.holder(w, h)?,
            None => self.plate_holder()?,
        };
        for spot in spots {
            let v = sprite(&self.radial(spot)?)?;
            if let Some(o) = &spot.opacity {
                self.bind(&v.cast()?, "Opacity", o)?;
            }
            hold.Children()?.InsertAtTop(&v)?;
        }
        if let Some(e) = extra {
            hold.Children()?.InsertAtTop(&sprite(e)?)?;
        }
        Ok(hold)
    }

    /// 흐림 뒤 색 회전, `blur`는 흐림 표준편차 px (0이면 안 흐림), 색 회전은 폭 °와 주기 초
    fn effect(&self, source: &CompositionBrush, blur: f32, (range, period): (f32, f32)) -> Result<CompositionBrush> {
        let mut src: IGraphicsEffectSource = CompositionEffectSourceParameter::Create(&HSTRING::from("source"))?.cast()?;
        if blur > 0.0 {
            src = Fx::make(
                "Blur",
                CLSID_D2D1GaussianBlur,
                vec![Prop::F32(blur), Prop::U32(D2D1_GAUSSIANBLUR_OPTIMIZATION_BALANCED.0 as u32), Prop::U32(D2D1_BORDER_MODE_SOFT.0 as u32)],
                vec![],
                vec![src],
            )
            .cast()?;
        }
        let fx = Fx::make("Hue", CLSID_D2D1HueRotation, vec![Prop::F32(-range)], vec![("Angle", 0)], vec![src]);
        let names = windows_collections::IIterable::<HSTRING>::from(vec![HSTRING::from("Hue.Angle")]);
        let brush = self.c.CreateEffectFactoryWithProperties(&fx, &names)?.CreateBrush()?;
        let a = self.c.CreateScalarKeyFrameAnimation()?;
        let ease = self.ease(Curve::InOut)?;
        for (k, v) in [(0.0, -range), (0.5, range), (1.0, -range)] {
            a.InsertKeyFrameWithEasingFunction(k, v, &ease)?;
        }
        a.SetDuration(ts(period))?;
        a.SetIterationBehavior(AnimationIterationBehavior::Forever)?;
        self.motion.borrow_mut().push((brush.cast()?, HSTRING::from("Hue.Angle"), a.cast()?));
        brush.SetSourceParameter(&HSTRING::from("source"), source)?;
        brush.cast()
    }

    /// 빛 자리를 따라가는 흰 타원 마스크, 알파는 가운데 1, `mid`에서 0.5, 끝 0
    fn spot_mask(&self, mid: f32, rx: &str, ry: &str) -> Result<CompositionBrush> {
        let b = self.c.CreateRadialGradientBrush()?;
        b.SetMappingMode(CompositionMappingMode::Absolute)?;
        for (o, a) in [(0.0, 1.0), (mid, 0.5), (1.0, 0.0)] {
            b.ColorStops()?.Append(&self.c.CreateColorGradientStopWithOffsetAndColor(o, rgb([255.0; 3], a))?)?;
        }
        let bo: CompositionObject = b.cast()?;
        self.bind(&bo, "EllipseCenter", "Vector2(p.x * p.cw, p.ch)")?;
        self.bind(&bo, "EllipseRadius", &format!("Vector2({rx} * {s}, {ry} * {s})", s = self.s))?;
        b.cast()
    }

    /// 판 테두리의 `thick` px 고리 (바깥 모서리 `outer`), 지금 판 크기로 그려서 모서리가 판과 맞음
    fn ring(&self, outer: f32, thick: f32) -> Result<CompositionBrush> {
        self.plate_surface(&self.rim(outer, thick, &self.c.CreateColorBrushWithColor(rgb([255.0; 3], 1.0))?.cast()?)?.cast()?)
    }

    /// 판 가장자리 안쪽에 `thick` px 굵기 선을 `ink`로 그음
    fn rim(&self, outer: f32, thick: f32, ink: &CompositionBrush) -> Result<ShapeVisual> {
        let g = self.c.CreateRoundedRectangleGeometry()?;
        g.SetOffset(Vector2 { X: thick / 2.0, Y: thick / 2.0 })?;
        let go: CompositionObject = g.cast()?;
        self.bind(&go, "Size", &format!("Vector2(Max(p.cw - {thick}, 0), Max(p.ch - {thick}, 0))"))?;
        let r = format!("Max({} - {}, 0)", corner(outer), thick / 2.0);
        self.bind(&go, "CornerRadius", &format!("Vector2({r}, {r})"))?;
        let shape = self.c.CreateSpriteShapeWithGeometry(&g)?;
        shape.SetStrokeBrush(ink)?;
        shape.SetStrokeThickness(thick)?;
        let v = self.c.CreateShapeVisual()?;
        self.bind(&v.cast()?, "Size", PLATE)?;
        v.Shapes()?.Append(&shape)?;
        Ok(v)
    }

    /// 가장자리 띠: 위아래·좌우 28 DIP에서 흐려지는 두 띠를 더함
    fn edges(&self) -> Result<CompositionBrush> {
        self.stretched(|dc| unsafe { self.paint_edges(dc, 28.0 * self.s, D2D1_PRIMITIVE_BLEND_ADD) })
    }

    /// 가장자리 띠를 Direct2D로: 위아래·좌우 `e` px에서 흐려지는 두 띠를 `blend`로 겹침
    unsafe fn paint_edges(&self, dc: &ID2D1DeviceContext, e: f32, blend: D2D1_PRIMITIVE_BLEND) -> Result<()> {
        let (w, h) = (self.w, self.h);
        let band = |len: f32| {
            let a = (e / len).min(1.0);
            let b = ((len - e) / len).max(a);
            [(0.0, 1.0), (a, 0.0), (b, 0.0), (1.0, 1.0)].map(|(position, al)| D2D1_GRADIENT_STOP { position, color: gfx::white(al) })
        };
        let full = rect(0.0, 0.0, w, h);
        dc.FillRectangle(&full, &gfx::gradient(dc, &band(h), gfx::pt(0.0, 0.0), gfx::pt(0.0, h))?);
        dc.SetPrimitiveBlend(blend);
        dc.FillRectangle(&full, &gfx::gradient(dc, &band(w), gfx::pt(0.0, 0.0), gfx::pt(w, 0.0))?);
        dc.SetPrimitiveBlend(D2D1_PRIMITIVE_BLEND_SOURCE_OVER);
        Ok(())
    }

    /// 그리는 중인 `dc`의 타깃을 잠깐 바꿔 `paint`를 명령 목록에 단위 변환으로 기록
    unsafe fn listed(&self, dc: &ID2D1DeviceContext, paint: impl FnOnce() -> Result<()>) -> Result<ID2D1CommandList> {
        let cl = dc.CreateCommandList()?;
        let home = dc.GetTarget()?;
        let mut place = Matrix3x2::identity();
        dc.GetTransform(&mut place);
        dc.SetTransform(&Matrix3x2::identity());
        dc.SetTarget(&cl);
        let r = paint();
        cl.Close()?;
        dc.SetTarget(&home);
        dc.SetTransform(&place);
        r.map(|()| cl)
    }

    /// 판 모양 (모서리 `radius`)
    unsafe fn body(&self, dc: &ID2D1DeviceContext, radius: f32) -> Result<ID2D1Geometry> {
        dc.GetFactory()?.CreateRoundedRectangleGeometry(&rounded(rect(0.0, 0.0, self.w, self.h), radius))?.cast()
    }

    /// 판 안쪽 그림자, 가장자리 `spread` px 안까지 흰색 `a`로 칠해 표준편차 `blur` px로 흐림
    unsafe fn inset(&self, dc: &ID2D1DeviceContext, radius: f32, a: f32, spread: f32, blur: f32) -> Result<()> {
        let (w, h, s) = (self.w, self.h, self.s);
        let f = dc.GetFactory()?;
        let big = f.CreateRectangleGeometry(&rect(-40.0 * s, -40.0 * s, w + 40.0 * s, h + 40.0 * s))?;
        let hole = f.CreateRoundedRectangleGeometry(&rounded(rect(spread, spread, w - spread, h - spread), (radius - spread).max(0.0)))?;
        let frame = f.CreatePathGeometry()?;
        let sink = frame.Open()?;
        big.CombineWithGeometry(&hole, D2D1_COMBINE_MODE_EXCLUDE, None, 0.25, &sink)?;
        sink.Close()?;
        let cl = self.listed(dc, || {
            dc.FillGeometry(&frame, &dc.CreateSolidColorBrush(&gfx::white(a), None)?, None);
            Ok(())
        })?;
        let fx = gfx::blurred(dc, &cl.cast()?, blur)?;
        dc.PushLayer(&gfx::layer(1.0, Some(&self.body(dc, radius)?)), None);
        dc.DrawImage(&fx.GetOutput()?, None, None, D2D1_INTERPOLATION_MODE_LINEAR, D2D1_COMPOSITE_MODE_SOURCE_OVER);
        dc.PopLayer();
        Ok(())
    }

    /// 조각 그라데이션을 Direct2D로 한 번 그림 (움직이지 않는 조각)
    unsafe fn paint_spot(&self, dc: &ID2D1DeviceContext, c: [f32; 3], a: f32, center: (f32, f32), radius: (f32, f32)) -> Result<()> {
        let col = |al: f32| D2D1_COLOR_F { r: c[0] / 255.0, g: c[1] / 255.0, b: c[2] / 255.0, a: al };
        let stops = [D2D1_GRADIENT_STOP { position: 0.0, color: col(a) }, D2D1_GRADIENT_STOP { position: 1.0, color: col(0.0) }];
        let rt: ID2D1RenderTarget = dc.cast()?;
        let coll = rt.CreateGradientStopCollection(&stops, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP)?;
        let b = dc.CreateRadialGradientBrush(
            &D2D1_RADIAL_GRADIENT_BRUSH_PROPERTIES { center: gfx::pt(center.0, center.1), gradientOriginOffset: gfx::pt(0.0, 0.0), radiusX: radius.0, radiusY: radius.1 },
            None,
            &coll,
        )?;
        dc.FillRectangle(&rect(0.0, 0.0, self.w, self.h), &b);
        Ok(())
    }

    /// 판 모양으로 자름, 지금 판 크기를 따라감
    fn clip(&self, v: &ContainerVisual, radius: f32) -> Result<()> {
        let g = self.c.CreateRoundedRectangleGeometry()?;
        let go: CompositionObject = g.cast()?;
        self.bind(&go, "Size", PLATE)?;
        let r = corner(radius);
        self.bind(&go, "CornerRadius", &format!("Vector2({r}, {r})"))?;
        v.SetClip(&self.c.CreateGeometricClipWithGeometry(&g)?)
    }

    /// 겹 하나를 `parent`에 붙임, 모은 빛을 마스크로 가림
    /// 불투명도는 나타남 × 판 불투명도 × `k`, `edge`면 양 끝에서 흐려지는 값도 곱함
    fn layer(&self, parent: &ContainerVisual, source: &CompositionBrush, mask: &CompositionBrush, k: f32, edge: bool) -> Result<()> {
        let v = self.plate_sprite(&self.masked(source, mask)?)?;
        let e = if edge { " * p.edge" } else { "" };
        self.bind(&v.cast()?, "Opacity", &format!("Clamp(p.fade * p.alpha{e} * {k}, 0, 1)"))?;
        parent.Children()?.InsertAtTop(&v)
    }

    // ---------------------------------------------------------------- 도는 빛

    /// 판 가운데에서 도는 원뿔 무늬를 테두리에만 비춤: 안쪽에 스미는 빛, 테두리 선, `under`엔 판 밖으로 번지는 빛
    /// 무늬와 가림은 한 번 그려 두고 합성기가 무늬의 각도만 돌림
    /// 돌려주는 층은 끝날 때만 보임: 같은 무늬의 결과 색과, 테두리에 고르게 퍼진 결과 색
    fn spin(&self, over: &ContainerVisual, under: &ContainerVisual, radius: f32) -> Result<Vec<ContainerVisual>> {
        let (w, h, s) = (self.w, self.h, self.s);
        for name in ["angle", "coast", "even"].into_iter().chain(FINISH.iter().map(|f| f.name)) {
            self.props.InsertScalar(&HSTRING::from(name), 0.0)?;
        }
        // 잦아들던 중에 다시 돌아도 빛이 튀지 않게 멈춘 자리에서 이어 돎
        let a = self.c.CreateScalarKeyFrameAnimation()?;
        let linear = self.ease(Curve::Linear)?;
        a.InsertExpressionKeyFrameWithEasingFunction(0.0, &HSTRING::from("this.StartingValue"), &linear)?;
        a.InsertExpressionKeyFrameWithEasingFunction(1.0, &HSTRING::from("this.StartingValue + 360"), &linear)?;
        a.SetDuration(ts(SPIN_SECS))?;
        a.SetIterationBehavior(AnimationIterationBehavior::Forever)?;
        self.motion.borrow_mut().push((self.props.cast()?, HSTRING::from("angle"), a.cast()?));
        let pad = SPIN_ROOM * s;
        // 번짐까지 들어간 판 대각선보다 크게, 판이 조금 커져도 (스프링이 넘칠 때) 모서리까지 덮음
        // 판 px의 `res`배로 그릴 무늬 한 변과 픽셀마다의 각도 (`SPIN_FINE`으로 나눈 번호)
        let dial = |res: f32| {
            let side = ((w + 2.0 * pad).hypot(h + 2.0 * pad) * 1.05 * res).ceil();
            let turn = |x: f32, y: f32| ((x - side / 2.0).atan2(side / 2.0 - y) / std::f32::consts::TAU).rem_euclid(1.0) * SPIN_FINE as f32;
            let n = side as usize;
            (res, side, (0..n * n).map(|i| turn((i % n) as f32 + 0.5, (i / n) as f32 + 0.5) as usize % SPIN_FINE).collect::<Vec<_>>())
        };
        let (fine, rough) = (dial(SPIN_RES), dial(SPIN_RES / 2.0));
        let light = spin_light();
        // 꼬리 `tail`, 심 `core` 세기의 무늬, 가장 밝은 자리를 1로 둠, `ink`가 없으면 도는 빛의 색
        let cone = |(res, side, turns): &(f32, f32, Vec<usize>), (tail, core): (f32, f32), ink: Option<[f32; 3]>, center: &str| -> Result<CompositionBrush> {
            // 픽셀마다 섞으면 큰 화면에서 알림이 늦게 떠서 각도별 색을 먼저 다 구함
            let inks: Vec<[u8; 4]> = (0..SPIN_FINE)
                .map(|i| {
                    let f = (i as f32 + 0.5) * SPIN_STEPS as f32 / SPIN_FINE as f32;
                    let (a, b, k) = (light[f as usize % SPIN_STEPS], light[(f as usize + 1) % SPIN_STEPS], f.fract());
                    let [r, g, bl, t, c] = std::array::from_fn(|i| a[i] + (b[i] - a[i]) * k);
                    bgra(ink.unwrap_or([r, g, bl]), (tail * t + core * c) / (tail + core))
                })
                .collect();
            let px: Vec<u8> = turns.iter().flat_map(|&i| inks[i]).collect();
            let b: CompositionSurfaceBrush = self.bitmap(*side, *side, &px)?.cast()?;
            b.SetHorizontalAlignmentRatio(0.5)?;
            b.SetVerticalAlignmentRatio(0.5)?;
            b.SetScale(Vector2 { X: 1.0 / res, Y: 1.0 / res })?;
            let bo: CompositionObject = b.cast()?;
            self.bind(&bo, "CenterPoint", center)?;
            self.bind(&bo, "RotationAngleInDegrees", "p.angle + p.coast")?;
            b.cast()
        };
        // 판 가장자리에서 안쪽으로 들어온 깊이 (DIP), 밖이면 음수
        let round = radius.min(w.min(h) / 2.0);
        let depth = move |x: f32, y: f32| {
            let (qx, qy) = ((x - w / 2.0).abs() - (w / 2.0 - round), (y - h / 2.0).abs() - (h / 2.0 - round));
            (round - qx.max(0.0).hypot(qy.max(0.0)) - qx.max(qy).min(0.0)) / s
        };
        let white = [255.0; 3];
        let inner = self.pixels(w, h, |x, y| {
            let d = depth(x, y).max(0.0);
            (white, 0.55 * (-d / 3.4).exp() + 0.45 * (-d / 12.0).exp() * (1.0 - ramp(14.0, 31.0, d)))
        })?;
        self.bind(&inner.cast()?, "Scale", &format!("Vector2(p.cw / {w}, p.ch / {h})"))?;
        let edge = self.ring(radius, 1.0)?;
        // 아래로 갈수록 진하게 번짐, 판 밑에 1 px 겹쳐서 경계가 안 뜸
        let (ow, oh) = (w + 2.0 * pad, h + 2.0 * pad);
        let outer = self.pixels(ow, oh, |x, y| {
            let (d, y) = (depth(x - pad, y - pad), (y - pad) / s);
            let a = (d.min(0.0) / 5.0).exp() * (0.25 + 0.75 * ramp(6.0, 58.0, y)) * (1.0 - ramp(12.0, SPIN_ROOM, -d));
            (white, if d * s > 1.0 { 0.0 } else { a })
        })?;
        self.clip(over, radius)?;
        let (middle, outside) = ("Vector2(p.cw / 2, p.ch / 2)", format!("Vector2({}, {})", ow / 2.0, oh / 2.0));
        // 안쪽, 테두리 선, 판 밖 세 겹, `share`는 지금 이 색이 맡는 몫
        let lay = |over: &ContainerVisual, under: &ContainerVisual, inks: [&CompositionBrush; 3], levels: [f32; 3], share: &str| -> Result<()> {
            let [a, b, c] = [
                self.plate_sprite(&self.masked(inks[0], &inner)?)?,
                self.plate_sprite(&self.masked(inks[1], &edge)?)?,
                self.sprite(ow, oh, &self.masked(inks[2], &outer)?)?,
            ];
            c.SetOffset(Vector3 { X: -pad, Y: -pad, Z: 0.0 })?;
            for ((v, k), at) in [&a, &b, &c].into_iter().zip(levels).zip([over, over, under]) {
                self.bind(&v.cast()?, "Opacity", &format!("Clamp(p.fade * p.alpha * ({share}) * {k}, 0, 1)"))?;
                at.Children()?.InsertAtTop(v)?;
            }
            Ok(())
        };
        let own = |tail: f32, core: f32, center: &str| cone(&fine, (tail, core), None, center);
        let left = FINISH.iter().map(|f| format!(" - p.{}", f.name)).collect::<String>();
        lay(over, under, [&own(0.21, 0.1, middle)?, &own(0.2, 0.27, middle)?, &own(0.07, 0.08, &outside)?], [0.31, 0.47, 0.15], &format!("1{left}"))?;
        let ends = [self.plate_holder()?, self.holder(w, h)?];
        for f in &FINISH {
            let (deep, pale) = f.tone.inks();
            // 심은 물드는 동안 옅어짐
            let tinted = |tail: f32, core: f32, ink: [f32; 3], center: &str| cone(&rough, (tail, core), Some(ink), center);
            let turning = [&tinted(0.21, 0.05, deep, middle)?, &tinted(0.2, 0.135, pale, middle)?, &tinted(0.07, 0.04, deep, &outside)?];
            lay(&ends[0], &ends[1], turning, [0.416, 0.335, 0.176], &format!("p.{} * {}", f.name, if f.even { "(1 - p.even)" } else { "1" }))?;
            if f.even {
                let ink = |c: [f32; 3]| -> Result<CompositionBrush> { self.c.CreateColorBrushWithColor(rgb(c, 1.0))?.cast() };
                lay(&ends[0], &ends[1], [&ink(deep)?, &ink(pale)?, &ink(deep)?], [0.185, 0.11, 0.062], &format!("p.{} * p.even", f.name))?;
            }
        }
        for (v, at) in ends.iter().zip([over, under]) {
            v.SetIsVisible(false)?;
            at.Children()?.InsertAtTop(v)?;
        }
        Ok(ends.into())
    }

    /// 픽셀마다 (색 0..255, 불투명도)를 매겨 한 번 그려 두는 그림, `at`은 px 가운데 좌표를 받음
    fn pixels(&self, w: f32, h: f32, at: impl Fn(f32, f32) -> ([f32; 3], f32)) -> Result<CompositionBrush> {
        let (cols, rows) = (w.ceil() as u32, h.ceil() as u32);
        let mut px = Vec::with_capacity((cols * rows * 4) as usize);
        for y in 0..rows {
            for x in 0..cols {
                let (ink, a) = at(x as f32 + 0.5, y as f32 + 0.5);
                px.extend(bgra(ink, a));
            }
        }
        self.bitmap(w, h, &px)
    }

    /// 색을 미리 곱해 둔 픽셀을 그대로 옮긴 그림
    fn bitmap(&self, w: f32, h: f32, px: &[u8]) -> Result<CompositionBrush> {
        let (cols, rows) = (w.ceil() as u32, h.ceil() as u32);
        self.drawn(w, h, |dc| unsafe {
            let props = gfx::bitmap_props(D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_BITMAP_OPTIONS_NONE);
            let bmp = dc.CreateBitmap(D2D_SIZE_U { width: cols, height: rows }, Some(px.as_ptr() as _), cols * 4, &props)?;
            dc.DrawBitmap(&bmp, None, 1.0, D2D1_INTERPOLATION_MODE_NEAREST_NEIGHBOR, None, None);
            Ok(())
        })
    }

    // ---------------------------------------------------------------- 은은한 빛

    /// 판 안쪽 아래에 스미는 빛 둘 (넓은 빛 위에 심)과 테두리 선, `under`엔 판 아래로 비치는 빛
    /// 조각마다 그라데이션 하나씩, 판 모양 도형을 채우는 것보다 네모에 칠하고 한 번 자르는 쪽이 가벼움
    fn soft(&self, over: &ContainerVisual, under: Option<&ContainerVisual>, radius: f32, kind: Kind) -> Result<()> {
        let (w, h, s) = (self.w, self.h, self.s);
        let (secs, again) = lap(kind);
        for (name, pick) in POSE {
            let keys = samples(secs, |t| pick(pose(kind, t, w / s)));
            if again && !still(&keys) {
                let wait = if matches!(kind, Kind::Flow | Kind::Touch) { FLOW_WAIT } else { 0.0 };
                self.motion(name, secs, &keys, Curve::Linear, wait)?;
            } else {
                self.props.InsertScalar(&HSTRING::from(name), keys[0].1)?;
            }
        }
        let look = match kind {
            Kind::Glow(tone) => tone.soft(),
            Kind::Touch => Soft { line: (W, 0.8), ..SOFT_WHITE },
            _ => SOFT_WHITE,
        };
        // 타원 반지름은 표준편차의 3배, 세로 퍼짐은 낮은 판이면 얇게
        let tall = if kind == Kind::Touch { 6.0 } else { (h / s * 0.17).min(15.0) };
        let spot = |(c, a): ([f32; 3], f32), center: String, (wide, high): (f32, f32), dim: &str| Spot {
            stops: BELL.iter().enumerate().map(|(i, &v)| (i as f32 / (BELL.len() - 1) as f32, rgb(c, v))).collect(),
            center,
            radius: format!("Vector2(p.spread * {}, {})", 3.0 * wide * s, 3.0 * high * s),
            opacity: Some(format!("Clamp(p.fade * p.alpha * p.level * {a}{dim}, 0, 1)")),
        };
        let foot = format!("Vector2(p.x * p.cw, p.ch + {})", 2.0 * s);
        let inner = [spot(look.wide, foot.clone(), (1.15, tall * 1.7), ""), spot(look.core, foot, (0.8, tall * look.core_high), "")];
        self.clip(over, radius)?;
        over.Children()?.InsertAtTop(&self.group(&inner, None, None)?)?;
        // 테두리 선: 아래 끝에서 가장 밝고 옆과 위로 옅어짐
        // 판 테두리처럼 배율과 상관없이 1 px, 더 굵으면 빛이 닿은 데만 판이 불룩해 보임
        let line = spot(look.line, "Vector2(p.x * p.cw, p.ch)".into(), (1.0, (h / s).min(64.0) * 0.3), "");
        let rim = self.rim(radius, 1.0, &self.radial(&line)?)?;
        self.bind(&rim.cast()?, "Opacity", line.opacity.as_deref().unwrap_or("1"))?;
        over.Children()?.InsertAtTop(&rim)?;
        let Some(under) = under else { return Ok(()) };
        // 모서리 가까이에선 둥근 모서리 밖 배경에 뜨지 않게 안쪽에 묶어 두고 들어온 만큼만 밝힘
        let (pad, room) = (64.0 * s, 3.0 * look.below_high * s);
        let edge = radius.min(self.w.min(self.h) / 2.0) * 0.6;
        let inside = format!("Clamp(p.x * {w}, {edge}, {})", w - edge);
        let dim = format!(" * Clamp(0.5 + Min(p.x * {w} - {edge}, {} - p.x * {w}) / (p.spread * {}), 0, 1)", w - edge, 2.6 * s);
        let below = spot(look.below, format!("Vector2({inside} + {pad}, {room})"), (0.95, look.below_high), &dim);
        let hold = self.group(&[below], Some((w + 2.0 * pad, 2.0 * room)), None)?;
        hold.SetOffset(Vector3 { X: -pad, Y: h + s - room, Z: 0.0 })?;
        under.Children()?.InsertAtTop(&hold)
    }

    // ---------------------------------------------------------------- 아래 테두리를 오가는 빛

    fn line(&self, root: &ContainerVisual, radius: f32) -> Result<()> {
        let s = self.s;
        let p10 = |v: [f32; 11]| -> Vec<(f32, f32)> { v.iter().enumerate().map(|(i, &x)| (i as f32 / 10.0, x)).collect() };
        self.motion("x", 3.1, &p10([0.06, 0.15, 0.25, 0.35, 0.44, 0.5, 0.56, 0.65, 0.75, 0.85, 0.94]), Curve::Linear, 0.0)?;
        self.motion("w", 3.1, &p10([0.5, 0.8, 1.1, 1.3, 1.45, 1.5, 1.45, 1.3, 1.1, 0.8, 0.5]), Curve::Linear, 0.0)?;
        self.motion("edge", 3.1, &[(0.0, 0.0), (0.125, 0.0), (0.325, 1.0), (0.675, 1.0), (0.875, 0.0), (1.0, 0.0)], Curve::Linear, 0.0)?;
        self.motion("h", 4.0, &[(0.0, 0.8), (0.25, 1.25), (0.55, 0.85), (0.8, 1.3), (1.0, 0.8)], Curve::InOut, 0.0)?;
        self.motion("spike", 4.1, &[(0.0, 0.8), (0.25, 1.3), (0.5, 0.9), (0.75, 1.4), (1.0, 0.8)], Curve::InOut, 0.0)?;
        self.motion("spike2", 5.3, &[(0.0, 1.2), (0.25, 0.7), (0.5, 1.4), (0.75, 0.8), (1.0, 1.2)], Curve::InOut, 0.0)?;
        // 밝기만 1.3배
        let col = |c: [f32; 3], a: f32| rgb(c.map(|v| v * 1.3), a);
        let at = |x: f32, abs: bool, dy: f32| {
            let x = if abs { format!("{x} * p.cw") } else { format!("p.x * p.cw{}", plus(x * s)) };
            format!("Vector2({x}, p.ch{})", plus(dy * s))
        };
        let spots = |list: &[LineSpot]| -> Vec<Spot> {
            list.iter()
                .rev()
                .map(|b| Spot {
                    stops: b.stops.iter().map(|&(o, c, a)| (o, col(c, a))).collect(),
                    center: at(b.x, b.fixed, b.dy),
                    radius: format!("Vector2({} * {} * {s}, {} * {} * {s})", b.rx, b.wk, b.ry, b.hk),
                    opacity: None,
                })
                .collect()
        };
        let shade = self.stretched(|dc| unsafe { self.inset(dc, radius, 0.13, s, 4.5 * s) })?;
        let inner_src = self.effect(&self.plate_surface(&self.group(&spots(&LINE_INNER), None, Some(&shade))?)?, 0.0, (13.0, 12.0))?;
        let stroke_src = self.effect(&self.plate_surface(&self.group(&spots(&LINE_STROKE), None, None)?)?, 0.0, (13.0, 12.0))?;
        let bloom_src = self.effect(&self.plate_surface(&self.group(&spots(&LINE_BLOOM), None, None)?)?, 8.0 * s, (23.0, 8.0))?;
        let mask_of = |shape: &CompositionBrush| self.both(&self.spot_mask(0.45, "78 * p.w", "60 * p.h")?, shape);
        self.clip(root, radius)?;
        self.layer(root, &inner_src, &mask_of(&self.edges()?)?, 0.7, true)?;
        self.layer(root, &stroke_src, &mask_of(&self.ring(radius - s, s)?)?, 1.14, true)?;
        self.layer(root, &bloom_src, &self.spot_mask(0.35, "84 * p.w", "110 * p.h")?, 0.8, true)
    }

    // ---------------------------------------------------------------- 판 전체를 비스듬히 훑는 빛

    /// 색 층 둘 (테두리, 안쪽)은 판에 고정해 한 번 그려 두고 비스듬한 틈 마스크만 합성기가 움직임
    /// 틈은 왼쪽 위에서 오른쪽 아래로 (x + y)가 커지는 쪽으로 감
    fn sweep(&self, root: &ContainerVisual, radius: f32) -> Result<()> {
        let (w, h) = (self.w, self.h);
        let u = w + h;
        let z = SWEEP_REACH * u;
        self.motion("c", SWEEP_SECS, &[(0.0, SWEEP_PATH.0 * u), (1.0, SWEEP_PATH.1 * u)], Curve::Bezier(SWEEP_EASE), 0.0)?;
        let edge = self.drawn(w, h, |dc| unsafe { self.sweep_edge(dc, radius) })?;
        let inner = self.drawn(w, h, |dc| unsafe { self.sweep_inner(dc, radius) })?;
        let wave = self.wave(z)?;
        self.clip(root, radius)?;
        self.layer(root, &inner, &wave, 1.0, false)?;
        self.layer(root, &edge, &self.gap(&SWEEP_EDGE_GAP, z)?, 1.0, false)
    }

    /// 안쪽 빛 틈: 대각선 띠를 낮은 주파수 잡음으로 구불구불하게 밀고 흐린 그림, 한 번 그려 두고 `p.c`를 따라 통째로 내려감
    /// 그림 안에서 틈 가운데는 (x + y)가 `along`인 대각선, 위아래로 잡음과 흐림이 번질 여유를 둠
    fn wave(&self, z: f32) -> Result<CompositionBrush> {
        let (w, s, k) = (self.w, self.s, WAVE_RES);
        let room = WAVE_ROOM * s;
        let along = 0.8 * z + w + room;
        let h = along + 0.8 * z + room;
        let (from, to) = (SWEEP_INNER_GAP[0].0, SWEEP_INNER_GAP[SWEEP_INNER_GAP.len() - 1].0);
        let img = self.drawn(w * k, h * k, |dc| unsafe {
            let stops = SWEEP_INNER_GAP.map(|(d, a)| D2D1_GRADIENT_STOP { position: (d - from) / (to - from), color: gfx::white(a) });
            let (a, b) = ((along + from * z) * k / 2.0, (along + to * z) * k / 2.0);
            let band = gfx::gradient(dc, &stops, gfx::pt(a, a), gfx::pt(b, b))?;
            let pad = room * k;
            let cl = self.listed(dc, || {
                dc.FillRectangle(&rect(-pad, -pad, (w + room) * k, (h + room) * k), &band);
                Ok(())
            })?;
            let noise = dc.CreateEffect(&CLSID_D2D1Turbulence)?;
            gfx::set_floats(&noise, D2D1_TURBULENCE_PROP_SIZE.0 as u32, &[(w * k).ceil(), (h * k).ceil()])?;
            gfx::set_floats(&noise, D2D1_TURBULENCE_PROP_BASE_FREQUENCY.0 as u32, &[WAVE_FREQ.0 / (s * k), WAVE_FREQ.1 / (s * k)])?;
            gfx::set_u32(&noise, D2D1_TURBULENCE_PROP_NUM_OCTAVES.0 as u32, 2)?;
            gfx::set_u32(&noise, D2D1_TURBULENCE_PROP_SEED.0 as u32, 7)?;
            let moved = dc.CreateEffect(&CLSID_D2D1DisplacementMap)?;
            gfx::set_input_image(&moved, 0, &cl.cast()?);
            gfx::set_input_effect(&moved, 1, &noise)?;
            gfx::set_f32(&moved, D2D1_DISPLACEMENTMAP_PROP_SCALE.0 as u32, WAVE_PUSH * s * k)?;
            gfx::set_u32(&moved, D2D1_DISPLACEMENTMAP_PROP_X_CHANNEL_SELECT.0 as u32, D2D1_CHANNEL_SELECTOR_R.0 as u32)?;
            gfx::set_u32(&moved, D2D1_DISPLACEMENTMAP_PROP_Y_CHANNEL_SELECT.0 as u32, D2D1_CHANNEL_SELECTOR_G.0 as u32)?;
            let soft = gfx::blurred(dc, &moved.GetOutput()?, WAVE_BLUR * s * k)?;
            dc.DrawImage(&soft.GetOutput()?, None, None, D2D1_INTERPOLATION_MODE_LINEAR, D2D1_COMPOSITE_MODE_SOURCE_OVER);
            Ok(())
        })?;
        self.bind(&img.cast()?, "TransformMatrix", &format!("Matrix3x2({0}, 0, 0, {0}, 0, p.c - {along})", 1.0 / k))?;
        Ok(img)
    }

    /// 틈 마스크: (x + y)가 `p.c`인 대각선에서 `stops` (z 단위 거리, 불투명도)대로, 그 밖은 0
    fn gap(&self, stops: &[(f32, f32)], z: f32) -> Result<CompositionBrush> {
        let b = self.c.CreateLinearGradientBrush()?;
        b.SetMappingMode(CompositionMappingMode::Absolute)?;
        let (from, to) = (stops[0].0 * z, stops[stops.len() - 1].0 * z);
        for &(d, a) in stops {
            b.ColorStops()?.Append(&self.c.CreateColorGradientStopWithOffsetAndColor((d * z - from) / (to - from), rgb([255.0; 3], a))?)?;
        }
        // 대각선 x = y 위에서 (x + y)가 v인 점은 (v / 2, v / 2)
        let bo: CompositionObject = b.cast()?;
        self.bind(&bo, "StartPoint", &format!("Vector2((p.c{f}) / 2, (p.c{f}) / 2)", f = plus(from)))?;
        self.bind(&bo, "EndPoint", &format!("Vector2((p.c{t}) / 2, (p.c{t}) / 2)", t = plus(to)))?;
        b.cast()
    }

    /// 조각 목록을 그림, 앞에 있을수록 위
    unsafe fn paint_spots(&self, dc: &ID2D1DeviceContext, spots: &[SweepSpot]) -> Result<()> {
        for &(c, a, center, radius) in spots.iter().rev() {
            self.paint_spot(dc, c, a, center, radius)?;
        }
        Ok(())
    }

    /// 테두리 색 조각, 반지름에 `k`, 불투명도에 `m`을 곱함 (px)
    fn edge_spots(&self, k: f32, m: f32) -> Vec<SweepSpot> {
        let (w, h, s) = (self.w, self.h, self.s);
        let spot = |x: f32, y: f32, rx: f32, ry: f32, hue: usize, a: f32| {
            (HUES[hue % 9], (a * m * 100.0).round() / 100.0, (x, y), ((rx * k).round() * s, (ry * k).round() * s))
        };
        let mut out: Vec<SweepSpot> = SWEEP_EDGE.iter().map(|&(xf, yf, yd, rx, ry, hue, a)| spot(xf * w, yf * h + yd * s, rx, ry, hue, a)).collect();
        for &(right, y, first, second) in SWEEP_SIDE.iter().filter(|p| p.1 <= h / s - 80.0) {
            let (x, y) = (if right { w } else { 8.0 * s }, y * s);
            let ((rx, ry, a), (rx2, ry2, a2)) = if right { ((32.0, 68.0, 0.5), (62.0, 78.0, 0.56)) } else { ((24.0, 57.0, 0.44), (48.0, 113.0, 0.55)) };
            out.push(spot(x, y, rx, ry, first, a));
            out.push(spot(x, y, rx2, ry2, second, a2));
        }
        out
    }

    /// 테두리 층: 1 DIP 선, 2 DIP 흐린 것 (안쪽 88 DIP까지), 40 DIP 흐린 것 (안쪽 52 DIP까지)을 합쳐 0.7
    unsafe fn sweep_edge(&self, dc: &ID2D1DeviceContext, radius: f32) -> Result<()> {
        let (w, h, s) = (self.w, self.h, self.s);
        let body = self.body(dc, radius)?;
        // 판 모양 안에 그린 것을 흐리고 가장자리 띠만 남김
        let faded = |paint: &dyn Fn() -> Result<()>, blur: f32, band: f32| -> Result<ID2D1Effect> {
            let cl = self.listed(dc, || {
                dc.PushLayer(&gfx::layer(1.0, Some(&body)), None);
                let r = paint();
                dc.PopLayer();
                r
            })?;
            let soft = gfx::blurred(dc, &cl.cast()?, blur)?;
            let band = self.listed(dc, || self.paint_edges(dc, band, D2D1_PRIMITIVE_BLEND_SOURCE_OVER))?;
            let masked = dc.CreateEffect(&CLSID_D2D1AlphaMask)?;
            gfx::set_input_effect(&masked, 0, &soft)?;
            gfx::set_input_image(&masked, 1, &band.cast()?);
            Ok(masked)
        };
        let far = faded(&|| self.paint_spots(dc, &self.edge_spots(1.31, 0.65)), 40.0 * s, 52.0 * s)?;
        let near = faded(
            &|| {
                self.paint_spots(dc, &self.edge_spots(0.93, 0.55))?;
                for (x, y) in [(0.0, 0.0), (w, 0.0), (0.0, h), (w, h)] {
                    self.paint_spot(dc, [255.0; 3], 0.06, (x, y), (50.4 * s, 50.4 * s))?;
                }
                self.inset(dc, radius, 0.05, 2.0 * s, 14.0 * s)
            },
            2.0 * s,
            88.0 * s,
        )?;
        let f = dc.GetFactory()?;
        let hole = f.CreateRoundedRectangleGeometry(&rounded(rect(s, s, w - s, h - s), (radius - s).max(0.0)))?;
        let ring = f.CreatePathGeometry()?;
        let sink = ring.Open()?;
        body.CombineWithGeometry(&hole, D2D1_COMBINE_MODE_EXCLUDE, None, 0.25, &sink)?;
        sink.Close()?;
        dc.PushLayer(&gfx::layer(0.7, Some(&body)), None);
        for fx in [&far, &near] {
            dc.DrawImage(&fx.GetOutput()?, None, None, D2D1_INTERPOLATION_MODE_LINEAR, D2D1_COMPOSITE_MODE_SOURCE_OVER);
        }
        dc.PushLayer(&gfx::layer(1.0, Some(&ring.cast()?)), None);
        let r = self.paint_spots(dc, &self.edge_spots(1.0, 1.0)).and_then(|()| {
            dc.FillRectangle(&rect(0.0, 0.0, w, h), &dc.CreateSolidColorBrush(&gfx::white(0.12), None)?);
            Ok(())
        });
        dc.PopLayer();
        dc.PopLayer();
        r
    }

    /// 안쪽 층: 판 높이 440 DIP마다 옅은 큰 색 조각 여섯과 흰 0.03
    unsafe fn sweep_inner(&self, dc: &ID2D1DeviceContext, radius: f32) -> Result<()> {
        let (w, h, s) = (self.w, self.h, self.s);
        let mut spots = Vec::new();
        for k in (0..).take_while(|k| *k as f32 * 440.0 < h / s) {
            for &(xp, yp, rx, ry, hue, a) in &SWEEP_INNER {
                let y = (k as f32 * 440.0 + yp * 4.4).round();
                spots.push((HUES[(hue + 2 * k) % 9], a, (xp / 100.0 * w, y * s), (rx * s, ry * s)));
            }
        }
        dc.PushLayer(&gfx::layer(1.0, Some(&self.body(dc, radius)?)), None);
        let r = self.paint_spots(dc, &spots).and_then(|()| {
            dc.FillRectangle(&rect(0.0, 0.0, w, h), &dc.CreateSolidColorBrush(&gfx::white(0.03), None)?);
            Ok(())
        });
        dc.PopLayer();
        r
    }
}

/// 늘 양 끝이 반원인 판의 모서리, 튀며 커지는 순간에도 높이의 반을 따라감
pub const CAPSULE: f32 = f32::INFINITY;

/// 지금 판에 맞는 모서리 반지름 식, 판 높이·너비의 반을 안 넘음
fn corner(radius: f32) -> String {
    let half = "Min(p.cw, p.ch) / 2";
    if radius == CAPSULE { half.to_owned() } else { format!("Min({radius}, {half})") }
}

/// 색 (0..255)에 불투명도를 미리 곱한 한 픽셀
fn bgra([r, g, b]: [f32; 3], a: f32) -> [u8; 4] {
    [b * a, g * a, r * a, 255.0 * a].map(|v| (v + 0.5) as u8)
}

/// 도는 빛의 각도별 색 (0..255)과 꼬리, 심의 세기, 12시부터 시계 방향으로 고르게 나눔
fn spin_light() -> [[f32; 5]; SPIN_STEPS] {
    // 꺾이는 자리가 줄로 보이지 않게 앞뒤를 조금 섞음
    let soft = |stops: &[(f32, f32)], f: f32| {
        let (sum, all) = (-4..=4).fold((0.0, 0.0), |(sum, all), i| {
            let g = (-(i * i) as f32 / 6.0).exp();
            (sum + g * stop_at(stops, (f + i as f32 * 0.007).rem_euclid(1.0)), all + g)
        });
        sum / all
    };
    std::array::from_fn(|i| {
        let f = i as f32 / SPIN_STEPS as f32;
        // 앞쪽은 파랑, 지나온 쪽은 주황으로 식음
        let (to, k) = if f > SPIN_PEAK { (SPIN_HEAD, ramp(0.02, 0.2, f - SPIN_PEAK)) } else { (SPIN_TAIL, ramp(0.05, 0.3, SPIN_PEAK - f)) };
        let [r, g, b] = to.map(|v| 255.0 + (v - 255.0) * k);
        [r, g, b, soft(&SPIN_BODY, f), soft(&SPIN_CORE, f)]
    })
}

/// 멈춤점 (비율, 알파) 사이를 직선으로 이음, 양 끝 밖은 끝 값 그대로
fn stop_at(stops: &[(f32, f32)], f: f32) -> f32 {
    let k = stops.partition_point(|&(at, _)| at < f).clamp(1, stops.len() - 1);
    let ((a, p), (b, q)) = (stops[k - 1], stops[k]);
    p + (q - p) * ((f - a) / (b - a)).clamp(0.0, 1.0)
}

// ---------------------------------------------------------------- 빛 모양 수치 (DIP)

/// 도는 빛의 원뿔 무늬 (꼬리, 심), 멈춤점은 (12시부터 시계 방향 비율, 알파)
const SPIN_BODY: [(f32, f32); 10] = [(0.0, 0.0), (0.30, 0.0), (0.36, 0.1), (0.44, 0.35), (0.52, 1.0), (0.80, 1.0), (0.86, 0.35), (0.92, 0.1), (0.95, 0.0), (1.0, 0.0)];
const SPIN_CORE: [(f32, f32); 11] = [(0.0, 0.0), (0.52, 0.0), (0.57, 0.12), (0.60, 0.3), (0.63, 0.62), (0.66, 0.9), (0.68, 1.0), (0.70, 0.9), (0.73, 0.45), (0.76, 0.14), (0.79, 0.0)];
/// 심이 가장 밝은 자리, 그 앞쪽과 지나온 쪽의 색 (진행 고리의 번지는 색)
pub const SPIN_PEAK: f32 = 0.68;
const SPIN_HEAD: [f32; 3] = [120.0, 184.0, 255.0];
const SPIN_TAIL: [f32; 3] = [255.0, 158.0, 92.0];
/// 무늬를 나눈 수, 무늬 그림을 판 px의 몇 배로 그릴지, 판 밖으로 번지는 여유
const SPIN_STEPS: usize = 192;
/// 무늬를 그릴 때 각도를 나누는 수
const SPIN_FINE: usize = SPIN_STEPS * 16;
const SPIN_RES: f32 = 0.5;
const SPIN_ROOM: f32 = 20.0;

/// 돌던 빛이 결과 빛으로 끝나는 방식, 시간은 초
struct Finish {
    tone: Glow,
    /// 물든 정도를 담는 속성
    name: &'static str,
    /// 느려지는 빠르기 (시간 상수), 작을수록 빨리 멈춤
    slow: f32,
    /// 결과 색으로 다 물드는 때
    tint: f32,
    /// 물든 빛이 테두리에 고르게 퍼짐, 아니면 멈춘 자리에서 식음
    even: bool,
    /// 밝기 (때, 값), 마지막에 0
    fade: &'static [(f32, f32)],
}

const FINISH: [Finish; 2] = [
    Finish { tone: Glow::Done, name: "done", slow: 0.5, tint: 0.5, even: true, fade: &[(0.8, 1.15), (1.1, 1.15), (2.5, 0.0)] },
    Finish { tone: Glow::Failed, name: "failed", slow: 0.2, tint: 0.28, even: false, fade: &[(0.45, 1.0), (1.6, 0.0)] },
];

impl Finish {
    fn secs(&self) -> f32 {
        self.fade[self.fade.len() - 1].0
    }

    /// 끝나기 시작해 `t`초 동안 더 도는 각도 (도), 처음 빠르기는 돌던 빠르기와 같음
    fn coast(&self, t: f32) -> f32 {
        360.0 / SPIN_SECS * self.slow * (1.0 - (-t / self.slow).exp())
    }
}

/// 은은한 빛의 색과 세기: 안쪽 넓은 빛, 그 위 심과 세로 퍼짐에 곱할 값, 테두리 선, 판 아래로 비치는 빛과 세로 퍼짐 (DIP)
struct Soft {
    wide: ([f32; 3], f32),
    core: ([f32; 3], f32),
    core_high: f32,
    line: ([f32; 3], f32),
    below: ([f32; 3], f32),
    below_high: f32,
}

/// 넓은 빛만 살짝 푸르게, 다 흰색이면 검은 판에서 누렇게 떠 보임
const SOFT_WHITE: Soft = Soft { wide: ([176.0, 206.0, 255.0], 0.15), core: (W, 0.3), core_high: 1.0, line: (W, 0.95), below: (W, 0.1), below_high: 7.0 };

impl Glow {
    /// 결과 빛의 색: 번지는 진한 색과 거의 흰색인 선
    fn inks(self) -> ([f32; 3], [f32; 3]) {
        match self {
            Glow::Done => ([40.0, 196.0, 132.0], [176.0, 255.0, 222.0]),
            Glow::Warning => ([238.0, 134.0, 40.0], [255.0, 218.0, 176.0]),
            Glow::Failed => ([240.0, 84.0, 98.0], [255.0, 196.0, 200.0]),
            Glow::Hard => ([240.0, 72.0, 122.0], [255.0, 194.0, 212.0]),
            Glow::Max => ([178.0, 92.0, 236.0], [234.0, 208.0, 255.0]),
        }
    }

    /// 배지와 판정 글자 색에 맞춘 결과 빛
    fn soft(self) -> Soft {
        let (deep, pale) = self.inks();
        Soft { wide: (deep, 0.34), core: (pale, 0.16), core_high: 0.8, line: (pale, 0.8), below: (deep, 0.17), below_high: 8.0 }
    }
}

/// 표준편차 3배까지의 종 모양, 가운데 1에서 끝 0으로
const BELL: [f32; 13] = [1.0, 0.969, 0.881, 0.752, 0.602, 0.452, 0.317, 0.208, 0.125, 0.069, 0.033, 0.012, 0.0];

/// 오가는 빛의 조각: 멈춤점 (위치, 색, 알파), 반지름 DIP와 거기 곱할 값 (`wk`, `hk`)
/// `x`는 빛 자리에서 DIP (`fixed`면 줄 너비 비율), `dy`는 아래 끝에서 DIP (아래로 +)
struct LineSpot {
    stops: &'static [(f32, [f32; 3], f32)],
    rx: f32,
    ry: f32,
    wk: &'static str,
    hk: &'static str,
    x: f32,
    fixed: bool,
    dy: f32,
}

#[allow(clippy::too_many_arguments)]
const fn spot(stops: &'static [(f32, [f32; 3], f32)], rx: f32, ry: f32, wk: &'static str, hk: &'static str, x: f32, fixed: bool, dy: f32) -> LineSpot {
    LineSpot { stops, rx, ry, wk, hk, x, fixed, dy }
}

macro_rules! fade_to {
    ($c:expr, $a:expr) => {
        &[(0.0, $c, $a), (1.0, $c, 0.0)]
    };
}

const W: [f32; 3] = [255.0, 255.0, 255.0];
/// 여러 색 빛의 아홉 색
const HUES: [[f32; 3]; 9] = [
    [255.0, 50.0, 100.0],
    [40.0, 180.0, 220.0],
    [50.0, 200.0, 80.0],
    [180.0, 40.0, 240.0],
    [255.0, 160.0, 30.0],
    [100.0, 70.0, 255.0],
    [40.0, 140.0, 255.0],
    [240.0, 50.0, 180.0],
    [30.0, 185.0, 170.0],
];
/// 테두리 선: 빛 자리 둘레 아홉 색 + 흰 심 (앞에 있을수록 위)
const LINE_STROKE: [LineSpot; 10] = [
    spot(&[(0.0, W, 0.38), (0.30, W, 0.12), (0.65, W, 0.0)], 24.0, 28.0, "p.w", "p.h", 0.0, false, 2.0),
    spot(fade_to!(HUES[0], 1.0), 36.0, 36.0, "p.w", "p.h", 0.0, false, 2.0),
    spot(fade_to!(HUES[1], 1.0), 30.0, 32.0, "p.w", "p.h", 39.0, false, 0.0),
    spot(fade_to!(HUES[2], 1.0), 33.0, 28.0, "p.w", "p.h", -36.0, false, 2.0),
    spot(fade_to!(HUES[3], 1.0), 29.0, 34.0, "p.w", "p.h", -54.0, false, 0.0),
    spot(fade_to!(HUES[4], 1.0), 27.0, 30.0, "p.w", "p.h", 51.0, false, -1.0),
    spot(fade_to!(HUES[5], 1.0), 36.0, 24.0, "p.w", "p.h", 21.0, false, 1.0),
    spot(fade_to!(HUES[6], 1.0), 30.0, 22.0, "p.w", "p.h", -21.0, false, 0.0),
    spot(fade_to!(HUES[7], 1.0), 25.0, 28.0, "p.w", "p.h", 66.0, false, 1.0),
    spot(fade_to!(HUES[8], 1.0), 23.0, 30.0, "p.w", "p.h", -66.0, false, -1.0),
];
/// 안쪽 빛: 같은 자리에 조금 작고 옅게, 아래 끝에서 위로
const LINE_INNER: [LineSpot; 9] = [
    spot(fade_to!(HUES[0], 0.48), 33.0, 30.0, "p.w", "p.h", 0.0, false, 0.0),
    spot(fade_to!(HUES[1], 0.42), 24.0, 26.0, "p.w", "p.h", 39.0, false, -3.0),
    spot(fade_to!(HUES[2], 0.48), 27.0, 24.0, "p.w", "p.h", -36.0, false, 0.0),
    spot(fade_to!(HUES[3], 0.42), 23.0, 28.0, "p.w", "p.h", -54.0, false, -2.0),
    spot(fade_to!(HUES[4], 0.50), 24.0, 24.0, "p.w", "p.h", 51.0, false, -1.0),
    spot(fade_to!(HUES[5], 0.45), 30.0, 20.0, "p.w", "p.h", 21.0, false, 0.0),
    spot(fade_to!(HUES[6], 0.40), 25.0, 18.0, "p.w", "p.h", -21.0, false, -2.0),
    spot(fade_to!(HUES[7], 0.45), 21.0, 24.0, "p.w", "p.h", 66.0, false, 0.0),
    spot(fade_to!(HUES[8], 0.52), 18.0, 26.0, "p.w", "p.h", -66.0, false, -1.0),
];
/// 번짐: 줄 너비에 고정된 가는 가시 일곱 개 + 빛 자리의 흰 심 둘
const LINE_BLOOM: [LineSpot; 9] = [
    spot(&[(0.0, [255.0, 60.0, 80.0], 1.0), (0.30, [255.0, 60.0, 80.0], 1.0), (0.88, [255.0, 60.0, 80.0], 0.0)], 0.8, 92.0, "p.spike", "p.h", 0.08, true, -2.0),
    spot(&[(0.0, [40.0, 190.0, 180.0], 0.98), (0.5, [40.0, 190.0, 180.0], 0.49), (0.95, [40.0, 190.0, 180.0], 0.0)], 10.0, 35.0, "p.spike2", "p.h", 0.22, true, -4.0),
    spot(&[(0.0, [100.0, 70.0, 255.0], 1.0), (0.40, [100.0, 70.0, 255.0], 1.0), (0.90, [100.0, 70.0, 255.0], 0.0)], 2.0, 72.0, "(2 - p.spike)", "p.h", 0.36, true, -3.0),
    spot(&[(0.0, [255.0, 170.0, 40.0], 0.59), (0.55, [255.0, 170.0, 40.0], 0.29), (0.96, [255.0, 170.0, 40.0], 0.0)], 14.0, 28.0, "p.spike2", "p.h", 0.50, true, -2.0),
    spot(&[(0.0, [50.0, 200.0, 100.0], 1.0), (0.35, [50.0, 200.0, 100.0], 1.0), (0.89, [50.0, 200.0, 100.0], 0.0)], 1.2, 85.0, "(2 - p.spike2)", "p.h", 0.64, true, -4.0),
    spot(&[(0.0, [200.0, 50.0, 240.0], 0.91), (0.48, [200.0, 50.0, 240.0], 0.45), (0.94, [200.0, 50.0, 240.0], 0.0)], 7.0, 45.0, "p.spike", "p.h", 0.78, true, -2.0),
    spot(&[(0.0, [40.0, 140.0, 255.0], 1.0), (0.42, [40.0, 140.0, 255.0], 1.0), (0.91, [40.0, 140.0, 255.0], 0.0)], 0.6, 60.0, "(2 - p.spike)", "p.h", 0.92, true, -3.0),
    spot(&[(0.0, W, 1.0), (0.20, W, 0.9), (0.50, W, 0.5), (1.0, W, 0.0)], 21.0, 15.0, "p.spike", "p.spike2", 0.0, false, 1.0),
    spot(&[(0.0, W, 0.3), (0.25, W, 0.12), (0.55, W, 0.03), (0.80, W, 0.0)], 42.0, 40.0, "p.w", "p.h", 0.0, false, 0.0),
];

/// 훑는 빛 조각 (색, 불투명도, 가운데, 반지름), px
type SweepSpot = ([f32; 3], f32, (f32, f32), (f32, f32));
/// 훑는 빛 테두리 조각 (가로 비율, 세로 비율, 세로 DIP, 반지름 가로·세로 DIP, 색 번호, 불투명도), 앞에 있을수록 위
const SWEEP_EDGE: [(f32, f32, f32, f32, f32, usize, f32); 5] = [
    (0.33, 0.0, -21.0, 113.0, 48.0, 0, 0.62),
    (0.12, 0.0, -14.0, 97.0, 42.0, 6, 0.48),
    (0.94, 0.0, 0.0, 119.0, 38.0, 4, 0.65),
    (0.74, 1.0, 0.0, 292.0, 38.0, 5, 0.58),
    (0.55, 1.0, 0.0, 138.0, 32.0, 6, 0.51),
];
/// 옆 테두리 조각 둘씩 (오른쪽 테두리면 참, 위에서 DIP, 색 번호 둘), 판 아래 끝 80 DIP 안쪽 것만
const SWEEP_SIDE: [(bool, f32, usize, usize); 5] = [(true, 104.0, 7, 3), (false, 262.0, 2, 8), (true, 488.0, 1, 5), (false, 646.0, 4, 0), (true, 872.0, 6, 2)];
/// 안쪽 조각 (가로 %, 세로 440 DIP의 %, 반지름 가로·세로 DIP, 색 번호, 불투명도), 440 DIP마다 색을 둘씩 밀어 되풀이
const SWEEP_INNER: [(f32, f32, f32, f32, usize, f32); 6] = [
    (20.0, 15.0, 216.0, 168.0, 6, 0.14),
    (65.0, 25.0, 192.0, 144.0, 0, 0.13),
    (30.0, 55.0, 168.0, 192.0, 2, 0.12),
    (75.0, 65.0, 216.0, 168.0, 3, 0.13),
    (45.0, 85.0, 168.0, 144.0, 4, 0.12),
    (10.0, 85.0, 144.0, 144.0, 8, 0.11),
];
/// 테두리 빛 틈 (틈 가운데에서 z 단위 거리, 불투명도), 가는 쪽 (+)은 짧고 또렷, 뒤쪽은 길게 흐림
const SWEEP_EDGE_GAP: [(f32, f32); 7] = [(-1.4, 0.0), (-1.0, 0.06), (-0.6, 0.18), (-0.25, 0.45), (0.0, 1.0), (0.18, 0.5), (0.35, 0.0)];
/// 안쪽 빛 틈, 앞뒤 같음
const SWEEP_INNER_GAP: [(f32, f32); 7] = [(-0.8, 0.0), (-0.45, 0.25), (-0.18, 0.7), (0.0, 1.0), (0.18, 0.7), (0.45, 0.25), (0.8, 0.0)];
/// 안쪽 틈 물결: 잡음 주파수 (DIP당 가로·세로), 미는 폭 (DIP, 가운데에서 ±절반), 흐림 표준편차 (DIP)
const WAVE_FREQ: (f32, f32) = (0.003, 0.005);
const WAVE_PUSH: f32 = 138.0;
const WAVE_BLUR: f32 = 15.0;
/// 띠 위아래 여유 (DIP), 미는 폭 절반 + 흐림 3배보다 넉넉히
const WAVE_ROOM: f32 = 160.0;
/// 물결 그림을 판 px의 몇 배로 그릴지, 흐린 그림이라 작게 그려 늘려도 티 안 남
const WAVE_RES: f32 = 0.25;
