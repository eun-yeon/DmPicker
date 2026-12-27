//! 창 도우미 (게임 창 찾기, 우리 팝업 창), DPI 도우미, 앱 파일 저장
//! 창 수준 API만 씀, 안티치트 때문에 게임 프로세스엔 접근 안 함

use std::cell::Cell;
use std::path::Path;
use std::sync::mpsc::{self, Receiver};
use std::sync::OnceLock;

use dmpicker_engine::Rect;
use windows::core::{s, w, Result, HSTRING, PCWSTR};
use windows::Win32::Foundation::{COLORREF, FILETIME, HWND, LPARAM, POINT, RECT, SYSTEMTIME, WPARAM};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
use windows::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_DWORD};
use windows::Win32::System::SystemInformation::OSVERSIONINFOW;
use windows::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime};
use windows::Win32::UI::Accessibility::{HIGHCONTRASTW, HCF_HIGHCONTRASTON};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::Input::KeyboardAndMouse::{SendInput, TrackMouseEvent, INPUT, INPUT_MOUSE, TME_LEAVE, TRACKMOUSEEVENT};
use windows::Win32::UI::WindowsAndMessaging::*;

/// 유리 효과를 켤 수 있는 윈도우 11 (빌드 22000 이상), 처음 한 번만 확인함
pub fn glass_supported() -> bool {
    static SUPPORTED: OnceLock<bool> = OnceLock::new();
    *SUPPORTED.get_or_init(|| unsafe {
        // 매니페스트에 따라 달라지지 않는 실제 빌드 번호가 필요함
        type Version = unsafe extern "system" fn(*mut OSVERSIONINFOW) -> i32;
        let Ok(lib) = GetModuleHandleW(w!("ntdll.dll")) else { return false };
        let Some(found) = GetProcAddress(lib, s!("RtlGetVersion")) else { return false };
        let version: Version = std::mem::transmute(found);
        let mut info = OSVERSIONINFOW {
            dwOSVersionInfoSize: std::mem::size_of::<OSVERSIONINFOW>() as u32,
            ..Default::default()
        };
        version(&mut info) >= 0 && info.dwBuildNumber >= 22000
    })
}

/// 유리 효과를 쉬는 이유, 설정 시트에 켜는 법을 다르게 안내함
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GlassPause {
    Transparency,
    Power,
    /// 원격 세션, 고대비
    Unavailable,
}

/// 윈도우가 투명 효과를 끄는 상황이면 그 이유, 그동안 유리 효과도 잠시 끔
/// (원격 세션, 투명 효과 끔, 절전 모드, 고대비)
pub fn glass_paused() -> Option<GlassPause> {
    unsafe {
        if GetSystemMetrics(SM_REMOTESESSION) != 0 {
            return Some(GlassPause::Unavailable);
        }
        let mut transparency = 1u32;
        let mut size = std::mem::size_of::<u32>() as u32;
        if RegGetValueW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"),
            w!("EnableTransparency"),
            RRF_RT_REG_DWORD,
            None,
            Some(&mut transparency as *mut _ as *mut _),
            Some(&mut size),
        ).is_ok() && transparency == 0 {
            return Some(GlassPause::Transparency);
        }
        let mut power = SYSTEM_POWER_STATUS::default();
        if GetSystemPowerStatus(&mut power).is_ok() && power.SystemStatusFlag == 1 {
            return Some(GlassPause::Power);
        }
        let mut contrast = HIGHCONTRASTW {
            cbSize: std::mem::size_of::<HIGHCONTRASTW>() as u32,
            ..Default::default()
        };
        if SystemParametersInfoW(SPI_GETHIGHCONTRAST, contrast.cbSize, Some(&mut contrast as *mut _ as *mut _), Default::default()).is_ok()
            && contrast.dwFlags.contains(HCF_HIGHCONTRASTON)
        {
            return Some(GlassPause::Unavailable);
        }
        None
    }
}

pub fn find_game() -> Option<HWND> {
    dmpicker_engine::capture::find_game_window().map(|h| h.raw())
}

/// `class`를 등록하고 그 클래스로 테두리 없는 최상위 창을 숨긴 채 만듦
pub fn create_popup(class: PCWSTR, style: WNDCLASS_STYLES, title: &str, ex_style: WINDOW_EX_STYLE, wndproc: WNDPROC) -> Result<HWND> {
    unsafe {
        let hinst = GetModuleHandleW(None)?;
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style,
            lpfnWndProc: wndproc,
            hInstance: hinst.into(),
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            lpszClassName: class,
            ..Default::default()
        };
        RegisterClassExW(&wc);
        CreateWindowExW(ex_style, class, &HSTRING::from(title), WS_POPUP, 0, 0, 0, 0, None, None, Some(hinst.into()), None)
    }
}

/// 게임 위에 뜨는 창, 포커스를 안 가져가고 클릭은 통과함
pub fn create_overlay(class: PCWSTR, title: &str, wndproc: WNDPROC) -> Result<HWND> {
    let ex = WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_TRANSPARENT | WS_EX_LAYERED | WS_EX_NOREDIRECTIONBITMAP;
    let hwnd = create_popup(class, WNDCLASS_STYLES::default(), title, ex, wndproc)?;
    unsafe {
        let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), 255, LWA_ALPHA);
    }
    Ok(hwnd)
}

/// 클립보드의 유니코드 글 형식
const CF_UNICODETEXT: u32 = 13;

/// 마우스 메시지의 자리 (창 px, 휠과 WM_NCHITTEST는 화면 px), 왼쪽이나 위 모니터는 음수
pub fn mouse_at(lp: LPARAM) -> (f32, f32) {
    (lp.0 as i16 as f32, (lp.0 >> 16) as i16 as f32)
}

/// 화면 px로 온 마우스 자리를 창 px로
pub fn mouse_in(hwnd: HWND, lp: LPARAM) -> (f32, f32) {
    let (x, y) = mouse_at(lp);
    let mut at = POINT { x: x as i32, y: y as i32 };
    let _ = unsafe { ScreenToClient(hwnd, &mut at) };
    (at.x as f32, at.y as f32)
}

/// 마우스가 창을 벗어날 때 한 번 WM_MOUSELEAVE를 받음, 받고 나면 다시 불러야 함
pub fn track_leave(hwnd: HWND) {
    let mut track = TRACKMOUSEEVENT { cbSize: size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: hwnd, dwHoverTime: 0 };
    let _ = unsafe { TrackMouseEvent(&mut track) };
}

/// 클립보드의 글, 없거나 못 열면 None
pub fn clipboard_text(owner: HWND) -> Option<String> {
    use windows::Win32::Foundation::HGLOBAL;
    use windows::Win32::System::DataExchange::{CloseClipboard, GetClipboardData, OpenClipboard};
    use windows::Win32::System::Memory::{GlobalLock, GlobalSize, GlobalUnlock};
    unsafe {
        OpenClipboard(Some(owner)).ok()?;
        let text = GetClipboardData(CF_UNICODETEXT).ok().and_then(|h| {
            let g = HGLOBAL(h.0);
            let p = GlobalLock(g) as *const u16;
            if p.is_null() {
                return None;
            }
            // 끝 NUL은 할당 크기 안에서만 찾음
            let cap = GlobalSize(g) / 2;
            let n = (0..cap).take_while(|&i| *p.add(i) != 0).count();
            let s = String::from_utf16_lossy(std::slice::from_raw_parts(p, n));
            let _ = GlobalUnlock(g);
            Some(s)
        });
        let _ = CloseClipboard();
        text
    }
}

/// 클립보드에 글을 넣음, 넣었으면 true (다른 프로그램이 잡고 있으면 false)
pub fn set_clipboard_text(owner: HWND, text: &str) -> bool {
    use windows::Win32::Foundation::{GlobalFree, HANDLE};
    use windows::Win32::System::DataExchange::{CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData};
    use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
    let w: Vec<u16> = text.encode_utf16().chain([0]).collect();
    unsafe {
        if OpenClipboard(Some(owner)).is_err() {
            return false;
        }
        let mut done = false;
        if EmptyClipboard().is_ok() {
            if let Ok(g) = GlobalAlloc(GMEM_MOVEABLE, w.len() * 2) {
                let p = GlobalLock(g) as *mut u16;
                if !p.is_null() {
                    std::ptr::copy_nonoverlapping(w.as_ptr(), p, w.len());
                    let _ = GlobalUnlock(g);
                    // 넘긴 메모리는 클립보드가 가짐
                    done = SetClipboardData(CF_UNICODETEXT, Some(HANDLE(g.0))).is_ok();
                }
                if !done {
                    let _ = GlobalFree(Some(g));
                }
            }
        }
        let _ = CloseClipboard();
        done
    }
}

/// 게임 창의 클라이언트 영역, 화면 (물리 픽셀) 좌표, 게임이 없거나 최소화했으면 None
pub fn game_rect() -> Option<RECT> {
    let h = find_game()?;
    unsafe {
        // 최소화한 창은 화면 밖 좌표라 거기 맞춰 띄우면 안 보임
        if IsIconic(h).as_bool() {
            return None;
        }
        let mut rc = RECT::default();
        GetClientRect(h, &mut rc).ok()?;
        let mut p = POINT { x: 0, y: 0 };
        if !ClientToScreen(h, &mut p).as_bool() {
            return None;
        }
        Some(RECT { left: p.x, top: p.y, right: p.x + rc.right, bottom: p.y + rc.bottom })
    }
}

pub fn monitor_for_rect(rc: &RECT) -> HMONITOR {
    unsafe { MonitorFromRect(rc, MONITOR_DEFAULTTONEAREST) }
}

fn monitor_info(m: HMONITOR) -> MONITORINFO {
    let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
    unsafe { let _ = GetMonitorInfoW(m, &mut mi); }
    mi
}

pub fn monitor_work_area(m: HMONITOR) -> RECT {
    monitor_info(m).rcWork
}

/// `rc`에서 화면에 보이는 아래 끝
/// 모니터만 한 창 모드는 제목 줄만큼 밀려서 아래가 작업 표시줄 뒤나 화면 밖으로 나감
/// 테두리 없는 창은 작업 표시줄까지 덮음
pub fn seen_bottom(rc: &RECT) -> i32 {
    let mi = monitor_info(monitor_for_rect(rc));
    let (screen, work) = (mi.rcMonitor, mi.rcWork);
    let full = rc.left <= screen.left && rc.right >= screen.right && rc.top <= screen.top && rc.bottom >= screen.bottom;
    rc.bottom.min(if full { screen.bottom } else { work.bottom })
}

/// 창이 `area`보다 크면 왼쪽이나 위를 맞춤
pub fn keep_inside(area: RECT, (x, y): (i32, i32), (w, h): (i32, i32)) -> (i32, i32) {
    (x.clamp(area.left, (area.right - w).max(area.left)), y.clamp(area.top, (area.bottom - h).max(area.top)))
}

/// `from`과 `to`를 감싼 사각형
fn path(from: POINT, to: POINT) -> Rect {
    Rect::new(from.x.min(to.x), from.y.min(to.y), (from.x - to.x).abs() + 1, (from.y - to.y).abs() + 1)
}

/// 포인터를 치워 둘 모서리, 표와 목록에서 가장 먼 왼쪽 아래부터 봄
fn pointer_target(game: RECT, screen: RECT, area: Rect) -> Option<POINT> {
    let (left, right) = (game.left.max(screen.left), game.right.min(screen.right) - 1);
    let (top, bottom) = (game.top.max(screen.top), game.bottom.min(screen.bottom) - 1);
    [(left, bottom), (left, top), (right, bottom), (right, top)]
        .map(|(x, y)| POINT { x, y })
        .into_iter()
        .find(|&p| path(p, p).intersect(&area).is_none())
}

/// 포인터가 기록 읽기에 닿은 정도
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Contact {
    Clear,
    /// 게임이 그린 커서가 표나 목록을 가림
    Table,
    /// 스치기만 해도 곡이 바뀜
    List,
}

/// 두 번 보는 사이에 지나간 길은 알 수 없어서 둘을 감싼 사각형으로 봄
fn contact(from: POINT, to: POINT, area: Rect, list: Rect) -> Contact {
    let path = path(from, to);
    if path.intersect(&list).is_some() {
        Contact::List
    } else if path.intersect(&area).is_some() {
        Contact::Table
    } else {
        Contact::Clear
    }
}

pub struct MusicPointer {
    area: Rect,
    list: Rect,
    corner: Option<POINT>,
    last: Cell<Option<POINT>>,
}

impl MusicPointer {
    pub fn new(area: Rect, list: Rect) -> Option<Self> {
        let game = game_rect()?;
        // 작업 표시줄은 포인터가 닿기만 해도 열리는 것들이 있어서 피함
        let screen = monitor_work_area(monitor_for_rect(&game));
        Some(Self { area, list, corner: pointer_target(game, screen, area), last: Cell::new(None) })
    }

    /// 지난번에 본 뒤로 닿은 곳
    /// 다른 창에 가려진 자리도 같이 봄, 그 밑의 게임이 반응할 수 있음
    pub fn contact(&self) -> Result<Contact> {
        let mut now = POINT::default();
        unsafe { GetCursorPos(&mut now)? };
        let from = self.last.replace(Some(now)).unwrap_or(now);
        Ok(contact(from, now, self.area, self.list))
    }

    pub fn park(&self) -> bool {
        self.corner.is_some_and(|to| {
            self.last.set(Some(to));
            unsafe { SetCursorPos(to.x, to.y) }.is_ok()
        })
    }
}

/// 게임이 없을 때 검색창·알림을 띄울 곳, 커서가 있는 모니터의 작업 영역
pub fn cursor_work_area() -> RECT {
    let mut p = POINT::default();
    unsafe {
        let _ = GetCursorPos(&mut p);
    }
    let rc = RECT { left: p.x, top: p.y, right: p.x + 1, bottom: p.y + 1 };
    monitor_work_area(monitor_for_rect(&rc))
}

/// `hwnd`가 있는 모니터의 주사율 (모르면 60)
pub fn refresh_hz(hwnd: HWND) -> u32 {
    unsafe {
        let mut mi = MONITORINFOEXW::default();
        mi.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
        let mut dm = DEVMODEW { dmSize: std::mem::size_of::<DEVMODEW>() as u16, ..Default::default() };
        let ok = GetMonitorInfoW(MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST), &mut mi as *mut _ as *mut MONITORINFO).as_bool()
            && EnumDisplaySettingsW(PCWSTR(mi.szDevice.as_ptr()), ENUM_CURRENT_SETTINGS, &mut dm).as_bool();
        if ok && dm.dmDisplayFrequency > 1 { dm.dmDisplayFrequency } else { 60 }
    }
}

pub fn monitor_scale(m: HMONITOR) -> f32 {
    unsafe {
        let (mut x, mut y) = (96u32, 96u32);
        if GetDpiForMonitor(m, MDT_EFFECTIVE_DPI, &mut x, &mut y).is_ok() { x as f32 / 96.0 } else { 1.0 }
    }
}

/// `rc`에 띄울 검색창·알림 배율, `game`이면 `rc`는 게임 클라이언트 영역
/// 게임은 UI를 화면 높이에 비례해 키움 (16:9보다 세로로 길면 폭에 맞춘 16:9 화면의 높이)
/// 그래서 게임 위에선 FHD에서 보던 비율대로 그 높이 / 1080, 다만 Windows 배율보다 작게는 안 함
pub fn ui_scale(rc: &RECT, game: bool) -> f32 {
    let dpi = monitor_scale(monitor_for_rect(rc));
    if !game {
        return dpi;
    }
    let (w, h) = ((rc.right - rc.left) as f32, (rc.bottom - rc.top) as f32);
    dpi.max(h.min(w * 9.0 / 16.0) / 1080.0)
}

/// 방금 다른 창을 누른 뒤엔 윈도우가 `SetForegroundWindow`를 거절함
/// 움직임도 버튼도 없는 마우스 입력을 먼저 보내면 마지막 입력이 우리 것이라 받아 줌
pub fn allow_front() {
    let nothing = INPUT { r#type: INPUT_MOUSE, ..Default::default() };
    unsafe {
        SendInput(&[nothing], size_of::<INPUT>() as i32);
    }
}

/// 스크린샷·녹화 도구, 이 중 하나가 포커스를 가져가도 검색창은 안 닫힘
const CAPTURE_TOOLS: &[&str] = &[
    "snippingtool.exe",       // Win+Shift+S, 캡처 도구 (Windows 11)
    "screenclippinghost.exe", // Win+Shift+S (Windows 10)
    "screensketch.exe",
    "sharex.exe",
    "lightshot.exe",
    "greenshot.exe",
    "picpick.exe",
    "snagit32.exe",
    "snagiteditor.exe",
    "gyazo.exe",
    "flameshot.exe",
    "gamebar.exe",
    "gamebarftserver.exe",
    "obs64.exe",
    "obs32.exe",
    "bdcam.exe",
    "nvidia overlay.exe",
    "nvidia share.exe",
];

/// `hwnd`가 알려진 캡처 도구 창이면 true
/// 안티치트 때문에 게임 프로세스는 절대 안 열고, 프로세스 id로 먼저 걸러냄
pub fn is_capture_tool(hwnd: HWND) -> bool {
    unsafe {
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if pid == 0 {
            return false;
        }
        if let Some(game) = find_game() {
            let mut gpid = 0u32;
            GetWindowThreadProcessId(game, Some(&mut gpid));
            if gpid == pid {
                return false;
            }
        }
        exe_path(pid).is_some_and(|path| CAPTURE_TOOLS.contains(&path.rsplit('\\').next().unwrap_or("")))
    }
}

/// dmpicker.rc의 1번
pub const EXE_ICON: PCWSTR = PCWSTR(1 as _);

/// 한 변이 `side`픽셀인 exe 아이콘, 파일에 없는 크기면 다른 그림을 줄여 써서 흐려짐
pub fn exe_icon(side: i32) -> Option<HICON> {
    unsafe { LoadImageW(Some(GetModuleHandleW(None).ok()?.into()), EXE_ICON, IMAGE_ICON, side, side, LR_DEFAULTCOLOR) }
        .inspect_err(|e| eprintln!("icon {side}: {e:?}"))
        .ok()
        .map(|icon| HICON(icon.0))
}

/// 프로세스의 실행 파일 경로 (소문자), 게임 프로세스에는 안 씀
pub fn exe_path(pid: u32) -> Option<String> {
    use windows::core::PWSTR;
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Threading::{OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION};
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buf = [0u16; 520];
        let mut len = buf.len() as u32;
        let read = QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len);
        let _ = CloseHandle(h);
        read.ok()?;
        Some(String::from_utf16_lossy(&buf[..len as usize]).to_lowercase())
    }
}

/// 임시 파일에 다 쓰고 디스크에 내린 뒤 바꿔 끼움, 쓰다 꺼져도 원래 파일이 남음
pub fn save_file(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    dmpicker_update::store::atomic_write(path, bytes).map_err(std::io::Error::other)
}

/// `HWND`는 스레드로 못 넘겨서 정수로 받음
pub fn notify(hwnd: isize, message: u32) {
    unsafe {
        let _ = PostMessageW(Some(HWND(hwnd as _)), message, WPARAM(0), LPARAM(0));
    }
}

/// 작업 스레드가 값을 넣을 때마다 `hwnd`에 `message`를 보내는 통로
pub fn channel<T: Send + 'static>(hwnd: isize, message: u32) -> (impl Fn(T) + Send + 'static, Receiver<T>) {
    let (tx, rx) = mpsc::channel();
    let send = move |value| {
        if tx.send(value).is_ok() {
            notify(hwnd, message);
        }
    };
    (send, rx)
}

/// 유닉스 초가 이 PC 시간대로 며칠인지 (`day`)
pub fn local_day(secs: u64) -> Option<i32> {
    let local = local_time(&filetime(secs)?)?;
    Some(crate::day::number((local.wYear.into(), local.wMonth.into(), local.wDay.into())))
}

/// 유닉스 초를 이 PC 시간대의 "20261219201530"으로
pub fn local_stamp(secs: u64) -> Option<String> {
    let t = local_time(&filetime(secs)?)?;
    Some(format!("{:04}{:02}{:02}{:02}{:02}{:02}", t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond))
}

/// 유닉스 초를 이 PC 시간대의 "12월 19일 20:15"로
pub fn local_label(secs: u64) -> Option<String> {
    let local = local_time(&filetime(secs)?)?;
    Some(format!("{}월 {}일 {:02}:{:02}", local.wMonth, local.wDay, local.wHour, local.wMinute))
}

fn local_time(stamp: &FILETIME) -> Option<SYSTEMTIME> {
    let (mut utc, mut local) = (SYSTEMTIME::default(), SYSTEMTIME::default());
    unsafe {
        FileTimeToSystemTime(stamp, &mut utc).ok()?;
        SystemTimeToTzSpecificLocalTime(None, &utc, &mut local).ok()?;
    }
    Some(local)
}

fn filetime(secs: u64) -> Option<FILETIME> {
    // FILETIME은 1601년부터 100ns 단위, 1970년까지 11,644,473,600초
    let ticks = secs.checked_add(11_644_473_600)?.checked_mul(10_000_000)?;
    Some(FILETIME { dwLowDateTime: ticks as u32, dwHighDateTime: (ticks >> 32) as u32 })
}
