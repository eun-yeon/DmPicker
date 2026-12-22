//! 작업 표시줄 알림 영역 아이콘과 시작 시 실행, 왼쪽·오른쪽 클릭이면 메뉴 (menu.rs), 더블클릭이면 창 (client.rs)

use std::os::windows::ffi::OsStrExt;

use windows::core::{w, Result, HSTRING, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, WIN32_ERROR, WPARAM};
use windows::Win32::System::Registry::{RegDeleteKeyValueW, RegGetValueW, RegSetKeyValueW, HKEY_CURRENT_USER, REG_SZ, RRF_RT_ANY, RRF_RT_REG_SZ};
use windows::Win32::UI::HiDpi::{GetDpiForSystem, GetSystemMetricsForDpi};
use windows::Win32::UI::Input::KeyboardAndMouse::GetDoubleClickTime;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::{sys, APP_NAME};

const CLASS: PCWSTR = w!("DmPickerTray");
/// 아이콘 클릭이 오는 메시지 (main.rs의 WM_APP 메시지와 안 겹치게)
const WM_TRAY: u32 = WM_APP + 10;
/// 또 켠 앱이 이미 떠 있는 앱에 보내는 `WM_TRAY`의 lParam, 아이콘 알림과 안 겹침
const SHOW: u32 = 1;
/// 검색창 타이머 번호 (main.rs, popup.rs)와 안 겹치게
const TIMER_CLICK: usize = 10;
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
    /// 왼쪽 클릭한 자리, 두 번째 클릭이 안 오면 메뉴를 띄움
    waiting: Option<(i32, i32)>,
    /// 방금 더블클릭함, 두 번째 뗌에도 선택 알림이 와서 그건 버림
    doubled: bool,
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
        let tray = Self { hwnd, taskbar_created, icon: load_icon().unwrap_or_default(), waiting: None, doubled: false };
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

    /// 아이콘을 누름, 왼쪽 클릭 메뉴는 더블클릭이 아닌 게 정해진 뒤에
    /// 바로 띄우면 더블클릭할 때마다 메뉴가 번쩍임
    /// 탐색기가 다시 시작됐으면 아이콘을 다시 올림
    pub fn clicked(&mut self, msg: u32, wp: WPARAM, lp: LPARAM) -> Option<Click> {
        if msg == self.taskbar_created {
            self.add();
            return None;
        }
        if msg == WM_TIMER && wp.0 == TIMER_CLICK {
            return self.settle().map(|(x, y)| Click::Menu(x, y));
        }
        if msg != WM_TRAY {
            return None;
        }
        // 버전 4: lParam 아래 16비트가 알림, wParam이 아이콘 자리
        let at = (wp.0 as i16 as i32, (wp.0 >> 16) as i16 as i32);
        match (lp.0 & 0xFFFF) as u32 {
            WM_CONTEXTMENU => {
                self.settle();
                Some(Click::Menu(at.0, at.1))
            }
            WM_LBUTTONDOWN => {
                self.doubled = false;
                None
            }
            NIN_SELECT if !std::mem::take(&mut self.doubled) => {
                self.waiting = Some(at);
                unsafe {
                    // 클릭 직후에만 앞으로 나올 수 있어서 미리 잡아 둠, 메뉴 밖을 눌렀을 때 닫히려면 메뉴가 앞에 있어야 함
                    let _ = SetForegroundWindow(self.hwnd);
                    SetTimer(Some(self.hwnd), TIMER_CLICK, GetDoubleClickTime(), None);
                }
                None
            }
            SHOW => Some(Click::Open),
            WM_LBUTTONDBLCLK => {
                self.settle();
                self.doubled = true;
                Some(Click::Open)
            }
            _ => None,
        }
    }

    /// 기다리던 클릭을 거둠
    fn settle(&mut self) -> Option<(i32, i32)> {
        let _ = unsafe { KillTimer(Some(self.hwnd), TIMER_CLICK) };
        self.waiting.take()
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

pub fn show_running() {
    unsafe {
        let Ok(hwnd) = FindWindowW(CLASS, None) else { return };
        let mut pid = 0;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        // 방금 켠 이쪽만 앞으로 나올 수 있어서 넘겨줌
        let _ = AllowSetForegroundWindow(pid);
        let _ = PostMessageW(Some(hwnd), WM_TRAY, WPARAM(0), LPARAM(SHOW as isize));
    }
}

/// 창 없이 트레이에서만 시작하는 인자
pub const QUIET: &str = "--tray";

/// 따옴표로 감싼 지금 exe 경로, `quiet`면 [`QUIET`]까지, 널로 끝남
fn run_command(quiet: bool) -> Option<Vec<u16>> {
    let exe = std::env::current_exe().ok()?;
    let quote = [u16::from(b'"')];
    let arg = if quiet { format!(" {QUIET}") } else { String::new() };
    Some(quote.into_iter().chain(exe.as_os_str().encode_wide()).chain(quote).chain(arg.encode_utf16()).chain([0]).collect())
}

fn write_autostart(command: &[u16]) -> WIN32_ERROR {
    unsafe { RegSetKeyValueW(HKEY_CURRENT_USER, RUN_KEY, &HSTRING::from(APP_NAME), REG_SZ.0, Some(command.as_ptr().cast()), size_of_val(command) as u32) }
}

/// 전 버전은 인자 없이 적어 둬서 그대로면 로그인할 때마다 창이 뜸
pub fn quiet_autostart() {
    let (mut buf, name) = ([0u16; 1024], HSTRING::from(APP_NAME));
    let mut size = size_of_val(&buf) as u32;
    let read = unsafe { RegGetValueW(HKEY_CURRENT_USER, RUN_KEY, &name, RRF_RT_REG_SZ, None, Some(buf.as_mut_ptr().cast()), Some(&mut size)) };
    // 다른 자리에 둔 앱을 가리키면 안 건드림
    if read.is_ok() && run_command(false).is_some_and(|old| buf.starts_with(&old)) {
        if let Some(command) = run_command(true) {
            let _ = write_autostart(&command);
        }
    }
}

/// 시작 시 실행 값을 쓰거나 지움
pub fn toggle_autostart() {
    let on = !autostart_on();
    let r = if on {
        let Some(command) = run_command(true) else { return };
        write_autostart(&command)
    } else {
        unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, RUN_KEY, &HSTRING::from(APP_NAME)) }
    };
    if r.is_err() {
        eprintln!("autostart: {r:?}");
    }
}
