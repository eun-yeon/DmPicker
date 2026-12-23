//! 작업 표시줄 알림 영역 아이콘과 시작 시 실행, 오른쪽 클릭이면 메뉴 (menu.rs), 더블클릭이면 창 (client.rs)

use std::os::windows::ffi::OsStrExt;

use windows::core::{w, Result, HSTRING, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, WIN32_ERROR, WPARAM};
use windows::Win32::System::Registry::{RegDeleteKeyValueW, RegGetValueW, RegSetKeyValueW, HKEY_CURRENT_USER, REG_SZ, RRF_RT_ANY, RRF_RT_REG_SZ};
use windows::Win32::UI::HiDpi::{GetDpiForSystem, GetSystemMetricsForDpi};
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::{sys, APP_NAME};

const CLASS: PCWSTR = w!("DmPickerTray");
/// 아이콘 클릭이 오는 메시지 (main.rs의 WM_APP 메시지와 안 겹치게)
const WM_TRAY: u32 = WM_APP + 10;
/// 또 켠 앱이 이미 떠 있는 앱에 보내는 `WM_TRAY`의 lParam, 아이콘 알림과 안 겹침
const SHOW: u32 = 1;
const RUN_KEY: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");

/// 아이콘 그림, 배율별 크기 (16 = 100 %, 24 = 150 %), 파일만 바꾸면 됨
/// 맞는 크기가 없으면 그보다 큰 것 중 가장 작은 걸 줄여 씀 (더 크면 48을 늘림)
static ICONS: [(i32, &[u8]); 5] = [
    (16, include_bytes!("../assets/tray/16.png")),
    (20, include_bytes!("../assets/tray/20.png")),
    (24, include_bytes!("../assets/tray/24.png")),
    (32, include_bytes!("../assets/tray/32.png")),
    (48, include_bytes!("../assets/tray/48.png")),
];

pub struct Tray {
    /// 아이콘 메시지를 받는 숨은 창 (탐색기가 다시 시작될 때 오는 방송도 받게 최상위 창)
    pub hwnd: HWND,
    taskbar_created: u32,
    icon: HICON,
}

pub enum Click {
    /// 메뉴를 띄울 자리 (화면 좌표)
    Menu(i32, i32),
    Open,
}

pub fn taskbar_created() -> u32 {
    unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) }
}

impl Tray {
    pub fn new(wndproc: WNDPROC) -> Result<Self> {
        let hwnd = sys::create_popup(CLASS, WNDCLASS_STYLES::default(), APP_NAME, WS_EX_TOOLWINDOW, wndproc)?;
        let taskbar_created = taskbar_created();
        let tray = Self { hwnd, taskbar_created, icon: load_icon().unwrap_or_default() };
        tray.add();
        Ok(tray)
    }

    fn data(&self) -> NOTIFYICONDATAW {
        NOTIFYICONDATAW { cbSize: size_of::<NOTIFYICONDATAW>() as u32, hWnd: self.hwnd, uID: 1, ..Default::default() }
    }

    /// 아이콘을 올림, 탐색기가 아직 안 떴으면 실패하고 TaskbarCreated 때 다시 올림
    fn add(&self) {
        let mut nid = self.data();
        nid.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP | NIF_SHOWTIP;
        nid.uCallbackMessage = WM_TRAY;
        nid.hIcon = self.icon;
        for (d, c) in nid.szTip.iter_mut().zip(APP_NAME.encode_utf16()) {
            *d = c;
        }
        unsafe {
            if Shell_NotifyIconW(NIM_ADD, &nid).as_bool() {
                nid.Anonymous.uVersion = NOTIFYICON_VERSION_4;
                let _ = Shell_NotifyIconW(NIM_SETVERSION, &nid);
            } else {
                eprintln!("tray: add failed");
            }
        }
    }

    pub fn remove(&self) {
        unsafe {
            let _ = Shell_NotifyIconW(NIM_DELETE, &self.data());
        }
    }

    /// 아이콘을 누름, 왼쪽은 더블클릭만 받음
    /// 탐색기가 다시 시작됐으면 아이콘을 다시 올림
    pub fn clicked(&self, msg: u32, wp: WPARAM, lp: LPARAM) -> Option<Click> {
        if msg == self.taskbar_created {
            self.add();
            return None;
        }
        if msg != WM_TRAY {
            return None;
        }
        // 버전 4: lParam 아래 16비트가 알림, wParam이 아이콘 자리
        match (lp.0 & 0xFFFF) as u32 {
            WM_CONTEXTMENU => Some(Click::Menu(wp.0 as i16 as i32, (wp.0 >> 16) as i16 as i32)),
            WM_LBUTTONDBLCLK | SHOW => Some(Click::Open),
            _ => None,
        }
    }
}

/// 작업 표시줄 배율에 맞는 크기로 만든 아이콘
fn load_icon() -> Option<HICON> {
    let size = unsafe { GetSystemMetricsForDpi(SM_CXSMICON, GetDpiForSystem()) };
    let (_, png) = ICONS.iter().find(|(s, _)| *s >= size).unwrap_or(&ICONS[ICONS.len() - 1]);
    unsafe { CreateIconFromResourceEx(png, true, 0x0003_0000, size, size, LR_DEFAULTCOLOR) }
        .inspect_err(|e| eprintln!("tray: icon {e:?}"))
        .ok()
}

/// 시작 시 실행을 켜고 끄는 줄의 이름
pub const AUTOSTART: &str = "Windows 시작 시 실행";

/// 시작 시 실행 값이 있는지 (가리키는 경로는 안 봄)
pub fn autostart_on() -> bool {
    unsafe { RegGetValueW(HKEY_CURRENT_USER, RUN_KEY, &HSTRING::from(APP_NAME), RRF_RT_ANY, None, None, None) }.is_ok()
}

/// 이미 켜져 있는 앱의 창을 띄움, 다른 폴더의 앱이면 거짓
pub fn show_running() -> bool {
    unsafe {
        let Ok(hwnd) = FindWindowW(CLASS, None) else { return true };
        let mut pid = 0;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        // 1.3.0까지는 창을 띄우라는 신호를 모르고, 그 뒤로는 옛 창이 떠서 새 버전이 켜진 줄 앎
        if sys::exe_path(pid).is_some_and(|path| Some(path) != sys::exe_path(std::process::id())) {
            return false;
        }
        // 방금 켠 이쪽만 앞으로 나올 수 있어서 넘겨줌
        let _ = AllowSetForegroundWindow(pid);
        let _ = PostMessageW(Some(hwnd), WM_TRAY, WPARAM(0), LPARAM(SHOW as isize));
    }
    true
}

/// 창 없이 트레이에서만 시작하는 인자
pub const QUIET: &str = "--tray";

/// 따옴표로 감싼 지금 exe 경로와 [`QUIET`], 널로 끝남
fn run_command() -> Option<Vec<u16>> {
    let exe = std::env::current_exe().ok()?;
    let quote = [u16::from(b'"')];
    Some(quote.into_iter().chain(exe.as_os_str().encode_wide()).chain(quote).chain(format!(" {QUIET}\0").encode_utf16()).collect())
}

fn write_autostart(command: &[u16]) -> WIN32_ERROR {
    unsafe { RegSetKeyValueW(HKEY_CURRENT_USER, RUN_KEY, &HSTRING::from(APP_NAME), REG_SZ.0, Some(command.as_ptr().cast()), size_of_val(command) as u32) }
}

/// 시작 시 실행이 켜져 있으면 지금 앱으로 맞춤, 새 버전을 다른 폴더에 풀면 로그인할 때 옛 버전이 켜짐
/// 전 버전은 인자 없이 적어 둬서 그대로면 로그인할 때마다 창도 뜸
pub fn renew_autostart() {
    let (mut buf, name) = ([0u16; 1024], HSTRING::from(APP_NAME));
    let mut size = size_of_val(&buf) as u32;
    let read = unsafe { RegGetValueW(HKEY_CURRENT_USER, RUN_KEY, &name, RRF_RT_REG_SZ, None, Some(buf.as_mut_ptr().cast()), Some(&mut size)) };
    if let Some(command) = run_command().filter(|c| read.is_ok() && !buf.starts_with(c)) {
        let _ = write_autostart(&command);
    }
}

/// 시작 시 실행 값을 쓰거나 지움
pub fn toggle_autostart() {
    let on = !autostart_on();
    let r = if on {
        let Some(command) = run_command() else { return };
        write_autostart(&command)
    } else {
        unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, RUN_KEY, &HSTRING::from(APP_NAME)) }
    };
    if r.is_err() {
        eprintln!("autostart: {r:?}");
    }
}
