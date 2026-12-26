//! 방송용 창: 검색창·알림·성과 등록 창·밴픽 층수를 게임 크기의 투명한 창 하나에 그대로 비춤
//! 원래 창은 방송 프로그램에서 못 고름, 검색창은 그쪽을 누르는 순간 포커스를 잃어 닫히고 알림은 잠깐만 뜸

use std::cell::RefCell;

use windows::core::{w, Interface, Result};
use windows::UI::Color;
use windows::UI::Composition::Desktop::DesktopWindowTarget;
use windows::UI::Composition::{CompositionStretch, CompositionSurfaceBrush, CompositionVisualSurface, ContainerVisual, SpriteVisual};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::System::WinRT::Composition::ICompositorDesktopInterop;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows_numerics::{Vector2, Vector3};

use crate::{gfx, scene, sys, toast};

/// 창 좌표의 끝 근처, 모니터를 어떻게 놓아도 안 닿음
const FAR: i32 = -32000;

struct Screen {
    hwnd: HWND,
    _target: DesktopWindowTarget,
    root: ContainerVisual,
    layers: Vec<Layer>,
}

struct Layer {
    hwnd: HWND,
    front: ContainerVisual,
    visual: ContainerVisual,
    plate: SpriteVisual,
    picture: SpriteVisual,
    surface: CompositionVisualSurface,
}

thread_local! {
    static SCREEN: RefCell<Option<Screen>> = const { RefCell::new(None) };
}

extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if msg == WM_WINDOWPOSCHANGING {
        // 모니터를 빼면 윈도우가 창을 화면 안으로 옮길 수 있음, 그러면 안 보이는 창이 클릭을 가로챔
        let pos = unsafe { &mut *(lp.0 as *mut WINDOWPOS) };
        (pos.x, pos.y) = (FAR, FAR);
    }
    unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
}

/// 장면을 만들기 전에 부름, 먼저 만든 장면은 안 비침
/// 못 만들어도 화면엔 그대로 나옴
pub fn open() {
    match Screen::new() {
        Ok(s) => SCREEN.set(Some(s)),
        Err(e) => eprintln!("mirror: {e:?}"),
    }
}

/// 창에 새로 올린 장면, `mask`는 판 모양 칸 (없으면 판을 안 채움)
pub fn add(hwnd: HWND, front: &ContainerVisual, mask: Option<&CompositionSurfaceBrush>) {
    SCREEN.with_borrow_mut(|s| {
        let Some(s) = s else { return };
        match Layer::new(hwnd, front, mask).and_then(|l| s.root.Children()?.InsertAtTop(&l.visual).map(|_| l)) {
            Ok(l) => s.layers.push(l),
            Err(e) => eprintln!("mirror: {e:?}"),
        }
    });
    follow(hwnd);
}

pub fn remove(front: &ContainerVisual) {
    SCREEN.with_borrow_mut(|s| {
        let Some(s) = s else { return };
        if let Some(i) = s.layers.iter().position(|l| l.front == *front) {
            let old = s.layers.swap_remove(i);
            let _ = s.root.Children().and_then(|all| all.Remove(&old.visual));
        }
    });
}

/// 유리 효과가 꺼진 만큼은 창이 같은 색을 직접 깖 ([`gfx::PlateFx::draw`])
/// 켜고 끄는 동안 반씩만 겹치면 옅어져서, 판 안쪽 진하기가 그대로이게 나머지를 채움
pub fn set_glass(front: &ContainerVisual, glass: f32) {
    let rest = glass / (1.0 - gfx::WALL.a * (1.0 - glass));
    SCREEN.with_borrow(|s| {
        for l in s.iter().flat_map(|s| &s.layers).filter(|l| l.front == *front) {
            let _ = l.plate.SetOpacity(rest);
        }
    });
}

/// 게임을 켜거나 해상도를 바꾸면 창이 뜨기 전에 미리 맞춤
/// 뜰 때 크기가 바뀌면 방송 프로그램에서 게임에 맞춰 둔 자리가 어긋남
pub fn settle() {
    if let Some(game) = sys::game_rect() {
        SCREEN.with_borrow(|s| s.as_ref().map(|s| s.fit(game)));
    }
}

/// 창이 뜨거나 숨거나 옮겨지거나 크기가 바뀜 (WM_WINDOWPOSCHANGED)
pub fn follow(hwnd: HWND) {
    SCREEN.with_borrow(|s| {
        let Some(s) = s else { return };
        if s.layers.iter().all(|l| l.hwnd != hwnd) {
            return;
        }
        let (game, _) = toast::anchor();
        s.fit(game);
        let mut r = RECT::default();
        let shown = unsafe { GetWindowRect(hwnd, &mut r).is_ok() && IsWindowVisible(hwnd).as_bool() };
        for l in s.layers.iter().filter(|l| l.hwnd == hwnd) {
            let size = Vector2 { X: (r.right - r.left) as f32, Y: (r.bottom - r.top) as f32 };
            let _ = l.surface.SetSourceSize(size);
            let _ = l.plate.SetSize(size);
            let _ = l.picture.SetSize(size);
            let _ = l.visual.SetOffset(Vector3 { X: (r.left - game.left) as f32, Y: (r.top - game.top) as f32, Z: 0.0 });
            let _ = l.visual.SetIsVisible(shown);
        }
    });
}

impl Screen {
    fn new() -> Result<Self> {
        let c = scene::compositor()?;
        // 클래스 이름에 Chrome이 들어가야 방송 프로그램이 합성기로 그린 창을 읽는 방식을 저절로 고름, 아니면 검게 나옴
        let hwnd = sys::create_popup(w!("DmPickerChromeless"), Default::default(), "DM PICKER 오버레이", WS_EX_NOACTIVATE | WS_EX_NOREDIRECTIONBITMAP, Some(wndproc))?;
        let target = unsafe { c.cast::<ICompositorDesktopInterop>()?.CreateDesktopWindowTarget(hwnd, true)? };
        let root = c.CreateContainerVisual()?;
        target.SetRoot(&root)?;
        let s = Self { hwnd, _target: target, root, layers: Vec::new() };
        s.fit(toast::anchor().0);
        Ok(s)
    }

    fn fit(&self, game: RECT) {
        let _ = unsafe { SetWindowPos(self.hwnd, None, FAR, FAR, game.right - game.left, game.bottom - game.top, SWP_NOACTIVATE | SWP_NOZORDER | SWP_SHOWWINDOW) };
    }
}

impl Layer {
    fn new(hwnd: HWND, front: &ContainerVisual, mask: Option<&CompositionSurfaceBrush>) -> Result<Self> {
        let c = scene::compositor()?;
        let visual = c.CreateContainerVisual()?;
        let plate = c.CreateSpriteVisual()?;
        // 뒤 화면 흐림은 화면에 보이는 창에서만 나옴, 대신 유리 효과가 꺼졌을 때와 같은 색을 깖
        if let Some(mask) = mask {
            let byte = |v: f32| (v * 255.0).round() as u8;
            let t = gfx::WALL;
            let brush = c.CreateMaskBrush()?;
            brush.SetSource(&c.CreateColorBrushWithColor(Color { A: byte(t.a), R: byte(t.r), G: byte(t.g), B: byte(t.b) })?)?;
            brush.SetMask(mask)?;
            plate.SetBrush(&brush)?;
            plate.SetOpacity(0.0)?;
        }
        let surface = c.CreateVisualSurface()?;
        surface.SetSourceVisual(front)?;
        let brush = c.CreateSurfaceBrushWithSurface(&surface)?;
        brush.SetStretch(CompositionStretch::None)?;
        let picture = c.CreateSpriteVisual()?;
        picture.SetBrush(&brush)?;
        visual.Children()?.InsertAtTop(&plate)?;
        visual.Children()?.InsertAtTop(&picture)?;
        Ok(Self { hwnd, front: front.clone(), visual, plate, picture, surface })
    }
}
