//! 게임이 꺼져 있어도 트레이에서 열어 두는 창: 왼쪽 메뉴로 최근 등록, V-Archive 연결, 설정을 오감

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::ops::Range;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use dmpicker_engine::SongId;
use dmpicker_search::{Mode, Song};
use windows::core::{w, Interface, Result, BOOL, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::{D2D1_COLOR_F, D2D1_COMPOSITE_MODE_SOURCE_OVER, D2D_RECT_F};
use windows::Win32::Graphics::Direct2D::{
    ID2D1Bitmap1, ID2D1Geometry, ID2D1Image, ID2D1SolidColorBrush, D2D1_ANTIALIAS_MODE_ALIASED, D2D1_DRAW_TEXT_OPTIONS_NONE,
    D2D1_INTERPOLATION_MODE_LINEAR, D2D1_LAYER_PARAMETERS1,
};
use windows::Win32::Graphics::Dwm::{DwmExtendFrameIntoClientArea, DwmSetWindowAttribute, DWMWA_USE_IMMERSIVE_DARK_MODE};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::MARGINS;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, ReleaseCapture, SetCapture, VIRTUAL_KEY, VK_CONTROL, VK_DOWN, VK_ESCAPE, VK_PROCESSKEY, VK_SHIFT, VK_UP, VK_V,
};
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::anim::{Ease, Spring, Tween};
use crate::gfx::{self, alpha_step, rect, rounded, rrect, white, with_alpha, Gfx, Retarget, BEARING, DISABLED, FAINT, FILL_FRAME, FILL_HOVER, FILL_SELECTED, FILL_TRACK, SUB, TEXT, TINT};
use crate::icons::Icon;
use crate::kind_menu;
use crate::live_text::{self, Align, LiveText, Pen, LIT_SECS, SWAP};
use crate::pick_bar;
use crate::popup::{self, lay, Badges, Crossfade, Fonts, Paint, Popup, Toggle, ToggleMotion};
use crate::recent_filter::{self as filter, Filter, Flyout, Part};
use crate::scroll::Span;
use crate::side::{Band, List, RowLook, RowState, Search};
use crate::swipe::Swipe;
use crate::{auto_record, day, link, shots, side, sys, tier, tray, varchive, After, App, APP_NAME};

const STYLE: WINDOW_STYLE = WINDOW_STYLE(WS_CAPTION.0 | WS_SYSMENU.0 | WS_MINIMIZEBOX.0);
const EX_STYLE: WINDOW_EX_STYLE = WINDOW_EX_STYLE(WS_EX_APPWINDOW.0 | WS_EX_NOREDIRECTIONBITMAP.0);

const W: f32 = 760.0;
/// 제목 줄 버튼과 메뉴 칸이 같은 크기, 둘레가 사방 8이고 사이는 4
const CELL: f32 = 28.0;
const CELL_GAP: f32 = 4.0;
const CELL_ICON: f32 = 18.0;
/// 직접 그리는 제목 줄, 접은 메뉴 폭과 같음
const BAR_H: f32 = CELL + lay::PAD * 2.0;
/// 왼쪽 메뉴, 접으면 아이콘만 남고 아이콘 자리는 그대로
const MENU_W: f32 = 208.0;
const RAIL_W: f32 = BAR_H;
/// 메뉴 아이콘의 왼쪽
const MENU_X: f32 = (RAIL_W - CELL_ICON) / 2.0;
/// 최소화와 닫기, 윈도우 창 버튼처럼 제목 줄 높이를 다 쓰고 오른쪽 끝에 붙음
const WINDOW_BTN_W: f32 = 46.0;
/// 마우스를 올린 닫기, 윈도우 창 버튼과 같은 빨강
const CLOSE_LIT: D2D1_COLOR_F = D2D1_COLOR_F { r: 196.0 / 255.0, g: 43.0 / 255.0, b: 28.0 / 255.0, a: 1.0 };
/// 메뉴를 접었을 때 제목 왼쪽, 왼쪽 버튼 셋에서 8 띄움
const TITLE_X: f32 = lay::PAD * 2.0 + CELL * 3.0 + CELL_GAP * 2.0;
/// 목록 위에 떠 있는 검색바, 양옆과 아래가 16
const FIELD_H: f32 = 40.0;
/// 검색바 뒤로 지나가는 줄을 흐리는 정도
const FIELD_BLUR: f32 = 12.0;
/// 검색바 위에 다 보이는 줄 수, 다음 줄부터는 검색바 뒤로 지나감
const ROWS: usize = 8;
/// 휠 한 칸이 한 줄이라 어디서 멈춰도 제목 줄 아래와 검색바 위의 여백이 같음
const LIST_H: f32 = lay::ROW_H * ROWS as f32 + lay::PAD * 2.0 + FIELD_H + lay::INSET;
const H: f32 = BAR_H + LIST_H;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Page {
    Recent,
    Link,
    Settings,
}

/// `Page` 차례 그대로, 하위 칸이 이어지는 설정은 맨 끝
const PAGES: [(Page, Icon, &str); 3] = [
    (Page::Recent, Icon::History, "최근 등록"),
    (Page::Link, Icon::Upload, "V-Archive"),
    (Page::Settings, Icon::Settings, "설정"),
];

/// 화면과 그때 고른 설정의 하위 칸
type Place = (Page, usize);

/// 메뉴 칸과 하위 칸을 더한 수
const CELLS: usize = PAGES.len() + GROUPS.len();

/// 계정 칸 안쪽 양옆 여백, 거기서 연 메뉴의 줄 둘레 4와 줄 안쪽 8을 더한 값
pub(crate) const ACCOUNT_INSET: f32 = 12.0;

/// 계정 칸에서 여는 곳, 모두 V-Archive 닉네임으로 찾아서 연동 전엔 첫 화면을 엶
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Site {
    Djmaxgg,
    Varchive,
    Hangi,
    Lope,
}

impl Site {
    pub const ALL: [Self; 4] = [Self::Hangi, Self::Lope, Self::Djmaxgg, Self::Varchive];

    pub fn name(self) -> &'static str {
        match self {
            Self::Djmaxgg => "디맥지지",
            Self::Varchive => "V-Archive",
            Self::Hangi => "행이봇",
            Self::Lope => "로페봇",
        }
    }

    pub fn url(self, nickname: &str, mode: Mode) -> String {
        let home = match self {
            Self::Djmaxgg => "https://djmax.gg",
            Self::Varchive => varchive::SITE,
            Self::Hangi => "https://xn--7n3br4q8ll.com",
            Self::Lope => "https://xn--2o2bk9ff9x.com",
        };
        if nickname.is_empty() {
            return home.to_owned();
        }
        let name: String = nickname.bytes().map(|b| match b {
            b'0'..=b'9' | b'A'..=b'Z' | b'a'..=b'z' | b'-' | b'_' | b'.' | b'~' => char::from(b).to_string(),
            _ => format!("%{b:02X}"),
        }).collect();
        let button = varchive::button(mode);
        match self {
            Self::Djmaxgg => format!("{home}/player/{name}"),
            Self::Varchive => format!("{home}/archive/{name}/tier/{button}"),
            Self::Hangi => format!("{home}/search?nickname={name}&button={button}"),
            Self::Lope => format!("{home}/?nickname={name}&btn={button}"),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Switch {
    Popup(Toggle),
    Screenshots,
    BanPick,
    Broadcast,
    LowToast,
    Autostart,
    CloseToTray,
}

impl Switch {
    fn name(self) -> &'static str {
        match self {
            Self::Popup(toggle) => toggle.text().0,
            Self::Screenshots => "자동 성과 스크린샷",
            Self::BanPick => "밴픽 상수 보기",
            Self::Broadcast => "방송 모드",
            Self::LowToast => "알림 아래에 표시",
            Self::Autostart => tray::AUTOSTART,
            Self::CloseToTray => "시스템 트레이 최소화",
        }
    }

    fn tip(self) -> Option<&'static str> {
        match self {
            Self::Popup(toggle) => toggle.tip(),
            Self::Broadcast => Some("V-Archive 닉네임과 계정 파일 이름을 가림"),
            Self::Screenshots | Self::BanPick | Self::LowToast | Self::Autostart | Self::CloseToTray => None,
        }
    }
}

/// 설정 화면 차례, 검색창 설정과 같고 여기에만 있는 건 그 아래
const SWITCHES: [Switch; 10] = [
    Switch::Popup(Toggle::KeepQuery), Switch::Popup(Toggle::ShowDlc), Switch::Popup(Toggle::Glass), Switch::Popup(Toggle::AutoRecord),
    Switch::Screenshots, Switch::BanPick, Switch::Broadcast, Switch::LowToast, Switch::Autostart, Switch::CloseToTray,
];
/// 종류를 고르는 버튼이 붙은 줄
const AUTO: usize = Toggle::AutoRecord as usize;
/// 폴더 열기 버튼이 붙은 줄
const SHOTS: usize = AUTO + 1;
const _: () = assert!(matches!(SWITCHES[SHOTS], Switch::Screenshots));
const FOLDER: &str = "폴더 열기";

/// 설정의 하위 칸, 이름과 거기 나오는 `SWITCHES` 줄
const GROUPS: [(&str, Range<usize>); 3] = [("검색창", 0..AUTO), ("플레이", AUTO..BROADCAST), ("기타", BROADCAST..SWITCHES.len())];
const BROADCAST: usize = SHOTS + 2;
const _: () = assert!(matches!(SWITCHES[BROADCAST], Switch::Broadcast));
/// 하위 칸 왼쪽의 세로선, 밝은 부분은 고른 칸의 글 높이만큼
const LINE_W: f32 = 2.0;
const LINE_LIT: f32 = 16.0;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Hit {
    Fold,
    Back,
    Forward,
    Search,
    Scroll,
    Minimize,
    Close,
    Page(Page),
    /// 설정의 하위 칸 (`GROUPS` 차례)
    Group(usize),
    /// 하위 칸을 고르는 판이 사라지는 중, 뒤에 있는 게 안 눌리게 가림
    Chooser,
    Account,
    Filter(Part),
    Picks(pick_bar::Part),
    MyPage,
    Switch(usize),
    Info(usize),
    Kinds(kind_menu::Part),
    Folder,
    Link(link::Button),
}

/// 화면에 보이는 것, 달라졌을 때만 다시 그림
#[derive(Default, PartialEq)]
struct Look {
    nickname: String,
    /// 설명과 값, 지금 못 쓰면 값이 None
    switches: [(&'static str, Option<bool>); SWITCHES.len()],
    kinds: [bool; 3],
    link: link::Look,
    /// 왼쪽 메뉴를 접음
    folded: bool,
}

/// 바뀔 수 있는 설명, 글은 바꾸고 진행 중이면 빛 띠
struct Live {
    switches: [LiveText; SWITCHES.len()],
    link: [LiveText; 2],
    /// 필터 메뉴의 등록한 수
    count: LiveText,
    /// 고른 수
    picked: LiveText,
}

impl Live {
    fn all(&mut self) -> impl Iterator<Item = &mut LiveText> {
        self.switches.iter_mut().chain(&mut self.link).chain([&mut self.count, &mut self.picked])
    }
}

struct Res {
    gfx: Gfx,
    fonts: Fonts,
    badges: Option<Badges>,
    jackets: HashMap<SongId, Option<ID2D1Bitmap1>>,
    /// 도는 티어 그림 (`tier::art`)
    tiers: HashMap<usize, Option<ID2D1Bitmap1>>,
    scale: f32,
}

pub(crate) struct Window {
    pub hwnd: HWND,
    res: Option<Res>,
    look: Look,
    list: List,
    made: Made,
    filter: filter::Menu,
    picks: pick_bar::Bar,
    /// 오른쪽 버튼으로 줄을 쓸고 있음
    swipe: Option<Swipe<usize, bool>>,
    search: Search,
    /// 검색바에 입력하는 중
    typing: bool,
    /// 찾는 글이 정해짐, 다음 `refresh`에서 다시 찾음
    refind: bool,
    caret_t0: Instant,
    text_scroll: Cell<f32>,
    jacket_dir: PathBuf,
    pub scale: f32,
    page: Page,
    /// 설정에서 고른 하위 칸, 다른 화면에 다녀와도 그대로
    group: usize,
    /// 뒤로 갈 화면과 앞으로 갈 화면, 끝이 가장 가까움
    trail: (Vec<Place>, Vec<Place>),
    /// 왼쪽 메뉴를 편 정도
    menu: Spring,
    /// 고른 메뉴 강조가 있는 칸
    nav: Spring,
    /// 설정의 하위 칸이 보이는 정도
    groups: Tween,
    /// 접은 메뉴의 톱니에서 하위 칸을 고르는 판이 떠 있음
    choosing: bool,
    /// 그 판이 보이는 정도
    chooser: Tween,
    /// 세로선의 밝은 부분이 있는 하위 칸
    line: Spring,
    /// 메뉴 칸마다 글이 밝은 정도, 고르거나 마우스를 올리면 1, 하위 칸까지 차례대로이고 맨 뒤는 계정 칸
    inks: [Tween; CELLS + 1],
    swap: Crossfade,
    live: RefCell<Live>,
    /// 그린 프레임 번호 (`LiveText::show`)
    frame: u64,
    toggles: [ToggleMotion; SWITCHES.len()],
    kinds: kind_menu::Menu,
    tips: [Tween; SWITCHES.len()],
    hover: Option<Hit>,
    cursor: Option<(f32, f32)>,
    down: Option<Hit>,
    /// 마지막으로 누른 게 선택 막대, 이어서 온 두 번째 누름은 그새 바뀐 버튼이나 막대가 들어간 검색바에 떨어져서 버림
    on_picks: bool,
    /// 판정 이름을 지나가는 빛 띠 (초), 게임이 앞에 있으면 (`resting`) 다 지나간 자리에서 쉼
    band: f32,
    resting: bool,
    /// 판정 이름이 있는 줄이 보임
    judged: Cell<bool>,
    /// 티어 그림이 도는 시계 (초), 승급이 여럿이어도 같이 돌게 하나만 둠, 빛 띠처럼 한 바퀴를 마치고 쉼
    turn: f32,
    /// 도는 티어 그림이 보임
    turning: Cell<bool>,
    shown: bool,
    /// 제목 줄을 잡고 옮기는 중
    dragging: bool,
    /// 앞에 있는 창, 뒤에 있으면 제목 줄을 흐리게
    active: bool,
    dirty: bool,
    last: Instant,
}

impl Window {
    pub fn new(wndproc: WNDPROC) -> Result<Self> {
        // 이름에 Chrome이 없으면 방송 프로그램에서 검게 나옴 (`mirror`)
        let hwnd = sys::create_popup(w!("DmPickerClientChromeless"), CS_DBLCLKS, APP_NAME, EX_STYLE, wndproc)?;
        unsafe {
            SetWindowLongPtrW(hwnd, GWL_STYLE, STYLE.0 as isize);
            // exe 아이콘 (dmpicker.rc의 1번)
            let icon = LoadIconW(Some(GetModuleHandleW(None)?.into()), PCWSTR(1 as _)).unwrap_or_default();
            for size in [ICON_SMALL, ICON_BIG] {
                SendMessageW(hwnd, WM_SETICON, Some(WPARAM(size as usize)), Some(LPARAM(icon.0 as isize)));
            }
            // 배율이 다른 모니터로 옮길 때 크기가 바뀌는 한 프레임은 가장자리가 비고, 밝은 테마에선 그게 하얗게 비침
            let dark = BOOL(1);
            let _ = DwmSetWindowAttribute(hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE, (&raw const dark).cast(), size_of_val(&dark) as u32);
            // 윈도우 제목 줄을 없애면 (WM_NCCALCSIZE) 창 그림자도 사라져서 1px만 남김
            let _ = DwmExtendFrameIntoClientArea(hwnd, &MARGINS { cyBottomHeight: 1, ..Default::default() });
        }
        Ok(Self {
            hwnd,
            res: None,
            look: Look::default(),
            list: List::new(),
            made: Made::default(),
            filter: filter::Menu::new(popup::Place { right: W - lay::INSET, top: H - lay::INSET - FIELD_H, h: FIELD_H, icon: CELL_ICON }),
            picks: pick_bar::Bar::new(FIELD_H),
            swipe: None,
            search: Search::default(),
            typing: false,
            refind: false,
            caret_t0: Instant::now(),
            text_scroll: Cell::new(0.0),
            jacket_dir: PathBuf::new(),
            scale: 1.0,
            page: Page::Recent,
            group: 0,
            trail: Default::default(),
            menu: Spring::new(1.0, popup::PANEL_SPRING.0, popup::PANEL_SPRING.1),
            nav: popup::SEL_SPRING,
            groups: Tween::new(0.0),
            choosing: false,
            chooser: Tween::new(0.0),
            line: popup::SEL_SPRING,
            inks: [Tween::new(0.0); CELLS + 1],
            swap: Crossfade::new(),
            live: RefCell::new(Live {
                switches: std::array::from_fn(|_| LiveText::new(SWAP)),
                link: std::array::from_fn(|_| LiveText::new(SWAP)),
                count: LiveText::new(SWAP),
                picked: LiveText::new(SWAP),
            }),
            frame: 0,
            toggles: std::array::from_fn(|_| ToggleMotion::new()),
            kinds: kind_menu::Menu::new(),
            tips: [Tween::new(0.0); SWITCHES.len()],
            hover: None,
            cursor: None,
            down: None,
            on_picks: false,
            band: 0.0,
            resting: false,
            judged: Cell::new(false),
            turn: 0.0,
            turning: Cell::new(false),
            shown: false,
            dragging: false,
            active: true,
            dirty: false,
            last: Instant::now(),
        })
    }

    /// 있는 모니터의 배율, 작업 영역보다 크면 그만큼 줄임
    /// 목록 간격이 모두 4의 배수라 0.25 단위로 줄여야 반올림 오차 없이 간격이 맞음
    fn rescale(&mut self, area: RECT) -> (i32, i32) {
        let fit = ((area.right - area.left) as f32 / W).min((area.bottom - area.top) as f32 / H);
        let scale = sys::ui_scale(&area, false).min((fit * 4.0).floor() / 4.0);
        // 구르는 중이면 멈출 줄로, 지금 자리에서 끊으면 줄 중간에 섬
        if self.scale != scale {
            let row = self.list.scroll.target / self.px(lay::ROW_H);
            self.scale = scale;
            self.list.scroll.snap((row * self.px(lay::ROW_H)).round());
            self.picks.snap(self.has_picks());
        }
        (self.px(W) as i32, self.px(H) as i32)
    }

    /// 그림부터 새 크기로 그리고 창을 맞춤, 창부터 키우면 새로 그리는 동안 늘어난 자리가 빔
    fn resize(&mut self, (x, y): (i32, i32), (w, h): (i32, i32)) {
        if self.shown {
            self.paint();
        }
        let _ = unsafe { SetWindowPos(self.hwnd, None, x, y, w, h, SWP_NOZORDER | SWP_NOACTIVATE) };
        self.wake();
    }

    /// 더 작은 모니터로 옮겼거나 해상도가 바뀜, 배율이 같으면 WM_DPICHANGED가 안 와서 창이 화면 밖으로 나감
    fn refit(&mut self) {
        if !self.shown || unsafe { IsIconic(self.hwnd) }.as_bool() {
            return;
        }
        let mut r = RECT::default();
        let _ = unsafe { GetWindowRect(self.hwnd, &mut r) };
        let area = sys::monitor_work_area(sys::monitor_for_rect(&r));
        let size = self.rescale(area);
        // 최소화한 채 닫았다 열면 배율은 맞춰 둬도 창은 옛 크기로 돌아옴
        if (r.right - r.left, r.bottom - r.top) != size {
            self.resize(sys::keep_inside(area, (r.left, r.top), size), size);
        }
        // 주사율이 다른 모니터일 수 있음
        if let Some(res) = &self.res {
            res.gfx.retune(self.hwnd);
        }
    }

    fn present(&mut self) {
        unsafe {
            if !self.shown {
                let area = sys::cursor_work_area();
                let (w, h) = self.rescale(area);
                let (x, y) = ((area.left + area.right - w) / 2, (area.top + area.bottom - h) / 2);
                let _ = SetWindowPos(self.hwnd, None, x, y.max(area.top), w, h, SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED);
                self.shown = true;
                self.active = true;
                for (motion, (_, on)) in self.toggles.iter_mut().zip(&self.look.switches) {
                    motion.snap(*on == Some(true));
                }
                for spring in [&mut self.nav, &mut self.menu, &mut self.line] {
                    spring.snap(spring.target);
                }
                self.groups.snap((self.page == Page::Settings) as u8 as f32);
                for i in 0..self.inks.len() {
                    self.inks[i].snap(self.ink(i));
                }
                // 닫힌 사이 바뀐 글이 옛 글부터 번지며 나오지 않게 이어 그리던 걸 끊음
                self.frame += 1;
                self.paint();
                if self.res.is_none() {
                    self.shown = false;
                    return; // 못 그림, 빈 창이 포커스를 가져가지 않게
                }
            }
            let _ = ShowWindow(self.hwnd, if IsIconic(self.hwnd).as_bool() { SW_RESTORE } else { SW_SHOW });
            // 최소화한 동안 해상도가 바뀌었을 수 있음, 여기서 온 WM_SIZE는 못 받음
            self.refit();
            let _ = SetForegroundWindow(self.hwnd);
            // 메시지를 처리하던 중이면 앞으로 왔다는 알림 (WM_ACTIVATE)을 못 받음
            self.active = GetForegroundWindow() == self.hwnd;
            self.wake();
        }
    }

    fn hide(&mut self) {
        self.shown = false;
        (self.hover, self.cursor) = (None, None);
        self.release();
        self.end_search();
        self.list.scroll.reset();
        self.pick_all(false);
        self.reset_menus();
        let _ = unsafe { ShowWindow(self.hwnd, SW_HIDE) };
        // 다시 열 때까지 그래픽 메모리를 안 쥐고 있음, 숨기기 전에 버리면 빈 창이 하얗게 비침
        self.drop_res();
    }

    /// 섞던 그림과 번지던 글도 옛 장치 것이라 같이 버림
    fn drop_res(&mut self) {
        self.judged.set(false);
        self.turning.set(false);
        self.swap.reset();
        self.filter.beads.drop_path();
        self.live.get_mut().all().for_each(LiveText::unbind);
        self.res = None;
    }

    fn end_swipe(&mut self) {
        if self.swipe.take().is_some() {
            let _ = unsafe { ReleaseCapture() };
        }
    }

    fn release(&mut self) {
        self.end_swipe();
        if let Some(down) = self.down.take() {
            if let Hit::Switch(i) = down {
                self.toggles[i].release();
            }
            self.filter.beads.lost_capture();
            self.list.release(self.px(lay::ROW_H));
            let _ = unsafe { ReleaseCapture() };
        }
    }

    pub fn animating(&self) -> bool {
        let passing = |seen: &Cell<bool>, at: f32| seen.get() && (!self.resting || at > 0.0);
        self.shown && (self.moving() || (passing(&self.judged, self.band) || passing(&self.turning, self.turn)) && !unsafe { IsIconic(self.hwnd) }.as_bool())
    }

    /// 판정 이름의 빛 띠와 도는 티어 말고 움직이는 게 있음
    fn moving(&self) -> bool {
        self.dirty || self.searchable() && (self.filter.moving() || self.picks.moving()) || self.swap.animating() || self.list.moving()
            || [&self.nav, &self.menu, &self.line].iter().any(|s| !s.settled_to(1e-3))
            || self.toggles.iter().any(|t| !t.done())
            || self.kinds.moving()
            || self.tips.iter().any(|t| !t.done())
            || self.inks.iter().any(|t| !t.done())
            // 최소화한 동안엔 빛 띠를 안 그림, 되돌리면 (WM_SIZE) 이어짐
            || self.live.borrow_mut().all().any(|t| t.moving(self.frame)) && !unsafe { IsIconic(self.hwnd) }.as_bool()
    }

    /// 움직이는 동안 프레임마다 부름
    /// 빛 띠나 티어만 움직일 땐 두 번에 한 번, 그것도 띠가 글 위에 있거나 티어 칸이 바뀔 때만 그림, 창 전체를 다시 그리는 값이 커서
    pub fn step(&mut self) {
        if !self.moving() {
            let dt = self.last.elapsed();
            if dt < Duration::from_millis(12) {
                return;
            }
            let was = (self.band, self.turn);
            self.pass(dt.as_secs_f32());
            let lit = self.judged.get() && [was.0, self.band].into_iter().any(|t| live_text::band_seen(t / LIT_SECS));
            if !lit && !(self.turning.get() && tier::frame(was.1) != tier::frame(self.turn)) {
                self.last = Instant::now();
                return;
            }
            (self.band, self.turn) = was;
        }
        self.paint();
    }

    fn pass(&mut self, dt: f32) {
        for (at, lap) in [(&mut self.band, LIT_SECS), (&mut self.turn, tier::LAP)] {
            if !self.resting || *at > 0.0 {
                *at += dt;
            }
            if *at >= lap {
                *at = if self.resting { 0.0 } else { *at % lap };
            }
        }
    }

    /// 쉬던 움직임을 시작하기 전에 부름, 쉰 시간은 뺌
    fn wake(&mut self) {
        if !self.animating() {
            self.last = Instant::now();
        }
        self.dirty = true;
    }

    fn update(&mut self, look: Look) {
        if self.look == look {
            return;
        }
        self.wake();
        for (i, ((motion, (_, old)), (_, on))) in self.toggles.iter_mut().zip(&self.look.switches).zip(&look.switches).enumerate() {
            // 자동 등록을 끄면 켜져 있던 모양 그대로 흐려짐
            if SWITCHES[i] == Switch::Screenshots && on.is_none() {
                continue;
            }
            // 못 쓰다가 쓸 수 있게 된 건 켠 게 아니라서 노브가 안 움직임
            if old.is_some() && on.is_some() { motion.go(*on == Some(true)) } else { motion.snap(*on == Some(true)) }
        }
        // 연결하면 같은 자리에 다른 버튼이 와서 섞어 바꾸고 옛 버튼의 호버를 지움
        if self.shown && self.page == Page::Link && self.look.link.linked != look.link.linked {
            self.swap.swap();
            self.hover = None;
        }
        // 토글이 잠기거나 풀릴 때 한 프레임에 튀지 않게 섞음
        if self.shown && self.switches().contains(&AUTO) && self.look.switches[AUTO].1.is_some() != look.switches[AUTO].1.is_some() {
            self.swap.swap();
        }
        self.menu.target = !look.folded as u8 as f32;
        self.kinds.mark(look.kinds);
        if look.switches[AUTO].1 != Some(true) {
            self.kinds.set_open(false);
        }
        self.look = look;
    }

    /// 트레이 메뉴가 위에 뜸, 앞에서 밀려난 알림은 띄우는 동안 와서 못 받음
    pub fn covered(&mut self) {
        self.set_picking(false);
        self.dim_frame();
        self.close_menus(None);
        self.wake();
    }

    /// `but`이 들어 있거나 여닫는 메뉴는 그대로 둠
    fn close_menus(&mut self, but: Option<Hit>) {
        if !matches!(but, Some(Hit::Filter(_))) {
            self.filter.set_open(false);
        }
        if !matches!(but, Some(Hit::Kinds(_))) {
            self.kinds.set_open(false);
        }
        self.choosing &= matches!(but, Some(Hit::Group(_) | Hit::Page(Page::Settings)));
    }

    fn reset_menus(&mut self) {
        self.filter.reset();
        self.kinds.reset();
        self.choosing = false;
        self.chooser.snap(0.0);
        let on = self.has_picks();
        self.picks.snap(on);
        self.tips.iter_mut().for_each(|t| t.snap(0.0));
    }

    /// 여기서 연 메뉴가 닫힘, `back`이면 이 창이 다시 앞으로 옴
    pub fn menu_closed(&mut self, back: bool) {
        self.active = back;
        self.wake();
    }

    pub fn set_picking(&mut self, on: bool) {
        if PICKING.replace(on) != on {
            if !on && !self.active {
                self.dim_frame();
            }
            self.wake();
        }
    }

    /// 그림자와 테두리를 뒤에 있는 창 모습으로
    fn dim_frame(&self) {
        unsafe { DefWindowProcW(self.hwnd, WM_NCACTIVATE, WPARAM(0), LPARAM(0)) };
    }

    /// 메뉴 칸을 누름, 접은 메뉴의 톱니는 하위 칸을 고르는 판을 여닫음
    fn press_page(&mut self, page: Page) {
        if page == Page::Settings && self.look.folded {
            self.choosing = !self.choosing;
        } else {
            self.go(page, self.group);
        }
    }

    fn go(&mut self, page: Page, group: usize) {
        self.choosing = false;
        let from = (self.page, self.group);
        if from != (page, group) {
            self.trail.0.push(from);
            self.trail.1.clear();
            self.turn(page, group);
        }
    }

    /// 위아래 키로 옮길 옆 칸, 하위 칸은 설정 자리에서 차례대로 이어짐
    fn beside(&self, down: bool) -> Option<Hit> {
        let at = self.page as usize + if self.page == Page::Settings { self.group } else { 0 };
        let next = at.checked_add_signed(if down { 1 } else { -1 })?;
        match next.checked_sub(Page::Settings as usize) {
            Some(group) => (group < GROUPS.len()).then_some(Hit::Group(group)),
            None => Some(Hit::Page(PAGES[next].0)),
        }
    }

    /// 뒤로 (`back`) 가거나 다시 앞으로 감
    fn retrace(&mut self, back: bool) {
        let (behind, ahead) = &mut self.trail;
        let (from, to) = if back { (behind, ahead) } else { (ahead, behind) };
        if let Some((page, group)) = from.pop() {
            to.push((self.page, self.group));
            self.turn(page, if page == Page::Settings { group } else { self.group });
        }
    }

    fn turn(&mut self, page: Page, group: usize) {
        self.wake();
        self.end_search();
        self.release();
        self.pick_all(false);
        // 톱니에서 뜬 판은 왼쪽 메뉴에 딸린 거라 바뀐 화면 위에서 마저 사라짐
        let chooser = self.chooser;
        self.reset_menus();
        self.chooser = chooser;
        (self.page, self.group) = (page, group);
        self.nav.target = page as usize as f32;
        // 안 보이던 선은 고른 칸에서 바로 나타남
        if self.groups_shown() == 0.0 {
            self.line.snap(group as f32);
        } else {
            self.line.target = group as f32;
        }
        self.swap.reset();
        // 키로 옮기면 멈춘 커서 밑에 하위 칸이 생기거나 없어짐
        if let Some(at) = self.cursor {
            self.point(at);
        }
    }

    /// 검색바에 입력을 시작하거나 끝냄
    fn focus(&mut self, on: bool) {
        self.typing = on;
        // 열린 메뉴가 찾은 결과를 가림
        if on {
            self.close_menus(None);
        }
        self.caret_t0 = Instant::now();
        self.wake();
        unsafe {
            if on {
                SetTimer(Some(self.hwnd), popup::TIMER_CARET, popup::CARET_BLINK_MS, None);
            } else {
                let _ = KillTimer(Some(self.hwnd), popup::TIMER_CARET);
            }
        }
    }

    /// 글이 바뀜, 목록은 검색창처럼 입력이 멈춘 뒤에 바뀜
    fn typed(&mut self) {
        self.focus(true);
        self.search.queue(self.hwnd);
    }

    /// 찾던 글을 지우고 입력을 끝냄, 목록은 다음 `refresh`에서 다시 채움
    fn end_search(&mut self) {
        // 누른 채로 끝내면 마우스를 움직일 때 다시 입력 중이 됨
        if self.down == Some(Hit::Search) {
            self.release();
        }
        let _ = unsafe { KillTimer(Some(self.hwnd), popup::TIMER_SEARCH) };
        self.search.finish(self.hwnd);
        self.search.edit.clear();
        self.refind |= self.search.commit();
        self.text_scroll.set(0.0);
        self.focus(false);
    }

    /// 검색바 편집 키, 처리했으면 참, 입력 중이 아니면 붙여넣기만 받음
    fn edit_key(&mut self, key: VIRTUAL_KEY) -> bool {
        let paste = key == VK_V && unsafe { GetKeyState(VK_CONTROL.0 as i32) } < 0;
        if !self.typing && !paste {
            return false;
        }
        let Some((typed, edited)) = self.search.key(self.hwnd, key) else { return false };
        if typed {
            self.typed();
        } else {
            self.focus(true);
        }
        // 키로 다 지웠으면 기다리지 않고 바로 다 보임
        if edited && self.search.text().is_empty() {
            unsafe { SetTimer(Some(self.hwnd), popup::TIMER_SEARCH, 0, None) };
        }
        true
    }

    /// 누른 자리에 가장 가까운 글자 사이로 캐럿을 옮김, `extend`면 선택을 넓힘
    fn place_caret(&mut self, x: f32, extend: bool) {
        let Some(res) = &self.res else { return };
        let p = Paint { g: &res.gfx, f: &res.fonts, s: self.scale };
        let at = p.input_index(&self.search.text(), x - self.field_text().0 + self.text_scroll.get());
        self.search.edit.move_to(at, extend);
        self.focus(true);
    }

    // ---------------------------------------------------------------- 자리

    fn px(&self, v: f32) -> f32 {
        (v * self.scale).round()
    }

    /// 왼쪽 메뉴 오른쪽 끝, 접고 펴는 동안 내용도 따라감
    fn menu_w(&self) -> f32 {
        self.px(RAIL_W + (MENU_W - RAIL_W) * self.menu.value)
    }

    fn nav_rect(&self, at: f32) -> D2D_RECT_F {
        let (pad, h) = (self.px(lay::PAD), self.px(CELL));
        // 제목 줄 선과의 틈도 목록 첫 줄처럼 8
        let top = self.px(BAR_H + lay::PAD) + (at * (h + self.px(CELL_GAP))).round();
        rect(pad, top, self.menu_w() - pad, top + h)
    }

    /// 하위 칸을 고르는 판이 조금이라도 보이면 그 자리, 첫 줄이 톱니와 같은 높이
    fn chooser_rect(&self) -> Option<D2D_RECT_F> {
        if self.chooser.done() && self.chooser.target() == 0.0 {
            return None;
        }
        let (left, top) = (self.menu_w() + self.px(filter::GAP), self.nav_rect(Page::Settings as usize as f32).top - self.px(filter::EDGE));
        Some(rect(left, top, left + self.px(filter::MENU_W), top + self.px(filter::EDGE + filter::STEP * GROUPS.len() as f32)))
    }

    fn account_rect(&self) -> D2D_RECT_F {
        let (pad, bottom) = (self.px(lay::PAD), self.px(H - lay::PAD));
        rect(pad, bottom - self.px(CELL), self.menu_w() - pad, bottom)
    }

    /// 제목 줄 버튼과 아이콘 크기, 자리
    fn bar_buttons(&self) -> [(Hit, Icon, f32, D2D_RECT_F); 5] {
        let at = |i: f32| {
            let x = lay::PAD + (CELL + CELL_GAP) * i;
            rect(self.px(x), self.px(lay::PAD), self.px(x + CELL), self.px(lay::PAD + CELL))
        };
        let window = |i: f32| rect(self.px(W - WINDOW_BTN_W * i), 0.0, self.px(W - WINDOW_BTN_W * (i - 1.0)), self.px(BAR_H));
        [
            (Hit::Fold, Icon::Sidebar, CELL_ICON, at(0.0)),
            (Hit::Back, Icon::Back, CELL_ICON, at(1.0)),
            (Hit::Forward, Icon::Forward, CELL_ICON, at(2.0)),
            (Hit::Minimize, Icon::Minimize, 14.0, window(2.0)),
            (Hit::Close, Icon::Close, 16.0, window(1.0)),
        ]
    }

    fn field(&self) -> D2D_RECT_F {
        let r = self.wide_field();
        rect(r.left, r.top, r.right - self.picks.cut(self.scale), r.bottom)
    }

    /// 선택 막대까지 덮는 검색바 자리
    fn wide_field(&self) -> D2D_RECT_F {
        let r = self.full_field();
        rect(r.left, r.top, r.right - self.filter.beads.bar_cut(self.scale), r.bottom)
    }

    /// 필터 버튼까지 덮는 검색바 자리
    fn full_field(&self) -> D2D_RECT_F {
        let bottom = self.px(H - lay::INSET);
        rect(self.menu_w() + self.px(lay::INSET), bottom - self.px(FIELD_H), self.px(W - lay::INSET), bottom)
    }

    /// 검색바 글 자리의 왼쪽과 폭, 아이콘 가운데는 둥근 끝의 중심이고 글은 곡 제목과 같은 세로선
    fn field_text(&self) -> (f32, f32) {
        let r = self.field();
        let x = r.left + self.px((FIELD_H + CELL_ICON) / 2.0 + 13.0);
        (x, r.right - self.px(FIELD_H / 2.0) - x)
    }

    fn searchable(&self) -> bool {
        self.page == Page::Recent
    }

    /// 마이페이지 줄의 버튼, 토큰을 복사하는 곳이라 연결 줄보다 위
    fn my_page_button(&self) -> D2D_RECT_F {
        let (right, top) = (self.px(W - lay::INSET), self.px(Self::line_top(0) + 2.0));
        rect(right - self.px(lay::BUTTON_W), top, right, top + self.px(lay::BUTTON_H))
    }

    /// 그 아래 연결 줄, 성과 등록 창의 연결 시트 그대로
    fn sheet(&self) -> D2D_RECT_F {
        let top = BAR_H + lay::LINE_H;
        rect(self.menu_w(), self.px(top), self.px(W), self.px(top + link::HEIGHT))
    }

    /// 화면의 `i`번째 줄 위쪽 (DIP)
    fn line_top(i: usize) -> f32 {
        BAR_H + lay::INSET + lay::ROW_H * i as f32
    }

    /// 설정 줄 `i`의 위쪽 (DIP), 고른 하위 칸의 첫 줄부터 셈
    fn switch_top(&self, i: usize) -> f32 {
        Self::line_top(i.saturating_sub(self.switches().start))
    }

    fn switch_rect(&self, i: usize) -> D2D_RECT_F {
        let (right, cy) = (self.px(W - lay::INSET), self.px(self.switch_top(i) + 2.0 + lay::BUTTON_H / 2.0));
        rect(right - self.px(lay::TOGGLE_W), cy - self.px(lay::TOGGLE_H / 2.0), right, cy + self.px(lay::TOGGLE_H / 2.0))
    }

    fn info_rect(&self, i: usize) -> Option<D2D_RECT_F> {
        SWITCHES[i].tip()?;
        let res = self.res.as_ref()?;
        let p = Paint { g: &res.gfx, f: &res.fonts, s: self.scale };
        Some(p.info_rect(SWITCHES[i].name(), self.menu_w() + p.px(lay::INSET), (p.px(self.switch_top(i) - 2.0), p.px(20.0))))
    }

    /// 바로 위 줄의 종류 버튼과 같은 모양
    fn folder_button(&self) -> Option<D2D_RECT_F> {
        let res = self.res.as_ref()?;
        let p = Paint { g: &res.gfx, f: &res.fonts, s: self.scale };
        Some(kind_menu::beside(self.switch_rect(SHOTS), p.measure(FOLDER, &p.f.item).ceil() + p.px(lay::PAD) * 2.0, self.scale))
    }

    /// 지금 화면에 있는 설정 줄
    fn switches(&self) -> Range<usize> {
        if self.page == Page::Settings { GROUPS[self.group].1.clone() } else { 0..0 }
    }

    fn hit(&self, at: (f32, f32)) -> Option<Hit> {
        let inside = |r: D2D_RECT_F| side::inside(&r, at);
        if let Some(b) = self.bar_buttons().into_iter().find(|b| inside(b.3)) {
            return Some(b.0);
        }
        // 칸 사이 틈도 가까운 칸으로 침, 오갈 때 호버가 끊기지 않음
        let half = self.px(CELL_GAP) / 2.0;
        let cells = if self.page == Page::Settings && !self.look.folded { CELLS } else { PAGES.len() };
        if let Some(i) = (0..cells).find(|&i| {
            let r = self.nav_rect(i as f32);
            inside(rect(r.left, r.top - half, r.right, r.bottom + half))
        }) {
            return Some(PAGES.get(i).map_or_else(|| Hit::Group(i - PAGES.len()), |page| Hit::Page(page.0)));
        }
        if !self.look.folded && inside(self.account_rect()) {
            return Some(Hit::Account);
        }
        // 아직 옛 화면이 더 진하게 보이는 동안엔 안 보이는 새 버튼을 누르게 하지 않음
        if !self.swap.fresh() {
            return None;
        }
        if let Some(menu) = self.chooser_rect().filter(|&r| inside(r)) {
            return Some(if self.choosing { Hit::Group(filter::row_at(menu, at.1, GROUPS.len(), self.scale)) } else { Hit::Chooser });
        }
        if self.searchable() {
            if let Some(part) = self.filter.hit(at, self.full_field(), self.scale) {
                return Some(Hit::Filter(part));
            }
            // 덜 갈라져서 겹친 데는 검색바가 먼저
            if inside(self.field()) {
                return Some(Hit::Search);
            }
            if let Some(part) = self.picks.hit(at, self.wide_field(), self.scale) {
                return Some(Hit::Picks(part));
            }
            if self.list.scroll.over(at) {
                return Some(Hit::Scroll);
            }
        }
        if self.switches().contains(&AUTO) && self.look.switches[AUTO].1 == Some(true) {
            if let Some(part) = self.kinds.hit(at, self.switch_rect(AUTO), self.scale) {
                return Some(Hit::Kinds(part));
            }
        }
        if self.switches().contains(&SHOTS) && self.folder_button().is_some_and(inside) {
            return Some(Hit::Folder);
        }
        if let Some(i) = self.switches().find(|&i| self.info_rect(i).is_some_and(|r| inside(popup::info_zone(r, self.scale)))) {
            return Some(Hit::Info(i));
        }
        if let Some(i) = self.switches().find(|&i| self.look.switches[i].1.is_some() && inside(popup::toggle_zone(self.switch_rect(i), self.scale))) {
            return Some(Hit::Switch(i));
        }
        if self.page != Page::Link {
            return None;
        }
        if inside(self.my_page_button()) {
            return Some(Hit::MyPage);
        }
        self.look.link.hit(&self.sheet(), self.scale, at).map(Hit::Link)
    }

    fn point(&mut self, at: (f32, f32)) {
        self.cursor = Some(at);
        let hover = self.hit(at);
        if self.hover != hover {
            self.wake();
            self.hover = hover;
            let shape = if hover == Some(Hit::Search) { IDC_IBEAM } else { IDC_ARROW };
            unsafe { SetCursor(LoadCursorW(None, shape).ok()) };
        }
    }

    fn follow(&mut self, at: (f32, f32)) {
        self.point(at);
        if self.searchable() {
            let part = if let Some(Hit::Filter(part)) = self.hover { Some(part) } else { None };
            self.filter.track(at, part, self.full_field(), self.scale);
            if self.filter.moving() {
                self.wake();
            }
        }
    }

    /// 목록을 끝까지 내린 자리, 마지막 줄이 떠 있는 바 위까지 올라옴
    fn scroll_end(&self) -> f32 {
        self.list.scroll_max(self.px(lay::ROW_H), ROWS)
    }

    /// 맨 위로 올렸을 때 첫 줄 자리
    fn list_top(&self) -> f32 {
        self.px(BAR_H + lay::PAD)
    }

    fn span(&self) -> Option<Span> {
        let (top, row_h) = (self.list_top(), self.px(lay::ROW_H));
        let area = rect(self.menu_w(), top, self.px(W), top + row_h * ROWS as f32);
        self.searchable().then(|| Span::new(area, self.list.full(row_h), self.scale))
    }

    fn scroll_by(&mut self, delta: i32) -> bool {
        self.wake();
        self.list.wheel_by(delta, self.px(lay::ROW_H), self.scroll_end())
    }

    // ---------------------------------------------------------------- 줄 고르기

    /// 고른 줄의 번호
    fn picked(&self) -> impl Iterator<Item = usize> + '_ {
        self.list.items.iter().filter(|it| it.picked && it.live()).map(|it| it.id)
    }

    fn has_picks(&self) -> bool {
        self.picked().next().is_some()
    }

    /// 지금 보이는 날과 찾은 결과를 모두 고르거나 뺌
    fn pick_all(&mut self, on: bool) {
        self.list.items.iter_mut().filter(|it| it.live()).for_each(|it| it.picked = on);
        self.wake();
    }

    /// 누른 줄을 뒤집고 뗄 때까지 지나가는 줄도 같은 쪽으로
    fn begin_swipe(&mut self, at: (f32, f32)) {
        let (top, row_h) = (self.list_top(), self.px(lay::ROW_H));
        // 바 위아래 틈에도 줄이 비치는데 거기서 누르면 가려진 줄이 골라짐
        let seen = self.searchable() && side::inside(&rect(self.menu_w(), top, self.px(W), top + row_h * ROWS as f32), at);
        if !seen || !self.swap.fresh() || self.hit(at).is_some() {
            return;
        }
        let Some(i) = self.list.at(top - self.list.scroll.value, row_h, at.1) else { return };
        self.close_menus(None);
        let mut swipe = Swipe::new(self.list.items[i].id, !self.list.items[i].picked);
        swipe.down = Some(at.1);
        self.swipe = Some(swipe);
        unsafe { SetCapture(self.hwnd) };
        self.swipe_to(i);
        self.list.stop((top, at.1), row_h, self.scroll_end());
    }

    fn swipe_to(&mut self, i: usize) {
        let (Some(swipe), to) = (&mut self.swipe, self.list.items[i].id) else { return };
        let rows = self.list.items.iter_mut().filter(|it| it.live()).map(|it| (it.id, &mut it.picked));
        if swipe.reach(to, rows, |picked, on| *picked = on) {
            self.wake();
        }
    }

    /// 쓸다가 닿은 높이, 목록 밖이면 보이는 끝 줄이고 굴리는 중이면 멈췄을 때 커서 아래 오는 줄까지
    fn swipe_at(&mut self, y: f32) {
        let (top, row_h) = (self.list_top(), self.px(lay::ROW_H));
        let y = y.clamp(top, top + row_h * ROWS as f32 - 1.0);
        if let Some(i) = self.list.nearest(top - self.list.scroll.target, row_h, y) {
            self.swipe_to(i);
        }
    }

    // ---------------------------------------------------------------- 그리기

    fn paint(&mut self) {
        let now = Instant::now();
        // 막대가 사라질 때가 지나면 `wake`가 쉰 시간을 못 빼서, 오래 쉬었으면 한 프레임으로 침
        let dt = Some((now - self.last).as_secs_f32()).filter(|&dt| dt < 0.1).unwrap_or(1.0 / gfx::TOAST_MAX_FPS as f32);
        self.last = now;
        // 가만히 있는 커서 밑으로 메뉴가 오거나, 왼쪽 메뉴를 접어 내용이 밀려날 수 있음, 이번에 멈춰도 멈춘 자리로 다시 봄
        let moving = self.searchable() && (self.filter.moving() || self.picks.moving()) || self.kinds.moving()
            || matches!(self.hover, Some(Hit::Group(_) | Hit::Chooser)) || !self.menu.settled_to(1e-3);
        self.list.scroll.lay(self.span(), self.hover == Some(Hit::Scroll));
        self.list.step(dt);
        for spring in [&mut self.nav, &mut self.menu, &mut self.line] {
            spring.step(dt);
        }
        filter::fade(&mut self.groups, self.page == Page::Settings);
        filter::fade(&mut self.chooser, self.choosing);
        // 다 나타나거나 사라진 모습까지 그림, 커서를 다시 본 뒤에 재면 그 사이 끝나서 옛 호버가 남을 수 있음
        let fading = !self.groups.done() || !self.chooser.done();
        self.kinds.step();
        if self.searchable() {
            let picked = self.picked().count();
            self.picks.step(dt, picked, picked == self.list.rows(), self.scale);
            self.filter.beads.nudge.target = self.picks.push(self.scale);
            self.filter.step(dt, self.scale);
        }
        if let Some(at) = self.cursor.filter(|_| moving && self.down.is_none() && self.swipe.is_none()) {
            if self.hit(at) != self.hover {
                self.follow(at);
            }
        }
        self.pass(dt);
        self.frame += 1;
        self.live.get_mut().all().for_each(|t| t.step(dt));
        for i in 0..self.inks.len() {
            // 느리게 출발해서 지나가는 칸은 거의 안 밝아짐, 바로 바꾸면 위아래로 오갈 때 깜빡여 보임
            self.inks[i].go(self.ink(i), popup::QUICK_SECS, Ease::STANDARD);
        }
        for i in 0..self.tips.len() {
            filter::fade(&mut self.tips[i], self.page == Page::Settings && self.hover == Some(Hit::Info(i)));
        }
        self.dirty = fading;
        let fresh = self.res.is_none();
        if let Err(e) = self.draw() {
            eprintln!("client: {e:?}");
            // 장치부터 새로 만들어 다시 그림, 새 장치로도 안 되면 그만둠
            self.drop_res();
            self.dirty = !fresh;
        }
    }

    fn draw(&mut self) -> Result<()> {
        let s = self.scale;
        if self.res.as_ref().is_none_or(|r| r.scale != s) {
            let old = self.res.take();
            self.drop_res();
            let (w, h) = ((W * s).round() as u32, (H * s).round() as u32);
            let (gfx, jackets, tiers) = match old {
                Some(mut r) => {
                    r.gfx.resize(w, h)?;
                    (r.gfx, r.jackets, r.tiers)
                }
                None => (Gfx::new(self.hwnd, w, h, gfx::TOAST_MAX_FPS, None)?, HashMap::new(), HashMap::new()),
            };
            let (fonts, badges) = (Fonts::new(&gfx, s)?.with_small_input(), popup::badge_bitmaps(&gfx, lay::RATE_BADGE, s));
            self.res = Some(Res { gfx, fonts, badges, jackets, tiers, scale: s });
        }
        let area = self.list_rect();
        if let Some(res) = &mut self.res {
            let songs: Vec<_> = visible(&self.list, area, s).map(|b| self.list.items[b.index].look.song).collect();
            if res.jackets.len() > ROWS * 8 {
                res.jackets.retain(|id, _| songs.contains(id));
            }
            for song in songs {
                res.jackets.entry(song).or_insert_with(|| popup::load_jacket(&res.gfx, &self.jacket_dir, song));
            }
            for art in visible(&self.list, area, s).filter_map(|b| self.list.items[b.index].look.art()) {
                res.tiers.entry(art).or_insert_with(|| tier::load(&res.gfx, art));
            }
        }
        let Some(res) = &self.res else { return Ok(()) };
        self.judged.set(false);
        self.turning.set(false);
        let p = Paint { g: &res.gfx, f: &res.fonts, s };
        self.picks.lay(&p)?;
        let (bar, picks) = (self.field(), self.picks.shape(self.wide_field(), s));
        let blob = if self.searchable() { Some(self.filter.beads.geometry_with(p.g, bar, picks, s)?.cast()?) } else { None };
        let (g, dc) = (p.g, &p.g.dc);
        unsafe {
            // 번지며 바뀌는 글은 기록을 시작하기 전에 미리 그려 둠
            for t in self.live.borrow_mut().all() {
                t.prepare(g)?;
            }
            let (page, parts) = {
                let _home = Retarget(dc, dc.GetTarget()?);
                // 기록하는 중엔 또 기록할 수 없어서 줄부터 따로
                let rows = match blob {
                    Some(blob) => Some(self.layers(&p, res, blob)?),
                    None => None,
                };
                let kinds = record_panel(&p, self.kinds.panel(self.switch_rect(AUTO), s), || self.kinds.draw(&p, self.over_kinds()))?;
                let chooser = record_panel(&p, self.chooser_rect().map(|r| (r, self.chooser.value())), || self.draw_chooser(&p))?;
                let list = popup::record(dc, || {
                    self.draw_page(&p, rows.as_ref())?;
                    [kinds, chooser].iter().flatten().for_each(|panel| show_panel(&p, panel));
                    Ok(())
                })?;
                self.swap.compose(g, list)?
            };
            self.swap.last = parts;
            self.swap.retire();
            let d = gfx::Drawing::begin(dc, &windows_numerics::Matrix3x2::identity());
            dc.Clear(Some(&TINT));
            // 제목 줄과 메뉴가 한 판, 내용은 그보다 어둡게 들어감
            let (bar, frame) = (self.px(BAR_H), g.brush(white(FILL_FRAME))?);
            dc.FillRectangle(&rect(0.0, 0.0, g.size.0, bar), &frame);
            dc.FillRectangle(&rect(0.0, bar, self.menu_w(), g.size.1), &frame);
            dc.FillRectangle(&rect(0.0, bar - self.px(1.0), g.size.0, bar), &g.brush(white(FILL_HOVER))?);
            self.draw_menu(&p)?;
            dc.DrawImage(&page, None, None, D2D1_INTERPOLATION_MODE_LINEAR, D2D1_COMPOSITE_MODE_SOURCE_OVER);
            self.draw_bar(&p)?;
            d.end()?;
            g.present()
        }
    }

    /// 메뉴 칸 `i`나 그다음 계정 칸이 향하는 밝기
    fn ink(&self, i: usize) -> f32 {
        let on = match PAGES.get(i) {
            Some(&(page, ..)) => self.page == page || self.lit(Hit::Page(page)) || page == Page::Settings && self.choosing,
            None if i == CELLS => PICKING.get() || self.lit(Hit::Account),
            None => {
                let group = i - PAGES.len();
                // 접으면 글이 안 보여서 마우스를 올려도 다시 그릴 게 없음
                self.page == Page::Settings && self.group == group || !self.look.folded && self.lit(Hit::Group(group))
            }
        };
        on as u8 as f32
    }

    fn lit(&self, hit: Hit) -> bool {
        self.hover == Some(hit) && self.down.is_none_or(|d| d == hit)
    }

    fn draw_menu(&self, p: &Paint) -> Result<()> {
        let g = p.g;
        let (x, right) = (p.px(MENU_X), p.px(MENU_W - lay::INSET));
        // 접히는 동안 글은 줄바꿈이나 말줄임 없이 메뉴 끝에서 잘리며 흐려짐
        let open = alpha_step(self.menu.value);
        let faded = |c| with_alpha(c, open);
        unsafe { g.dc.PushAxisAlignedClip(&rect(0.0, 0.0, self.menu_w(), g.size.1), D2D1_ANTIALIAS_MODE_ALIASED) };
        let drawn = self.draw_nav(p, (x, right), faded);
        unsafe { g.dc.PopAxisAlignedClip() };
        drawn
    }

    fn draw_nav(&self, p: &Paint, (x, right): (f32, f32), faded: impl Fn(D2D1_COLOR_F) -> D2D1_COLOR_F) -> Result<()> {
        let (g, f) = (p.g, p.f);
        unsafe { g.dc.FillRoundedRectangle(&rounded(self.nav_rect(self.nav.value), p.px(lay::BUTTON_R)), &g.brush(white(FILL_SELECTED))?) };
        for (i, (_, icon, name)) in PAGES.into_iter().enumerate() {
            let r = self.nav_rect(i as f32);
            // 칸 사이가 좁아 호버에도 판을 깔면 고른 칸과 한 덩어리로 보임
            let ink = self.cell_ink(i);
            let size = p.px(CELL_ICON);
            g.fill_icon(icon, x + size / 2.0, (r.top + r.bottom) / 2.0, size, &g.brush(ink)?)?;
            let (left, band) = (x + size + p.px(lay::PAD), (r.top, r.bottom - r.top));
            p.text_line(name, &f.item, band, &g.brush(faded(ink))?, (left, right))?;
            if i == Page::Recent as usize {
                self.draw_day(p, band, &g.brush(faded(SUB))?, (left + p.measure(name, &f.item), right))?;
            }
        }
        self.draw_groups(p, (x, right))?;
        // 계정 칸, 다른 칸과 떨어져 있어 호버에 판을 깖
        let r = self.account_rect();
        // 제목 줄 아래와 같은 선, 칸 위아래가 똑같이 비어 제목 줄과 높이가 같음
        let y = r.top - p.px(lay::PAD);
        unsafe { g.dc.FillRectangle(&rect(0.0, y - p.px(1.0), self.menu_w(), y), &g.brush(faded(white(FILL_HOVER)))?) };
        let lit = alpha_step(self.inks[CELLS].value());
        unsafe { g.dc.FillRoundedRectangle(&rounded(r, p.px(lay::BUTTON_R)), &g.brush(faded(white(FILL_HOVER * lit)))?) };
        let (x, right, cy) = (r.left + p.px(ACCOUNT_INSET), p.px(MENU_W) - p.px(lay::PAD) - p.px(ACCOUNT_INSET), (r.top + r.bottom) / 2.0);
        // 아이콘 양옆 빈칸을 뺌
        g.fill_icon(Icon::UpDown, right - p.px(3.0), cy, p.px(14.0), &g.brush(faded(white(FAINT.a + (TEXT.a - FAINT.a) * lit)))?)?;
        let (name, ink) = if self.look.nickname.is_empty() { ("연동 전", SUB) } else { (self.look.nickname.as_str(), TEXT) };
        p.text_line(name, &f.item, (r.top, r.bottom - r.top), &g.brush(faded(ink))?, (x, right - p.px(14.0)))
    }

    fn cell_ink(&self, i: usize) -> D2D1_COLOR_F {
        D2D1_COLOR_F { a: SUB.a + (TEXT.a - SUB.a) * alpha_step(self.inks[i].value()), ..TEXT }
    }

    /// 메뉴를 접으면 하위 칸도 글과 같이 흐려짐
    fn groups_shown(&self) -> f32 {
        alpha_step(self.groups.value() * self.menu.value)
    }

    /// 설정의 하위 칸, 글은 메뉴 글과 같은 세로선이고 선은 아이콘 가운데 아래로 이어짐
    fn draw_groups(&self, p: &Paint, (x, right): (f32, f32)) -> Result<()> {
        let (g, open) = (p.g, self.groups_shown());
        if open == 0.0 {
            return Ok(());
        }
        let cell = |at: f32| self.nav_rect(PAGES.len() as f32 + at);
        let (size, w, lit) = (p.px(CELL_ICON), p.px(LINE_W), p.px(LINE_LIT));
        let left = (x + (size - w) / 2.0).round();
        let mark = |at: f32| cell(at).top + ((p.px(CELL) - lit) / 2.0).round();
        let bar = |top: f32, bottom: f32| rrect(left, top, left + w, bottom, w / 2.0);
        unsafe {
            g.dc.FillRoundedRectangle(&bar(mark(0.0), mark(GROUPS.len() as f32 - 1.0) + lit), &g.brush(white(FILL_HOVER * open))?);
            let at = mark(self.line.value);
            g.dc.FillRoundedRectangle(&bar(at, at + lit), &g.brush(with_alpha(TEXT, open))?);
        }
        for (i, (name, _)) in GROUPS.iter().enumerate() {
            let (r, ink) = (cell(i as f32), self.cell_ink(PAGES.len() + i));
            p.text_line(name, &p.f.item, (r.top, r.bottom - r.top), &g.brush(with_alpha(ink, open))?, (x + size + p.px(lay::PAD), right))?;
        }
        Ok(())
    }

    /// 판 왼쪽 위가 (0, 0)
    fn draw_chooser(&self, p: &Paint) -> Result<()> {
        for (i, (name, _)) in GROUPS.iter().enumerate() {
            let on = self.page == Page::Settings && self.group == i;
            filter::draw_choice(p, filter::row_rect(filter::EDGE + filter::STEP * i as f32, filter::MENU_W, p.s), name, on, self.lit(Hit::Group(i)))?;
        }
        Ok(())
    }

    /// 달력에서 고른 날을 화면 이름 옆에 작게, 오늘이면 안 씀, 같은 띠 가운데라 이름과 높이 가운데가 맞음
    fn draw_day(&self, p: &Paint, band: (f32, f32), b: &ID2D1SolidColorBrush, (left, right): (f32, f32)) -> Result<()> {
        let Some(day) = self.filter.filter.day else { return Ok(()) };
        p.text_line(&day::short(day, self.filter.today), &p.f.small, band, b, (left + p.px(lay::CHIP_GAP), right))
    }

    /// 제목 줄 버튼, 뒤에 있는 창도 마우스를 올린 버튼은 또렷하게
    fn draw_bar(&self, p: &Paint) -> Result<()> {
        let g = p.g;
        for (hit, icon, size, r) in self.bar_buttons() {
            let usable = match hit {
                Hit::Back => !self.trail.0.is_empty(),
                Hit::Forward => !self.trail.1.is_empty(),
                _ => true,
            };
            let lit = usable && self.lit(hit);
            if lit {
                let (radius, fill) = match hit {
                    Hit::Close => (0.0, CLOSE_LIT),
                    Hit::Minimize => (0.0, white(FILL_HOVER)),
                    _ => (p.px(lay::BUTTON_R), white(FILL_HOVER)),
                };
                unsafe { g.dc.FillRoundedRectangle(&rounded(r, radius), &g.brush(fill)?) };
            }
            let ink = if lit { TEXT } else if usable && self.active { SUB } else { DISABLED };
            g.fill_icon(icon, (r.left + r.right) / 2.0, (r.top + r.bottom) / 2.0, p.px(size), &g.brush(ink)?)?;
        }
        Ok(())
    }

    unsafe fn layers(&self, p: &Paint, res: &Res, blob: ID2D1Geometry) -> Result<Layers> {
        let (dc, over) = (&p.g.dc, self.over());
        let rows = popup::record(dc, || self.draw_rows(p, res))?.cast()?;
        let bar = self.full_field();
        let live = &mut *self.live.borrow_mut();
        let picks = if self.picks.alpha() > 0.0 {
            let content = popup::record(dc, || self.picks.draw(p, self.wide_field(), self.over_picks(), (&mut live.picked, self.frame)))?.cast()?;
            Some((content, self.picks.alpha()))
        } else {
            None
        };
        let menu = record_panel(p, self.filter.menu(bar, p.s), || self.filter.draw_menu(p, over, (&mut live.count, self.frame)))?;
        let [modes, dates] = Flyout::ALL.map(|f| record_panel(p, self.filter.beside(f, bar, p.s), || self.filter.draw_beside(f, p, over)));
        let icon = self.filter.beads.record_swap(p.g, 0, &self.filter.icon, over == Some(Part::Button) || self.filter.open, p.s)?;
        Ok(Layers { rows, blob, icon, picks, panels: [menu, modes?, dates?] })
    }

    fn over(&self) -> Option<Part> {
        match self.hover {
            Some(hit @ Hit::Filter(part)) if self.lit(hit) => Some(part),
            _ => None,
        }
    }

    fn over_picks(&self) -> Option<pick_bar::Part> {
        match self.hover {
            Some(hit @ Hit::Picks(part)) if self.lit(hit) => Some(part),
            _ => None,
        }
    }

    fn over_kinds(&self) -> Option<kind_menu::Part> {
        match self.hover {
            Some(hit @ Hit::Kinds(part)) if self.lit(hit) => Some(part),
            _ => None,
        }
    }

    /// 검색바와 녹아 붙은 선택 막대와 필터 버튼
    /// 바와 버튼이 한 모양이라 바에 호버 밝기를 넣으면 버튼까지 같이 깜빡임, 곡 검색 바처럼 안 넣음
    fn draw_field(&self, p: &Paint, l: &Layers) -> Result<()> {
        let (g, dc, r, area) = (p.g, &p.g.dc, self.field(), self.full_field());
        let half = (r.bottom - r.top) / 2.0;
        // 튀거나 밀려난 버튼은 자리 밖으로 조금 나감
        let out = p.px(lay::INSET);
        let area = rect(area.left, area.top - out, area.right + out, area.bottom + out);
        unsafe {
            // 흐린 그림은 빈 데가 투명해서 먼저 덮지 않으면 뒤 글이 또렷하게 겹침
            dc.FillGeometry(&l.blob, &g.brush(TINT)?, None);
            dc.PushLayer(&D2D1_LAYER_PARAMETERS1 { contentBounds: area, ..gfx::layer(1.0, Some(&l.blob)) }, None);
            dc.DrawImage(&gfx::blurred(dc, &l.rows, FIELD_BLUR * p.s)?.GetOutput()?, None, None, D2D1_INTERPOLATION_MODE_LINEAR, D2D1_COMPOSITE_MODE_SOURCE_OVER);
            dc.PopLayer();
            gfx::draw_blob(g, &l.blob, (r.top, r.bottom), 1.0)?;
            dc.FillGeometry(&l.blob, &g.brush(white(FILL_TRACK))?, None);
        }
        let icon = (!self.filter.icon.moving()).then(|| self.filter.icon.icon());
        if self.filter.beads.draw(g, 0, icon, (self.over() == Some(Part::Button), self.filter.open), p.s)? {
            l.icon.iter().for_each(|image| unsafe { dc.DrawImage(image, None, None, D2D1_INTERPOLATION_MODE_LINEAR, D2D1_COMPOSITE_MODE_SOURCE_OVER) });
        }
        g.fill_icon(Icon::Search, r.left + half, r.top + half, p.px(CELL_ICON), &g.brush(SUB)?)?;
        let caret = self.typing && self.active && popup::caret_on(self.caret_t0, Instant::now());
        let fit = |caret_x, end, room| popup::fit_scroll(self.text_scroll.get(), caret_x, end, room);
        let moved = p.draw_input(r, self.field_text(), side::SEARCH_HINT, (&self.search.edit, &self.search.preedit), caret, fit)?;
        self.text_scroll.set(moved);
        l.picks.iter().chain(l.panels.iter().flatten()).for_each(|panel| show_panel(p, panel));
        Ok(())
    }

    /// 제목과 내용, `recent`는 최근 등록 화면에서 먼저 기록한 그림
    fn draw_page(&self, p: &Paint, recent: Option<&Layers>) -> Result<()> {
        let (g, f) = (p.g, p.f);
        let x = self.menu_w() + p.px(lay::INSET);
        let text_b = g.brush(TEXT)?;
        let live = &mut *self.live.borrow_mut();
        // 펼친 메뉴엔 고른 이름이 보여서 제목은 메뉴 글이 사라지는 만큼만 나타남
        let shown = alpha_step(1.0 - self.menu.value);
        if shown > 0.0 {
            let title_x = p.px(TITLE_X + (MENU_W + lay::INSET - TITLE_X) * self.menu.value);
            let (name, band) = (PAGES[self.page as usize].2, (0.0, p.px(BAR_H)));
            p.text_line(name, &f.page, band, &g.brush(with_alpha(TEXT, shown))?, (title_x, p.px(W)))?;
            if self.page == Page::Recent {
                self.draw_day(p, band, &g.brush(with_alpha(SUB, shown))?, (title_x + p.measure(name, &f.page), p.px(W)))?;
            }
        }
        for i in self.switches() {
            let switch = SWITCHES[i];
            let (note, on) = self.look.switches[i];
            let r = self.switch_rect(i);
            let line = &mut live.switches[i];
            let top = self.switch_top(i);
            let span = (x, r.left - p.px(12.0));
            p.text_line(switch.name(), &f.item_bold, (p.px(top - 2.0), p.px(20.0)), &text_b, span)?;
            if let Some(r) = self.info_rect(i) {
                p.draw_info(r, self.hover == Some(Hit::Info(i)))?;
            }
            line.show(note, false, 0, self.frame);
            let pen = Pen { g, font: &f.sub, scale: p.s, tones: &[FAINT], width: span.1 - span.0, align: Align::Left };
            unsafe { line.draw(&pen, gfx::pt(x - BEARING, p.px(top + 20.0)))? };
            // 스크린샷은 보는 앞에서 잠기고 풀려서 자동 등록 토글 색과 같이 섞어 바꿈
            let usable = if switch == Switch::Screenshots { alpha_step(self.toggles[AUTO].values().1) } else { on.is_some() as u8 as f32 };
            let live = || popup::draw_toggle(g, r, self.toggles[i].values(), self.lit(Hit::Switch(i)), p.s);
            if usable == 1.0 {
                live()?;
            } else if usable == 0.0 {
                popup::draw_toggle_off(g, r, p.s)?;
            } else {
                unsafe {
                    let fade = |alpha| g.dc.PushLayer(&D2D1_LAYER_PARAMETERS1 { contentBounds: r, ..gfx::layer(alpha, None) }, None);
                    fade(1.0 - usable);
                    popup::draw_toggle_off(g, r, p.s)?;
                    g.dc.PopLayer();
                    fade(usable);
                    live()?;
                    g.dc.PopLayer();
                }
            }
            if i == AUTO {
                // 마우스를 올려 둔 채 연결이 끊기면 못 누르는데 강조만 남음
                let lit = self.look.switches[AUTO].1 == Some(true) && self.lit(Hit::Kinds(kind_menu::Part::Button));
                self.kinds.draw_button(p, r, self.look.kinds, lit, self.toggles[i].values().1)?;
            }
            // 찍어 둔 사진은 토글을 꺼도 남아서 늘 누를 수 있음
            if let Some(r) = (i == SHOTS).then(|| self.folder_button()).flatten() {
                let lit = self.lit(Hit::Folder);
                if lit {
                    filter::highlight(p, r, FILL_HOVER)?;
                }
                popup::draw_centered(g, &f.item, r, FOLDER, if lit { TEXT } else { SUB })?;
            }
        }
        for i in self.switches() {
            if let (Some(tip), Some(r)) = (SWITCHES[i].tip(), self.info_rect(i)) {
                // 첫 줄은 위에 띄우면 제목 줄을 덮음
                p.draw_tip(tip, r, i == self.switches().start, self.tips[i].value())?;
            }
        }
        if self.page == Page::Link {
            let (r, top) = (self.my_page_button(), Self::line_top(0));
            let span = (x, r.left - p.px(12.0));
            p.text_line("마이페이지", &f.item_bold, (p.px(top - 2.0), p.px(20.0)), &text_b, span)?;
            let l = g.layout("V-Archive 내 페이지로 이동", &f.sub, (span.1 - span.0).max(0.0), p.px(20.0))?;
            unsafe { g.dc.DrawTextLayout(gfx::pt(x - BEARING, p.px(top + 20.0)), &l, &g.brush(FAINT)?, D2D1_DRAW_TEXT_OPTIONS_NONE) };
            popup::draw_button(g, &f.item, r, "열기", self.lit(Hit::MyPage), p.s)?;
            self.look.link.draw(p, &self.sheet(), (&mut live.link, self.frame), |b| self.lit(Hit::Link(b)))?;
        }
        let Some(l) = recent else { return Ok(()) };
        // 줄은 떠 있는 검색바 뒤를 지나 창 아래 끝까지 이어짐, 끝을 흐리면 바 밑에서 끊겨 보임
        unsafe { popup::draw_scrolled(&g.dc, &l.rows, self.list_rect(), (p.px(lay::PAD), 0.0))? };
        self.list.scroll.draw(g)?;
        self.draw_field(p, l)
    }

    fn list_rect(&self) -> D2D_RECT_F {
        rect(self.menu_w(), self.px(BAR_H), self.px(W), self.px(H))
    }

    fn draw_rows(&self, p: &Paint, res: &Res) -> Result<()> {
        let (g, area) = (p.g, self.list_rect());
        if self.list.items.is_empty() {
            let empty = if let (why, None) = self.look.switches[AUTO] {
                why
            } else if self.filter.filter.active() || !self.search.text().is_empty() {
                popup::NO_MATCH
            } else if self.filter.marks.is_empty() {
                auto_record::NO_UPLOADS
            } else {
                "오늘 등록한 기록 없음"
            };
            popup::draw_centered(g, &p.f.item, area, empty, SUB)?;
        }
        // 이어서 고른 줄은 한 덩어리, 접히며 흐려지는 줄이 섞여도 남는 줄의 강조는 그대로
        let mut picks: Vec<(Band, f32)> = Vec::new();
        for b in visible(&self.list, area, p.s).filter(|b| self.list.items[b.index].picked) {
            let alpha = self.list.items[b.index].alpha();
            match picks.last_mut().filter(|(last, _)| last.index + 1 == b.index) {
                Some((last, most)) => (last.index, last.bottom, *most) = (b.index, b.bottom, most.max(alpha)),
                None => picks.push((b, alpha)),
            }
        }
        for (b, alpha) in picks {
            let r = rect(area.left + p.px(lay::PAD), b.top, area.right - p.px(lay::PAD), b.bottom);
            let fill = white(alpha_step(FILL_SELECTED * alpha));
            unsafe { g.dc.FillRoundedRectangle(&rounded(r, p.px(lay::PANEL_R - lay::PAD)), &g.brush(fill)?) };
        }
        for b in visible(&self.list, area, p.s) {
            let it = &self.list.items[b.index];
            let row = &it.look;
            let jacket = res.jackets.get(&row.song).and_then(Option::as_ref);
            self.judged.set(self.judged.get() || row.judge.is_some());
            // 재킷이 위 글과 같은 세로선에 오게 줄 강조 여백만큼 왼쪽에서 시작
            let look = (alpha_step(it.alpha()), self.band / LIT_SECS);
            let emblem = row.art().and_then(|art| res.tiers.get(&art)?.as_ref()).map(|sheet| (sheet, tier::frame(self.turn)));
            // 그림이 위아래로 가려졌으면 곡 줄이 보여도 안 돌림
            let seen = b.y > area.top && b.y - p.px(lay::ROW_H) < area.bottom;
            self.turning.set(self.turning.get() || seen && emblem.is_some());
            let (left, right) = (area.left + p.px(lay::PAD), area.right - p.px(lay::INSET));
            b.clipped(&g.dc, (area.left, area.right), || {
                side::draw_row(p, (jacket, res.badges.as_ref()), left, b.y, right, row, look)?;
                side::draw_feats(p, emblem, left, b.y, right, row, it.feats_alpha())
            })?;
        }
        Ok(())
    }
}

/// 줄을 만든 조건, 하나라도 달라지면 다시 만듦
#[derive(Clone, Copy, PartialEq, Default)]
struct Made {
    /// 등록 내역 차례 (`Jobs::serial`)
    serial: usize,
    member: Option<u64>,
    /// 검색 조건 차례 (`Popup::find_rev`)
    find_rev: u32,
    filter: Filter,
    today: i32,
}

/// 최근 등록 화면에서 먼저 기록해 두는 그림, `blob`은 바와 선택 막대와 필터 버튼이 녹아 붙은 모양
struct Layers {
    rows: ID2D1Image,
    blob: ID2D1Geometry,
    /// 바뀌는 중인 필터 버튼 아이콘
    icon: Vec<ID2D1Image>,
    /// 선택 막대의 내용
    picks: Option<Panel>,
    /// 필터 메뉴와 옆 판들, 뒤가 위에 뜸
    panels: [Option<Panel>; 1 + Flyout::ALL.len()],
}

/// 그림과 불투명도
type Panel = (ID2D1Image, f32);

/// 메뉴와 옆 판, 바탕까지 한 그림으로 만들어 통째로 흐려짐, `draw`는 판 왼쪽 위가 (0, 0)
unsafe fn record_panel(p: &Paint, shown: Option<(D2D_RECT_F, f32)>, draw: impl FnOnce() -> Result<()>) -> Result<Option<Panel>> {
    let Some((r, alpha)) = shown else { return Ok(None) };
    let image = popup::record(&p.g.dc, || {
        p.draw_over(r, filter::RADIUS)?;
        p.g.dc.SetTransform(&windows_numerics::Matrix3x2::translation(r.left, r.top));
        draw()
    })?;
    Ok(Some((image.cast()?, alpha)))
}

fn show_panel(p: &Paint, (image, alpha): &Panel) {
    let dc = &p.g.dc;
    unsafe {
        dc.PushLayer(&gfx::layer(*alpha, None), None);
        dc.DrawImage(image, None, None, D2D1_INTERPOLATION_MODE_LINEAR, D2D1_COMPOSITE_MODE_SOURCE_OVER);
        dc.PopLayer();
    }
}

fn visible(list: &List, area: D2D_RECT_F, s: f32) -> impl Iterator<Item = side::Band> + '_ {
    list.shown(area.top + (lay::PAD * s).round(), (lay::ROW_H * s).round(), (area.top, area.bottom))
}

/// 등록 기록 한 줄, 앞은 줄 번호
fn row(done: &auto_record::Done, songs: &HashMap<SongId, &Song>) -> (usize, side::Row, RowLook) {
    let state = done.failed.clone().map_or(RowState::Pending, RowState::Failed);
    let row = side::Row::Score { entry: done.entry.clone(), state };
    let chart = done.entry.chart;
    let song = songs.get(&chart.song);
    // 새 곡이 나온 뒤에 친 기록을 옛 곡 데이터로 열 수 있음, 데이터를 받으면 폴더가 바뀌어 다시 만듦
    let title = song.map_or_else(|| popup::unknown_song(chart.song), |s| s.name.clone());
    let of_chart = song.map(|s| (s.level(chart.mode, chart.diff), s.floor(chart.mode, chart.diff)));
    let (level, floor) = of_chart.unwrap_or_default();
    let mut look = RowLook::of(&row, title, level, floor);
    look.judge = auto_record::glow(done.entry.judge);
    look.feats = done.feats.clone();
    (done.id, row, look)
}

/// 보이는 동안 앱 상태를 따라감 (주기 타이머와 창에서 무언가 바꾼 뒤)
pub(crate) fn sync(a: &mut App) {
    if a.client.shown {
        refresh(a);
    }
}

fn refresh(a: &mut App) {
    let popup = &a.popup;
    let switches = SWITCHES.map(|switch| match switch {
        Switch::Popup(toggle) => popup.toggle_status(toggle),
        Switch::Screenshots if popup.toggle_value(Toggle::AutoRecord) => ("등록한 성과를 사진 폴더에 저장", Some(popup.screenshots)),
        Switch::Screenshots => ("자동 성과 등록을 켜면 사용 가능", None),
        Switch::BanPick => ("행이봇 상수를 밴픽 화면에 표시", Some(popup.ban_pick)),
        Switch::Broadcast => ("화면에 보이는 계정 정보를 가림", Some(popup.broadcast)),
        Switch::LowToast => ("알림을 게임 화면 아래쪽에 표시", Some(popup.low_toast)),
        Switch::Autostart => ("로그인하면 트레이에서 바로 시작", Some(tray::autostart_on())),
        Switch::CloseToTray => ("창을 닫아도 트레이에서 계속 실행", Some(popup.close_to_tray)),
    });
    let look = Look {
        nickname: popup.member_label().to_owned(),
        switches,
        kinds: popup.auto_kinds,
        link: link::Look::new(popup),
        folded: popup.menu_folded,
    };
    a.client.update(look);
    let resting = crate::game_front();
    if a.client.resting != resting {
        a.client.wake();
        a.client.resting = resting;
    }
    // 계정 파일과 조회 토큰의 회원이 다르면 누구 기록인지 헷갈려서 비움
    // 키워드나 기본 모드가 바뀌면 찾은 줄도 달라짐
    let today = sys::local_day(varchive::now()).unwrap_or_default();
    let member = a.popup.account_no.filter(|_| auto_record::switch(a).is_some());
    // 전 회원 때 고른 날이 남으면 새 회원의 목록이 비어 보임
    if a.client.made.member != member {
        a.client.filter.filter = Filter::default();
    }
    let made = Made { serial: a.auto.serial, member, find_rev: a.popup.find_rev, filter: a.client.filter.filter, today };
    // 곡 데이터를 새로 받으면 폴더가 달라짐, 제목과 재킷이 바뀌었을 수 있음
    let dir = a.popup.jacket_dir();
    let moved = a.client.jacket_dir != dir;
    if moved {
        a.client.jacket_dir = dir.to_owned();
    }
    if moved || a.client.made != made || a.client.refind {
        let App { client: c, auto, popup, .. } = a;
        c.wake();
        // 다른 회원의 목록이나 찾은 결과는 처음부터 보이고 줄도 바로 바뀜
        let still = !moved && c.made.member == member && !c.refind;
        let midnight = c.made.today != today && made.filter.day.is_none();
        let same = still && c.made.filter == made.filter && !midnight;
        if !same {
            c.end_swipe();
            c.list.renew();
        }
        c.made = made;
        let kept = || auto.done(member).filter(|d| made.filter.keeps(&d.entry));
        c.filter.marks = kept().map(|d| d.day).collect();
        // 쌓여도 하루치만 만듦
        let day = made.filter.day.unwrap_or(today);
        let shown = || kept().filter(|d| d.day == day);
        c.refind = false;
        c.filter.today = today;
        c.filter.count = shown().filter(|d| d.failed.is_none()).count();
        let watched = still && c.shown && c.page == Page::Recent;
        if midnight {
            // 열린 메뉴도 옛 화면에 담겨 목록과 같이 겹쳐 사라짐
            c.filter.reset();
            if watched {
                c.swap.swap();
            }
        }
        c.search.run(popup, shown().map(|d| d.entry.chart.song));
        let songs = popup.songs().iter().map(|s| (s.id, s)).collect();
        let rows: Vec<_> = shown().filter(|d| c.search.keeps(d.entry.chart)).map(|d| row(d, &songs)).collect();
        let row_h = c.px(lay::ROW_H);
        c.list.merge(rows, same && watched, row_h);
        // 못 보냈던 줄이 지워지면 끝이 당겨짐
        let end = c.scroll_end();
        c.list.fit(end);
        if let Some(res) = c.res.as_mut().filter(|_| moved) {
            res.jackets.clear();
        }
    }
}

pub(crate) fn open(a: &mut App) {
    // 앱을 또 켜서 온 거면 계정 메뉴가 떠 있을 수 있음, 창만 앞으로 오면 메뉴가 닫힐 때를 놓침
    a.menu.hide();
    a.client.set_picking(false);
    // 검색창이 떠 있으면 거기서 읽은 대로
    if !a.popup.visible {
        a.popup.check_glass();
    }
    // 처음 연결하던 중에 끊겼으면 다시 물어봄
    if a.popup.records.needs_member() {
        crate::request_records(a);
    }
    a.auto.take_history();
    refresh(a);
    a.client.present();
}

/// 닫기 버튼, Alt + F4, 작업 표시줄에서 닫기가 모두 옴, Esc는 앱을 안 끔
fn close(a: &mut App) {
    // 돌던 작업을 멈추길 기다리는 동안 창이 굳은 채 남지 않게 먼저 숨김
    a.client.hide();
    if !a.popup.close_to_tray {
        crate::quit(a);
    }
}

/// 이 창에서만 바꾸는 값을 뒤집고 저장
fn flip(a: &mut App, value: fn(&mut Popup) -> &mut bool) {
    let value = value(&mut a.popup);
    *value = !*value;
    crate::save_settings(a);
}

fn press(a: &mut App, hit: Hit) -> Option<After> {
    match hit {
        Hit::Minimize => {
            let _ = unsafe { ShowWindow(a.client.hwnd, SW_MINIMIZE) };
        }
        Hit::Close => close(a),
        Hit::Fold => flip(a, |p| &mut p.menu_folded),
        Hit::Back | Hit::Forward => a.client.retrace(hit == Hit::Back),
        // 누를 때 이미 캐럿을 둠
        Hit::Search => {}
        Hit::Info(_) | Hit::Scroll | Hit::Picks(pick_bar::Part::Body) | Hit::Kinds(kind_menu::Part::Body) | Hit::Chooser => {}
        Hit::Page(page) => a.client.press_page(page),
        Hit::Group(group) => a.client.go(Page::Settings, group),
        Hit::Account => {
            let (cell, mut r) = (a.client.account_rect(), RECT::default());
            let _ = unsafe { GetWindowRect(a.client.hwnd, &mut r) };
            // 뒤로 밀리는 알림이 메뉴를 띄우는 동안 와서 먼저 켬
            a.client.set_picking(true);
            crate::menu::open_sites(a, r.left + cell.left as i32, r.top + (cell.top - a.client.px(CELL_GAP)) as i32, MENU_W - 2.0 * lay::PAD);
            a.client.set_picking(a.menu.sites_open());
        }
        Hit::Filter(part) => {
            a.client.filter.press(part);
        }
        Hit::Picks(pick_bar::Part::All) => {
            let on = !a.client.picks.all;
            a.client.pick_all(on);
        }
        Hit::Picks(pick_bar::Part::Delete) => {
            let ids: Vec<_> = a.client.picked().collect();
            if let Err(e) = a.auto.remove(&a.store, &ids) {
                eprintln!("등록 내역을 지우지 못함 {e}");
            }
        }
        Hit::MyPage => return Some(After::Open(varchive::MY_PAGE.to_owned())),
        Hit::Switch(i) => match SWITCHES[i] {
            Switch::Popup(toggle) => crate::flip(a, toggle),
            Switch::Screenshots => {
                flip(a, |p| &mut p.screenshots);
                auto_record::sync(a);
            }
            Switch::BanPick => flip(a, |p| &mut p.ban_pick),
            Switch::Broadcast => flip(a, |p| &mut p.broadcast),
            Switch::LowToast => {
                flip(a, |p| &mut p.low_toast);
                a.toast.follow(&a.popup);
            }
            Switch::Autostart => tray::toggle_autostart(),
            Switch::CloseToTray => flip(a, |p| &mut p.close_to_tray),
        },
        Hit::Kinds(kind_menu::Part::Button) => a.client.kinds.set_open(!a.client.kinds.open),
        Hit::Kinds(kind_menu::Part::Kind(i)) => crate::flip_kind(a, i),
        Hit::Folder => match shots::open_dir() {
            Ok(dir) => return Some(After::Open(dir.to_string_lossy().into_owned())),
            Err(e) => eprintln!("스크린샷 폴더를 만들지 못함 {e}"),
        },
        Hit::Link(button) => return crate::press_link(a, button, a.client.hwnd),
    }
    None
}

/// 한글 조합 중에도 Esc와 화살표는 창에서 처리하고 자모와 Backspace는 입력기에 맡김
fn key(w: &mut Window, key: VIRTUAL_KEY) -> VIRTUAL_KEY {
    // 잡은 채로 화면을 바꾸면 목록이 줄 중간에 섬
    if w.down == Some(Hit::Scroll) {
        w.release();
    }
    let Some(real) = (key == VK_PROCESSKEY).then(|| popup::ime_key(w.hwnd, false)).flatten() else { return key };
    if w.search.finish(w.hwnd) {
        w.typed();
    }
    real
}

thread_local! {
    /// 계정 메뉴가 떠 있음, 앱을 빌린 중에도 봐야 해서 따로 둠
    static PICKING: Cell<bool> = const { Cell::new(false) };
}

/// 여기서 연 메뉴에 밀린 것뿐이라 창을 앞에 있는 모습으로 둠, 안 그러면 여닫을 때마다 그림자가 깜빡임
pub(crate) fn holds_frame(msg: u32, wp: WPARAM) -> bool {
    msg == WM_NCACTIVATE && wp.0 == 0 && PICKING.get()
}

pub(crate) fn message(a: &mut App, msg: u32, wp: WPARAM, lp: LPARAM) -> (Option<LRESULT>, Option<After>) {
    let w = &mut a.client;
    let mut pressed = None;
    match msg {
        WM_CLOSE => close(a),
        // Alt나 F10만 누르면 안 보이는 창 메뉴로 들어가서 다음 키까지 화면이 멈춤, Alt + Space는 그대로 둠
        WM_SYSCOMMAND if wp.0 & 0xFFF0 == SC_KEYMENU as usize && lp.0 == 0 => return (Some(LRESULT(0)), None),
        WM_NCHITTEST => {
            let at = sys::mouse_in(w.hwnd, lp);
            let bar = at.1 < w.px(BAR_H) && w.hit(at).is_none();
            return (Some(LRESULT(if bar { HTCAPTION } else { HTCLIENT } as isize)), None);
        }
        WM_ACTIVATE => {
            w.active = (wp.0 & 0xFFFF) as u32 != WA_INACTIVE;
            if !w.active {
                w.close_menus(None);
            }
            w.wake();
            return (None, None);
        }
        WM_DPICHANGED => {
            let r = unsafe { &*(lp.0 as *const RECT) };
            let size = w.rescale(sys::monitor_work_area(sys::monitor_for_rect(r)));
            w.resize((r.left, r.top), size);
        }
        // 창을 끄는 동안엔 프레임이 안 돌아서 페이드 중이던 것도 반쯤 흐려진 채 멈춤
        WM_NCLBUTTONDOWN => {
            w.reset_menus();
            w.paint();
            return (None, None);
        }
        WM_DISPLAYCHANGE => w.refit(),
        WM_ENTERSIZEMOVE => w.dragging = true,
        // 키로 다른 모니터에 보냄, 끄는 중에 크기를 바꾸면 윈도우가 되돌림
        WM_MOVE if !w.dragging => w.refit(),
        WM_EXITSIZEMOVE => {
            w.dragging = false;
            w.refit();
        }
        WM_SIZE => {
            match wp.0 as u32 {
                SIZE_MINIMIZED => w.reset_menus(),
                // 최소화한 동안 해상도가 바뀌었을 수 있음
                _ => w.refit(),
            }
            w.wake();
            return (None, None);
        }
        WM_SETCURSOR if (lp.0 & 0xFFFF) as u32 == HTCLIENT && (w.down == Some(Hit::Search) || w.hover == Some(Hit::Search)) => unsafe {
            SetCursor(LoadCursorW(None, IDC_IBEAM).ok());
            return (Some(LRESULT(1)), None);
        },
        WM_TIMER if wp.0 == popup::TIMER_CARET => {
            if w.active {
                w.wake();
            }
        }
        WM_TIMER if wp.0 == popup::TIMER_SEARCH => {
            let _ = unsafe { KillTimer(Some(w.hwnd), popup::TIMER_SEARCH) };
            w.refind |= w.search.commit();
            sync(a);
            return (Some(LRESULT(0)), None);
        }
        WM_MOUSEMOVE if w.swipe.is_some() => {
            let (y, slop) = (sys::mouse_at(lp).1, w.px(popup::DRAG_START));
            if w.swipe.as_mut().is_some_and(|s| s.moved(y, slop)) {
                w.swipe_at(y);
            }
        }
        WM_MOUSEMOVE if w.down == Some(Hit::Search) => w.place_caret(sys::mouse_at(lp).0, true),
        WM_MOUSEMOVE if w.down == Some(Hit::Scroll) => {
            if w.list.scroll.drag(sys::mouse_at(lp).1) {
                w.wake();
            }
        }
        WM_MOUSEMOVE => {
            w.follow(sys::mouse_at(lp));
            sys::track_leave(w.hwnd);
        }
        popup::WM_MOUSELEAVE => {
            w.wake();
            (w.hover, w.cursor) = (None, None);
            w.filter.left();
        }
        WM_RBUTTONDOWN | WM_RBUTTONDBLCLK if w.down.is_none() => w.begin_swipe(sys::mouse_at(lp)),
        WM_RBUTTONUP if w.swipe.is_some() => {
            w.release();
            w.follow(sys::mouse_at(lp));
        }
        WM_LBUTTONDOWN | WM_LBUTTONDBLCLK | WM_LBUTTONUP if w.swipe.is_some() => {}
        // 연결하면 붙여넣기 자리에 연결 해제가 와서 두 번 누르면 바로 풀림, 마이페이지와 폴더는 두 번 열림
        WM_LBUTTONDBLCLK if w.on_picks || matches!(w.hit(sys::mouse_at(lp)), Some(Hit::Link(_) | Hit::MyPage | Hit::Folder)) => {}
        WM_LBUTTONDOWN | WM_LBUTTONDBLCLK => {
            w.wake();
            w.down = w.hit(sys::mouse_at(lp)).filter(|&h| h != Hit::Account || !a.menu.just_left());
            w.on_picks = matches!(w.down, Some(Hit::Picks(_)));
            match w.down {
                Some(Hit::Filter(Part::Button)) => w.filter.hold(sys::mouse_at(lp), w.hwnd),
                Some(_) => unsafe {
                    SetCapture(w.hwnd);
                },
                None => {}
            }
            w.close_menus(w.down);
            // 목록을 내려 가며 더 고를 수 있게 스크롤 막대는 빼고 어디를 눌러도 고른 줄이 풀림
            // 검색바는 바로 넓어지면 긴 검색어가 커서 밑에서 밀려 글자가 골라지므로 뗄 때 풀림
            if !matches!(w.down, Some(Hit::Picks(_) | Hit::Scroll | Hit::Search)) {
                w.pick_all(false);
            }
            if let Some(Hit::Switch(i)) = w.down {
                w.toggles[i].press();
            }
            if w.typing || w.down == Some(Hit::Search) {
                if w.search.finish(w.hwnd) {
                    w.typed();
                }
                w.focus(false);
            }
            if w.down == Some(Hit::Search) {
                w.place_caret(sys::mouse_at(lp).0, unsafe { GetKeyState(VK_SHIFT.0 as i32) } < 0);
            }
            if w.down == Some(Hit::Scroll) {
                let row_h = w.px(lay::ROW_H);
                w.list.press(sys::mouse_at(lp).1, row_h, ROWS);
            }
        }
        WM_LBUTTONUP => {
            w.wake();
            pressed = w.down.filter(|&d| w.hit(sys::mouse_at(lp)) == Some(d));
            if w.down == Some(Hit::Search) {
                w.pick_all(false);
            }
            w.release();
            // 끄는 동안엔 호버를 안 봤음, 막대는 키로 먼저 놓였을 수도 있음
            w.follow(sys::mouse_at(lp));
        }
        WM_CAPTURECHANGED => {
            w.wake();
            w.release();
        }
        WM_MOUSEWHEEL => {
            let at = sys::mouse_in(w.hwnd, lp);
            if w.swipe.is_some() {
                if w.scroll_by((wp.0 >> 16) as i16 as i32) {
                    w.swipe_at(at.1);
                }
                return (Some(LRESULT(0)), None);
            }
            let over_menu = match w.hit(at) {
                Some(Hit::Filter(part)) => part != Part::Button,
                hit => matches!(hit, Some(Hit::Group(_) | Hit::Chooser)),
            };
            if w.page == Page::Recent && side::inside(&w.list_rect(), at) && !over_menu {
                w.scroll_by((wp.0 >> 16) as i16 as i32);
            }
        }
        WM_IME_STARTCOMPOSITION | WM_IME_COMPOSITION | WM_IME_ENDCOMPOSITION => {
            if !w.searchable() {
                popup::cancel_rate_ime(w.hwnd, msg, lp);
                return (Some(LRESULT(0)), None);
            }
            match w.search.ime(w.hwnd, msg, lp) {
                Some(true) => w.typed(),
                Some(false) => w.focus(true),
                None => {}
            }
            if let Some(res) = &w.res {
                let p = Paint { g: &res.gfx, f: &res.fonts, s: w.scale };
                let (r, (x, _)) = (w.field(), w.field_text());
                popup::place_ime(w.hwnd, x - w.text_scroll.get() + p.input_x(&w.search.text(), w.search.edit.caret()), r.top, r.bottom - r.top);
            }
        }
        // 칸을 누르지 않고 바로 쳐도 찾음, 검색창처럼
        WM_CHAR if w.searchable() => {
            if w.search.char(wp.0 as u32) {
                w.typed();
            }
        }
        WM_KEYDOWN => match key(w, VIRTUAL_KEY(wp.0 as u16)) {
            VK_ESCAPE if w.filter.back() || w.kinds.back() || std::mem::take(&mut w.choosing) => {
                w.release();
                w.wake();
            }
            VK_ESCAPE if w.has_picks() => {
                w.release();
                w.pick_all(false);
            }
            VK_ESCAPE if w.typing || w.search.changed() || !w.search.text().is_empty() => {
                w.end_search();
                sync(a);
            }
            VK_ESCAPE => w.hide(),
            key if w.searchable() && w.edit_key(key) => {}
            VK_UP | VK_DOWN if w.filter.open || w.kinds.open || w.choosing => {}
            key @ (VK_UP | VK_DOWN) if !w.typing => {
                pressed = w.beside(key == VK_DOWN);
            }
            VK_V if w.page == Page::Link && unsafe { GetKeyState(VK_CONTROL.0 as i32) } < 0 => {
                // 누르고 있어도 한 번만
                pressed = (lp.0 >> 30 & 1 == 0).then_some(Hit::Link(link::Button::Paste));
            }
            _ => return (None, None),
        },
        _ => return (None, None),
    }
    let after = pressed.and_then(|hit| press(a, hit));
    if pressed.is_some() {
        sync(a);
    }
    (Some(LRESULT(0)), after)
}
