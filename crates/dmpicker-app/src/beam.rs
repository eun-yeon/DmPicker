//! 판 테두리를 따라 움직이는 빛, 움직임은 합성기가 화면 주사율로 그리고 앱은 켜고 끄고 자리만 알려 줌
//! - `Kind::Spin`: 흰 빛이 테두리를 돎 (검색창을 열 때 한 바퀴, 곡 목록 인식 중 알림)
//! - `Kind::Line`: 빛이 아래 테두리를 좌우로 오감 (목록 인식 카드는 흰색, 무작위로 고르기 줄은 여러 색)
//! - `Kind::Glow`: 판 바깥으로 빛이 번졌다 사라짐 (인식 결과 알림, 완료는 초록, 실패는 빨강)
//! - `Kind::Sweep`: 비스듬한 틈으로 판 전체를 훑는 색 빛 (성과 등록 중 가운데 창)
//!
//! 겹마다 빛 조각 (타원 그라데이션)을 한 칸에 모아 그린 뒤 마스크로 가림
//! 마스크는 한 번 그려 둔 모양 (테두리 고리, 가장자리 띠)에 빛 자리를 따라 움직이는 가림을 곱한 것
//! 조각의 자리·크기는 속성 집합 값을 따라가는 식으로 묶임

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
/// 도는 빛이 한 바퀴 도는 초
pub const SPIN_SECS: f32 = 1.96;
/// 도는 빛 겹 불투명도에 곱함, 무늬 그대로면 게임 위에서 거의 안 보임
const SPIN_GAIN: f32 = 3.0;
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
            Glow::Done | Glow::Failed => "",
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
    Line { colorful: bool },
    Glow(Glow),
    Sweep,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum State {
    Off,
    On,
    /// 이 시각부터 사라짐 (끔, 또는 한 번 보여 주기가 끝남), 다 사라지면 `settle`이 움직임을 멈춤
    Fading(Instant),
}

/// 빛 하나: 창의 위 층 (`Kind::Glow`는 아래 층에도)에 붙은 비주얼과 그 움직임
pub struct Beam {
    compositor: Compositor,
    over: ContainerVisual,
    under: Option<ContainerVisual>,
    parents: (ContainerVisual, ContainerVisual),
    props: CompositionPropertySet,
    /// 켤 때 다시 거는 움직임 (대상, 속성 이름, 애니메이션)
    motion: Vec<(CompositionObject, HSTRING, CompositionAnimation)>,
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
        let under = match kind {
            Kind::Spin => {
                m.spin(&over, radius)?;
                None
            }
            Kind::Line { colorful } => {
                m.line(&over, radius, colorful)?;
                None
            }
            Kind::Glow(tone) => {
                let under = c.CreateContainerVisual()?;
                under.SetSize(Vector2 { X: w, Y: h })?;
                m.glow(&over, &under, radius, tone)?;
                Some(under)
            }
            Kind::Sweep => {
                m.sweep(&over, radius)?;
                None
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
            compositor: c.clone(),
            over,
            under,
            parents: (scene.over.clone(), scene.under.clone()),
            props,
            motion,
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
                self.fade(&[(1.0, 1.0)], FADE_IN)?;
                self.state.set(State::On);
                Ok(())
            }
            (false, State::On) => self.fade_out(),
        }
    }

    /// 지금 밝기에서 사라짐, 한 번 보여 주던 빛 (`once`)도 남은 시간을 안 채움
    /// 이미 사라지는 중이면 그대로 둠, 자주 불러도 끝이 안 밀림
    pub fn fade_out(&self) -> Result<()> {
        match self.state.get() {
            State::Off => return Ok(()),
            State::Fading(at) if at <= Instant::now() => return Ok(()),
            _ => {}
        }
        self.fade(&[(1.0, 0.0)], FADE_OUT)?;
        self.state.set(State::Fading(Instant::now()));
        Ok(())
    }

    /// 서서히 나타나지 않고 바로 다 보이게 켬, 판 밖에서 들어오는 빛이라 나타나는 동안이 안 보임
    pub fn show(&self) -> Result<()> {
        self.start()?;
        let fade = HSTRING::from("fade");
        self.props.StopAnimation(&fade)?;
        self.props.InsertScalar(&fade, 1.0)?;
        self.state.set(State::On);
        Ok(())
    }

    /// 한 번 보여 주기: 나타나서 `hold`초 뒤 사라짐, 사라지던 중이면 그 밝기에서 이어 감
    pub fn once(&self, hold: f32) -> Result<()> {
        self.start()?;
        let total = hold + FADE_OUT;
        self.fade(&[(FADE_IN.min(hold) / total, 1.0), (hold / total, 1.0), (1.0, 0.0)], total)?;
        self.state.set(State::Fading(Instant::now() + Duration::from_secs_f32(hold)));
        Ok(())
    }

    /// 다 사라진 빛의 움직임을 멈춤, 주기 타이머에서 부름
    /// 안 멈추면 안 보이는 빛도 합성기가 계속 돌림
    pub fn settle(&self) {
        if let State::Fading(at) = self.state.get() {
            if at.elapsed() >= Duration::from_secs_f32(FADE_OUT + 0.1) {
                self.stop();
            }
        }
    }

    /// 바로 숨기고 움직임을 멈춤 (창을 숨길 때)
    pub fn stop(&self) {
        if self.state.get() == State::Off {
            return;
        }
        self.state.set(State::Off);
        for (obj, name, _) in &self.motion {
            let _ = obj.StopAnimation(name);
        }
        let _ = self.props.StopAnimation(&HSTRING::from("fade"));
        let _ = self.props.InsertScalar(&HSTRING::from("fade"), 0.0);
        for v in std::iter::once(&self.over).chain(&self.under) {
            let _ = v.SetIsVisible(false);
        }
    }

    fn start(&self) -> Result<()> {
        if self.state.get() == State::Off {
            for (obj, name, anim) in &self.motion {
                obj.StartAnimation(name, anim)?;
            }
        }
        for v in std::iter::once(&self.over).chain(&self.under) {
            v.SetIsVisible(true)?;
        }
        Ok(())
    }

    /// 나타남 정도 (0..1)를 `keys` (진행, 값)대로, 구간마다 ease 곡선 (0.25, 0.1, 0.25, 1)
    /// 0에 키가 없으면 지금 값에서 시작
    fn fade(&self, keys: &[(f32, f32)], secs: f32) -> Result<()> {
        let c = &self.compositor;
        let a = c.CreateScalarKeyFrameAnimation()?;
        let ease = c.CreateCubicBezierEasingFunction(Vector2 { X: 0.25, Y: 0.1 }, Vector2 { X: 0.25, Y: 1.0 })?;
        for &(at, v) in keys {
            if at == 0.0 {
                a.InsertKeyFrame(at, v)?;
            } else {
                a.InsertKeyFrameWithEasingFunction(at, v, &ease)?;
            }
        }
        a.SetDuration(ts(secs))?;
        self.props.StartAnimation(&HSTRING::from("fade"), &a)
    }
}

/// 키프레임 사이 곡선: 직선, ease-in-out, 사인 in-out, 앱도 같은 값을 계산하는 곡선
#[derive(Clone, Copy)]
enum Curve {
    Linear,
    InOut,
    Sine,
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

/// 밝기, 채도 순으로 색에 미리 입힘 (표준 saturate 행렬, 단계마다 0..1로 자름)
fn tint(c: [f32; 3], bright: f32, sat: f32) -> [f32; 3] {
    let v = sat;
    let m = [
        [0.213 + 0.787 * v, 0.715 - 0.715 * v, 0.072 - 0.072 * v],
        [0.213 - 0.213 * v, 0.715 + 0.285 * v, 0.072 - 0.072 * v],
        [0.213 - 0.213 * v, 0.715 - 0.715 * v, 0.072 + 0.928 * v],
    ];
    let b = c.map(|x| (x / 255.0 * bright).min(1.0));
    m.map(|r| (r[0] * b[0] + r[1] * b[1] + r[2] * b[2]).clamp(0.0, 1.0) * 255.0)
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

    /// 비주얼 묶음을 한 장의 표면으로 (겹 마스크·효과를 한 번에 씌우려고)
    fn surface_of(&self, v: &ContainerVisual, w: f32, h: f32) -> Result<CompositionBrush> {
        let vs = self.c.CreateVisualSurface()?;
        vs.SetSourceVisual(v)?;
        vs.SetSourceSize(Vector2 { X: w, Y: h })?;
        self.c.CreateSurfaceBrushWithSurface(&vs)?.cast()
    }

    /// 지금 판 크기만큼 담는 표면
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
            Curve::Sine => bezier(0.37, 0.63),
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
            let b = self.c.CreateRadialGradientBrush()?;
            b.SetMappingMode(CompositionMappingMode::Absolute)?;
            for &(o, color) in &spot.stops {
                b.ColorStops()?.Append(&self.c.CreateColorGradientStopWithOffsetAndColor(o, color)?)?;
            }
            let bo: CompositionObject = b.cast()?;
            self.bind(&bo, "EllipseCenter", &spot.center)?;
            self.bind(&bo, "EllipseRadius", &spot.radius)?;
            let v = sprite(&b.cast()?)?;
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

    /// 흐림 뒤 색 회전, `blur`는 흐림 표준편차 px (0이면 안 흐림), `hue`는 (폭 °, 주기 초)
    fn effect(&self, source: &CompositionBrush, blur: f32, hue: Option<(f32, f32)>) -> Result<CompositionBrush> {
        if blur <= 0.0 && hue.is_none() {
            return Ok(source.clone());
        }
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
        let brush = match hue {
            Some((range, period)) => {
                let fx = Fx::make("Hue", CLSID_D2D1HueRotation, vec![Prop::F32(-range)], vec![("Angle", 0)], vec![src]);
                let names = windows_collections::IIterable::<HSTRING>::from(vec![HSTRING::from("Hue.Angle")]);
                let b = self.c.CreateEffectFactoryWithProperties(&fx, &names)?.CreateBrush()?;
                let a = self.c.CreateScalarKeyFrameAnimation()?;
                let ease = self.ease(Curve::InOut)?;
                for (k, v) in [(0.0, -range), (0.5, range), (1.0, -range)] {
                    a.InsertKeyFrameWithEasingFunction(k, v, &ease)?;
                }
                a.SetDuration(ts(period))?;
                a.SetIterationBehavior(AnimationIterationBehavior::Forever)?;
                self.motion.borrow_mut().push((b.cast()?, HSTRING::from("Hue.Angle"), a.cast()?));
                b
            }
            None => self.c.CreateEffectFactory(&src.cast::<IGraphicsEffect>()?)?.CreateBrush()?,
        };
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

    /// 판 테두리의 1 DIP 고리 (바깥 모서리 `outer`), 지금 판 크기로 그려서 모서리가 판과 맞음
    /// 고리 가운데를 지나는 선을 1 DIP 굵기로
    fn ring(&self, outer: f32) -> Result<CompositionBrush> {
        let s = self.s;
        let g = self.c.CreateRoundedRectangleGeometry()?;
        g.SetOffset(Vector2 { X: s / 2.0, Y: s / 2.0 })?;
        let go: CompositionObject = g.cast()?;
        self.bind(&go, "Size", &format!("Vector2(Max(p.cw - {s}, 0), Max(p.ch - {s}, 0))"))?;
        let r = format!("Max({} - {}, 0)", corner(outer), s / 2.0);
        self.bind(&go, "CornerRadius", &format!("Vector2({r}, {r})"))?;
        let shape = self.c.CreateSpriteShapeWithGeometry(&g)?;
        shape.SetStrokeBrush(&self.c.CreateColorBrushWithColor(rgb([255.0; 3], 1.0))?)?;
        shape.SetStrokeThickness(s)?;
        let v = self.c.CreateShapeVisual()?;
        self.bind(&v.cast()?, "Size", PLATE)?;
        v.Shapes()?.Append(&shape)?;
        self.plate_surface(&v.cast()?)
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

    /// `w`×`h` 둥근 칸으로 자름
    fn clip_fixed(&self, v: &ContainerVisual, w: f32, h: f32, radius: f32) -> Result<()> {
        let g = self.c.CreateRoundedRectangleGeometry()?;
        g.SetSize(Vector2 { X: w, Y: h })?;
        g.SetCornerRadius(Vector2 { X: radius, Y: radius })?;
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

    /// 원뿔 그라데이션 무늬 셋 (가림, 흰 심, 번짐)을 판 대각선보다 큰 정사각형에 그려 두고 합성기가 돌림
    /// 움직이지 않는 회색 조각과 안쪽 빛은 Direct2D로 한 번 그림
    fn spin(&self, root: &ContainerVisual, radius: f32) -> Result<()> {
        let (w, h, s) = (self.w, self.h, self.s);
        self.motion("angle", SPIN_SECS, &[(0.0, 0.0), (1.0, 360.0)], Curve::Linear, 0.0)?;
        // 판이 조금 커져도 (스프링이 넘칠 때) 모서리까지 덮게 대각선보다 5 % 크게
        let side = (((w * w + h * h).sqrt() * 1.05).ceil() as u32 + 2) & !1;
        let [mask, core, bloom] = conic_images(side);
        let turning = |pixels: Vec<u8>, blur: f32| -> Result<ContainerVisual> {
            let l = side as f32;
            let img = self.drawn(l, l, |dc| unsafe {
                let props = gfx::bitmap_props(D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_BITMAP_OPTIONS_NONE);
                let bmp = dc.CreateBitmap(D2D_SIZE_U { width: side, height: side }, Some(pixels.as_ptr() as _), side * 4, &props)?;
                if blur > 0.0 {
                    dc.DrawImage(&gfx::blurred(dc, &bmp.cast()?, blur)?.GetOutput()?, None, None, D2D1_INTERPOLATION_MODE_LINEAR, D2D1_COMPOSITE_MODE_SOURCE_OVER);
                } else {
                    dc.DrawBitmap(&bmp, None, 1.0, D2D1_INTERPOLATION_MODE_NEAREST_NEIGHBOR, None, None);
                }
                Ok(())
            })?;
            let v = self.sprite(l, l, &img)?;
            // 늘리지 않고 판 가운데에서 돎
            self.bind(&v.cast()?, "Offset", &format!("Vector3((p.cw - {l}) / 2, (p.ch - {l}) / 2, 0)"))?;
            v.SetCenterPoint(Vector3 { X: l / 2.0, Y: l / 2.0, Z: 0.0 })?;
            self.bind(&v.cast()?, "RotationAngleInDegrees", "p.angle")?;
            let hold = self.plate_holder()?;
            hold.Children()?.InsertAtTop(&v)?;
            Ok(hold)
        };
        let (mask_v, core_v, bloom_v) = (turning(mask, 0.0)?, turning(core, 0.0)?, turning(bloom, 8.0 * s)?);
        let mask_b = self.plate_surface(&mask_v)?;
        let ring = self.ring(radius - s)?;
        // 테두리 선: 회색 조각 위에 흰 심, 도는 가림 × 고리
        let greys = self.stretched(|dc| unsafe {
            for &(c, x, y, rx, ry) in SPIN_GREYS.iter().rev() {
                self.paint_spot(dc, [c; 3], 1.0, (x * w, y * h), (rx * s, ry * s))?;
            }
            Ok(())
        })?;
        let stroke_v = self.plate_holder()?;
        stroke_v.Children()?.InsertAtTop(&self.plate_sprite(&greys)?)?;
        stroke_v.Children()?.InsertAtTop(&core_v)?;
        // 안쪽 빛: 옅은 회색 조각과 안쪽 그림자, 도는 가림 × 가장자리 띠
        let inner = self.stretched(|dc| unsafe {
            for &(c, x, y, rx, ry) in SPIN_GREYS.iter().rev() {
                self.paint_spot(dc, [c; 3], 0.225, (x * w, y * h), ((rx * 0.9).round() * s, (ry * 0.9).round() * s))?;
            }
            self.inset(dc, radius, 0.27, s, 4.5 * s)
        })?;
        self.clip(root, radius)?;
        self.layer(root, &inner, &self.both(&mask_b, &self.edges()?)?, 0.21 * SPIN_GAIN, false)?;
        self.layer(root, &self.plate_surface(&stroke_v)?, &self.both(&mask_b, &ring)?, 0.13 * SPIN_GAIN, false)?;
        self.layer(root, &self.plate_surface(&bloom_v)?, &ring, 0.12 * SPIN_GAIN, false)
    }

    // ---------------------------------------------------------------- 아래 테두리를 오가는 빛

    fn line(&self, root: &ContainerVisual, radius: f32, colorful: bool) -> Result<()> {
        let s = self.s;
        let p10 = |v: [f32; 11]| -> Vec<(f32, f32)> { v.iter().enumerate().map(|(i, &x)| (i as f32 / 10.0, x)).collect() };
        self.motion("x", 3.1, &p10([0.06, 0.15, 0.25, 0.35, 0.44, 0.5, 0.56, 0.65, 0.75, 0.85, 0.94]), Curve::Linear, 0.0)?;
        self.motion("w", 3.1, &p10([0.5, 0.8, 1.1, 1.3, 1.45, 1.5, 1.45, 1.3, 1.1, 0.8, 0.5]), Curve::Linear, 0.0)?;
        self.motion("edge", 3.1, &[(0.0, 0.0), (0.125, 0.0), (0.325, 1.0), (0.675, 1.0), (0.875, 0.0), (1.0, 0.0)], Curve::Linear, 0.0)?;
        self.motion("h", 4.0, &[(0.0, 0.8), (0.25, 1.25), (0.55, 0.85), (0.8, 1.3), (1.0, 0.8)], Curve::InOut, 0.0)?;
        self.motion("spike", 4.1, &[(0.0, 0.8), (0.25, 1.3), (0.5, 0.9), (0.75, 1.4), (1.0, 0.8)], Curve::InOut, 0.0)?;
        self.motion("spike2", 5.3, &[(0.0, 1.2), (0.25, 0.7), (0.5, 1.4), (0.75, 0.8), (1.0, 1.2)], Curve::InOut, 0.0)?;
        let (stroke, inner, bloom) = if colorful { (&LINE_STROKE, &LINE_INNER, &LINE_BLOOM) } else { (&LINE_STROKE_MONO, &LINE_INNER_MONO, &LINE_BLOOM_MONO) };
        // 여러 색만 밝기 1.3배, 채도와 흰색은 그대로
        let col = |c: [f32; 3], a: f32| if colorful { rgb(tint(c, 1.3, 1.0), a) } else { rgb(c, a) };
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
        let shade = self.stretched(|dc| unsafe { self.inset(dc, radius, if colorful { 0.13 } else { 0.1 }, s, 4.5 * s) })?;
        let hue = |range, period| colorful.then_some((range, period));
        let inner_src = self.effect(&self.plate_surface(&self.group(&spots(inner), None, Some(&shade))?)?, 0.0, hue(13.0, 12.0))?;
        let stroke_src = self.effect(&self.plate_surface(&self.group(&spots(stroke), None, None)?)?, 0.0, hue(13.0, 12.0))?;
        let blur = (if colorful { 8.0 } else { 6.0 }) * s;
        let bloom_src = self.effect(&self.plate_surface(&self.group(&spots(bloom), None, None)?)?, blur, hue(23.0, 8.0))?;
        let mask_of = |shape: &CompositionBrush| self.both(&self.spot_mask(0.45, "78 * p.w", "60 * p.h")?, shape);
        self.clip(root, radius)?;
        self.layer(root, &inner_src, &mask_of(&self.edges()?)?, 0.7, true)?;
        self.layer(root, &stroke_src, &mask_of(&self.ring(radius - s)?)?, 1.14, true)?;
        self.layer(root, &bloom_src, &self.spot_mask(0.35, "84 * p.w", "110 * p.h")?, 0.8, true)
    }

    // ---------------------------------------------------------------- 판 바깥으로 번지는 빛

    /// 판 테두리 빛 (위 층)과 판 뒤로 번지는 빛 둘 (아래 층, 10 · 30 DIP 넓힌 칸을 흐림)
    /// 조각마다 크기·자리·밝기가 서로 다른 주기로 오감
    fn glow(&self, over: &ContainerVisual, under: &ContainerVisual, radius: f32, tone: Glow) -> Result<()> {
        let (w, h, s) = (self.w, self.h, self.s);
        let palette = match tone {
            Glow::Done => &GLOW_DONE,
            Glow::Failed => &GLOW_FAILED,
            Glow::Hard => &GLOW_HARD,
            Glow::Max => &GLOW_MAX,
        };
        let col = |ci: usize, a: f32| rgb(tint(palette[ci], 1.9, 1.2), a);
        // 판 크기에 맞춰 빛을 늘림, 수치는 350 × 140 DIP 판 기준이고 0.35~4배까지
        let (sx, sy) = ((w / s / 350.0).clamp(0.35, 4.0), (h / s / 140.0).clamp(0.35, 4.0));
        // 오가는 값 (이름, 처음, 반대쪽, 주기 초, 늦춤 초)
        // 폭은 sp 크기, dr 자리 (DIP), op 밝기, gh 높이, 기준 주기는 bs 자리·밝기, ss 크기, ghs 높이
        let (sp, dr, op, gh, bs, ss, ghs) = (0.28f32, 14.0f32, 0.46f32, 0.16f32, 2.3f32, 6.4f32, 2.4f32);
        let waves: [(&str, f32, f32, f32, f32); 17] = [
            ("bw1", 1.0 - sp, 1.0 + sp * 1.1, ss * 0.9, 0.0),
            ("bh1", 1.0 + sp * 0.9, 1.0 - sp * 0.85, ss * 1.26, 0.0),
            ("bx1", -dr, dr * 0.9, bs * 1.6, 0.0),
            ("by1", dr * 0.55, -dr * 0.7, bs * 1.6, 0.0),
            ("bw2", 1.0 + sp, 1.0 - sp * 0.85, ss * 1.1, 0.0),
            ("bh2", 1.0 - sp * 0.8, 1.0 + sp * 1.05, ss * 0.81, 0.0),
            ("bx2", dr * 0.8, -dr * 0.9, bs * 1.88, 0.0),
            ("by2", -dr, dr * 0.65, bs * 1.88, 0.0),
            ("bw3", 1.0 - sp * 0.6, 1.0 + sp * 1.15, ss * 0.98, 0.0),
            ("bh3", 1.0 + sp * 0.75, 1.0 - sp, ss * 1.4, 0.0),
            ("bx3", -dr * 0.6, dr, bs * 1.45, 0.0),
            ("by3", -dr * 0.85, dr * 0.45, bs * 1.45, 0.0),
            ("bgh", 1.0 - gh, 1.0 + gh, ghs, 0.0),
            ("tl", 1.0 - op, 1.0, bs, 0.0),
            ("tr", 1.0 - op, 1.0, bs * 1.32, bs * 0.28),
            ("bl", 1.0 - op, 1.0, bs * 0.84, bs * 0.55),
            ("br", 1.0 - op, 1.0, bs * 1.58, bs * 0.83),
        ];
        for (name, a, b, period, delay) in waves {
            // 처음과 반대쪽 사이를 사인 곡선으로 오감
            self.motion(name, period, &[(0.0, a), (0.5, b), (1.0, a)], Curve::Sine, delay)?;
        }
        // 테두리 둘레 여덟 조각, 칸 (`bw`×`bh`)의 비율 자리에서 오가는 값만큼 움직임
        let edge_spots = |bw: &str, bh: &str| -> Vec<Spot> {
            GLOW_EDGE
                .iter()
                .rev()
                .map(|&(ci, region, quad, rx, ry, fx, fy)| Spot {
                    stops: vec![(0.0, col(ci, 1.0)), (1.0, col(ci, 0.0))],
                    center: format!("Vector2({fx} * {bw} + p.bx{region} * {s}, {fy} * {bh} + p.by{region} * {s})"),
                    radius: format!("Vector2({rx} * p.bw{region} * {sx} * {s}, {ry} * p.bh{region} * p.bgh * {sy} * {s})"),
                    opacity: Some(format!("p.{quad}")),
                })
                .collect()
        };
        // 위 층: 테두리 고리, 지금 판 크기를 따라감
        self.clip(over, radius)?;
        let edge_src = self.plate_surface(&self.group(&edge_spots("p.cw", "p.ch"), None, None)?)?;
        self.layer(over, &edge_src, &self.ring(radius)?, 0.94, false)?;
        // 아래 층: `pad` DIP 넓힌 칸을 흐리고 가로 0.95, 세로 0.9로 줄임, `room`은 흐림이 퍼질 여백
        let behind = |pad: f32, blur: f32, k: f32, spots: Vec<Spot>| -> Result<()> {
            let (bw, bh, room) = (w + 2.0 * pad * s, h + 2.0 * pad * s, (2.5 * blur * s).ceil());
            let inside = self.group(&spots, Some((bw, bh)), None)?;
            self.clip_fixed(&inside, bw, bh, radius + pad * s)?;
            let frame = self.holder(bw + 2.0 * room, bh + 2.0 * room)?;
            inside.SetOffset(Vector3 { X: room, Y: room, Z: 0.0 })?;
            frame.Children()?.InsertAtTop(&inside)?;
            let (fw, fh) = (bw + 2.0 * room, bh + 2.0 * room);
            let v = self.sprite(fw, fh, &self.effect(&self.surface_of(&frame, fw, fh)?, blur * s, None)?)?;
            v.SetOffset(Vector3 { X: -pad * s - room, Y: -pad * s - room, Z: 0.0 })?;
            v.SetCenterPoint(Vector3 { X: fw / 2.0, Y: fh / 2.0, Z: 0.0 })?;
            v.SetScale(Vector3 { X: 0.95, Y: 0.9, Z: 1.0 })?;
            self.bind(&v.cast()?, "Opacity", &format!("Clamp(p.fade * p.alpha * {k}, 0, 1)"))?;
            under.Children()?.InsertAtTop(&v)
        };
        let (bw, bh) = (w + 60.0 * s, h + 60.0 * s);
        let bloom_spots = GLOW_BLOOM
            .iter()
            .rev()
            .map(|&(ci, rx, ry, fx, fy)| Spot {
                stops: vec![(0.0, col(ci, 1.0 - op * 0.5)), (1.0, col(ci, 0.0))],
                center: format!("Vector2({} , {})", fx * bw, fy * bh),
                radius: format!("Vector2({}, {})", rx * sx * s, ry * sy * s),
                opacity: None,
            })
            .collect();
        behind(30.0, 22.5, 0.3, bloom_spots)?;
        behind(10.0, 3.0, 0.34, edge_spots(&(w + 20.0 * s).to_string(), &(h + 20.0 * s).to_string()))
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

/// 지금 판에 맞는 모서리 반지름 식, 판 높이·너비의 반을 안 넘음
fn corner(radius: f32) -> String {
    format!("Min({radius}, Min(p.cw, p.ch) / 2)")
}

/// 원뿔 그라데이션 셋 (가림, 흰 심, 번짐), 12시부터 시계 방향 비율에 따른 흰색 알파, premultiplied BGRA
fn conic_images(side: u32) -> [Vec<u8>; 3] {
    let n = (side * side * 4) as usize;
    let mut out = [vec![0u8; n], vec![0u8; n], vec![0u8; n]];
    let c = side as f32 / 2.0;
    for y in 0..side {
        for x in 0..side {
            let (dx, dy) = (x as f32 + 0.5 - c, y as f32 + 0.5 - c);
            let f = (dx.atan2(-dy) / std::f32::consts::TAU).rem_euclid(1.0);
            let i = ((y * side + x) * 4) as usize;
            for (img, stops) in out.iter_mut().zip([&SPIN_MASK[..], &SPIN_CORE[..], &SPIN_BLOOM[..]]) {
                let a = (stop_at(stops, f) * 255.0).round() as u8;
                img[i..i + 4].copy_from_slice(&[a, a, a, a]);
            }
        }
    }
    out
}

/// 멈춤점 (비율, 알파) 사이를 직선으로 이음
fn stop_at(stops: &[(f32, f32)], f: f32) -> f32 {
    for k in stops.windows(2) {
        if f <= k[1].0 {
            let t = if k[1].0 > k[0].0 { (f - k[0].0) / (k[1].0 - k[0].0) } else { 1.0 };
            return k[0].1 + (k[1].1 - k[0].1) * t;
        }
    }
    stops[stops.len() - 1].1
}

// ---------------------------------------------------------------- 빛 모양 수치 (DIP)

/// 도는 빛의 원뿔 무늬 (가림, 흰 심, 번짐), 멈춤점은 (12시부터 시계 방향 비율, 알파)
const SPIN_MASK: [(f32, f32); 10] = [(0.0, 0.0), (0.30, 0.0), (0.36, 0.1), (0.44, 0.35), (0.52, 1.0), (0.80, 1.0), (0.86, 0.35), (0.92, 0.1), (0.95, 0.0), (1.0, 0.0)];
const SPIN_CORE: [(f32, f32); 11] = [(0.0, 0.0), (0.54, 0.0), (0.57, 0.1), (0.60, 0.3), (0.63, 0.6), (0.66, 0.75), (0.69, 0.6), (0.72, 0.3), (0.75, 0.1), (0.78, 0.0), (1.0, 0.0)];
const SPIN_BLOOM: [(f32, f32); 14] = [
    (0.0, 0.0),
    (0.58, 0.0),
    (0.62, 0.03),
    (0.65, 0.08),
    (0.67, 0.2),
    (0.69, 0.45),
    (0.70, 0.85),
    (0.705, 0.85),
    (0.715, 0.45),
    (0.73, 0.2),
    (0.75, 0.08),
    (0.78, 0.03),
    (0.82, 0.0),
    (1.0, 0.0),
];
/// 도는 빛 테두리의 회색 조각 (회색 0..255, 자리 가로·세로 비율, 반지름 가로·세로 DIP), 앞에 있을수록 위
const SPIN_GREYS: [(f32, f32, f32, f32, f32); 9] = [
    (180.0, 0.33, -0.074, 70.0, 40.0),
    (140.0, 0.12, -0.05, 60.0, 35.0),
    (160.0, 0.021, 0.683, 40.0, 70.0),
    (130.0, 0.021, 0.683, 20.0, 35.0),
    (170.0, 0.744, 1.0, 180.0, 32.0),
    (150.0, 0.55, 1.0, 85.0, 26.0),
    (190.0, 0.939, 0.0, 74.0, 32.0),
    (145.0, 1.0, 0.271, 26.0, 42.0),
    (165.0, 1.0, 0.271, 52.0, 48.0),
];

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
const LINE_STROKE_MONO: [LineSpot; 10] = [
    spot(&[(0.0, W, 0.38), (0.30, W, 0.12), (0.65, W, 0.0)], 24.0, 28.0, "p.w", "p.h", 0.0, false, 2.0),
    spot(fade_to!([200.0; 3], 1.0), 36.0, 36.0, "p.w", "p.h", 0.0, false, 2.0),
    spot(fade_to!([170.0; 3], 1.0), 30.0, 32.0, "p.w", "p.h", 39.0, false, 0.0),
    spot(fade_to!([155.0; 3], 1.0), 33.0, 28.0, "p.w", "p.h", -36.0, false, 2.0),
    spot(fade_to!([185.0; 3], 1.0), 29.0, 34.0, "p.w", "p.h", -54.0, false, 0.0),
    spot(fade_to!([165.0; 3], 1.0), 27.0, 30.0, "p.w", "p.h", 51.0, false, -1.0),
    spot(fade_to!([180.0; 3], 1.0), 36.0, 24.0, "p.w", "p.h", 21.0, false, 1.0),
    spot(fade_to!([160.0; 3], 1.0), 30.0, 22.0, "p.w", "p.h", -21.0, false, 0.0),
    spot(fade_to!([175.0; 3], 1.0), 25.0, 28.0, "p.w", "p.h", 66.0, false, 1.0),
    spot(fade_to!([190.0; 3], 1.0), 23.0, 30.0, "p.w", "p.h", -66.0, false, -1.0),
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
const LINE_INNER_MONO: [LineSpot; 9] = [
    spot(fade_to!([200.0; 3], 0.48), 33.0, 30.0, "p.w", "p.h", 0.0, false, 0.0),
    spot(fade_to!([170.0; 3], 0.42), 24.0, 26.0, "p.w", "p.h", 39.0, false, -3.0),
    spot(fade_to!([155.0; 3], 0.48), 27.0, 24.0, "p.w", "p.h", -36.0, false, 0.0),
    spot(fade_to!([185.0; 3], 0.42), 23.0, 28.0, "p.w", "p.h", -54.0, false, -2.0),
    spot(fade_to!([165.0; 3], 0.50), 24.0, 24.0, "p.w", "p.h", 51.0, false, -1.0),
    spot(fade_to!([180.0; 3], 0.45), 30.0, 20.0, "p.w", "p.h", 21.0, false, 0.0),
    spot(fade_to!([160.0; 3], 0.40), 25.0, 18.0, "p.w", "p.h", -21.0, false, -2.0),
    spot(fade_to!([175.0; 3], 0.45), 21.0, 24.0, "p.w", "p.h", 66.0, false, 0.0),
    spot(fade_to!([190.0; 3], 0.52), 18.0, 26.0, "p.w", "p.h", -66.0, false, -1.0),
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
const LINE_BLOOM_MONO: [LineSpot; 9] = [
    spot(&[(0.0, [200.0; 3], 0.14), (0.30, [200.0; 3], 0.09), (0.88, [200.0; 3], 0.0)], 12.0, 42.0, "p.spike", "p.h", 0.08, true, -2.0),
    spot(&[(0.0, [170.0; 3], 0.12), (0.5, [170.0; 3], 0.06), (0.95, [170.0; 3], 0.0)], 10.0, 35.0, "p.spike2", "p.h", 0.22, true, -4.0),
    spot(&[(0.0, [200.0; 3], 0.14), (0.40, [200.0; 3], 0.10), (0.90, [200.0; 3], 0.0)], 14.0, 38.0, "(2 - p.spike)", "p.h", 0.36, true, -3.0),
    spot(&[(0.0, [180.0; 3], 0.08), (0.55, [180.0; 3], 0.03), (0.96, [180.0; 3], 0.0)], 14.0, 28.0, "p.spike2", "p.h", 0.50, true, -2.0),
    spot(&[(0.0, [190.0; 3], 0.14), (0.35, [190.0; 3], 0.10), (0.89, [190.0; 3], 0.0)], 12.0, 40.0, "(2 - p.spike2)", "p.h", 0.64, true, -4.0),
    spot(&[(0.0, [170.0; 3], 0.13), (0.48, [170.0; 3], 0.04), (0.94, [170.0; 3], 0.0)], 7.0, 45.0, "p.spike", "p.h", 0.78, true, -2.0),
    spot(&[(0.0, [185.0; 3], 0.14), (0.42, [185.0; 3], 0.10), (0.91, [185.0; 3], 0.0)], 10.0, 32.0, "(2 - p.spike)", "p.h", 0.92, true, -3.0),
    spot(&[(0.0, W, 0.5), (0.20, W, 0.45), (0.50, W, 0.25), (1.0, W, 0.0)], 21.0, 15.0, "p.spike", "p.spike2", 0.0, false, 1.0),
    spot(&[(0.0, W, 0.15), (0.25, W, 0.06), (0.55, W, 0.015), (0.80, W, 0.0)], 42.0, 40.0, "p.w", "p.h", 0.0, false, 0.0),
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

/// 번지는 빛의 색, 완료 배지 초록 #13A065와 실패 배지 빨강 #F04452 둘레, 밝기 1.9·채도 1.2를 입혀 씀
const GLOW_DONE: [[f32; 3]; 9] = [
    [19.0, 160.0, 101.0],
    [40.0, 185.0, 125.0],
    [30.0, 150.0, 95.0],
    [15.0, 140.0, 110.0],
    [60.0, 195.0, 130.0],
    [25.0, 170.0, 115.0],
    [80.0, 205.0, 145.0],
    [20.0, 130.0, 95.0],
    [45.0, 180.0, 140.0],
];
const GLOW_HARD: [[f32; 3]; 9] = [
    [214.0, 40.0, 92.0],
    [235.0, 70.0, 120.0],
    [200.0, 35.0, 85.0],
    [225.0, 60.0, 130.0],
    [245.0, 85.0, 130.0],
    [215.0, 50.0, 100.0],
    [250.0, 100.0, 145.0],
    [190.0, 30.0, 80.0],
    [230.0, 65.0, 115.0],
];
const GLOW_MAX: [[f32; 3]; 9] = [
    [165.0, 60.0, 215.0],
    [190.0, 90.0, 235.0],
    [150.0, 50.0, 200.0],
    [140.0, 75.0, 225.0],
    [200.0, 105.0, 240.0],
    [170.0, 70.0, 220.0],
    [210.0, 120.0, 245.0],
    [140.0, 45.0, 190.0],
    [185.0, 85.0, 230.0],
];
const GLOW_FAILED: [[f32; 3]; 9] = [
    [240.0, 68.0, 82.0],
    [255.0, 95.0, 95.0],
    [225.0, 60.0, 75.0],
    [250.0, 120.0, 110.0],
    [255.0, 80.0, 90.0],
    [235.0, 75.0, 95.0],
    [255.0, 110.0, 100.0],
    [210.0, 55.0, 70.0],
    [245.0, 90.0, 105.0],
];
/// 테두리 둘레 조각 (색 번호, 오가는 값 묶음, 밝기를 따를 모서리, 반지름 가로·세로 DIP, 자리 가로·세로 비율)
const GLOW_EDGE: [(usize, u8, &str, f32, f32, f32, f32); 8] = [
    (0, 1, "tl", 80.0, 19.0, 0.27, 0.0),
    (6, 2, "tr", 74.0, 11.0, 0.73, -0.01),
    (7, 3, "tr", 15.0, 44.0, 1.0, 0.33),
    (8, 1, "br", 19.0, 38.0, 1.01, 0.72),
    (4, 2, "br", 84.0, 13.0, 0.67, 1.0),
    (1, 3, "bl", 60.0, 21.0, 0.24, 1.01),
    (2, 1, "bl", 17.0, 40.0, 0.0, 0.60),
    (3, 2, "tl", 13.0, 32.0, -0.01, 0.28),
];
/// 넓게 번지는 조각 (색 번호, 반지름 가로·세로 DIP, 자리 가로·세로 비율)
const GLOW_BLOOM: [(usize, f32, f32, f32, f32); 7] = [
    (0, 110.0, 30.0, 0.27, 0.03),
    (6, 100.0, 20.0, 0.73, 0.01),
    (7, 26.0, 62.0, 1.0, 0.33),
    (8, 30.0, 56.0, 1.01, 0.72),
    (4, 120.0, 22.0, 0.67, 0.99),
    (1, 88.0, 32.0, 0.24, 0.99),
    (2, 28.0, 58.0, 0.0, 0.60),
];
