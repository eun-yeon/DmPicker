//! Direct2D 기반: 팝업 창의 픽셀별 알파 서피스, 효과 도우미, 텍스트 형식, 아이콘,
//! 검색창과 알림이 같이 쓰는 색과 그림자
//! 서피스는 합성기 (Windows.UI.Composition)에 올리고, 못 쓰면 DirectComposition으로 올림

use windows::core::{Error, Interface, Result, HSTRING};
use windows::Win32::Foundation::{D2DERR_RECREATE_TARGET, HWND, S_OK};
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::Direct3D::*;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::DirectComposition::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;

use crate::icons::{Icon, VIEW};
use crate::scene::Scene;

// 색: 어두운 판 위에 불투명도만 다른 흰색
// 글자·아이콘·채움이 판처럼 배경색을 띠고, 배경이 얼마나 밝든 진하기 순서가 유지됨
pub const fn white(a: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F { r: 1.0, g: 1.0, b: 1.0, a }
}
/// 기본 글자: 입력한 글, 제목, 곡 이름, 레벨
pub const TEXT: D2D1_COLOR_F = white(0.96);
/// 보조: 라벨, 아랫줄, 평소 아이콘
pub const SUB: D2D1_COLOR_F = white(0.70);
/// 3순위: 안내 문구, 메모, 없는 레벨
/// 11-12 px 글자가 읽히는 가장 흐린 값 (판 뒤가 가장 밝아도 4.5:1 이상)
pub const FAINT: D2D1_COLOR_F = white(0.55);
/// 4순위: 고를 수 없는 줄의 글자, 재킷도 이만큼 흐리게
pub const DISABLED: D2D1_COLOR_F = white(0.32);
/// 커서: 순백, 옆 글자보다 한 단계 밝게 (얇은 선은 더 흐려 보임)
pub const CARET: D2D1_COLOR_F = white(1.0);
/// 채움 불투명도, 흐린 순으로 TRACK 세그먼트 컨트롤 트랙, HOVER 호버,
/// SELECTED 고른 줄·평소 버튼, STRONG 호버한 버튼·세그먼트 손잡이, PRESSED 누르는 버튼
pub const FILL_TRACK: f32 = 0.06;
pub const FILL_HOVER: f32 = 0.10;
pub const FILL_SELECTED: f32 = 0.14;
pub const FILL_STRONG: f32 = 0.20;
pub const FILL_PRESSED: f32 = 0.26;
/// 클라이언트 창과 트레이 메뉴 바탕
/// 무채색이 아니면 넓게 깔았을 때 남색으로 보임
pub const TINT: D2D1_COLOR_F = D2D1_COLOR_F { r: 0.0745, g: 0.0745, b: 0.0745, a: 1.0 }; // #131313
/// 클라이언트 창의 제목 줄과 메뉴와 검색바, 내용 바탕보다 이만큼 밝음
/// 3 %는 어두운 쪽이 눌리는 모니터에서 내용과 거의 같은 색으로 보임
pub const FILL_FRAME: f32 = 0.08;
/// 창 메뉴 위에 뜨는 메뉴와 달력, 그보다 한 단계 더 밝음
pub const FILL_OVER: f32 = FILL_FRAME * 2.0;
/// 게임 위 판 (바와 알림): 위는 검고 높이의 이 비율부터 맑아져 아래 끝에서 [`CLEAR`]만큼 뒤가 비침
const CLEAR_FROM: f32 = 0.45;
const CLEAR_CURVE: f32 = 1.6;
const CLEAR: f32 = 0.75;
/// 맑아지는 구간의 최대 높이 (DIP), 비율로만 두면 바보다 높은 알림은 글 뒤까지 비침
const CLEAR_H: f32 = 25.3;
/// 목록 판은 아래까지 글이 있어서 전체가 고르게 이만큼 비침
const SHEET_CLEAR: f32 = 0.34;
/// 게임 위 판의 테두리 선 (자리, 흰색 진하기), 맑아지는 아래가 조금 더 밝음
const RIM: [(f32, f32); 3] = [(0.0, 0.22), (0.45, 0.16), (1.0, 0.30)];
/// 판 가장자리를 흐리는 표준편차 (DIP), 선 위에서 판이 절반이 되어 뒤 배경빛이 안쪽으로 스밈
const EDGE_BLUR: f32 = 5.0;
/// 뒤를 못 흐릴 때 (유리 효과 꺼짐, 방송용 창) 흐린 화면 대신 판 밑에 까는 색
pub const WALL: D2D1_COLOR_F = D2D1_COLOR_F { r: 0.314, g: 0.314, b: 0.314, a: 0.86 };
/// 유리 효과가 `glass` (0..1)만큼 보일 때 [`WALL`] 밑에 까는 층의 불투명도
/// `glass` 그대로 쓰면 둘 다 옅은 중간에 흐리지 않은 게임 화면이 비침
pub fn glass_rest(glass: f32) -> f32 {
    glass / (1.0 - WALL.a * (1.0 - glass))
}

/// 즐겨찾기: 켜진 별의 테두리·채움과 켤 때 튀는 점
pub const FAVORITE: D2D1_COLOR_F = D2D1_COLOR_F { r: 1.0, g: 0.788, b: 0.290, a: 1.0 }; // #FFC94A

/// 글리프 왼쪽에 물리 px로 1쯤 여백이 있음, 그만큼 앞당겨 그려야 글자가 정렬선에 맞음
pub const BEARING: f32 = 1.0;

/// 애니메이션 프레임 상한, 프레임은 그래도 모니터 주사율에 맞춰 나감 (`Gfx::sync`)
/// 검색창과 앞에 있는 앱 창: 240 Hz까지는 주사율 그대로, CPU가 fps에 비례해 늘어서 더 빠른 모니터는 나눠서 이 아래로
pub const MAX_FPS: u32 = 240;
/// 알림·성과 패널과 뒤에 있는 앱 창: 곡 인식 중에도 계속 그려서, 키 입력이 게임 프레임에 기대는 인식이 게임과 CPU를 덜 다투게 낮춤
pub const TOAST_MAX_FPS: u32 = 120;

/// UI 글꼴, exe에 넣어 둬서 설치 안 된 PC에서도 같은 글꼴로 보임
/// Pretendard는 쓰는 굵기 (400 · 500 · 600)만 배포본 그대로, Floor는 층수와 BPM에 나오는 글자만 모아 둔 것
const UI_FAMILY: &str = "Pretendard";
static UI_FONTS: [&[u8]; 4] = [
    include_bytes!("../assets/fonts/Pretendard-Regular.woff2"),
    include_bytes!("../assets/fonts/Pretendard-Medium.woff2"),
    include_bytes!("../assets/fonts/Pretendard-SemiBold.woff2"),
    include_bytes!("../assets/fonts/Floor.woff2"),
];

type Pending<T> = Option<std::thread::JoinHandle<Result<T>>>;

thread_local! {
    static FIRST_DEVICE: std::cell::Cell<Pending<ID3D11Device>> = const { std::cell::Cell::new(None) };
    static FIRST_FONTS: std::cell::Cell<Pending<IDWriteFontCollection>> = const { std::cell::Cell::new(None) };
    // 검색창과 알림이 같이 씀, 압축은 처음 한 번만 풂
    static UI_COLLECTION: std::cell::OnceCell<Option<IDWriteFontCollection>> = const { std::cell::OnceCell::new() };
}

fn create_device() -> Result<ID3D11Device> {
    let mut d3d: Option<ID3D11Device> = None;
    unsafe {
        D3D11CreateDevice(
            None,
            D3D_DRIVER_TYPE_HARDWARE,
            Default::default(),
            // 드라이버 보조 스레드를 막음, NVIDIA와 Intel에서 재 보니 프레임 간격은 같고 그리기 CPU가 3~4할 줄어듦
            D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_PREVENT_INTERNAL_THREADING_OPTIMIZATIONS,
            None,
            D3D11_SDK_VERSION,
            Some(&mut d3d),
            None,
            None,
        )?;
    }
    Ok(d3d.unwrap())
}

/// 창이 뜨기까지 오래 걸리는 둘을 곡 목록 읽는 동안 만들어 둠, 실패하면 첫 창이 그 자리에서 다시 만듦
pub fn prepare_graphics() {
    FIRST_DEVICE.set(std::thread::Builder::new().spawn(create_device).ok());
    FIRST_FONTS.set(std::thread::Builder::new().spawn(|| {
        let dwrite: IDWriteFactory = unsafe { DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED) }?;
        load_ui_fonts(&dwrite)
    }).ok());
}

fn prepared<T>(job: Pending<T>, make: impl FnOnce() -> Result<T>) -> Result<T> {
    match job.and_then(|h| h.join().ok()) {
        Some(Ok(value)) => Ok(value),
        _ => make(),
    }
}

pub struct DrawContext {
    dc: ID2D1DeviceContext,
    // 같은 판정의 빛 띠는 줄마다 자리가 달라도 색 단계가 같음
    stops: std::cell::RefCell<std::collections::VecDeque<(Vec<[u32; 5]>, ID2D1GradientStopCollection)>>,
}

impl std::ops::Deref for DrawContext {
    type Target = ID2D1DeviceContext;

    fn deref(&self) -> &Self::Target {
        &self.dc
    }
}

pub struct Gfx {
    pub factory: ID2D1Factory1,
    dwrite: IDWriteFactory,
    pub dc: DrawContext,
    /// 못 읽었으면 None, 설치된 글꼴로 대신 그림
    ui_fonts: Option<IDWriteFontCollection>,
    swapchain: IDXGISwapChain1,
    /// 창 크기 (px), swapchain은 칸을 위에서 아래로 쌓음
    /// 그린 화면, 빛 띠를 비출 글 모양 (`shine`), 유리 효과 마스크 (쓸 수 있을 때)
    pub size: (f32, f32),
    /// 게임 위에 뜨는 창, 판이 비쳐서 커서를 다르게 그림
    pub overlay: bool,
    /// 글 모양 칸의 높이 (px), 창 위쪽 제목까지만, 0이면 칸 없음
    shine_height: u32,
    /// 유리 효과 마스크 칸이 있음
    mask_cell: bool,
    background: std::cell::RefCell<Option<Background>>,
    /// 비트맵을 더 할당할 수 없으면 이 장치에서는 바로 그리는 경로로 돌아감
    cache_full: std::cell::Cell<bool>,
    /// 버퍼마다 마스크 자리에 그린 모양, 같으면 다시 안 그림
    mask_keys: std::cell::RefCell<[Vec<f32>; 2]>,
    /// 이번 프레임에 마스크를 다시 그린 버퍼와 모양, EndDraw가 성공해야 Present 때 `mask_keys`에 넣음
    mask_drawn: std::cell::RefCell<Option<(usize, Vec<f32>)>>,
    /// 지금 그리는 버퍼 번호 (0, 1), D3D11 swapchain은 늘 0번 이름으로 버퍼를 돌려 써서 직접 셈
    back: std::cell::Cell<usize>,
    /// 창에 올린 방식: 합성기 (빛을 겹칠 수 있음) 또는 그걸 못 쓸 때 DirectComposition
    stage: Stage,
    /// 프레임당 vblank 수, 모니터 주사율을 나눠 `max_fps` 이하로 맞춤
    /// 모든 프레임이 같은 시간 보임 (240 Hz에서 타이머로 60 fps를 맞출 때 생기는 4-5-4 떨림 없음)
    sync: std::cell::Cell<u32>,
    max_fps: std::cell::Cell<u32>,
    // 애니메이션 중엔 프레임마다 객체를 새로 만드는 게 CPU를 제일 많이 써서 캐시함
    brushes: std::cell::RefCell<std::collections::HashMap<[u32; 4], ID2D1SolidColorBrush>>,
    /// 게임 위 판의 색과 테두리 선 단계, 자리와 진하기만 바꿔 씀
    clear_stops: ID2D1GradientStopCollection,
    rim_stops: ID2D1GradientStopCollection,
    /// 커서 둘레로 번지는 빛과 그 커서 높이 (px)
    caret_glow: std::cell::RefCell<Option<(f32, ID2D1Bitmap1)>>,
    layouts: std::cell::RefCell<std::collections::HashMap<(usize, String, u32, u32), IDWriteTextLayout>>,
    icons: std::cell::RefCell<std::collections::HashMap<Icon, ID2D1PathGeometry1>>,
}

/// 마지막 판 모양 (`key`)과 그 마스크, 그림은 같은 모양이 두 프레임 이어질 때부터 있음
/// 뒤에 비치는 게임은 합성기가 그려서 이 그림에 안 들어감
struct Background {
    key: Vec<f32>,
    mask: ID2D1Image,
    bitmap: Option<ID2D1Bitmap1>,
}

enum Stage {
    Scene(Scene),
    /// 놓으면 창에서 내려감
    Plain {
        dcomp: IDCompositionDevice,
        _target: IDCompositionTarget,
        visual: IDCompositionVisual,
        /// 지금 swapchain이 아직 창에 안 붙음, 첫 그림이 나갈 때 붙임 (`Gfx::present`)
        loose: std::cell::Cell<bool>,
    },
}

impl Gfx {
    /// `max_fps`: [`MAX_FPS`] 또는 [`TOAST_MAX_FPS`]
    /// `effects`는 합성기로 빛을 겹치거나 방송용 창에 비치는 창만: 빛 띠를 비출 글 모양 칸의 높이 (알림·성과 패널), 유리 효과 마스크 칸과 흐림 층까지 만들지
    pub fn new(hwnd: HWND, width: u32, height: u32, max_fps: u32, effects: Option<(u32, bool)>) -> Result<Self> {
        let (shine_height, glass) = effects.unwrap_or_default();
        unsafe {
            let d3d = prepared(FIRST_DEVICE.take(), create_device)?;
            let dxgi_device: IDXGIDevice = d3d.cast()?;
            // 대기 프레임 1개, Present가 화면을 기다려서 각 프레임이 실제로 보일 vblank 기준으로 계산됨
            // 애니메이션을 시작할 때 쌓인 프레임이 몰려 나가지 않음
            dxgi_device.cast::<IDXGIDevice1>()?.SetMaximumFrameLatency(1)?;

            let factory: ID2D1Factory1 = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            let d2d_device = factory.CreateDevice(&dxgi_device)?;
            let dc = d2d_device.CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS_NONE)?;

            let dxgi_factory: IDXGIFactory2 = CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0))?;
            // 글 모양과 유리 효과 마스크를 같은 버퍼 아래 칸에 그림, 판과 같은 Present로 나가서 한 프레임도 안 어긋남
            let cells = 1 + (shine_height > 0) as usize + glass as usize;
            let desc = DXGI_SWAP_CHAIN_DESC1 {
                Width: width,
                Height: height + shine_height + if glass { height } else { 0 },
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
                BufferCount: 2,
                SwapEffect: DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL,
                AlphaMode: DXGI_ALPHA_MODE_PREMULTIPLIED,
                ..Default::default()
            };
            let swapchain = dxgi_factory.CreateSwapChainForComposition(&dxgi_device, &desc, None)?;

            let scene = effects.and_then(|_| {
                Scene::new(hwnd, &swapchain, &d2d_device, (width as f32, height as f32), cells, glass).inspect_err(|e| eprintln!("scene: {e:?}")).ok()
            });
            let (stage, swapchain, cells) = match scene {
                Some(s) => (Stage::Scene(s), swapchain, cells),
                None => {
                    // 아래 칸을 비출 합성기가 없으니 창 크기로 다시 만듦
                    let swapchain = if cells > 1 {
                        drop(swapchain);
                        dxgi_factory.CreateSwapChainForComposition(&dxgi_device, &DXGI_SWAP_CHAIN_DESC1 { Height: height, ..desc }, None)?
                    } else {
                        swapchain
                    };
                    let dcomp: IDCompositionDevice = DCompositionCreateDevice(&dxgi_device)?;
                    let target = dcomp.CreateTargetForHwnd(hwnd, true)?;
                    let visual = dcomp.CreateVisual()?;
                    target.SetRoot(&visual)?;
                    (Stage::Plain { dcomp, _target: target, visual, loose: true.into() }, swapchain, 1)
                }
            };

            let dwrite: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
            let ui_fonts = UI_COLLECTION.with(|c| {
                c.get_or_init(|| prepared(FIRST_FONTS.take(), || load_ui_fonts(&dwrite)).inspect_err(|e| eprintln!("ui font load failed: {e:?}")).ok()).clone()
            });
            let clear: Vec<_> = (0..=12)
                .map(|i| i as f32 / 12.0)
                .map(|u| D2D1_GRADIENT_STOP { position: u, color: color(0.0, 0.0, 0.0, 1.0 - CLEAR * u.powf(CLEAR_CURVE)) })
                .collect();
            let g = Self {
                clear_stops: stop_list(&dc, &clear)?,
                rim_stops: stop_list(&dc, &RIM.map(|(position, a)| D2D1_GRADIENT_STOP { position, color: white(a) }))?,
                caret_glow: Default::default(),
                factory,
                dwrite,
                dc: DrawContext { dc, stops: Default::default() },
                ui_fonts,
                swapchain,
                size: (width as f32, height as f32),
                overlay: effects.is_some(),
                shine_height: if cells > 1 { shine_height } else { 0 },
                mask_cell: cells > 1 && glass,
                background: Default::default(),
                cache_full: std::cell::Cell::new(false),
                mask_keys: Default::default(),
                mask_drawn: Default::default(),
                back: std::cell::Cell::new(0),
                stage,
                sync: std::cell::Cell::new(1),
                max_fps: max_fps.into(),
                brushes: Default::default(),
                layouts: Default::default(),
                icons: Default::default(),
            };
            g.bind_target()?;
            g.retune(hwnd);
            Ok(g)
        }
    }

    /// 합성기에 올렸으면 그 장면 (빛을 겹칠 수 있음)
    pub fn scene(&self) -> Option<&Scene> {
        match &self.stage {
            Stage::Scene(s) => Some(s),
            Stage::Plain { .. } => None,
        }
    }

    /// 판 뒤 흐림 층이 있음, 없으면 마스크를 안 그리고 판 밑엔 늘 [`WALL`]
    pub fn has_glass(&self) -> bool {
        self.scene().is_some_and(Scene::has_glass)
    }

    /// 판 모양 `key`의 마스크와 그림자·칠·테두리를 구운 그림
    /// 모양이 바뀌는 동안엔 프레임마다 새로 구워야 해서 그림은 None, 부르는 쪽이 `paint`로 직접 그림
    pub fn background(
        &self,
        key: &[f32],
        prepare: impl FnOnce() -> Result<ID2D1Image>,
        paint: impl FnOnce() -> Result<()>,
    ) -> Result<(ID2D1Image, Option<ID2D1Bitmap1>)> {
        let mut cache = self.background.borrow_mut();
        if let Some(bg) = cache.as_mut().filter(|bg| bg.key == key) {
            if bg.bitmap.is_none() {
                bg.bitmap = self.cache_bitmap(self.size, paint)?;
            }
            return Ok((bg.mask.clone(), bg.bitmap.clone()));
        }
        // prepare가 효과 입력을 일부만 바꾸고 실패해도 이전 입력을 재사용하지 않음
        *cache = None;
        let mask = prepare()?;
        *cache = Some(Background { key: key.to_vec(), mask: mask.clone(), bitmap: None });
        Ok((mask, None))
    }

    /// 투명 비트맵에 그림, 그리는 중 (BeginDraw 안)엔 못 부름
    /// 비트맵을 못 만들면 None, 부르는 쪽이 창에 직접 그림
    pub fn cache_bitmap(&self, size: (f32, f32), paint: impl FnOnce() -> Result<()>) -> Result<Option<ID2D1Bitmap1>> {
        if self.cache_full.get() {
            return Ok(None);
        }
        unsafe {
            let dc = &self.dc;
            let size = D2D_SIZE_U { width: size.0 as u32, height: size.1 as u32 };
            let props = bitmap_props(D2D1_BITMAP_OPTIONS_TARGET);
            let bmp = match dc.CreateBitmap(size, None, 0, &props) {
                Ok(bmp) => bmp,
                Err(e) if device_lost(&e) => return Err(e),
                Err(e) => {
                    eprintln!("bitmap cache: {e:?}");
                    self.cache_full.set(true);
                    return Ok(None);
                }
            };
            let _home = Retarget(dc, dc.GetTarget()?);
            dc.SetTarget(&bmp);
            let d = Drawing::begin(dc, &windows_numerics::Matrix3x2::identity());
            dc.Clear(None);
            paint()?;
            d.end()?;
            Ok(Some(bmp))
        }
    }

    /// 그림자가 아래 마스크 자리로 번지지 않게 창에 보이는 자리로 자름
    /// 구운 판 그림은 투명한 곳까지 덮어써서 먼저 안 지워도 됨
    /// 그리는 중 (BeginDraw 안)에 부르고 [`Gfx::end_content`]로 닫음
    pub fn begin_content(&self, background: Option<&ID2D1Bitmap1>) {
        // 지난 프레임이 EndDraw에서 실패했으면 그때 그린 마스크는 버림
        self.mask_drawn.take();
        unsafe {
            self.dc.PushAxisAlignedClip(&rect(0.0, 0.0, self.size.0, self.size.1), D2D1_ANTIALIAS_MODE_ALIASED);
            if let Some(bmp) = background {
                self.dc.DrawImage(bmp, None, None, D2D1_INTERPOLATION_MODE_NEAREST_NEIGHBOR, D2D1_COMPOSITE_MODE_SOURCE_COPY);
            } else {
                self.dc.Clear(None);
            }
        }
    }

    pub fn end_content(&self) {
        unsafe { self.dc.PopAxisAlignedClip() };
    }

    /// 그리는 중에 마스크 자리를 `paint`로 다시 그림, `paint`는 창 좌표 px로 판 모양을 흰색으로 칠하고 `a`는 그 불투명도
    /// 지금 버퍼에 같은 `key`로 그려 둔 적이 있으면 그대로 둠 (버퍼 내용은 다음 차례까지 남음)
    /// 유리 효과를 꺼도 그림, 다시 켜지는 첫 프레임부터 지금 모양이라야 함
    pub fn paint_mask(&self, key: &[f32], a: f32, paint: impl FnOnce() -> Result<()>) -> Result<()> {
        if !self.has_glass() {
            return Ok(());
        }
        let i = self.back.get();
        if self.mask_keys.borrow()[i] == key {
            return Ok(());
        }
        // 다 그려지기 전엔 이 버퍼 마스크를 못 믿음, 실패하면 다음 차례에 다시 그림
        self.mask_keys.borrow_mut()[i].clear();
        self.paint_cell(self.size.1 + self.shine_height as f32, self.size.1, &windows_numerics::Matrix3x2::identity(), || {
            faded(&self.dc, a, None, paint)
        })?;
        *self.mask_drawn.borrow_mut() = Some((i, key.to_vec()));
        Ok(())
    }

    /// 그리는 중에 글 모양 칸을 지우고 `paint`로 흰 글을 그림, `xf`는 글을 창에 놓는 변환, 칸이 없으면 None
    pub fn paint_shine<T>(&self, xf: &windows_numerics::Matrix3x2, paint: impl FnOnce() -> Result<T>) -> Result<Option<T>> {
        if self.shine_height == 0 {
            return Ok(None);
        }
        self.paint_cell(self.size.1, self.shine_height as f32, xf, paint).map(Some)
    }

    fn paint_cell<T>(&self, y: f32, height: f32, xf: &windows_numerics::Matrix3x2, paint: impl FnOnce() -> Result<T>) -> Result<T> {
        unsafe {
            let mut was = windows_numerics::Matrix3x2::identity();
            self.dc.GetTransform(&mut was);
            let down = windows_numerics::Matrix3x2::translation(0.0, y);
            self.dc.SetTransform(&down);
            self.dc.PushAxisAlignedClip(&rect(0.0, 0.0, self.size.0, height), D2D1_ANTIALIAS_MODE_ALIASED);
            self.dc.Clear(Some(&color(0.0, 0.0, 0.0, 0.0)));
            self.dc.SetTransform(&(*xf * down));
            let r = paint();
            self.dc.PopAxisAlignedClip();
            self.dc.SetTransform(&was);
            r
        }
    }

    /// 드라이버가 바뀌거나 다시 시작돼 못 쓰게 된 장치, 숨은 창은 그리다 실패할 일이 없어서 띄우기 전에 봄
    pub fn lost(&self) -> bool {
        unsafe { self.swapchain.GetDevice::<ID3D11Device>().and_then(|d| d.GetDeviceRemovedReason()) }.is_err()
    }

    /// 남겨 둔 장치를 이 크기로 이어 씀, 못 쓰게 됐으면 false라 버리고 새로 만들어야 함
    pub fn fit(&mut self, width: u32, height: u32) -> bool {
        !self.lost() && (self.size == (width as f32, height as f32) || self.resize(width, height).is_ok())
    }

    /// 창이 있는 모니터의 주사율을 다시 읽음 (창을 띄울 때 호출)
    pub fn retune(&self, hwnd: HWND) {
        // Present는 1..=4만 받음 (주사율이 상한의 4배를 넘으면 상한보다 조금 빨라짐)
        self.sync.set(crate::sys::refresh_hz(hwnd).div_ceil(self.max_fps.get()).clamp(1, 4));
    }

    /// 띄워 둔 채 상한을 바꿈
    pub fn pace(&self, hwnd: HWND, max_fps: u32) {
        if self.max_fps.replace(max_fps) != max_fps {
            self.retune(hwnd);
        }
    }

    /// 장치와 거기서 만든 것은 그대로 두고 창 크기만 바꿈, 글 모양 칸 높이는 처음 그대로
    /// 장치부터 새로 만들면 수십 ms 걸려서 그동안 다른 창의 움직임까지 멈춤
    /// 합성기에 올린 창은 버퍼가 비워져서 안 보일 때만 부름, 실패하면 이 장치를 버리고 새로 만들어야 함
    pub fn resize(&mut self, width: u32, height: u32) -> Result<()> {
        self.background.take();
        self.mask_keys.take();
        self.mask_drawn.take();
        self.back.set(0);
        let cells = height + self.shine_height + if self.mask_cell { height } else { 0 };
        unsafe {
            // 버퍼를 쥔 그림이 남아 있으면 크기를 못 바꿈
            self.dc.SetTarget(None);
            if let Stage::Plain { loose, .. } = &self.stage {
                // 새 크기의 첫 그림이 나갈 때까지 창에는 옛 그림이 붙어 있음
                let desc = DXGI_SWAP_CHAIN_DESC1 { Width: width, Height: height, ..self.swapchain.GetDesc1()? };
                let device: IDXGIDevice = self.swapchain.GetDevice()?;
                self.swapchain = self.swapchain.GetParent::<IDXGIFactory2>()?.CreateSwapChainForComposition(&device, &desc, None)?;
                loose.set(true);
                // 배율이 바뀌면 글꼴도 새로 만들어서 옛 글꼴로 잰 글은 못 씀
                self.layouts.take();
            } else {
                self.swapchain.ResizeBuffers(0, width, cells, DXGI_FORMAT_UNKNOWN, DXGI_SWAP_CHAIN_FLAG(0))?;
            }
        }
        self.size = (width as f32, height as f32);
        if let Some(scene) = self.scene() {
            scene.resize(self.size)?;
        }
        self.bind_target()
    }

    fn bind_target(&self) -> Result<()> {
        unsafe {
            let surface: IDXGISurface = self.swapchain.GetBuffer(0)?;
            let props = bitmap_props(D2D1_BITMAP_OPTIONS_TARGET | D2D1_BITMAP_OPTIONS_CANNOT_DRAW);
            let bmp = self.dc.CreateBitmapFromDxgiSurface(&surface, Some(&props))?;
            self.dc.SetTarget(&bmp);
        }
        Ok(())
    }

    /// EndDraw가 성공한 뒤에 부름
    /// 합성기를 안 쓰는 창은 첫 그림이 창에 붙을 때까지 기다림, 그 전에 창을 보이면 빈 창이 한두 프레임 비침
    pub fn present(&self) -> Result<()> {
        let drawn = self.mask_drawn.take();
        let hr = unsafe { self.swapchain.Present(self.sync.get(), DXGI_PRESENT(0)) };
        // 화면에 넘겼을 때만 다음 버퍼로 바뀜
        // 그 밖의 결과 (가려짐 등)면 버퍼마다 뭐가 남았는지 몰라서 다음부터 다시 그림
        if hr == S_OK {
            if let Some((i, key)) = drawn {
                self.mask_keys.borrow_mut()[i] = key;
            }
            self.back.set(1 - self.back.get());
        } else {
            *self.mask_keys.borrow_mut() = Default::default();
        }
        hr.ok()?;
        if let Stage::Plain { dcomp, visual, loose, .. } = &self.stage {
            if loose.get() {
                unsafe {
                    visual.SetContent(&self.swapchain)?;
                    dcomp.Commit()?;
                    dcomp.WaitForCommitCompletion()?;
                }
                loose.set(false);
            }
        }
        Ok(())
    }

    /// straight RGBA 픽셀로 premultiplied BGRA 비트맵을 만듦
    pub fn bitmap_from_rgba(&self, w: u32, h: u32, rgba: &[u8]) -> Result<ID2D1Bitmap1> {
        let mut bgra = vec![0u8; rgba.len()];
        for (d, s) in bgra.chunks_exact_mut(4).zip(rgba.chunks_exact(4)) {
            let a = s[3] as u32;
            d[0] = ((s[2] as u32 * a + 127) / 255) as u8;
            d[1] = ((s[1] as u32 * a + 127) / 255) as u8;
            d[2] = ((s[0] as u32 * a + 127) / 255) as u8;
            d[3] = s[3];
        }
        self.bitmap_from_bgra(w, h, &bgra)
    }

    pub fn bitmap_from_bgra(&self, w: u32, h: u32, bgra: &[u8]) -> Result<ID2D1Bitmap1> {
        let props = bitmap_props(D2D1_BITMAP_OPTIONS_NONE);
        unsafe { self.dc.CreateBitmap(D2D_SIZE_U { width: w, height: h }, Some(bgra.as_ptr() as _), w * 4, &props) }
    }

    pub fn effect(&self, clsid: &windows::core::GUID) -> Result<ID2D1Effect> {
        unsafe { self.dc.CreateEffect(clsid) }
    }

    pub fn brush(&self, c: D2D1_COLOR_F) -> Result<ID2D1SolidColorBrush> {
        let key = [c.r.to_bits(), c.g.to_bits(), c.b.to_bits(), c.a.to_bits()];
        if let Some(b) = self.brushes.borrow().get(&key) {
            return Ok(b.clone());
        }
        let b = unsafe { self.dc.CreateSolidColorBrush(&c, None)? };
        let mut m = self.brushes.borrow_mut();
        if m.len() > 512 {
            m.clear();
        }
        m.insert(key, b.clone());
        Ok(b)
    }

    fn line(&self, stops: &ID2D1GradientStopCollection, top: f32, bottom: f32, a: f32) -> Result<ID2D1Brush> {
        let ends = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES { startPoint: pt(0.0, top), endPoint: pt(0.0, bottom) };
        let look = D2D1_BRUSH_PROPERTIES { opacity: a, transform: windows_numerics::Matrix3x2::identity() };
        Ok(unsafe { self.dc.CreateLinearGradientBrush(&ends, Some(&look), stops)? }.into())
    }

    /// 게임 위 판의 색, `sheet`면 고르게 비치는 목록 판
    pub fn plate_ink(&self, sheet: bool, top: f32, bottom: f32, a: f32, s: f32) -> Result<ID2D1Brush> {
        if sheet {
            return Ok(self.brush(color(0.0, 0.0, 0.0, (1.0 - SHEET_CLEAR) * a))?.into());
        }
        self.line(&self.clear_stops, (bottom - CLEAR_H * s).max(top + (bottom - top) * CLEAR_FROM), bottom, a)
    }

    /// 게임 위 판의 테두리 선, 긴 판은 아래 28 DIP에서만 바뀜
    pub fn plate_rim(&self, top: f32, bottom: f32, a: f32, s: f32) -> Result<ID2D1Brush> {
        self.line(&self.rim_stops, (bottom - 28.0 * s).max(top + (bottom - top) * 0.4), bottom, a)
    }

    /// 커서 가운데 (`x`, `y`)에서 번지는 빛, `h`는 커서 높이 (px)
    /// 높이마다 색이 달라 그라데이션으로는 안 되고, 크기가 바뀔 때만 다시 만듦
    pub fn draw_caret_glow(&self, x: f32, y: f32, h: f32) -> Result<()> {
        let (w, t) = ((h * 1.3) as usize | 1, (h * 2.0) as usize | 1);
        let mut cache = self.caret_glow.borrow_mut();
        let glow = match cache.as_ref().filter(|(made, _)| *made == h) {
            Some((_, glow)) => glow.clone(),
            None => cache.insert((h, self.bitmap_from_bgra(w as u32, t as u32, &caret_glow(w, t, h))?)).1.clone(),
        };
        let (left, top) = ((x - w as f32 / 2.0).round(), (y - t as f32 / 2.0).round());
        let at = rect(left, top, left + w as f32, top + t as f32);
        unsafe { self.dc.DrawBitmap(&glow, Some(&at), 1.0, D2D1_INTERPOLATION_MODE_NEAREST_NEIGHBOR, None, None) };
        Ok(())
    }

    /// 아이콘을 가운데 (`cx`, `cy`)에 한 변 `size`인 상자로 채움, 경로는 처음 한 번만 만듦
    pub fn fill_icon(&self, icon: Icon, cx: f32, cy: f32, size: f32, brush: &ID2D1SolidColorBrush) -> Result<()> {
        self.fill_turned(icon, (cx, cy), size, 0.0, brush)
    }

    /// 가운데를 축으로 `turn`바퀴 돌린 [`Gfx::fill_icon`]
    pub fn fill_turned(&self, icon: Icon, (cx, cy): (f32, f32), size: f32, turn: f32, brush: &ID2D1SolidColorBrush) -> Result<()> {
        let cached = self.icons.borrow().get(&icon).cloned();
        let path = match cached {
            Some(p) => p,
            None => {
                let p = crate::icons::geometry(&self.factory, icon)?;
                self.icons.borrow_mut().insert(icon, p.clone());
                p
            }
        };
        let (k, half) = (size / VIEW, VIEW / 2.0);
        let (sin, cos) = (turn * std::f32::consts::TAU).sin_cos();
        let (x, y) = (k * cos, k * sin);
        let place = windows_numerics::Matrix3x2 { M11: x, M12: y, M21: -y, M22: x, M31: cx - half * (x - y), M32: cy - half * (x + y) };
        unsafe {
            let mut xf = windows_numerics::Matrix3x2::identity();
            self.dc.GetTransform(&mut xf);
            self.dc.SetTransform(&(place * xf));
            self.dc.FillGeometry(&path, brush, None);
            self.dc.SetTransform(&xf);
        }
        Ok(())
    }

    /// `from`에서 `to`로 `t`만큼 넘어간 아이콘, 윤곽이 같은 선과 채움을 제자리에서 바꿀 때 씀
    /// 덮어 그리면 양쪽에 있는 선이 넘어가는 동안 옅어져서 빈 레이어에 비율대로 더함
    pub fn fill_between(&self, (from, to): (Icon, Icon), t: f32, (cx, cy): (f32, f32), size: f32, ink: D2D1_COLOR_F) -> Result<()> {
        if t <= 0.0 || t >= 1.0 {
            return self.fill_icon(if t <= 0.0 { from } else { to }, cx, cy, size, &self.brush(ink)?);
        }
        let half = size / 2.0;
        let bounds = rect(cx - half, cy - half, cx + half, cy + half);
        let put = |icon, a| self.fill_icon(icon, cx, cy, size, &self.brush(D2D1_COLOR_F { a, ..ink })?);
        unsafe {
            self.dc.PushLayer(&D2D1_LAYER_PARAMETERS1 { contentBounds: bounds, ..layer(ink.a, None) }, None);
            self.dc.SetPrimitiveBlend(D2D1_PRIMITIVE_BLEND_ADD);
            let drawn = put(from, 1.0 - t).and_then(|()| put(to, t));
            self.dc.SetPrimitiveBlend(D2D1_PRIMITIVE_BLEND_SOURCE_OVER);
            self.dc.PopLayer();
            drawn
        }
    }

    /// UI 글자 형식, exe에 넣어 둔 글꼴로 그림
    pub fn ui_format(&self, size: f32, weight: DWRITE_FONT_WEIGHT) -> Result<IDWriteTextFormat> {
        self.format(UI_FAMILY, size, weight)
    }

    /// 게임 숫자와 같은 모양, 숫자와 점, `층`, `BPM`, 물결표, 공백만 있음
    pub fn floor_format(&self, size: f32) -> Result<IDWriteTextFormat> {
        self.format("Floor", size, DWRITE_FONT_WEIGHT_BLACK)
    }

    fn format(&self, family: &str, size: f32, weight: DWRITE_FONT_WEIGHT) -> Result<IDWriteTextFormat> {
        unsafe {
            let f = self.dwrite.CreateTextFormat(
                &HSTRING::from(family),
                self.ui_fonts.as_ref(),
                weight,
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                size,
                &HSTRING::from("ko-kr"),
            )?;
            f.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
            let trimming = DWRITE_TRIMMING { granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER, delimiter: 0, delimiterCount: 0 };
            let sign = self.dwrite.CreateEllipsisTrimmingSign(&f)?;
            f.SetTrimming(&trimming, &sign)?;
            Ok(f)
        }
    }

    /// 캐시된 텍스트 레이아웃, 글·형식·박스가 같으면 같은 객체
    /// 호출하는 쪽에서 정렬·범위를 매 프레임 다시 적용해도 가벼움
    pub fn layout(&self, text: &str, fmt: &IDWriteTextFormat, max_w: f32, max_h: f32) -> Result<IDWriteTextLayout> {
        let key = (fmt.as_raw() as usize, text.to_string(), max_w.to_bits(), max_h.to_bits());
        if let Some(l) = self.layouts.borrow().get(&key) {
            return Ok(l.clone());
        }
        let l = self.layout_fresh(text, fmt, max_w, max_h)?;
        let mut m = self.layouts.borrow_mut();
        if m.len() > 800 {
            m.clear();
        }
        m.insert(key, l.clone());
        Ok(l)
    }

    /// 박스 가운데에 맞춘 캐시 레이아웃
    pub fn layout_centered(&self, text: &str, fmt: &IDWriteTextFormat, max_w: f32, max_h: f32) -> Result<IDWriteTextLayout> {
        let l = self.layout(text, fmt, max_w, max_h)?;
        unsafe {
            l.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER)?;
            l.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
        }
        Ok(l)
    }

    /// 숫자 폭이 모두 같은 캐시 레이아웃, 자리마다 따로 그려도 칸 폭이 안 변함
    pub fn layout_tabular(&self, text: &str, fmt: &IDWriteTextFormat, max_w: f32, max_h: f32) -> Result<IDWriteTextLayout> {
        // 보통 레이아웃과 안 섞이게 글 앞에 표시를 붙여 따로 보관
        let key = (fmt.as_raw() as usize, format!("\u{1}{text}"), max_w.to_bits(), max_h.to_bits());
        if let Some(l) = self.layouts.borrow().get(&key) {
            return Ok(l.clone());
        }
        let l = self.layout_fresh(text, fmt, max_w, max_h)?;
        unsafe {
            let typo = self.dwrite.CreateTypography()?;
            typo.AddFontFeature(DWRITE_FONT_FEATURE { nameTag: DWRITE_FONT_FEATURE_TAG_TABULAR_FIGURES, parameter: 1 })?;
            l.SetTypography(&typo, DWRITE_TEXT_RANGE { startPosition: 0, length: text.encode_utf16().count() as u32 })?;
        }
        self.layouts.borrow_mut().insert(key, l.clone());
        Ok(l)
    }

    /// 캐시 안 하는 레이아웃, 범위별 스타일이 프레임마다 바뀌는 글에 씀
    pub fn layout_fresh(&self, text: &str, fmt: &IDWriteTextFormat, max_w: f32, max_h: f32) -> Result<IDWriteTextLayout> {
        let w: Vec<u16> = text.encode_utf16().collect();
        unsafe { self.dwrite.CreateTextLayout(&w, fmt, max_w, max_h) }
    }
}

/// 판 그림자: 검정 28 %, 표준편차 12 DIP로 흐려 6 DIP 아래로 (검색창과 알림이 같음)
const SHADOW_ALPHA: f32 = 0.28;
const SHADOW_BLUR: f32 = 12.0;
const SHADOW_DROP: f32 = 6.0;
/// 판 둘레 창 여백 (DIP): 그림자와 열 때 넘치는 자리 (검색창과 알림이 같음)
pub const MARGIN: f32 = 32.0;

/// 가장자리로 갈수록 옅어지는 판
struct SoftPlate {
    plate: ID2D1Effect,
    edge: ID2D1Effect,
}

impl SoftPlate {
    fn new(g: &Gfx, scale: f32) -> Result<Self> {
        let edge = g.effect(&CLSID_D2D1GaussianBlur)?;
        set_f32(&edge, D2D1_GAUSSIANBLUR_PROP_STANDARD_DEVIATION.0 as u32, EDGE_BLUR * scale)?;
        let plate = g.effect(&CLSID_D2D1AlphaMask)?;
        set_input_effect(&plate, 1, &edge)?;
        Ok(Self { plate, edge })
    }

    /// `whole`은 다 보일 때 모양, `tone`은 판 색으로 칠한 모양
    fn feed(&self, whole: &ID2D1Image, tone: &ID2D1Image) {
        set_input_image(&self.edge, 0, whole);
        set_input_image(&self.plate, 0, tone);
    }
}

/// 게임 위 판의 그림자와 바탕, 입력은 판 모양 (`PlateFx::feed`)
/// 출력은 입력과 같은 좌표라 변환 없이 그림
pub struct PlateFx {
    /// 판 안쪽을 뺀 그림자, 판이 비쳐서 그대로 두면 뒤가 탁해짐
    shadow: ID2D1Effect,
    /// 뒤를 못 흐릴 때 까는 [`WALL`], 유리 효과가 켜지고 꺼지는 동안엔 그 비율만큼
    wall: ID2D1Effect,
    wall_color: ID2D1Effect,
    wall_shown: std::cell::Cell<f32>,
    plate: SoftPlate,
    blur: ID2D1Effect,
    scale: f32,
}

impl PlateFx {
    pub fn new(g: &Gfx, scale: f32) -> Result<Self> {
        let blur = g.effect(&CLSID_D2D1Shadow)?;
        set_f32(&blur, D2D1_SHADOW_PROP_BLUR_STANDARD_DEVIATION.0 as u32, SHADOW_BLUR * scale)?;
        set_floats(&blur, D2D1_SHADOW_PROP_COLOR.0 as u32, &[0.0, 0.0, 0.0, SHADOW_ALPHA])?;
        let drop = g.effect(&CLSID_D2D12DAffineTransform)?;
        set_floats(&drop, D2D1_2DAFFINETRANSFORM_PROP_TRANSFORM_MATRIX.0 as u32, &[1.0, 0.0, 0.0, 1.0, 0.0, SHADOW_DROP * scale])?;
        set_input_effect(&drop, 0, &blur)?;
        let shadow = g.effect(&CLSID_D2D1Composite)?;
        set_u32(&shadow, D2D1_COMPOSITE_PROP_MODE.0 as u32, D2D1_COMPOSITE_MODE_DESTINATION_OUT.0 as u32)?;
        set_input_effect(&shadow, 0, &drop)?;
        let wall_color = g.effect(&CLSID_D2D1Flood)?;
        let wall = g.effect(&CLSID_D2D1AlphaMask)?;
        set_input_effect(&wall, 0, &wall_color)?;
        Ok(Self { shadow, wall, wall_color, wall_shown: std::cell::Cell::new(f32::NAN), plate: SoftPlate::new(g, scale)?, blur, scale })
    }

    /// `mask`는 판 불투명도만큼 흰 모양, `tone`은 판 색으로 칠한 모양
    /// `whole`은 다 보일 때 모양, 흐려지는 `mask`로 가장자리를 재면 불투명도가 두 번 곱해짐
    pub fn feed(&self, mask: &ID2D1Image, whole: &ID2D1Image, tone: &ID2D1Image) {
        set_input_image(&self.blur, 0, mask);
        set_input_image(&self.shadow, 1, mask);
        set_input_image(&self.wall, 1, mask);
        self.plate.feed(whole, tone);
    }

    /// 판 모양을 기록해 넣고 유리 효과 마스크로 쓸 그림을 돌려줌, `xf`는 판 전체를 움직이는 변환
    /// 그리기 전에 따로 기록함, `blob`이 있으면 첫 판은 그 모양
    pub fn cast(&self, g: &Gfx, plates: &[Plate], blob: Option<&ID2D1Geometry>, xf: &windows_numerics::Matrix3x2) -> Result<ID2D1Image> {
        let dc = &g.dc;
        let _home = Retarget(dc, unsafe { dc.GetTarget()? });
        let paint = |ink: &dyn Fn(&Plate) -> Result<ID2D1Brush>| -> Result<ID2D1Image> {
            unsafe {
                record(dc, || {
                    for (i, p) in plates.iter().enumerate().filter(|(_, p)| alpha_step(p.alpha) > 0.0) {
                        dc.SetTransform(&(p.xf * *xf));
                        match blob.filter(|_| i == 0) {
                            Some(blob) => dc.FillGeometry(blob, &ink(p)?, None),
                            None => dc.FillRoundedRectangle(&p.shape(), &ink(p)?),
                        }
                    }
                    Ok(())
                })?
                .cast()
            }
        };
        let mask = paint(&|p| Ok(g.brush(white(alpha_step(p.alpha)))?.into()))?;
        let fading = plates.iter().map(|p| alpha_step(p.alpha)).any(|a| a > 0.0 && a < 1.0);
        let whole = if fading { paint(&|_| Ok(g.brush(white(1.0))?.into()))? } else { mask.clone() };
        let tone = paint(&|p| g.plate_ink(p.sheet, p.rect.top, p.rect.bottom, alpha_step(p.alpha), self.scale))?;
        self.feed(&mask, &whole, &tone);
        Ok(mask)
    }

    /// 그림자와 바탕, 그리기 (BeginDraw) 안에서 단위 변환으로 부름, `glass`는 유리 효과가 보이는 정도 (0 끔 .. 1 켬)
    pub fn draw(&self, dc: &ID2D1DeviceContext, glass: f32) -> Result<()> {
        let wall = 1.0 - glass;
        if self.wall_shown.get() != wall {
            // 미리 곱한 알파
            let a = WALL.a * wall;
            set_floats(&self.wall_color, D2D1_FLOOD_PROP_COLOR.0 as u32, &[WALL.r * a, WALL.g * a, WALL.b * a, a])?;
            self.wall_shown.set(wall);
        }
        for fx in [Some(&self.shadow), Some(&self.wall).filter(|_| wall > 0.0), Some(&self.plate.plate)].into_iter().flatten() {
            unsafe { dc.DrawImage(&fx.GetOutput()?, None, None, D2D1_INTERPOLATION_MODE_LINEAR, D2D1_COMPOSITE_MODE_SOURCE_OVER) };
        }
        Ok(())
    }
}

/// `draw`가 그리는 것을 단위 변환으로 기록함, 그릴 땐 지금 변환으로 그 자리에 다시 그림
pub unsafe fn record(dc: &ID2D1DeviceContext, draw: impl FnOnce() -> Result<()>) -> Result<ID2D1CommandList> {
    let list = dc.CreateCommandList()?;
    dc.SetTarget(&list);
    let d = Drawing::begin(dc, &windows_numerics::Matrix3x2::identity());
    draw()?;
    d.end()?;
    list.Close()?;
    Ok(list)
}

/// 판 한 장: 바깥 테두리 자리, 모서리, 판을 따로 움직이는 변환, 불투명도
#[derive(Clone, Copy)]
pub struct Plate {
    pub rect: D2D_RECT_F,
    pub radius: f32,
    pub xf: windows_numerics::Matrix3x2,
    pub alpha: f32,
    /// 고르게 비치는 목록 판, 아니면 아래로 맑아지는 바와 알림
    pub sheet: bool,
}

impl Plate {
    /// 반 px 안쪽 모양, 1 px 테두리 선이 바깥 픽셀 한 줄에 그대로 그려짐
    pub fn shape(&self) -> D2D1_ROUNDED_RECT {
        let r = self.rect;
        rrect(r.left + 0.5, r.top + 0.5, r.right - 0.5, r.bottom - 0.5, (self.radius - 0.5).max(0.0))
    }
}

/// 둥근 판의 내용은 이걸로 그림, 스크롤되거나 펼쳐지며 잘린 글자가 테두리 선을 안 덮게 1 px 안쪽에서 자름
/// 다른 모양이라 못 쓰는 곳은 글이 선에 안 닿아야 함
pub fn draw_in_plate(g: &Gfx, content: &ID2D1Image, plate: D2D_RECT_F, radius: f32, a: f32) -> Result<()> {
    let inner = rect(plate.left + 1.0, plate.top + 1.0, plate.right - 1.0, (plate.bottom - 1.0).max(plate.top + 1.0));
    unsafe {
        let mask: ID2D1Geometry = g.factory.CreateRoundedRectangleGeometry(&rounded(inner, (radius - 1.0).max(0.0)))?.cast()?;
        g.dc.PushLayer(&D2D1_LAYER_PARAMETERS1 { contentBounds: inner, ..layer(a, Some(&mask)) }, None);
        g.dc.DrawImage(content, None, None, D2D1_INTERPOLATION_MODE_LINEAR, D2D1_COMPOSITE_MODE_SOURCE_OVER);
        g.dc.PopLayer();
    }
    Ok(())
}

/// 앱 창에 뜨는 메뉴와 안내 판의 테두리 선: 위는 밝게, 옆은 흐리게, 아래는 은은하게
/// 아무 모양이나 됨, `top`과 `bottom`은 테두리 빛이 흐르는 범위
pub fn draw_rim(g: &Gfx, shape: &ID2D1Geometry, (top, bottom): (f32, f32)) -> Result<()> {
    let stops = [(0.0, 0.22), (0.3, 0.10), (1.0, 0.06)].map(|(position, a)| D2D1_GRADIENT_STOP { position, color: white(a) });
    draw_line(g, shape, &g.dc.gradient(&stops, pt(0.0, top), pt(0.0, bottom))?.into());
    Ok(())
}

/// 2 px 선을 모양 안으로 잘라 안쪽 1 px 띠만
pub fn draw_line(g: &Gfx, shape: &ID2D1Geometry, ink: &ID2D1Brush) {
    unsafe {
        g.dc.PushLayer(&layer(1.0, Some(shape)), None);
        g.dc.DrawGeometry(shape, ink, 2.0, None);
        g.dc.PopLayer();
    }
}

/// 게임 위 판들: 그림자, 바탕, 테두리 선, 그리기 (BeginDraw) 안에서 단위 변환으로 부름
/// 모양은 같은 `plates`, `blob`, `xf`로 [`PlateFx::cast`]에 미리 넣어 둠
pub fn draw_plates(g: &Gfx, fx: &PlateFx, plates: &[Plate], blob: Option<&ID2D1Geometry>, xf: &windows_numerics::Matrix3x2, glass: f32) -> Result<()> {
    let dc = &g.dc;
    unsafe {
        fx.draw(dc, glass)?;
        for (i, p) in plates.iter().enumerate().filter(|(_, p)| alpha_step(p.alpha) > 0.0) {
            dc.SetTransform(&(p.xf * *xf));
            let ink = g.plate_rim(p.rect.top, p.rect.bottom, alpha_step(p.alpha), fx.scale)?;
            match blob.filter(|_| i == 0) {
                Some(blob) => draw_line(g, blob, &ink),
                None => dc.DrawRoundedRectangle(&p.shape(), &ink, 1.0, None),
            }
        }
        dc.SetTransform(&windows_numerics::Matrix3x2::identity());
    }
    Ok(())
}

/// 그래픽 장치가 사라진 오류 (드라이버 업데이트, TDR), 장치부터 새로 만들어야 다시 그려짐
pub fn device_lost(e: &Error) -> bool {
    [DXGI_ERROR_DEVICE_REMOVED, DXGI_ERROR_DEVICE_RESET, D2DERR_RECREATE_TARGET].contains(&e.code())
}

/// 꼭 끝나는 `BeginDraw`, `?`로 일찍 나가도 drop에서 끝냄
/// 그때 EndDraw가 오류로 남은 레이어·클립을 정리함
/// 그동안은 `xf` 변환으로 그리고 끝나면 단위 변환으로 돌아감
pub struct Drawing<'a>(&'a ID2D1DeviceContext);

impl<'a> Drawing<'a> {
    pub fn begin(dc: &'a ID2D1DeviceContext, xf: &windows_numerics::Matrix3x2) -> Self {
        unsafe {
            dc.BeginDraw();
            dc.SetTransform(xf);
        }
        Self(dc)
    }

    pub fn end(self) -> Result<()> {
        let dc = self.0;
        std::mem::forget(self);
        unsafe {
            let r = dc.EndDraw(None, None);
            dc.SetTransform(&windows_numerics::Matrix3x2::identity());
            r
        }
    }
}

impl Drop for Drawing<'_> {
    fn drop(&mut self) {
        unsafe {
            let _ = self.0.EndDraw(None, None);
            self.0.SetTransform(&windows_numerics::Matrix3x2::identity());
        }
    }
}

/// drop될 때 컨텍스트 타깃을 `.1`로 되돌림
/// 커맨드 리스트에 기록하다 `?`로 일찍 나가도 다음 프레임은 창에 그려짐
pub struct Retarget<'a>(pub &'a ID2D1DeviceContext, pub ID2D1Image);

impl Drop for Retarget<'_> {
    fn drop(&mut self) {
        unsafe { self.0.SetTarget(&self.1) };
    }
}

/// exe에 넣어 둔 woff2를 풀어 글꼴 모음으로 만듦
fn load_ui_fonts(dwrite: &IDWriteFactory) -> Result<IDWriteFontCollection> {
    unsafe {
        let f: IDWriteFactory5 = dwrite.cast()?;
        let loader = f.CreateInMemoryFontFileLoader()?;
        f.RegisterFontFileLoader(&loader)?;
        let set = f.CreateFontSetBuilder()?;
        for data in UI_FONTS {
            let stream = f.UnpackFontFile(DWRITE_CONTAINER_TYPE_WOFF2, data.as_ptr() as _, data.len() as u32)?;
            let size = stream.GetFileSize()?;
            let (mut ptr, mut ctx) = (std::ptr::null_mut(), std::ptr::null_mut());
            stream.ReadFileFragment(&mut ptr, 0, size, &mut ctx)?;
            // 주인 객체 없이 넘기면 DirectWrite가 복사해 둠, 스트림은 바로 버려도 됨
            let file = loader.CreateInMemoryFontFileReference(&f, ptr, size as u32, None);
            stream.ReleaseFileFragment(ctx);
            set.AddFontFile(&file?)?;
        }
        f.CreateFontCollectionFromFontSet(&set.CreateFontSet()?)?.cast()
    }
}

/// 커서 빛 한 장 (BGRA, 알파 곱한 값): 위에서 아래로 색이 바뀌는 선을 좁게 한 번 넓게 한 번 흐려 더한 모양
fn caret_glow(w: usize, t: usize, h: f32) -> Vec<u8> {
    // 커서 높이를 1로 본 -0.10부터 1.06까지 고르게 나눈 색, 빛이 커서 위아래로 조금 넘침
    const HUES: [[f32; 3]; 9] = [
        [0.088, 0.011, 0.082], [0.098, 0.056, 0.020], [0.133, 0.114, 0.0], [0.170, 0.164, 0.049], [0.160, 0.171, 0.111],
        [0.102, 0.141, 0.123], [0.032, 0.087, 0.096], [0.0, 0.038, 0.087], [0.0, 0.007, 0.107],
    ];
    // (표준편차, 진하기)
    const BLURS: [(f32, f32); 2] = [(0.11, 0.25), (0.20, 0.75)];
    const N: usize = 59;
    let line: Vec<(f32, [f32; 3])> = (0..N)
        .map(|i| {
            let u = i as f32 / (N - 1) as f32;
            let k = (u * 8.0).min(7.999);
            let (a, b, f) = (HUES[k as usize], HUES[k as usize + 1], k.fract());
            (-0.10 + 1.16 * u, std::array::from_fn(|c| a[c] + (b[c] - a[c]) * f))
        })
        .collect();
    let bell = |d: f32, q: f32| (-d * d / (2.0 * q * q)).exp();
    let mut px = Vec::with_capacity(w * t * 4);
    for y in 0..t {
        let v = (y as f32 + 0.5 - t as f32 / 2.0) / h + 0.5;
        let rows = BLURS.map(|(q, a)| {
            let mut sum = [0.0; 3];
            for (at, c) in &line {
                let k = a * bell(v - at, q) / (q * q);
                (0..3).for_each(|i| sum[i] += c[i] * k);
            }
            sum
        });
        for x in 0..w {
            let d = (x as f32 + 0.5 - w as f32 / 2.0) / h;
            // 네모로 잘린 자국이 안 남게 끝은 0으로 보냄
            let edge = ((0.65 - d.abs()) / 0.12).clamp(0.0, 1.0) * ((1.0 - (v - 0.5).abs()) / 0.12).clamp(0.0, 1.0);
            let c: [f32; 3] = std::array::from_fn(|i| (rows[0][i] * bell(d, BLURS[0].0) + rows[1][i] * bell(d, BLURS[1].0)) * edge);
            let a = c.iter().fold(0.0f32, |m, v| m.max(*v));
            px.extend([c[2], c[1], c[0], a].map(|v| v.round() as u8));
        }
    }
    px
}

/// 96 dpi BGRA 비트맵 속성
pub fn bitmap_props(options: D2D1_BITMAP_OPTIONS) -> D2D1_BITMAP_PROPERTIES1 {
    D2D1_BITMAP_PROPERTIES1 {
        pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED },
        dpiX: 96.0,
        dpiY: 96.0,
        bitmapOptions: options,
        colorContext: std::mem::ManuallyDrop::new(None),
    }
}

impl DrawContext {
    pub fn gradient(&self, stops: &[D2D1_GRADIENT_STOP], from: windows_numerics::Vector2, to: windows_numerics::Vector2) -> Result<ID2D1LinearGradientBrush> {
        let key = stops.iter().map(|s| [s.position, s.color.r, s.color.g, s.color.b, s.color.a].map(f32::to_bits));
        let mut kept = self.stops.borrow_mut();
        let list = if let Some((_, list)) = kept.iter().find(|(k, _)| k.iter().copied().eq(key.clone())) {
            list
        } else {
            let list = stop_list(&self.dc, stops)?;
            if kept.len() == 8 {
                kept.pop_front();
            }
            kept.push_back((key.collect(), list));
            &kept.back().unwrap().1
        };
        unsafe { self.dc.CreateLinearGradientBrush(&D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES { startPoint: from, endPoint: to }, None, list) }
    }
}

/// `from`에서 `to`로 가는 선형 그라데이션
pub fn gradient(dc: &ID2D1DeviceContext, stops: &[D2D1_GRADIENT_STOP], from: windows_numerics::Vector2, to: windows_numerics::Vector2) -> Result<ID2D1LinearGradientBrush> {
    unsafe { dc.CreateLinearGradientBrush(&D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES { startPoint: from, endPoint: to }, None, &stop_list(dc, stops)?) }
}

fn stop_list(dc: &ID2D1DeviceContext, stops: &[D2D1_GRADIENT_STOP]) -> Result<ID2D1GradientStopCollection> {
    let rt: &ID2D1RenderTarget = dc;
    unsafe { rt.CreateGradientStopCollection(stops, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP) }
}

/// 안을 통째로 `opacity`만큼 흐리고, `mask`가 있으면 그 모양으로 자르는 레이어
/// 마스크는 빌려 씀, 참조를 안 늘리고 구조체도 해제 안 해서 PopLayer까지 부르는 쪽이 쥐고 있어야 함
pub fn layer(opacity: f32, mask: Option<&ID2D1Geometry>) -> D2D1_LAYER_PARAMETERS1 {
    D2D1_LAYER_PARAMETERS1 {
        contentBounds: rect(-1e6, -1e6, 1e6, 1e6),
        geometricMask: std::mem::ManuallyDrop::new(mask.map(|m| unsafe { std::mem::transmute_copy(m) })),
        maskAntialiasMode: D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
        maskTransform: windows_numerics::Matrix3x2::identity(),
        opacity,
        opacityBrush: std::mem::ManuallyDrop::new(None),
        layerOptions: D2D1_LAYER_OPTIONS1_NONE,
    }
}

/// `draw`로 그리는 것을 통째로 `alpha`만큼 흐림, 다 보일 땐 창만 한 레이어를 안 엶
/// `bounds`는 레이어를 줄이는 데만 쓰여서 다 보일 땐 안 잘림
pub fn faded<T>(dc: &ID2D1DeviceContext, alpha: f32, bounds: Option<D2D_RECT_F>, draw: impl FnOnce() -> T) -> T {
    if alpha >= 1.0 {
        return draw();
    }
    let mut look = layer(alpha, None);
    if let Some(bounds) = bounds {
        look.contentBounds = bounds;
    }
    unsafe { dc.PushLayer(&look, None) };
    let drawn = draw();
    unsafe { dc.PopLayer() };
    drawn
}

/// 안을 `brush`의 불투명도만큼 비치게 하는 레이어, `bounds` 밖은 안 그림
/// 붓은 빌려 씀, PopLayer까지 부르는 쪽이 쥐고 있어야 함 (`layer`의 마스크와 같음)
pub fn fade_layer(bounds: D2D_RECT_F, brush: &ID2D1Brush) -> D2D1_LAYER_PARAMETERS1 {
    D2D1_LAYER_PARAMETERS1 { contentBounds: bounds, opacityBrush: std::mem::ManuallyDrop::new(Some(unsafe { std::mem::transmute_copy(brush) })), ..layer(1.0, None) }
}

pub const fn color(r: f32, g: f32, b: f32, a: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F { r, g, b, a }
}

pub fn with_alpha(mut c: D2D1_COLOR_F, a: f32) -> D2D1_COLOR_F {
    c.a *= a;
    c
}

/// 불투명도를 1/64 단위로 (흐려지는 동안 브러시 캐시가 안 커지게)
pub fn alpha_step(a: f32) -> f32 {
    (a.clamp(0.0, 1.0) * 64.0).round() / 64.0
}

pub fn rect(l: f32, t: f32, r: f32, b: f32) -> D2D_RECT_F {
    D2D_RECT_F { left: l, top: t, right: r, bottom: b }
}

/// 가운데 기준
pub fn scaled(r: D2D_RECT_F, (sx, sy): (f32, f32)) -> D2D_RECT_F {
    let (cx, cy) = ((r.left + r.right) / 2.0, (r.top + r.bottom) / 2.0);
    let (w, h) = ((r.right - r.left) * sx / 2.0, (r.bottom - r.top) * sy / 2.0);
    rect(cx - w, cy - h, cx + w, cy + h)
}

pub fn rrect(l: f32, t: f32, r: f32, b: f32, rad: f32) -> D2D1_ROUNDED_RECT {
    rounded(rect(l, t, r, b), rad)
}

pub fn rounded(r: D2D_RECT_F, rad: f32) -> D2D1_ROUNDED_RECT {
    D2D1_ROUNDED_RECT { rect: r, radiusX: rad, radiusY: rad }
}

pub fn circle(x: f32, y: f32, r: f32) -> D2D1_ELLIPSE {
    ellipse(x, y, r, r)
}

pub fn ellipse(x: f32, y: f32, rx: f32, ry: f32) -> D2D1_ELLIPSE {
    D2D1_ELLIPSE { point: pt(x, y), radiusX: rx, radiusY: ry }
}

pub fn pt(x: f32, y: f32) -> windows_numerics::Vector2 {
    windows_numerics::Vector2 { X: x, Y: y }
}

/// `image`를 표준편차 `blur` px로 흐리는 효과
pub fn blurred(dc: &ID2D1DeviceContext, image: &ID2D1Image, blur: f32) -> Result<ID2D1Effect> {
    let fx = unsafe { dc.CreateEffect(&CLSID_D2D1GaussianBlur)? };
    set_input_image(&fx, 0, image);
    set_f32(&fx, D2D1_GAUSSIANBLUR_PROP_STANDARD_DEVIATION.0 as u32, blur)?;
    Ok(fx)
}

pub fn set_f32(e: &ID2D1Effect, idx: u32, v: f32) -> Result<()> {
    unsafe { e.SetValue(idx, D2D1_PROPERTY_TYPE_UNKNOWN, &v.to_le_bytes()) }
}

pub fn set_u32(e: &ID2D1Effect, idx: u32, v: u32) -> Result<()> {
    unsafe { e.SetValue(idx, D2D1_PROPERTY_TYPE_UNKNOWN, &v.to_le_bytes()) }
}

/// 벡터나 행렬 속성, 행렬은 D2D가 받는 대로 행 우선
pub fn set_floats(e: &ID2D1Effect, idx: u32, v: &[f32]) -> Result<()> {
    let b: Vec<u8> = v.iter().flat_map(|x| x.to_le_bytes()).collect();
    unsafe { e.SetValue(idx, D2D1_PROPERTY_TYPE_UNKNOWN, &b) }
}

pub fn set_input_effect(e: &ID2D1Effect, idx: u32, input: &ID2D1Effect) -> Result<()> {
    unsafe {
        let out = input.GetOutput()?;
        e.SetInput(idx, &out, true);
    }
    Ok(())
}

pub fn set_input_image(e: &ID2D1Effect, idx: u32, img: &ID2D1Image) {
    unsafe { e.SetInput(idx, img, true) }
}
