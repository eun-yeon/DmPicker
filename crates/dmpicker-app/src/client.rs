//! 게임이 꺼져 있어도 트레이에서 열어 두는 창: 왼쪽 메뉴로 최근 등록, 최근 플레이, 성과표, 통계, 설정을 오감

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashMap};
use std::ops::Range;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use dmpicker_engine::SongId;
use dmpicker_search::{Mode, Song};
use windows::core::{w, Interface, Result, BOOL};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_COLOR_F, D2D1_COMPOSITE_MODE_SOURCE_OVER, D2D1_FIGURE_BEGIN_FILLED, D2D1_FIGURE_END_CLOSED, D2D1_FILL_MODE_WINDING, D2D1_GRADIENT_STOP, D2D_RECT_F,
};
use windows::Win32::Graphics::Direct2D::{
    ID2D1Bitmap1, ID2D1Brush, ID2D1CommandList, ID2D1Factory1, ID2D1Geometry, ID2D1Image, ID2D1PathGeometry1, ID2D1SolidColorBrush, D2D1_ANTIALIAS_MODE_ALIASED,
    D2D1_DRAW_TEXT_OPTIONS_NONE, D2D1_INTERPOLATION_MODE_LINEAR, D2D1_INTERPOLATION_MODE_NEAREST_NEIGHBOR, D2D1_LAYER_PARAMETERS1,
};
use windows::Win32::Graphics::Dwm::{DwmExtendFrameIntoClientArea, DwmSetWindowAttribute, DWMWA_USE_IMMERSIVE_DARK_MODE};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::MARGINS;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetDoubleClickTime, GetKeyState, ReleaseCapture, SetCapture, VIRTUAL_KEY, VK_BACK, VK_CONTROL, VK_DOWN, VK_ESCAPE, VK_PROCESSKEY, VK_RETURN, VK_SHIFT, VK_UP, VK_V,
};
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::anim::{Ease, Spring, Tween};
use crate::beam::Glow;
use crate::board::{self, Board};
use crate::board_filter;
use crate::count_tabs::CountTabs;
use crate::gfx::{self, alpha_step, rect, rounded, rrect, white, with_alpha, Gfx, Retarget, BEARING, DISABLED, FAINT, FILL_FRAME, FILL_HOVER, FILL_SELECTED, SUB, TEXT, TINT};
use crate::icons::Icon;
use crate::kind_menu;
use crate::live_text::{self, Align, LiveText, Pen, LIT_SECS, SWAP, SWAP_EASE};
use crate::pick_bar;
use crate::played::{self, Played};
use crate::popup::{self, lay, Badges, Crossfade, Fonts, Paint, Popup, Presence, Toggle, ToggleMotion, Touch};
use crate::recent_filter::{self as filter, Filter, Opener, Part};
use crate::rise::Rise;
use crate::scroll::{Scroll, Span};
use crate::side::{Band, List, Row, RowLook, RowState, Search};
use crate::song_notes::{self, Slot};
use crate::song_page::{self, SongPage};
use crate::stats::{self, Stats};
use crate::swipe::Swipe;
use crate::update::{DataNotice, Install, VersionLine};
use crate::upload::Chart;
use crate::{auto_record, day, link, shots, side, sys, tier, tray, varchive, After, App, APP_NAME};

const STYLE: WINDOW_STYLE = WINDOW_STYLE(WS_CAPTION.0 | WS_SYSMENU.0 | WS_MINIMIZEBOX.0);
const EX_STYLE: WINDOW_EX_STYLE = WINDOW_EX_STYLE(WS_EX_APPWINDOW.0 | WS_EX_NOREDIRECTIONBITMAP.0);

const W: f32 = 904.0;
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
const DOWNLOAD_SIZE: f32 = 16.0;
/// 마우스를 올린 닫기, 윈도우 창 버튼과 같은 빨강
const CLOSE_LIT: D2D1_COLOR_F = D2D1_COLOR_F { r: 196.0 / 255.0, g: 43.0 / 255.0, b: 28.0 / 255.0, a: 1.0 };
/// 메뉴를 접었을 때 제목 왼쪽, 왼쪽 버튼 셋에서 8 띄움
const TITLE_X: f32 = lay::PAD * 2.0 + CELL * 3.0 + CELL_GAP * 2.0;
/// 목록 위에 떠 있는 검색바, 양옆과 아래가 16
const FIELD_H: f32 = 40.0;
/// 검색바 밑을 지나는 줄을 흐리는 표준편차 (DIP), 더 작으면 글이 읽히고 더 크면 재킷 색이 넓게 번짐
const EDGE_BLUR: f32 = 6.0;
/// 그 위를 바탕색으로 덮는 정도, 흐리기만 하면 흰 글이 뿌연 얼룩으로 남음
const EDGE_DIM: f32 = 0.6;
/// 띠 위에서 다 진해지는 데까지 (DIP), 더 길면 필터 버튼 옆으로 숫자가 읽힘
const EDGE_RAMP: f32 = 16.0;
/// 성과표의 검색바 왼쪽에서 버튼을 고르는 판
const MODES_W: f32 = 44.0 * 4.0;
/// 검색바 위에 다 보이는 줄 수, 다음 줄부터는 검색바 뒤로 지나감
const ROWS: usize = 10;
/// 휠 한 칸이 한 줄이라 어디서 멈춰도 제목 줄 아래와 검색바 위의 여백이 같음
const LIST_H: f32 = lay::ROW_H * ROWS as f32 + lay::PAD * 2.0 + FIELD_H + lay::INSET;
const H: f32 = BAR_H + LIST_H;
/// 곡 데이터 안내의 글 두 줄, 검색창 안내 카드처럼 제목 18과 설명 14 사이가 4
const NOTICE_SUB: f32 = 22.0;
const NOTICE_H: f32 = 36.0;
/// 최근 플레이의 손잡이로 고르는 칸
const TABS: [&str; 2] = ["버서스, 래더", "프리스타일, 프리 매치, 팀 매치"];
const PLAYS: usize = 1;
const TABS_TOP: f32 = BAR_H + lay::INSET;
/// 손잡이 아래에서 시작하는 내용, 제목 줄에서 딱 한 줄 내려와서 검색바 위에 최근 등록보다 한 줄 적게 보임
const PLAYED_TOP: f32 = TABS_TOP + lay::TAB_H;
const _: () = assert!(PLAYED_TOP - BAR_H == lay::ROW_H);
/// 손잡이 아래에서 시작하는 목록에 다 보이는 줄 수
const TABBED_ROWS: usize = ROWS - 1;
const NONE_TODAY: &str = "오늘 등록한 기록 없음";
/// 판 하나: 지난 시간 줄과 곡 줄 다섯
const MATCH_H: f32 = CELL + lay::ROW_H * 5.0;
const MATCH_STEP: f32 = MATCH_H + lay::PAD;
/// 맨 위 판에서 한 판만큼 아래에 있는 판을 흐리는 정도, 그 사이는 떨어진 거리만큼
const BELOW_FADE: f32 = 0.6;

/// 보통 0.2~0.5초면 이룬 것이 와서 그때까지만 기다림, 더 늦으면 기록부터 보임
const HOLD_MS: u32 = 500;
const TIMER_HOLD: usize = 5; // 같은 창의 popup.rs TIMER_CARET (2)·TIMER_SEARCH (4)와 안 겹치게

/// 게임의 제외 표시를 한 변이 이만한 재킷에서 잼
const CROSS_VIEW: f32 = 241.0;
/// 획의 가운데에서 떨어진 거리와 거기서의 반 너비, 가운데가 굵고 끝이 뾰족함
const CROSS: [(f32, f32); 6] = [(0.0, 13.0), (20.0, 12.0), (40.0, 10.0), (60.0, 7.0), (75.0, 3.3), (85.0, 0.0)];
const CROSS_INK: D2D1_COLOR_F = D2D1_COLOR_F { r: 250.0 / 255.0, g: 21.0 / 255.0, b: 43.0 / 255.0, a: 1.0 };

#[derive(Clone, Copy, PartialEq, Eq)]
enum Page {
    Recent,
    Played,
    Board,
    Stats,
    Settings,
}

/// `Page` 차례 그대로, 하위 칸이 이어지는 설정은 맨 끝
const PAGES: [(Page, Icon, &str); 5] = [
    (Page::Recent, Icon::History, "최근 등록"),
    (Page::Played, Icon::Played, played::NAME),
    (Page::Board, Icon::Note, "성과표"),
    (Page::Stats, Icon::Chart, "통계"),
    (Page::Settings, Icon::Settings, "설정"),
];

/// 화면과 그때 고른 설정의 하위 칸, 열어 둔 곡의 채보
#[derive(Clone, Copy, PartialEq)]
struct Place {
    page: Page,
    group: usize,
    chart: Option<Chart>,
}

/// 목록이 밀리거나 같은 곡이 한 판에 여럿 나와도 커서 밑의 줄을 구분함
#[derive(Clone, Copy, PartialEq, Eq)]
enum RowId {
    /// `side::Item`의 번호
    Item(usize, Chart),
    /// 판의 시각과 그 판에서의 차례
    Match(u64, usize, Chart),
    /// 성과표엔 채보가 하나씩만 있음
    Cell(Chart),
}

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
        let name = encode(nickname);
        let button = varchive::button(mode);
        match self {
            Self::Djmaxgg => format!("{home}/player/{name}"),
            Self::Varchive => format!("{home}/archive/{name}/tier/{button}"),
            Self::Hangi => format!("{home}/search?nickname={name}&button={button}"),
            Self::Lope => format!("{home}/?nickname={name}&btn={button}"),
        }
    }
}

/// 주소의 한 칸에 넣을 글
pub(crate) fn encode(text: &str) -> String {
    text.bytes().map(|b| match b {
        b'0'..=b'9' | b'A'..=b'Z' | b'a'..=b'z' | b'-' | b'_' | b'.' | b'~' => char::from(b).to_string(),
        _ => format!("%{b:02X}"),
    }).collect()
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Switch {
    Popup(Toggle),
    Screenshots,
    HideNames,
    BanPick,
    Played,
    Broadcast,
    Animate,
    RandomToast,
    LowToast,
    Autostart,
    CloseToTray,
}

impl Switch {
    fn name(self) -> &'static str {
        match self {
            Self::Popup(toggle) => toggle.text().0,
            Self::Screenshots => "자동 성과 스크린샷",
            Self::HideNames => "성과 스크린샷 닉네임 가리기",
            Self::BanPick => "밴 화면에 상수 표시",
            Self::Played => played::NAME,
            Self::Broadcast => "방송 모드",
            Self::Animate => "앱 애니메이션",
            Self::RandomToast => "무작위 곡 알림",
            Self::LowToast => "알림 아래에 표시",
            Self::Autostart => tray::AUTOSTART,
            Self::CloseToTray => "시스템 트레이 최소화",
        }
    }

    fn tip(self) -> Option<&'static str> {
        match self {
            Self::Popup(toggle) => toggle.tip(),
            Self::Broadcast => Some("V-Archive 닉네임과 계정 파일 이름을 가림"),
            Self::Animate => Some("저사양 PC가 아니면 끄지 않아도 됨"),
            Self::Screenshots | Self::HideNames | Self::BanPick | Self::Played | Self::RandomToast | Self::LowToast | Self::Autostart | Self::CloseToTray => None,
        }
    }
}

/// 설정 화면 차례, 검색창 설정과 같고 여기에만 있는 건 그 아래
const SWITCHES: [Switch; 14] = [
    Switch::Popup(Toggle::KeepQuery), Switch::Popup(Toggle::ShowDlc), Switch::Popup(Toggle::Glass), Switch::Popup(Toggle::AutoRecord),
    Switch::Screenshots, Switch::HideNames, Switch::BanPick, Switch::Played, Switch::Broadcast, Switch::Animate, Switch::RandomToast, Switch::LowToast, Switch::Autostart, Switch::CloseToTray,
];
/// 종류를 고르는 버튼이 붙은 줄
const AUTO: usize = Toggle::AutoRecord as usize;
/// 폴더 열기 버튼이 붙은 줄
const SHOTS: usize = AUTO + 1;
const _: () = assert!(matches!(SWITCHES[SHOTS], Switch::Screenshots));
const FOLDER: &str = "폴더 열기";
/// 가릴 닉네임을 고르는 버튼이 붙은 줄
const HIDE: usize = SHOTS + 1;
const _: () = assert!(matches!(SWITCHES[HIDE], Switch::HideNames));

/// 설정의 하위 칸, 이름과 거기 나오는 `SWITCHES` 줄
const GROUPS: [(&str, Range<usize>); 4] = [("검색창", 0..AUTO), ("플레이", AUTO..BROADCAST), ("V-Archive", BROADCAST..BROADCAST), ("기타", BROADCAST..SWITCHES.len())];
/// 계정을 연결하는 하위 칸, 토글이 없음
const LINK: usize = 2;
const _: () = assert!(GROUPS[LINK].1.start == GROUPS[LINK].1.end);
const BROADCAST: usize = HIDE + 3;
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
    Update,
    Minimize,
    Close,
    Page(Page),
    /// 설정의 하위 칸 (`GROUPS` 차례)
    Group(usize),
    /// 고르는 판이 사라지는 중, 뒤에 있는 게 안 눌리게 가림
    Chooser,
    Account,
    Filter(Part),
    Picks(pick_bar::Part),
    /// 맨 위 넓은 탭의 칸
    Tab(usize),
    /// 성과표의 버튼
    Mode(Mode),
    Sift(board_filter::Part),
    Stats(stats::Part),
    Row(RowId),
    Song(song_page::Part),
    MyPage,
    Switch(usize),
    Info(usize),
    Kinds(kind_menu::Part),
    Names(kind_menu::Part),
    Folder,
    /// 버전 줄에서 확인 대신 업데이트를 누를 수 있음
    Version(bool),
    Link(link::Button),
    /// 곡 데이터 안내의 버튼
    Notice,
}

impl Hit {
    /// 글을 치는 자리
    fn types(self) -> bool {
        matches!(self, Self::Search | Self::Song(song_page::Part::Note(song_notes::Part::Type(_))))
    }
}

/// 화면에 보이는 것, 달라졌을 때만 다시 그림
#[derive(Default, PartialEq)]
struct Look {
    nickname: String,
    /// 설명과 값, 지금 못 쓰면 값이 None
    switches: [(&'static str, Option<bool>); SWITCHES.len()],
    kinds: [bool; auto_record::Kind::ALL.len()],
    /// 사진에서 가릴 닉네임
    names: [bool; 2],
    hard_max: bool,
    link: link::Look,
    version: VersionLine,
    /// 곡 데이터가 아직 없는 까닭
    notice: Option<DataNotice>,
    /// 왼쪽 메뉴를 접음
    folded: bool,
}

/// 바뀔 수 있는 설명, 글은 바꾸고 진행 중이면 빛 띠
struct Live {
    switches: [LiveText; SWITCHES.len()],
    link: [LiveText; 2],
    version: LiveText,
    update: LiveText,
    update_slide: Tween,
    update_icon: Option<ID2D1Image>,
    /// 곡 데이터 안내의 제목
    notice: LiveText,
    /// 필터 메뉴의 등록한 수
    count: LiveText,
    /// 고른 수
    picked: LiveText,
    /// 최근 플레이에 쌓인 판과 곡 수
    played: [LiveText; TABS.len()],
    /// 최근 플레이에 보이는 판과 곡 줄의 지난 시간, 판이나 곡의 시각과 곡의 채보로 가림
    agos: BTreeMap<(u64, Option<Chart>), LiveText>,
    stats: [LiveText; side::TABS.len()],
}

impl Live {
    fn all(&mut self) -> impl Iterator<Item = &mut LiveText> {
        let rows = self.played.iter_mut().chain(self.agos.values_mut()).chain(&mut self.stats);
        self.switches.iter_mut().chain(&mut self.link).chain([&mut self.version, &mut self.update, &mut self.notice, &mut self.count, &mut self.picked]).chain(rows)
    }
}

struct Res {
    gfx: Gfx,
    fonts: Fonts,
    /// 곡 화면의 메모, 고치는 동안에도 적어 둔 글과 굵기가 같음
    note_fonts: Fonts,
    badges: Option<Badges>,
    /// 재킷에 걸치는 배지
    jacket_badges: Option<Badges>,
    jackets: HashMap<SongId, Option<ID2D1Bitmap1>>,
    /// 도는 티어 그림 (`tier::art`)
    tiers: HashMap<usize, Option<ID2D1Bitmap1>>,
    cross: ID2D1PathGeometry1,
    scale: f32,
    rolled: RefCell<Option<Rolled>>,
}

impl Res {
    fn jacket(&self, song: SongId) -> Option<&ID2D1Bitmap1> {
        self.jackets.get(&song)?.as_ref()
    }
}

/// 한 장에 새로 굽는 줄 수, 한꺼번에 구우면 굴리기 시작할 때 그 장만 늦음
const BAKES: usize = 3;

/// 목록을 굴리는 동안만 쥐고 있는 그림, 자리만 바뀌는데 글과 모양을 매번 새로 그리면 CPU를 두 배 넘게 씀
/// 멈추는 장은 직접 그리고 비워서 가만히 있을 땐 메모리를 안 씀
#[derive(Default)]
struct Rolled {
    /// 목록 너비, 왼쪽 메뉴를 접고 펴면 달라짐
    width: f32,
    /// 검색바 모양과, 앞 장에도 같은 모양이었으면 구운 그림
    plate: Option<(Field, Option<Plate>)>,
    /// 줄 번호나 판의 시각, 판에서는 몇 번째 곡인지까지
    rows: HashMap<(u64, usize), Baked>,
}

/// 검색바의 바탕과 테두리, 놓을 자리
type Plate = (ID2D1Bitmap1, D2D_RECT_F);

struct Baked {
    look: Option<RowLook>,
    banned: bool,
    image: ID2D1Bitmap1,
    /// 그림 위쪽에서 곡 줄까지
    above: f32,
    /// 그림 왼쪽과 곡 줄 위쪽에서 잰 자리
    loose: Option<side::Loose>,
}

impl Rolled {
    fn row(&self, key: (u64, usize), look: Option<&RowLook>, banned: bool) -> Option<&Baked> {
        self.rows.get(&key).filter(|row| row.look.as_ref() == look && row.banned == banned)
    }
}

impl Baked {
    /// 정수 픽셀에만 놓여서 찍어 둔 그대로 옮겨짐
    fn draw(&self, g: &Gfx, left: f32, y: f32) {
        let (size, top) = (unsafe { self.image.GetSize() }, y - self.above);
        let at = rect(left, top, left + size.width, top + size.height);
        unsafe { g.dc.DrawBitmap(&self.image, Some(&at), 1.0, D2D1_INTERPOLATION_MODE_NEAREST_NEIGHBOR, None, None) };
    }
}

/// 판정 이름과 퍼펙트 레이트의 기준선에서 글자 위까지 (DIP), 큰 쪽에 맞춤
const NAME_H: f32 = 14.0;

/// 다 멈춘 창에서도 계속 움직이는 그림, 자리 (px)와 불투명도
struct Mover {
    what: Moving,
    at: (f32, f32),
    alpha: f32,
}

enum Moving {
    /// 도는 티어 그림 (`tier::art`)
    Tier(usize),
    /// 빛 띠가 지나가는 판정 이름, 자리는 왼쪽과 옆 글의 기준선
    Name(Glow),
    /// 빛 띠가 지나가는 퍼펙트 레이트, 자리는 오른쪽 끝과 기준선
    Perfect,
}

/// 멈춘 창에서 `Mover`를 뺀 그림
struct Still {
    under: ID2D1Bitmap1,
    /// 줄을 덮는 검색바와 그 밑의 띠, 그 자리
    over: Option<(ID2D1Bitmap1, D2D_RECT_F)>,
}

pub(crate) struct Window {
    pub hwnd: HWND,
    res: Option<Res>,
    /// 마지막으로 다 그린 모습, 다시 그리면 버림
    still: Option<Still>,
    capsule: Option<(D2D_RECT_F, ID2D1Geometry)>,
    /// 마지막으로 그린 줄에서 보이는 것
    movers: RefCell<Vec<Mover>>,
    look: Look,
    /// 빈 자리에 지금 보이는 안내, `look.notice`가 바뀌면 다 사라진 뒤에 따라감
    notice: Option<DataNotice>,
    /// 빈 자리 글이 보이는 정도와 비켜난 높이 (DIP)
    bare: [Tween; 2],
    list: List,
    made: Made,
    played: PlayedView,
    board: Board,
    stats: Stats,
    filter: filter::Menu,
    rise: Rise,
    /// 늘 떠 있는 바
    steady: Rise,
    /// 고른 날에 기록이 없어 검색바가 안 떠도 다른 날 기록이 있으면 필터 버튼은 있음, 지난 날을 여기서만 고름
    alone: bool,
    picks: pick_bar::Bar,
    /// 오른쪽 버튼으로 줄을 쓸고 있음
    swipe: Option<Swipe<usize, bool>>,
    find: Find,
    /// 글을 치는 중, 검색바나 곡 화면의 키워드와 메모 줄
    typing: bool,
    caret_t0: Instant,
    jacket_dir: PathBuf,
    pub scale: f32,
    page: Page,
    /// 목록에서 연 곡, 목록 자리에 바로 바뀌어 나옴
    song: Option<SongPage>,
    /// 거기서 적고 난 메모, 다음 `sync`에서 저장함
    unsaved: Vec<(Chart, String)>,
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
    /// 메뉴 칸마다 아이콘이 채워진 정도, 고른 칸만 1
    fills: [Tween; PAGES.len()],
    swap: Crossfade,
    live: RefCell<Live>,
    /// 그린 프레임 번호 (`LiveText::show`)
    frame: u64,
    toggles: [ToggleMotion; SWITCHES.len()],
    kinds: kind_menu::Menu,
    names: kind_menu::Menu,
    tips: [Tween; SWITCHES.len()],
    hover: Option<Hit>,
    cursor: Option<(f32, f32)>,
    down: Option<Hit>,
    /// 마지막으로 누른 게 선택 막대나 곡 줄이나 곡 화면에서 고르는 칸이나 키워드의 ×
    /// 이어서 온 두 번째 누름은 그새 바뀐 버튼이나 막대가 들어간 검색바, 새로 열린 곡 화면, 굴러 온 옆 난이도, 당겨 온 옆 키워드의 ×에 떨어져서 버림
    fleeting: bool,
    /// 메모를 못 써서 넘어가지 않고 멈춘 때
    stopped: Option<Instant>,
    /// 마지막으로 누른 데에 아무것도 없었음, 열린 메뉴나 고른 줄이 있었으면 그것만 풀림
    missed: bool,
    /// 판정 이름을 지나가는 빛 띠 (초), `resting`이면 다 지나간 자리에서 쉼
    band: f32,
    /// 앱 애니메이션을 껐고 게임이 앞에 있음
    resting: bool,
    /// 티어 그림이 도는 시계 (초), 승급이 여럿이어도 같이 돌게 하나만 둠, 빛 띠처럼 한 바퀴를 마치고 쉼
    turn: f32,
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
            let icon = LoadIconW(Some(GetModuleHandleW(None)?.into()), sys::EXE_ICON).unwrap_or_default();
            for size in [ICON_SMALL, ICON_BIG] {
                SendMessageW(hwnd, WM_SETICON, Some(WPARAM(size as usize)), Some(LPARAM(icon.0 as isize)));
            }
            // 배율이 다른 모니터로 옮길 때 크기가 바뀌는 한 프레임은 가장자리가 비고, 밝은 테마에선 그게 하얗게 비침
            let dark = BOOL(1);
            let _ = DwmSetWindowAttribute(hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE, (&raw const dark).cast(), size_of_val(&dark) as u32);
            // 윈도우 제목 줄을 없애면 (WM_NCCALCSIZE) 창 그림자도 사라져서 1px만 남김
            let _ = DwmExtendFrameIntoClientArea(hwnd, &MARGINS { cyBottomHeight: 1, ..Default::default() });
        }
        let button = popup::Place { right: W - lay::INSET, top: H - lay::INSET - FIELD_H, h: FIELD_H, icon: CELL_ICON };
        let mut steady = Rise::new();
        steady.go(true, false);
        Ok(Self {
            hwnd,
            res: None,
            still: None,
            capsule: None,
            movers: RefCell::default(),
            look: Look::default(),
            notice: None,
            bare: [Tween::new(1.0), Tween::new(0.0)],
            list: List::new(),
            made: Made::default(),
            played: PlayedView::new(),
            board: Board::new(button),
            stats: Stats::new(),
            filter: filter::Menu::new(button),
            rise: Rise::new(),
            steady,
            alone: false,
            picks: pick_bar::Bar::new(FIELD_H),
            swipe: None,
            find: Find::default(),
            typing: false,
            caret_t0: Instant::now(),
            jacket_dir: PathBuf::new(),
            scale: 1.0,
            page: Page::Recent,
            song: None,
            unsaved: Vec::new(),
            group: 0,
            trail: Default::default(),
            menu: Spring::new(1.0, popup::PANEL_SPRING.0, popup::PANEL_SPRING.1),
            nav: popup::SEL_SPRING,
            groups: Tween::new(0.0),
            choosing: false,
            chooser: Tween::new(0.0),
            line: popup::SEL_SPRING,
            inks: [Tween::new(0.0); CELLS + 1],
            fills: [Tween::new(0.0); PAGES.len()],
            swap: Crossfade::new(),
            live: RefCell::new(Live {
                switches: std::array::from_fn(|_| LiveText::new(SWAP)),
                link: std::array::from_fn(|_| LiveText::new(SWAP)),
                version: LiveText::new(SWAP).own_widths(),
                update: LiveText::new(SWAP),
                update_slide: Tween::new(0.0),
                update_icon: None,
                notice: LiveText::new(SWAP),
                count: LiveText::new(SWAP),
                picked: LiveText::new(SWAP),
                played: std::array::from_fn(|_| LiveText::new(SWAP)),
                agos: BTreeMap::new(),
                stats: std::array::from_fn(|_| LiveText::new(SWAP)),
            }),
            frame: 0,
            toggles: std::array::from_fn(|_| ToggleMotion::new()),
            kinds: kind_menu::Menu::kinds(),
            names: kind_menu::Menu::names(),
            tips: [Tween::new(0.0); SWITCHES.len()],
            hover: None,
            cursor: None,
            down: None,
            fleeting: false,
            stopped: None,
            missed: false,
            band: 0.0,
            resting: false,
            turn: 0.0,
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
            let was = (self.px(lay::ROW_H), self.px(MATCH_STEP));
            self.scale = scale;
            let now = (self.px(lay::ROW_H), self.px(MATCH_STEP));
            self.list.rescale(was.0, now.0, ROWS);
            self.played.list.rescale(was.0, now.0, TABBED_ROWS);
            for (scroll, was, now) in [(&mut self.played.scroll, was.1, now.1), (&mut self.board.scroll, was.0, now.0)] {
                scroll.snap((scroll.target / was * now).round());
            }
            if let Some(song) = &mut self.song {
                song.scroll.snap((song.scroll.target / was.0 * now.0).round());
            }
            self.picks.snap(self.has_picks());
            self.live.get_mut().update.still();
            self.stats.settle();
            self.played.tabs.forget();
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
        if !self.on_screen() {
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
                self.settle_notice();
                self.groups.snap((self.page == Page::Settings) as u8 as f32);
                self.played.tabs.thumb.snap(self.played.tab as f32);
                self.stats.tabs.thumb.snap(self.stats.tab as f32);
                self.board.tabs.snap(self.board.mode.index() as f32);
                for i in 0..self.inks.len() {
                    self.inks[i].snap(self.ink(i));
                }
                for (fill, page) in self.fills.iter_mut().zip(PAGES) {
                    fill.snap((self.page == page.0) as u8 as f32);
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
        self.close_notes();
        self.end_search();
        for scroll in [&mut self.list.scroll, &mut self.played.list.scroll, &mut self.played.scroll] {
            scroll.reset();
        }
        self.board.rewind();
        self.pick_all(false);
        // 접히며 빠지던 줄이 다시 열 때 나와서 이어 접히지 않게 목록을 새로 채움
        self.find.refind = true;
        self.reset_menus();
        self.stats.settle();
        let _ = unsafe { ShowWindow(self.hwnd, SW_HIDE) };
        // 다시 열 때까지 그래픽 메모리를 안 쥐고 있음, 숨기기 전에 버리면 빈 창이 하얗게 비침
        self.drop_res();
    }

    /// 섞던 그림과 번지던 글도 옛 장치 것이라 같이 버림
    fn drop_res(&mut self) {
        self.still = None;
        self.movers.get_mut().clear();
        self.swap.reset();
        self.filter.button.beads.drop_path();
        self.board.menu.button.beads.drop_path();
        self.live.get_mut().all().for_each(LiveText::unbind);
        self.live.get_mut().update_icon = None;
        self.capsule = None;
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
            self.filter.button.beads.lost_capture();
            self.board.menu.button.beads.lost_capture();
            self.list.release(self.px(lay::ROW_H));
            self.played.list.release(self.px(lay::ROW_H));
            if let Some((scroll, step, ..)) = self.stepped() {
                scroll.release(step);
            }
            let _ = unsafe { ReleaseCapture() };
        }
    }

    /// 이어서 온 두 번째 누름이 첫 누름 때문에 바뀐 데에 떨어지거나 같은 걸 또 열면 버림
    /// 연결하면 붙여넣기 자리에 연결 해제가 와서 두 번 누르면 바로 풀림, 마이페이지와 폴더와 릴리즈 페이지와 평면 채보는 두 번 열림
    /// 날짜를 고르면 메뉴가 닫히고 그 뒤에 있던 줄이 옴, 첫 누름이 빈 데였으면 그 누름으로 바뀐 줄이 아니라서 받음
    fn drops_second(&self, hit: Option<Hit>) -> bool {
        self.fleeting || match hit {
            Some(Hit::Row(_)) => !self.missed,
            hit => matches!(hit, Some(Hit::Link(_) | Hit::MyPage | Hit::Folder | Hit::Update | Hit::Version(_) | Hit::Notice | Hit::Song(song_page::Part::Flat))),
        }
    }

    /// 누르는 순간 고르는 칸, 강조만 먼저 보내면 딴 데서 뗄 때 되돌아옴
    fn chooses(&self, hit: Hit) -> bool {
        use song_page::Part;
        match hit {
            // 접은 메뉴의 톱니와 거기서 뜬 판은 다른 메뉴처럼 뗄 때 반응함
            Hit::Page(page) => page != Page::Settings || !self.look.folded,
            Hit::Group(_) => !self.choosing,
            _ => matches!(hit, Hit::Tab(_) | Hit::Mode(_) | Hit::Stats(stats::Part::Day(_)) | Hit::Song(Part::Mode(_) | Part::Diff(_) | Part::Memo(_))),
        }
    }

    /// 열어 두고 최소화하지 않음
    fn on_screen(&self) -> bool {
        self.shown && !unsafe { IsIconic(self.hwnd) }.as_bool()
    }

    pub fn animating(&self) -> bool {
        if !self.shown { return false; }
        let passing = |m: &Mover| !self.resting || match m.what { Moving::Tier(_) => self.turn, Moving::Name(_) | Moving::Perfect => self.band } > 0.0;
        self.moving() || (self.movers.borrow().iter().any(passing) || self.live.borrow_mut().all().any(|t| t.moving(self.frame))) && self.on_screen()
    }

    /// 뒤에 있을 땐 게임에서 곡을 인식하는 중일 수 있어서 알림만큼만 그림
    fn max_fps(&self) -> u32 {
        if self.active { gfx::MAX_FPS } else { gfx::TOAST_MAX_FPS }
    }

    /// 앞에서 움직이는 중이라 검색창처럼 쉬지 않고 그림, 빛 띠만 지나갈 땐 아님
    pub fn quick(&self) -> bool {
        self.active && self.on_screen() && self.moving()
    }

    /// 빛 띠와 도는 티어 말고 매 프레임 그릴 게 있음
    fn moving(&self) -> bool {
        self.dirty || self.rise().moving() || self.on_recent() && (self.filter.moving() || self.picks.moving()) || self.board.moving() || self.stats.moving() || self.song_moving() || self.swap.animating() || self.list.moving() || self.played.moving()
            || [&self.nav, &self.menu, &self.line].iter().any(|s| !s.settled_to(1e-3))
            || self.toggles.iter().any(|t| !t.done())
            || self.kinds.moving()
            || self.names.moving()
            || self.telling()
            || self.tips.iter().any(|t| !t.done())
            || self.live.borrow_mut().all().any(|t| t.drawn_at(self.frame) && t.changing()) && !unsafe { IsIconic(self.hwnd) }.as_bool()
    }

    /// 움직이는 동안 프레임마다 부름
    /// 빛 띠나 티어만 움직일 땐 두 번에 한 번, 그것도 띠가 글 위에 있거나 티어 칸이 바뀔 때만 그림
    pub fn step(&mut self) {
        if !self.moving() {
            let now = Instant::now();
            if now - self.last < Duration::from_millis(12) {
                return;
            }
            if self.live.get_mut().all().any(|t| t.moving(self.frame) && t.stale()) {
                return self.paint();
            }
            let was = (self.band, self.turn);
            self.pass(self.lapse(now));
            let lit = [was.0, self.band].into_iter().any(|t| live_text::band_seen(t / LIT_SECS));
            let turned = tier::frame(was.1) != tier::frame(self.turn);
            let changed = self.movers.borrow().iter().any(|m| match m.what { Moving::Tier(_) => turned, Moving::Name(_) | Moving::Perfect => lit });
            if !changed || self.paint_movers() {
                self.last = now;
                return;
            }
            (self.band, self.turn) = was;
        }
        self.paint();
    }

    /// 앞 프레임부터 `now`까지 (초)
    /// 막대가 사라질 때가 지나면 `wake`가 쉰 시간을 못 빼서, 오래 쉬었으면 한 프레임으로 침
    fn lapse(&self, now: Instant) -> f32 {
        Some((now - self.last).as_secs_f32()).filter(|&dt| dt < 0.1).unwrap_or(1.0 / self.max_fps() as f32)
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
            // 자동 등록이나 스크린샷을 끄면 켜져 있던 모양 그대로 흐려짐
            if matches!(SWITCHES[i], Switch::Screenshots | Switch::HideNames) && on.is_none() {
                continue;
            }
            // 못 쓰다가 쓸 수 있게 된 건 켠 게 아니라서 노브가 안 움직임
            if old.is_some() && on.is_some() { motion.go(*on == Some(true)) } else { motion.snap(*on == Some(true)) }
        }
        // 연결하면 같은 자리에 다른 버튼이 와서 섞어 바꾸고 옛 버튼의 호버를 지움
        if self.shown && self.on_link() && self.look.link.linked != look.link.linked {
            self.swap.swap();
            self.hover = None;
        }
        // 토글이 잠기거나 풀릴 때 한 프레임에 튀지 않게 섞음
        if self.shown && self.switches().contains(&AUTO) && self.look.switches[AUTO].1.is_some() != look.switches[AUTO].1.is_some() {
            self.swap.swap();
        }
        self.menu.target = !look.folded as u8 as f32;
        self.kinds.mark(look.kinds.into_iter().chain([look.hard_max]));
        self.names.mark(look.names);
        for (menu, row) in [(&mut self.kinds, AUTO), (&mut self.names, HIDE)] {
            if look.switches[row].1 != Some(true) {
                menu.set_open(false);
            }
        }
        let turned = self.look.version != look.version;
        self.look = look;
        // 확인이 끝나거나 못 보낸 기록이 없어지면 멈춘 커서 밑의 버튼도 바로 반응
        if turned {
            self.look_again();
        }
    }

    /// 트레이 메뉴가 위에 뜸, 앞에서 밀려난 알림은 띄우는 동안 와서 못 받음
    pub fn covered(&mut self) {
        self.rest_memo();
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
        if !matches!(but, Some(Hit::Sift(_))) {
            self.board.menu.set_open(false);
        }
        if !matches!(but, Some(Hit::Kinds(_))) {
            self.kinds.set_open(false);
        }
        if !matches!(but, Some(Hit::Names(_))) {
            self.names.set_open(false);
        }
        self.choosing &= matches!(but, Some(Hit::Group(_) | Hit::Page(Page::Settings)));
    }

    fn reset_menus(&mut self) {
        self.filter.reset();
        self.board.menu.rest();
        if let Some(song) = &mut self.song {
            song.settle();
        }
        self.rise.rest();
        self.played.rise.rest();
        self.played.follow_bans(false);
        self.kinds.reset();
        self.names.reset();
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
        self.visit(Place { page, group, chart: None });
    }

    fn place(&self) -> Place {
        Place { page: self.page, group: self.group, chart: self.song.as_ref().map(|song| song.chart) }
    }

    fn song_moving(&self) -> bool {
        self.song.as_ref().is_some_and(SongPage::moving)
    }

    fn visit(&mut self, to: Place) {
        self.choosing = false;
        let from = self.place();
        if from != to {
            self.trail.0.push(from);
            self.trail.1.clear();
            self.turn(to);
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
        let here = self.place();
        let (behind, ahead) = &mut self.trail;
        let (from, to) = if back { (behind, ahead) } else { (ahead, behind) };
        if let Some(place) = from.pop() {
            to.push(here);
            self.turn(Place { group: if place.page == Page::Settings { place.group } else { self.group }, ..place });
        }
    }

    /// 제목 줄 버튼이 켜져 있는지, 뒤로와 앞으로는 갈 화면이 있을 때만
    fn usable(&self, hit: Hit) -> bool {
        match hit {
            Hit::Back => !self.trail.0.is_empty(),
            Hit::Forward => !self.trail.1.is_empty(),
            _ => true,
        }
    }

    /// 마우스 옆 버튼으로 뒤로나 앞으로 버튼을 누름, 안 넘어갈 때는 거짓
    fn press_side(&mut self, hit: Hit) -> bool {
        // 저장을 못 해 멈췄는데 두 번 눌렀으면 까닭을 보기도 전에 넘어감
        let again = self.stopped.is_some_and(|at| at.elapsed().as_millis() < unsafe { GetDoubleClickTime() }.into());
        if again || !self.usable(hit) || self.down.is_some() || self.swipe.is_some() {
            return false;
        }
        self.down = Some(hit);
        self.close_notes();
        // 앞으로 가서 곡을 열면 목록의 찾던 글이 남으므로 조합 중인 글자부터 넣음
        if self.typing {
            self.finish();
            self.focus(false);
        }
        true
    }

    fn turn(&mut self, Place { page, group, chart }: Place) {
        self.wake();
        self.release();
        self.close_notes();
        self.pick_all(false);
        // 목록과 곡 화면 사이는 찾던 글과 굴린 자리를 그대로 둠
        if self.page != page {
            self.end_search();
            self.board.press(board_filter::Part::Reset);
        }
        self.swap.reset();
        // 톱니에서 뜬 판은 왼쪽 메뉴에 딸린 거라 바뀐 화면 위에서 마저 사라짐
        let chooser = self.chooser;
        self.reset_menus();
        self.stats.settle();
        self.chooser = chooser;
        self.song = chart.map(SongPage::new);
        (self.page, self.group) = (page, group);
        self.nav.target = page as usize as f32;
        // 안 보이던 선은 고른 칸에서 바로 나타남
        if self.groups_shown() == 0.0 {
            self.line.snap(group as f32);
        } else {
            self.line.target = group as f32;
        }
        self.played.tabs.thumb.snap(self.played.tab as f32);
        self.stats.tabs.thumb.snap(self.stats.tab as f32);
        self.board.tabs.snap(self.board.mode.index() as f32);
        self.lay_bars();
        // 키로 옮기면 멈춘 커서 밑에 하위 칸이 생기거나 없어짐
        if let Some(at) = self.cursor {
            self.point(at);
        }
    }

    /// 지금 화면에서 치는 글
    fn find(&self) -> &Find {
        match (&self.song, self.page) {
            (Some(song), _) => song.notes.find(),
            (_, Page::Played) => &self.played.find,
            (_, Page::Board) => &self.board.find,
            _ => &self.find,
        }
    }

    fn find_mut(&mut self) -> &mut Find {
        match self.song {
            Some(ref mut song) => song.notes.find_mut(),
            None => self.list_find(),
        }
    }

    /// 목록에서 찾는 글, 거기서 연 곡 화면을 보는 동안에도
    fn list_find(&mut self) -> &mut Find {
        match self.page {
            Page::Played => &mut self.played.find,
            Page::Board => &mut self.board.find,
            _ => &mut self.find,
        }
    }

    /// 조합 중인 글자를 확정
    fn finish(&mut self) {
        let hwnd = self.hwnd;
        if self.find_mut().search.finish(hwnd) {
            self.typed();
        }
    }

    /// 입력을 시작하거나 끝냄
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
        match &mut self.song {
            Some(song) => song.notes.typed(),
            None => popup::queue_search(self.hwnd, self.find().search.changed()),
        }
    }

    /// 찾던 글을 지우고 입력을 끝냄, 목록은 다음 `refresh`에서 다시 채움
    fn end_search(&mut self) {
        // 그 목록에서 연 곡의 메모를 치는 중일 수 있음
        if self.song.is_none() {
            self.end_typing();
        }
        let _ = unsafe { KillTimer(Some(self.hwnd), popup::TIMER_SEARCH) };
        let find = self.list_find();
        find.search.edit.clear();
        find.commit();
        find.text_scroll.set(0.0);
    }

    fn end_typing(&mut self) {
        // 누른 채로 끝내면 마우스를 움직일 때 다시 입력 중이 됨
        if self.down.is_some_and(Hit::types) {
            self.release();
        }
        let hwnd = self.hwnd;
        self.find_mut().search.finish(hwnd);
        self.focus(false);
    }

    /// 키워드와 메모를 그만 침, 넣지 않은 키워드는 버림
    fn close_notes(&mut self) {
        self.rest_memo();
        if self.song.as_ref().is_some_and(|song| song.notes.field.is_some()) {
            self.end_typing();
        }
        if self.song.as_mut().is_some_and(|song| song.notes.stop()) {
            self.wake();
        }
    }

    /// 곡 화면의 `field`를 치기 시작함, 치던 줄이면 이어서 침
    fn write_note(&mut self, field: Slot) {
        // 조합 중이던 글자는 치던 줄에 들어감
        self.finish();
        if self.song.as_ref().is_none_or(|song| song.notes.field == Some(field)) {
            return;
        }
        // 메모를 끝내며 이 줄을 누른 것까지 풀면 캐럿이 안 놓임
        let down = self.down.take();
        self.rest_memo();
        self.down = down;
        if let Some(song) = &mut self.song {
            let memo = song.memo().to_owned();
            song.notes.start(field, &memo);
        }
        self.focus(true);
    }

    /// 메모를 그만 적음
    pub fn rest_memo(&mut self) {
        if self.song.as_ref().is_none_or(|song| song.notes.field != Some(Slot::Memo)) {
            return;
        }
        self.end_typing();
        if let Some(song) = &mut self.song {
            let chart = song.chart;
            self.unsaved.extend(song.notes.stop_memo().map(|text| (chart, text)));
        }
    }

    /// 적고 난 메모를 저장
    pub fn save_memo(&mut self, popup: &mut Popup) {
        for (chart, text) in std::mem::take(&mut self.unsaved) {
            if let Err(why) = popup.library_mut().set_memo(chart.song, chart.mode, chart.diff, &text) {
                // 다른 채보나 화면, 닫기를 눌러 끝냈으면 떼면서 넘어가 까닭이 안 보임
                use song_page::Part::{Diff, Memo, Mode};
                if matches!(self.down, Some(Hit::Back | Hit::Forward | Hit::Close | Hit::Update | Hit::Page(_) | Hit::Group(_) | Hit::Song(Mode(_) | Diff(_) | Memo(_)))) {
                    self.release();
                    // 두 번 눌렀으면 두 번째에 넘어가 버림
                    self.fleeting = true;
                    self.stopped = Some(Instant::now());
                }
                if let Some(page) = self.song.as_mut().filter(|page| page.chart == chart) {
                    page.notes.tell(Slot::Memo, why);
                }
                self.wake();
            }
        }
    }

    /// 친 키워드를 넣고 이어서 침, 빈 줄이면 그만 침
    fn enter_word(&mut self, popup: &mut Popup) {
        let (word, Some(id)) = (self.find().search.text().trim().to_owned(), self.song.as_ref().map(|song| song.chart.song)) else { return };
        if word.is_empty() {
            return self.close_notes();
        }
        let measure = |word: &str| self.pen().map_or(0.0, |p| p.measure(word, &p.f.item));
        let why = popup.song(id).and_then(|song| popup.keyword_problem(song, &word, measure, self.scale)).or_else(|| popup.change_keywords(id, |words| words.push(word)).err());
        let Some(song) = &mut self.song else { return };
        match why {
            Some(why) => song.notes.tell(Slot::Word, why),
            None => song.notes.take_word(),
        }
        self.focus(true);
    }

    fn remove_word(&mut self, popup: &mut Popup, i: usize) {
        let Some(song) = &mut self.song else { return };
        song.notes.calm();
        if let Err(why) = popup.change_keywords(song.chart.song, |words| popup::remove_word(words, i)) {
            song.notes.tell(Slot::Word, why);
        }
    }

    /// 키워드나 메모를 칠 때만 다른 뜻인 키, 처리했으면 참, `held`는 누른 채 반복된 것
    fn note_key(&mut self, popup: &mut Popup, key: VIRTUAL_KEY, held: bool) -> bool {
        let Some(notes) = self.song.as_mut().map(|song| &mut song.notes).filter(|notes| notes.field.is_some()) else { return false };
        match (key, notes.field) {
            (VK_ESCAPE, _) => self.close_notes(),
            (VK_RETURN, Some(Slot::Memo)) => self.rest_memo(),
            // 누른 채 두면 키워드를 넣자마자 그만 치게 됨
            (VK_RETURN, Some(Slot::Word)) => if !held { self.enter_word(popup) },
            (VK_BACK, Some(Slot::Word)) if notes.find().search.text().is_empty() => {
                if let Some(i) = (!held).then(|| notes.back()).flatten() {
                    self.remove_word(popup, i);
                }
            }
            _ => {
                if notes.unmark() {
                    self.wake();
                }
                return false;
            }
        }
        self.wake();
        true
    }

    /// 편집 키, 처리했으면 참, 입력 중이 아니면 붙여넣기만 받음
    fn edit_key(&mut self, key: VIRTUAL_KEY) -> bool {
        let paste = key == VK_V && unsafe { GetKeyState(VK_CONTROL.0 as i32) } < 0;
        if !self.typing && !paste {
            return false;
        }
        let hwnd = self.hwnd;
        let Some((typed, edited)) = self.find_mut().search.key(hwnd, key) else { return false };
        if typed {
            self.typed();
        } else {
            self.focus(true);
        }
        // 키로 다 지웠으면 기다리지 않고 바로 다 보임
        if edited && self.song.is_none() && self.find().search.text().is_empty() {
            unsafe { SetTimer(Some(self.hwnd), popup::TIMER_SEARCH, 0, None) };
        }
        true
    }

    /// 누른 자리에 가장 가까운 글자 사이로 캐럿을 옮김, `extend`면 선택을 넓힘
    fn place_caret(&mut self, x: f32, extend: bool) {
        let Some(p) = self.pen() else { return };
        let find = self.find();
        let at = p.input_index(&find.search.text(), x - self.field_text().0 + find.text_scroll.get());
        self.find_mut().search.edit.move_to(at, extend);
        self.focus(true);
    }

    // ---------------------------------------------------------------- 자리

    fn px(&self, v: f32) -> f32 {
        (v * self.scale).round()
    }

    /// 지금 화면에서 치는 글을 재고 그림
    fn pen(&self) -> Option<Paint<'_>> {
        self.res.as_ref().map(|res| Paint { g: &res.gfx, f: if self.on_memo() { &res.note_fonts } else { &res.fonts }, s: self.scale })
    }

    fn on_memo(&self) -> bool {
        self.song.as_ref().is_some_and(|song| song.notes.field == Some(Slot::Memo))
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
        Some(rect(left, top, left + self.px(filter::MENU_W), top + self.px(filter::rows_h(GROUPS.len()))))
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

    fn update_button(&self) -> Option<(D2D_RECT_F, String)> {
        let version = self.look.version.newer?;
        let suffix = match self.look.version.install {
            Install::Unknown => return None,
            Install::Downloading => " 받는 중",
            Install::Retry | Install::Page => " 실패",
            _ => "",
        };
        let res = self.res.as_ref()?;
        let text = format!("{version} 업데이트{suffix}");
        let width = unsafe { live_text::width(&res.gfx, &res.fonts.item, &text) }.ok()?.ceil();
        let (right, pad) = (self.px(W - WINDOW_BTN_W * 2.0 - lay::PAD), self.px(lay::PAD));
        let left = right - width - self.px(lay::CHIP_GAP) - self.px(DOWNLOAD_SIZE) - pad;
        Some((rect(left, pad, right + pad, pad + self.px(CELL)), text))
    }

    /// 받는 중에도 글 위에서 창이 끌리지 않게 버튼 자리로 침
    fn bar_hit(&self, at: (f32, f32)) -> Option<Hit> {
        if at.1 >= self.px(BAR_H) { return None; }
        if let Some(b) = self.bar_buttons().into_iter().find(|b| side::inside(&b.3, at)) {
            return Some(b.0);
        }
        let (r, _) = self.update_button()?;
        side::inside(&r, at).then_some(Hit::Update)
    }

    /// 글을 치는 자리
    fn field(&self) -> D2D_RECT_F {
        if let Some(song) = &self.song {
            return song.notes.place(song.spot(self.song_area(), self.scale), self.scale);
        }
        let r = self.wide_field();
        self.rise().place(rect(r.left, r.top, r.right - self.picks.cut(self.scale), r.bottom))
    }

    /// 선택 막대까지 덮는 검색바 자리
    fn wide_field(&self) -> D2D_RECT_F {
        let r = self.full_field();
        rect(r.left, r.top, r.right - self.opener().map_or(0.0, |button| button.beads.bar_cut(self.scale)), r.bottom)
    }

    /// 필터 버튼까지 덮는 검색바 자리
    fn full_field(&self) -> D2D_RECT_F {
        let r = self.bar_row();
        let left = if self.on_board() { self.modes_rect().right + self.px(lay::BTN_GAP) } else { r.left };
        rect(left, r.top, r.right, r.bottom)
    }

    fn modes_rect(&self) -> D2D_RECT_F {
        let r = self.bar_row();
        rect(r.left, r.top, r.left + self.px(MODES_W), r.bottom)
    }

    /// 검색바와 그 옆의 것이 놓이는 줄
    fn bar_row(&self) -> D2D_RECT_F {
        let bottom = self.px(H - lay::INSET);
        rect(self.menu_w() + self.px(lay::INSET), bottom - self.px(FIELD_H), self.px(W - lay::INSET), bottom)
    }

    /// 검색바를 그림으로 둘 때의 자리, 테두리가 바 밖으로 조금 나감
    fn field_area(&self, p: &Paint) -> D2D_RECT_F {
        let (r, out) = (self.bar_row(), p.px(lay::INSET));
        rect(r.left - out, r.top - out, r.right + out, r.bottom + out)
    }

    /// 검색바 글 자리의 왼쪽과 폭, 아이콘 가운데는 둥근 끝의 중심이고 바가 줄 왼쪽 끝에서 시작하면 글은 곡 제목과 같은 세로선
    fn field_text(&self) -> (f32, f32) {
        let r = self.field();
        if self.song.is_some() {
            let x = r.left - BEARING;
            return (x, r.right - x);
        }
        let x = r.left + self.px((FIELD_H + CELL_ICON) / 2.0 + 13.0);
        (x, r.right - self.px(FIELD_H / 2.0) - x)
    }

    /// 검색바가 있는 화면, 기록이 없어 아직 안 뜬 것도 침 (`has_bar`)
    fn bar(&self) -> Option<Page> {
        (self.on_list() || self.has_modes()).then_some(self.page)
    }

    /// 등록하거나 친 기록이 없으면 찾을 것도 없어서 검색바가 없음, 그동안 친 글도 안 받음
    fn has_bar(&self) -> bool {
        self.bar().is_some() && self.rise().on
    }

    /// 곡 화면은 검색바가 없고 키워드와 메모를 눌러야 침
    fn can_type(&self) -> bool {
        self.song.as_ref().map_or_else(|| self.has_bar(), |song| song.notes.field.is_some())
    }

    fn caret(&self) -> bool {
        self.typing && self.active && popup::caret_on(self.caret_t0, Instant::now())
    }

    fn rise(&self) -> &Rise {
        match self.bar() {
            Some(Page::Recent) => &self.rise,
            Some(Page::Played) => &self.played.rise,
            _ => &self.steady,
        }
    }

    /// 바 오른쪽의 필터 버튼
    fn opener(&self) -> Option<&Opener> {
        match self.bar()? {
            Page::Recent => Some(&self.filter.button),
            Page::Board => Some(&self.board.menu.button),
            _ => None,
        }
    }

    /// 등록한 기록을 이룬 것과 한 번에 보이게 목록을 `HOLD_MS`까지 그대로 둠, 안 보고 있으면 기다릴 까닭이 없음
    /// `serial`은 등록 직전 내역의 차례, 아직 안 보인 앞의 기록이 있으면 그것까지 더 오래 가려짐
    pub(crate) fn hold(&self, serial: usize) -> bool {
        self.made.serial == serial && self.on_screen() && self.on_recent() && unsafe { SetTimer(Some(self.hwnd), TIMER_HOLD, HOLD_MS, None) } != 0
    }

    /// 최근 등록에서 곡 화면을 안 연 상태
    fn on_recent(&self) -> bool {
        self.page == Page::Recent && self.song.is_none()
    }

    fn played_shown(&self) -> bool {
        self.page == Page::Played && self.song.is_none()
    }

    fn on_plays(&self) -> bool {
        self.tabbed() && self.played.tab == PLAYS
    }

    fn on_matches(&self) -> bool {
        self.played_shown() && !self.on_plays()
    }

    fn on_board(&self) -> bool {
        self.page == Page::Board && self.song.is_none()
    }

    /// 곡 데이터가 아직 없으면 성과표에 버튼을 고르는 판과 검색바도 없음
    fn has_modes(&self) -> bool {
        self.on_board() && self.board.any
    }

    fn on_stats(&self) -> bool {
        self.page == Page::Stats && self.song.is_none()
    }

    /// `List`에 담은 줄이 보임
    fn on_list(&self) -> bool {
        self.on_recent() || self.on_plays()
    }

    /// 설정에서 최근 플레이를 끄면 손잡이도 없음
    fn tabbed(&self) -> bool {
        self.played_shown() && self.played.made.on
    }

    /// 맨 위 넓은 탭의 칸 수, 없는 화면은 0
    fn tab_count(&self) -> usize {
        if self.tabbed() {
            TABS.len()
        } else if self.on_stats() && self.stats.any {
            side::TABS.len()
        } else {
            0
        }
    }

    fn tabs_rect(&self) -> D2D_RECT_F {
        rect(self.menu_w() + self.px(lay::INSET), self.px(TABS_TOP), self.px(W - lay::INSET), self.px(TABS_TOP + lay::TAB_H))
    }

    /// 마이페이지 줄의 버튼, 토큰을 복사하는 곳이라 연결 줄보다 위
    fn my_page_button(&self) -> D2D_RECT_F {
        self.button_at(Self::line_top(0))
    }

    /// 위쪽이 `top` (DIP)인 줄의 오른쪽 버튼
    fn button_at(&self, top: f32) -> D2D_RECT_F {
        let (right, top) = (self.px(W - lay::INSET), self.px(top + 2.0));
        rect(right - self.px(lay::BUTTON_W), top, right, top + self.px(lay::BUTTON_H))
    }

    /// 보일 기록이 없음, 접힌 줄은 안 보이게 되고도 잠깐 목록에 남음
    fn is_bare(&self) -> bool {
        if self.on_matches() {
            return self.played.matches.is_empty();
        }
        if self.on_board() {
            return self.board.is_empty();
        }
        if self.on_stats() {
            return !self.stats.any;
        }
        let list = self.listed().0;
        self.on_list() && list.rows() == 0 && visible(list, self.list_rect(), self.scale).next().is_none()
    }

    /// 곡 데이터 안내가 나올 수 있는 자리, 검색으로 안 나온 건 데이터가 없어서가 아님
    fn has_notice(&self) -> bool {
        self.is_bare() && !self.has_bar()
    }

    /// 안내가 바뀌는 중
    fn telling(&self) -> bool {
        self.notice != self.look.notice || self.bare.iter().any(|t| !t.done())
    }

    fn settle_notice(&mut self) {
        self.notice = self.look.notice;
        self.bare[0].snap(1.0);
        self.bare[1].snap(0.0);
    }

    /// 안내마다 높이가 달라 섞으면 글이 겹쳐서, 옛 안내가 다 빠진 뒤 새 안내가 들어옴
    fn step_notice(&mut self) {
        if !self.has_notice() {
            return self.settle_notice();
        }
        let [shown, lift] = &mut self.bare;
        let go = |t: &mut Tween, to| t.go(to, SWAP.secs, SWAP_EASE);
        if shown.target() == 0.0 {
            if shown.done() {
                self.notice = self.look.notice;
                lift.snap(SWAP.rise);
                go(shown, 1.0);
                go(lift, 0.0);
            }
        } else if self.notice != self.look.notice {
            go(shown, 0.0);
            go(lift, -SWAP.rise);
        }
    }

    /// 안내의 버튼, 사라지는 중이거나 반도 안 나타났으면 없음
    fn notice_button(&self) -> Option<D2D_RECT_F> {
        let [shown, _] = &self.bare;
        let notice = self.notice.filter(|_| self.has_notice() && shown.target() == 1.0 && shown.value() >= 0.5)?;
        if notice == DataNotice::Outdated && !self.look.version.install.enabled() { return None; }
        self.notice_place(notice).1
    }

    /// 안내 글의 위쪽과 버튼 자리 (px), 둘을 한 덩어리로 빈 자리 가운데에 둠
    fn notice_place(&self, notice: DataNotice) -> (f32, Option<D2D_RECT_F>) {
        let (area, below, w) = (self.list_rect(), NOTICE_H + lay::INSET, self.px(lay::CARD_BTN_W));
        let button = notice.text(self.look.version.install).2.is_some();
        let top = ((area.top + area.bottom - self.px(if button { below + lay::BUTTON_H } else { NOTICE_H })) / 2.0).round();
        let (x, y) = (((area.left + area.right - w) / 2.0).round(), top + self.px(below));
        (top, button.then(|| rect(x, y, x + w, y + self.px(lay::BUTTON_H))))
    }

    /// 그 아래 연결 줄, 성과 등록 창의 연결 시트를 이 창의 줄 간격으로 씀
    fn sheet(&self) -> D2D_RECT_F {
        rect(self.menu_w(), self.px(BAR_H + lay::ROW_H), self.px(W), self.px(H))
    }

    /// 화면의 `i`번째 줄 위쪽 (DIP)
    fn line_top(i: usize) -> f32 {
        BAR_H + lay::INSET + lay::ROW_H * i as f32
    }

    /// 설정 줄 `i`의 위쪽 (DIP), 고른 하위 칸의 첫 줄부터 셈
    fn switch_top(&self, i: usize) -> f32 {
        Self::line_top(i.saturating_sub(self.switches().start))
    }

    /// 기타의 토글 바로 아래 줄, 다른 하위 칸이면 None
    fn version_top(&self) -> Option<f32> {
        (self.page == Page::Settings && self.group == GROUPS.len() - 1).then(|| self.switch_top(SWITCHES.len()))
    }

    fn switch_rect(&self, i: usize) -> D2D_RECT_F {
        let (right, cy) = (self.px(W - lay::INSET), self.px(self.switch_top(i) + 2.0 + lay::BUTTON_H / 2.0));
        rect(right - self.px(lay::TOGGLE_W), cy - self.px(lay::TOGGLE_H / 2.0), right, cy + self.px(lay::TOGGLE_H / 2.0))
    }

    fn info_rect(&self, i: usize) -> Option<D2D_RECT_F> {
        SWITCHES[i].tip()?;
        let p = self.pen()?;
        Some(p.info_rect(SWITCHES[i].name(), self.menu_w() + p.px(lay::INSET), (p.px(self.switch_top(i) - 2.0), p.px(20.0))))
    }

    /// 바로 위 줄의 종류 버튼과 같은 모양
    fn folder_button(&self) -> Option<D2D_RECT_F> {
        let p = self.pen()?;
        Some(kind_menu::beside(self.switch_rect(SHOTS), p.measure(FOLDER, &p.f.item).ceil() + p.px(lay::PAD) * 2.0, self.scale))
    }

    fn on_link(&self) -> bool {
        self.page == Page::Settings && self.group == LINK
    }

    /// 지금 화면에 있는 설정 줄
    fn switches(&self) -> Range<usize> {
        if self.page == Page::Settings { GROUPS[self.group].1.clone() } else { 0..0 }
    }

    fn hit(&self, at: (f32, f32)) -> Option<Hit> {
        if let Some(hit) = self.bar_hit(at) {
            return (hit != Hit::Update || self.look.version.install != Install::Downloading).then_some(hit);
        }
        self.content_hit(at)
    }

    fn content_hit(&self, at: (f32, f32)) -> Option<Hit> {
        let inside = |r: D2D_RECT_F| side::inside(&r, at);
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
        if let Some(song) = &self.song {
            if song.scroll.over(at) {
                return Some(Hit::Scroll);
            }
            return song.hit(at, self.song_area(), self.scale).filter(|_| inside(self.content_rect())).map(Hit::Song);
        }
        let recent = self.on_recent();
        // 메뉴가 떠 있거나 고른 줄이 있을 때 누르면 그것부터 닫거나 풀고 끝남
        let first = self.filter.button.open || self.board.menu.button.open || self.choosing || recent && self.has_picks();
        if self.has_modes() {
            if let Some(part) = self.board.menu.hit(at, self.full_field(), self.scale) {
                return Some(Hit::Sift(part));
            }
        }
        if let Some(part) = self.filter.hit(at, self.full_field(), self.scale).filter(|_| recent && (self.rise.on || self.alone)) {
            return Some(Hit::Filter(part));
        }
        // 덜 갈라져서 겹친 데는 검색바가 먼저
        if self.has_bar() && inside(self.field()) {
            return Some(Hit::Search);
        }
        if let Some(part) = self.picks.hit(at, self.wide_field(), self.scale).filter(|_| recent) {
            return Some(Hit::Picks(part));
        }
        let (tabs, cells) = (self.tabs_rect(), self.tab_count());
        if cells > 0 && inside(tabs) {
            return Some(Hit::Tab(popup::segment_at(&tabs, at.0, cells)));
        }
        let modes = self.modes_rect();
        if self.has_modes() && inside(modes) {
            return Some(Hit::Mode(Mode::ALL[popup::segment_at(&modes, at.0, Mode::ALL.len())]));
        }
        if self.scroll().is_some_and(|scroll| scroll.over(at)) {
            return Some(Hit::Scroll);
        }
        if !first && self.notice_button().is_some_and(inside) {
            return Some(Hit::Notice);
        }
        if !first && self.on_board() {
            return self.board.at(at, self.rows_rect(), self.scale).map(|chart| Hit::Row(RowId::Cell(chart)));
        }
        if !first && self.on_stats() {
            return self.stats.at(at, self.content_rect(), self.scale).map(Hit::Stats);
        }
        if !first && self.on_list() {
            return self.row_at(at).and_then(|i| row_id(&self.listed().0.items[i])).map(Hit::Row);
        }
        if !first && self.on_matches() && inside(self.list_rect()) {
            let mut rows = self.seen_matches().flat_map(|(m, y)| self.match_rows(m, y));
            return rows.find(|(r, ..)| inside(*r)).and_then(|(_, id, ..)| id).map(Hit::Row);
        }
        if self.switches().contains(&AUTO) {
            let enabled = self.look.switches[AUTO].1 == Some(true);
            if let Some(part) = self.kinds.hit(at, self.switch_rect(AUTO), self.scale).filter(|&part| enabled || part == kind_menu::Part::Body) {
                return Some(Hit::Kinds(part));
            }
        }
        if self.switches().contains(&HIDE) {
            let enabled = self.look.switches[HIDE].1 == Some(true);
            if let Some(part) = self.names.hit(at, self.switch_rect(HIDE), self.scale).filter(|&part| enabled || part == kind_menu::Part::Body) {
                return Some(Hit::Names(part));
            }
        }
        if self.switches().contains(&SHOTS) && self.folder_button().is_some_and(inside) {
            return Some(Hit::Folder);
        }
        if self.version_top().is_some_and(|top| inside(self.button_at(top))) {
            let install = self.look.version.install;
            return install.enabled().then_some(Hit::Version(install != Install::Unknown));
        }
        if let Some(i) = self.switches().find(|&i| self.info_rect(i).is_some_and(|r| inside(popup::info_zone(r, self.scale)))) {
            return Some(Hit::Info(i));
        }
        if let Some(i) = self.switches().find(|&i| self.look.switches[i].1.is_some() && inside(popup::toggle_zone(self.switch_rect(i), self.scale))) {
            return Some(Hit::Switch(i));
        }
        if !self.on_link() {
            return None;
        }
        if inside(self.my_page_button()) {
            return Some(Hit::MyPage);
        }
        self.look.link.hit((&self.sheet(), lay::ROW_H), self.scale, at).map(Hit::Link)
    }

    fn point(&mut self, at: (f32, f32)) {
        self.cursor = Some(at);
        // 쓰는 동안 지나가는 버튼은 못 누름
        let hover = self.hit(at).filter(|hit| self.swipe.is_none() || matches!(hit, Hit::Row(_)));
        if self.hover != hover {
            self.wake();
            self.hover = hover;
            let shape = if hover.is_some_and(Hit::types) { IDC_IBEAM } else { IDC_ARROW };
            unsafe { SetCursor(LoadCursorW(None, shape).ok()) };
        }
    }

    fn follow(&mut self, at: (f32, f32)) {
        self.point(at);
        if self.on_recent() {
            let part = if let Some(Hit::Filter(part)) = self.hover { Some(part) } else { None };
            self.filter.track(at, part, self.full_field(), self.scale);
            if self.filter.moving() {
                self.wake();
            }
        } else if self.on_board() {
            let part = if let Some(Hit::Sift(part)) = self.hover { Some(part) } else { None };
            self.board.menu.track(at, part, self.full_field(), self.scale);
            if self.board.moving() {
                self.wake();
            }
        } else if self.kinds.open {
            let part = if let Some(Hit::Kinds(part)) = self.hover { Some(part) } else { None };
            self.kinds.track(at, part, self.switch_rect(AUTO), self.scale);
            if self.kinds.moving() {
                self.wake();
            }
        }
    }

    /// 가만히 있는 커서 밑이 바뀌었으면 거기에 맞춤
    /// 커서가 옮겨 간 게 아니라서, 닫은 옆 판 자리에 남아 있어도 앞 판까지 닫지 않음
    fn look_again(&mut self) {
        if let Some(at) = self.cursor.filter(|_| self.down.is_none()) {
            self.point(at);
        }
    }

    /// 줄 수가 바뀌면 커서를 다시 보기 전에 부름, 안 그러면 막대 위의 커서가 줄에 있는 걸로 보임
    fn lay_bars(&mut self) {
        let (span, on_bar) = (self.span(), self.hover == Some(Hit::Scroll));
        let (recent, plays, board) = (self.on_recent(), self.on_plays(), self.on_board());
        self.list.scroll.lay(span.filter(|_| recent), on_bar);
        self.played.list.scroll.lay(span.filter(|_| plays), on_bar);
        self.played.scroll.lay(self.matches_span(), on_bar);
        self.board.scroll.lay(span.filter(|_| board), on_bar);
        self.lay_song_bar();
    }

    /// 칩을 재야 전체 높이가 나와서 잰 뒤에도 부름
    fn lay_song_bar(&mut self) {
        let (area, s, on_bar) = (self.content_rect(), self.scale, self.hover == Some(Hit::Scroll));
        if let Some(song) = &mut self.song {
            song.scroll.lay(Some(Span::new(area, song.full(s), s)), on_bar);
        }
    }

    /// 목록을 끝까지 내린 자리, 마지막 줄이 떠 있는 바 위까지 올라옴
    fn scroll_end(&self) -> f32 {
        self.list.scroll_max(self.px(lay::ROW_H), ROWS)
    }

    /// 손잡이와 곡 화면은 제목 줄 바로 아래부터
    fn content_rect(&self) -> D2D_RECT_F {
        rect(self.menu_w(), self.px(BAR_H), self.px(W), self.px(H))
    }

    /// 굴린 만큼 올라간 곡 화면
    fn song_area(&self) -> D2D_RECT_F {
        let (r, up) = (self.content_rect(), self.song.as_ref().map_or(0.0, |song| song.scroll.drawn()));
        rect(r.left, r.top - up, r.right, r.bottom - up)
    }

    /// 목록이 시작하는 자리 (DIP), 이 위로 올라간 줄은 가려짐
    fn list_edge(&self) -> f32 {
        if self.tabbed() {
            PLAYED_TOP
        } else {
            BAR_H
        }
    }

    fn list_rect(&self) -> D2D_RECT_F {
        D2D_RECT_F { top: self.px(self.list_edge()), ..self.content_rect() }
    }

    /// 맨 위로 올렸을 때 첫 줄 자리
    fn list_top(&self) -> f32 {
        self.px(self.list_edge() + lay::PAD)
    }

    /// 지금 화면의 목록과 다 보이는 줄 수
    fn listed(&self) -> (&List, usize) {
        if self.on_plays() { (&self.played.list, TABBED_ROWS) } else { (&self.list, ROWS) }
    }

    fn listed_mut(&mut self) -> &mut List {
        if self.on_plays() { &mut self.played.list } else { &mut self.list }
    }

    /// 지금 화면에서 내리는 것, 통계는 늘 다 보여서 없음
    fn scroll(&self) -> Option<&Scroll> {
        if let Some(song) = &self.song {
            Some(&song.scroll)
        } else if self.on_matches() {
            Some(&self.played.scroll)
        } else if self.on_board() {
            Some(&self.board.scroll)
        } else {
            self.on_list().then(|| &self.listed().0.scroll)
        }
    }

    /// `List`가 아닌 것의 굴린 자리와 한 칸, 한 화면, 끝까지 내린 자리
    fn stepped(&mut self) -> Option<(&mut Scroll, f32, f32, f32)> {
        let (row_h, step, end) = (self.px(lay::ROW_H), self.px(MATCH_STEP), self.matches_end());
        let (area, s) = (self.content_rect(), self.scale);
        if self.song.is_some() {
            let view = area.bottom - area.top;
            let song = self.song.as_mut()?;
            let end = (song.full(s) - view).max(0.0);
            Some((&mut song.scroll, row_h, view - row_h, end))
        } else if self.on_matches() {
            Some((&mut self.played.scroll, step, step, end))
        } else if self.on_board() {
            let end = self.board.end(ROWS, row_h);
            Some((&mut self.board.scroll, row_h, row_h * ROWS as f32, end))
        } else {
            None
        }
    }

    fn span(&self) -> Option<Span> {
        (self.on_list() || self.on_board()).then(|| {
            let row_h = self.px(lay::ROW_H);
            let full = if self.on_board() { self.board.full(row_h) } else { self.listed().0.full(row_h) };
            Span::new(self.rows_rect(), full, self.scale)
        })
    }

    /// 바와 검색바 사이에 다 보이는 줄
    fn rows_rect(&self) -> D2D_RECT_F {
        let (top, rows) = (self.list_top(), self.listed().1);
        rect(self.menu_w(), top, self.px(W), top + self.px(lay::ROW_H) * rows as f32)
    }

    /// 바 위아래 틈에도 줄이 비치는데 거기서 누르면 가려진 줄이 골라져서 다 보이는 줄만
    fn row_at(&self, at: (f32, f32)) -> Option<usize> {
        let list = self.listed().0;
        list.at(self.list_top() - list.scroll.value, self.px(lay::ROW_H), at.1).filter(|_| side::inside(&self.rows_rect(), at))
    }

    fn open_row(&mut self, id: RowId) {
        let (RowId::Item(_, chart) | RowId::Match(_, _, chart) | RowId::Cell(chart)) = id;
        self.visit(Place { chart: Some(chart), ..self.place() });
    }

    /// 밝혀 둔 키워드가 창 밖으로 나간 뒤 Backspace에 지워지지 않게 표시를 거둠
    fn unmark_word(&mut self) {
        if let Some(song) = &mut self.song {
            song.notes.unmark();
        }
    }

    fn scroll_by(&mut self, delta: i32) -> bool {
        self.wake();
        self.unmark_word();
        if let Some((scroll, step, _, end)) = self.stepped() {
            let (steps, was) = (scroll.steps(delta), scroll.target);
            scroll.go(was + steps as f32 * step, end);
            return scroll.target != was;
        }
        let ((list, rows), row_h) = (self.listed(), self.px(lay::ROW_H));
        let end = list.scroll_max(row_h, rows);
        self.listed_mut().wheel_by(delta, row_h, end)
    }

    /// 막대를 잡거나, 막대가 없는 데를 눌러 한 화면 넘김
    fn press_bar(&mut self, y: f32) {
        self.unmark_word();
        if let Some((scroll, _, page, end)) = self.stepped() {
            let pages = scroll.press(y) as f32;
            scroll.go(scroll.target + pages * page, end);
            return;
        }
        let (rows, row_h) = (self.listed().1, self.px(lay::ROW_H));
        self.listed_mut().press(y, row_h, rows);
    }

    // ---------------------------------------------------------------- 최근 플레이

    /// 끝까지 내리면 마지막 판이 맨 위에 옴
    fn matches_end(&self) -> f32 {
        self.px(MATCH_STEP) * self.played.matches.len().saturating_sub(1) as f32
    }

    fn matches_span(&self) -> Option<Span> {
        let area = rect(self.menu_w(), self.list_top(), self.px(W), self.px(H - lay::PAD));
        self.on_matches().then(|| Span::new(area, area.bottom - area.top + self.matches_end(), self.scale))
    }

    /// 조금이라도 보이는 판과 그 위쪽
    fn seen_matches(&self) -> impl Iterator<Item = (&MatchLook, f32)> + '_ {
        let (top, step, h, area) = (self.list_top() - self.played.scroll.drawn(), self.px(MATCH_STEP), self.px(MATCH_H), self.list_rect());
        let tops = self.played.matches.iter().enumerate().map(move |(i, m)| (m, top + step * i as f32));
        tops.filter(move |(_, y)| y + h > area.top && *y < area.bottom)
    }

    fn match_rows<'a>(&self, m: &'a MatchLook, y: f32) -> impl Iterator<Item = (D2D_RECT_F, Option<RowId>, Option<&'a RowLook>, bool)> {
        let (area, top, h) = (self.list_rect(), y + self.px(CELL), self.px(lay::ROW_H));
        m.songs.iter().enumerate().map(move |(i, (look, banned))| {
            let y = top + h * i as f32;
            let id = look.as_ref().and_then(|row| row.open).map(|chart| RowId::Match(m.at, i, chart));
            (rect(area.left, y, area.right, y + h), id, look.as_ref(), *banned)
        })
    }

    /// 위쪽이 `y`인 판의 불투명도, 내린 자리만 따라가서 넘기는 동안 이어서 밝아짐
    fn match_alpha(&self, y: f32) -> f32 {
        1.0 - BELOW_FADE * ((y - self.list_top()) / self.px(MATCH_STEP)).clamp(0.0, 1.0)
    }

    fn pick_tab(&mut self, tab: usize) {
        if self.played.tab != tab {
            self.end_search();
            self.played.rise.rest();
            self.played.tab = tab;
            self.played.tabs.thumb.go(tab as f32);
        }
    }

    /// 끄면 만들어 둔 줄도 같이 비움, 고른 칸은 다시 켤 때까지 남음
    /// 남겨 두면 지운 판이 그대로 보이고, 다시 켰을 때 전에 내려 둔 자리부터 보임
    pub fn forget_played(&mut self) {
        self.played.matches.clear();
        self.played.scroll.reset();
        self.played.list.renew();
    }

    /// 이 화면을 볼 때만 쌓인 판과 곡을 따라감, 고른 칸에 보이는 것만 만듦
    fn follow_played(&mut self, played: &Played, popup: &Popup, now: u64) {
        if !self.played_shown() {
            self.played.away = true;
            return;
        }
        let back = std::mem::take(&mut self.played.away);
        let tab = self.played.tab;
        let at: Vec<_> = if tab == PLAYS { played.plays.iter().map(|p| p.at).collect() } else { played.matches.iter().map(|m| m.at).collect() };
        let times = at.into_iter().map(|at| varchive::ago(at, now)).collect();
        let made = PlayedMade { serial: played.serial, on: popup.played, tab, find_rev: popup.find_rev, times };
        // 곡 칸에서만 찾음, 판을 볼 때까지 따르면 곡 칸에 갈 때까지 매번 다시 만듦
        let refind = tab == PLAYS && std::mem::take(&mut self.played.find.refind);
        if self.played.made == made && !refind {
            return;
        }
        self.wake();
        // 보고 있을 때 쌓인 것만 최근 등록처럼 밀며 들어옴
        let watched = self.on_screen() && !back && !refind && (self.played.made.on, self.played.made.tab) == (made.on, tab);
        let songs: HashMap<_, _> = popup.songs().iter().map(|s| (s.id, s)).collect();
        let (row_h, step) = (self.px(lay::ROW_H), self.px(MATCH_STEP));
        let view = &mut self.played;
        view.tabs.counts = [played.matches.len(), played.plays.len()];
        if tab == PLAYS {
            view.rise.go(!played.plays.is_empty(), watched);
            // 찾은 결과는 처음부터 보임
            if refind {
                view.list.renew();
            }
            view.find.search.run(popup, popup.mode_choice, played.plays.iter().map(|p| p.chart.song));
            let shown = played.plays.iter().zip(&made.times).filter(|(p, _)| view.find.search.keeps(p.chart));
            let rows = shown.map(|(p, ago)| (p.at as usize, Row::Review(p.chart), played_row(p.chart, &songs, |floor| (floor, ago.clone())))).collect();
            view.list.merge(rows, watched, row_h);
            let end = view.list.scroll_max(row_h, TABBED_ROWS);
            view.list.fit(end);
        } else {
            // 내려 둔 채 새 판이 쌓여도 곡 목록처럼 보던 판이 그대로 있음
            let fresh = played.matches.iter().position(|m| Some(m.at) == view.newest).unwrap_or(played.matches.len()) as f32 * step;
            // 막대를 잡고 있으면 자리를 막대가 정함
            let fresh = if view.scroll.held() { 0.0 } else { fresh };
            if view.scroll.target > 0.0 {
                view.scroll.value += fresh;
                view.scroll.target += fresh;
            } else if watched && fresh > 0.0 {
                view.scroll.tune(popup::SCROLL_SPRING);
                view.scroll.value += fresh;
            }
            let below = |floor: Option<f32>| (None, floor.map_or_else(String::new, |f| format!("{f:.1}층")));
            view.matches = played.matches.iter().zip(&made.times).map(|(m, ago)| {
                let row = |i: usize| m.lineup.songs[i].and_then(auto_record::chart).map(|chart| played_row(chart, &songs, below));
                MatchLook { at: m.at, ago: ago.clone(), mine: m.lineup.mine, songs: std::array::from_fn(|i| (row(i), m.lineup.bans[i])) }
            }).collect();
            // 앞 판의 시각과 견줘 새 판을 가려서 `newest`보다 먼저
            view.follow_bans(watched);
            view.newest = view.matches.first().map(|m| m.at);
        }
        view.made = made;
        // 끄면 비워져서 끝이 당겨짐
        let end = self.matches_end();
        if self.played.scroll.target > end {
            self.played.scroll.snap(end);
        }
        self.lay_bars();
        // 멈춘 커서 밑에 손잡이나 검색바가 생기거나 없어짐
        self.look_again();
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
        self.look_again();
    }

    /// 누른 줄을 뒤집고 뗄 때까지 지나가는 줄도 같은 쪽으로
    fn begin_swipe(&mut self, at: (f32, f32)) {
        if !self.on_recent() || !self.swap.fresh() || self.hit(at).is_some_and(|hit| !matches!(hit, Hit::Row(_))) {
            return;
        }
        let Some(i) = self.row_at(at) else { return };
        self.close_menus(None);
        let mut swipe = Swipe::new(self.list.items[i].id, !self.list.items[i].picked);
        swipe.down = Some(at.1);
        self.swipe = Some(swipe);
        self.cursor = Some(at);
        unsafe { SetCapture(self.hwnd) };
        self.swipe_to(i);
        self.list.stop((self.list_top(), at.1), self.px(lay::ROW_H), self.scroll_end());
    }

    fn swipe_to(&mut self, i: usize) {
        let (Some(swipe), to) = (&mut self.swipe, self.list.items[i].id) else { return };
        let rows = self.list.items.iter_mut().filter(|it| it.live()).map(|it| (it.id, &mut it.picked));
        if swipe.reach(to, rows, |picked, on| *picked = on) {
            self.wake();
            self.look_again();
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
        self.still = None;
        let now = Instant::now();
        let dt = self.lapse(now);
        self.last = now;
        // 가만히 있는 커서 밑으로 메뉴나 다른 줄이 오거나, 왼쪽 메뉴를 접어 내용이 밀려날 수 있음, 이번에 멈춰도 멈춘 자리로 다시 봄
        let moving = self.rise().moving() || self.on_recent() && (self.filter.moving() || self.picks.moving() || self.list.moving()) || self.board.moving() || self.played.moving() || self.song_moving() || self.kinds.moving() || self.names.moving()
            || matches!(self.hover, Some(Hit::Group(_) | Hit::Chooser | Hit::Song(song_page::Part::Note(_)))) || !self.menu.settled_to(1e-3) || self.telling();
        self.lay_bars();
        self.list.step(dt);
        self.played.step(dt);
        for spring in [&mut self.nav, &mut self.menu, &mut self.line] {
            spring.step(dt);
        }
        filter::fade(&mut self.groups, self.page == Page::Settings);
        filter::fade(&mut self.chooser, self.choosing);
        // 다 나타나거나 사라진 모습까지 그림, 커서를 다시 본 뒤에 재면 그 사이 끝나서 옛 호버가 남을 수 있음
        let fading = self.rise().moving() || self.telling() || self.swap.animating() || !self.groups.done() || !self.chooser.done() || self.song_moving() || self.stats.moving();
        let memo = if let Some(Hit::Song(song_page::Part::Memo(diff))) = self.hover { Some(diff) } else { None };
        if let Some(song) = &mut self.song {
            song.step(dt, memo, self.scale);
        }
        self.toggles.iter_mut().for_each(|t| t.step(dt));
        self.kinds.step();
        self.names.step();
        self.step_notice();
        if self.on_recent() {
            self.rise.step(dt);
            if self.rise.past(popup::BEAD_STAGGER.as_secs_f32()) {
                self.filter.button.beads.update(now, Some(true), false);
            }
            self.filter.button.beads.step_reveal(dt);
            let picked = self.picked().count();
            self.picks.step(dt, picked, picked == self.list.rows(), self.scale);
            // 바와 막대가 사라지고 남은 버튼은 밀 것이 없음
            self.filter.button.beads.nudge.target = if self.rise.on { self.picks.push(self.scale) } else { 0.0 };
            self.filter.step(dt, self.scale);
        }
        self.board.step(dt, self.scale);
        if self.on_stats() {
            // 쉬거나 안 보일 땐 창을 여러 번 그리지 않게 바로 바꿈
            if self.resting || !self.on_screen() {
                self.stats.settle();
            }
            self.stats.step(dt, self.content_rect(), self.scale);
        }
        if moving {
            self.look_again();
        }
        self.pass(dt);
        self.frame += 1;
        self.live.get_mut().all().for_each(|t| t.step(dt));
        for i in 0..self.inks.len() {
            // 느리게 출발해서 지나가는 칸은 거의 안 밝아짐, 바로 바꾸면 위아래로 오갈 때 깜빡여 보임
            self.inks[i].go(self.ink(i), popup::QUICK_SECS, Ease::STANDARD);
        }
        for (fill, page) in self.fills.iter_mut().zip(PAGES) {
            // 글 밝기와 같은 시간에 같은 모양으로 바뀜
            fill.go((self.page == page.0) as u8 as f32, popup::QUICK_SECS, Ease::STANDARD);
        }
        for i in 0..self.tips.len() {
            filter::fade(&mut self.tips[i], self.page == Page::Settings && self.hover == Some(Hit::Info(i)));
        }
        // 밝기와 채움은 시계를 따라가서, 그리기가 밀린 사이 끝나도 끝 모습까지 한 번 더 그림
        self.dirty = fading || self.inks.iter().chain(&self.fills).any(|t| !t.done());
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
                None => (Gfx::new(self.hwnd, w, h, self.max_fps(), None)?, HashMap::new(), HashMap::new()),
            };
            let fonts = Fonts::new(&gfx, s)?.with_small_input();
            let note_fonts = fonts.in_place();
            let [badges, jacket_badges] = [lay::RATE_BADGE, lay::BADGE].map(|size| popup::badge_bitmaps(&gfx, size, s));
            let cross = cross(&gfx.factory)?;
            self.res = Some(Res { gfx, fonts, note_fonts, badges, jacket_badges, jackets, tiers, cross, scale: s, rolled: RefCell::new(None) });
        }
        if let Some(res) = &self.res {
            res.gfx.pace(self.hwnd, self.max_fps());
        }
        let area = self.list_rect();
        let songs: Vec<_> = if let Some(song) = &self.song {
            vec![song.chart.song]
        } else if self.on_matches() {
            self.seen_matches().flat_map(|(m, _)| &m.songs).filter_map(|(look, _)| Some(look.as_ref()?.song)).collect()
        } else if self.on_board() {
            self.board.seen(area, self.list_top(), self.scale).flat_map(|(i, _)| self.board.charts(i)).map(|chart| chart.song).collect()
        } else if self.on_list() {
            let list = self.listed().0;
            visible(list, area, s).map(|b| list.items[b.index].look.song).collect()
        } else {
            Vec::new()
        };
        if let Some(res) = &mut self.res {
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
        let blob = self.lay_field()?;
        let Some(res) = &self.res else { return Ok(()) };
        let p = Paint { g: &res.gfx, f: &res.fonts, s };
        let (g, dc) = (p.g, &p.g.dc);
        self.bake(&p, res, blob.as_ref())?;
        unsafe {
            // 번지며 바뀌는 글은 기록을 시작하기 전에 미리 그려 둠
            for t in self.live.borrow_mut().all() {
                t.prepare(g)?;
            }
            let (page, parts) = {
                let _home = Retarget(dc, dc.GetTarget()?);
                let live = self.live.get_mut();
                live.update_icon = match live.update.appearing() {
                    Some((blur, alpha)) if alpha > 0.0 => Some(popup::soften(g, blur * s, || {
                        g.fill_icon(Icon::Download, 0.0, 0.0, p.px(DOWNLOAD_SIZE), &g.brush(white(1.0))?)
                    })?),
                    _ => None,
                };
                self.swap.compose(g, self.record_page(&p, res, blob, true)?.0)?
            };
            // 벗어났다 다시 들어온 줄이 그새 바뀐 만큼 굴러 나오지 않게 안 보이면 버림
            self.live.borrow_mut().agos.retain(|_, ago| ago.drawn_at(self.frame));
            self.swap.last = parts;
            self.swap.retire();
            let d = gfx::Drawing::begin(dc, &windows_numerics::Matrix3x2::identity());
            self.draw_window(&p, &page)?;
            d.end()?;
            g.present()
        }
    }

    /// 글 폭을 잰 뒤의 검색바 모양, 필터 버튼이 바에서 떨어져 있으면 true
    fn lay_field(&mut self) -> Result<Option<(ID2D1Geometry, bool)>> {
        let (tabbed, stats, area, s) = (self.tabbed(), self.on_stats(), self.song_area(), self.scale);
        let Some(res) = &self.res else { return Ok(None) };
        let p = Paint { g: &res.gfx, f: &res.fonts, s };
        self.picks.lay(&p)?;
        if tabbed {
            self.played.tabs.lay(&p, self.frame)?;
        }
        if stats {
            self.stats.tabs.lay(&p, self.frame)?;
        }
        if let Some(song) = &mut self.song {
            let moved = song.lay(&p, area);
            self.lay_song_bar();
            // 칩이 옮겨 와서 가만히 있는 커서 밑이 바뀜
            if moved {
                self.look_again();
            }
            return Ok(None);
        }
        let Some(kind) = self.bar() else { return Ok(None) };
        let (bar, picks) = (self.field(), self.picks.shape(self.wide_field(), s));
        // 먼저 있던 버튼은 제자리에 따로 그리고 바만 뜨고 사라짐, 한 모양이면 버튼까지 같이 커지고 흐려짐
        // 사라지기 시작한 장은 여기선 아직 1이어도 그릴 땐 흐려져 있을 수 있음
        let apart = self.alone && self.on_recent() && (!self.rise.on || self.rise.alpha() < 1.0);
        let shape = match kind {
            Page::Recent => self.filter.button.beads.geometry_with(p.g, bar, picks, !apart, s)?.cast()?,
            Page::Board => self.board.menu.button.beads.geometry(p.g, bar, s)?.cast()?,
            _ => match &self.capsule {
                // 새로 만들면 같은 자리여도 딴 모양으로 쳐서 굴리는 동안 저장한 바탕을 못 씀
                Some((last, shape)) if *last == bar => shape.clone(),
                _ => {
                    let shape = capsule(p.g, bar)?;
                    self.capsule = Some((bar, shape.clone()));
                    shape
                }
            },
        };
        Ok(Some((shape, apart)))
    }

    /// 굴리는 동안 보이는 줄과 검색바를 구워 둠
    fn bake(&self, p: &Paint, res: &Res, blob: Option<&(ID2D1Geometry, bool)>) -> Result<()> {
        let mut rolled = res.rolled.borrow_mut();
        // 왼쪽 메뉴를 접고 펴는 동안엔 너비가 매 장 달라서 구워도 못 쓰고, 곡 화면엔 구울 줄이 없음
        if self.song.is_some() || !self.scroll().is_some_and(Scroll::rolling) || !self.menu.settled_to(1e-3) {
            *rolled = None;
            return Ok(());
        }
        let (g, area) = (p.g, self.list_rect());
        let width = area.right - area.left;
        let kept = rolled.get_or_insert_default();
        if kept.width != width {
            *kept = Rolled { width, ..Default::default() };
        }
        if let Some((shape, _)) = blob.filter(|_| !self.rise().moving()) {
            let r = self.field();
            let field = (shape.clone(), (r.top, r.bottom));
            match &mut kept.plate {
                Some((last, image)) if *last == field => {
                    if image.is_none() {
                        let at = self.field_area(p);
                        *image = g.cache_bitmap((at.right - at.left, at.bottom - at.top), || {
                            unsafe { g.dc.SetTransform(&windows_numerics::Matrix3x2::translation(-at.left, -at.top)) };
                            self.draw_field_plate(g, &field)
                        })?.map(|bmp| (bmp, at));
                    }
                }
                plate => *plate = Some((field, None)),
            }
        }
        let (left, right, row_h) = (p.px(lay::PAD), width - p.px(lay::INSET), p.px(lay::ROW_H));
        let mut seen = Vec::new();
        let mut baked = 0;
        let mut keep = |key, look: Option<&RowLook>, banned, height: f32, above: f32, draw: &dyn Fn() -> Result<Option<side::Loose>>| -> Result<()> {
            seen.push(key);
            if baked == BAKES || kept.row(key, look, banned).is_some() {
                return Ok(());
            }
            baked += 1;
            let mut loose = None;
            let image = g.cache_bitmap((width, height), || {
                loose = draw()?;
                Ok(())
            })?;
            if let Some(image) = image {
                kept.rows.insert(key, Baked { look: look.cloned(), banned, image, above, loose });
            }
            Ok(())
        };
        if self.on_matches() {
            for (m, y) in self.seen_matches() {
                for (i, (look, banned)) in m.songs.iter().enumerate() {
                    let y = y + p.px(CELL) + row_h * i as f32;
                    if y + row_h > area.top && y < area.bottom {
                        keep((m.at, i), look.as_ref(), *banned, row_h, 0.0, &|| draw_pick(p, res, look.as_ref(), Presence::new(*banned as u8 as f32), (left, 0.0, right)).map(|_| None))?;
                    }
                }
            }
        } else if self.on_board() {
            for (i, _) in self.board.seen(area, self.list_top(), self.scale) {
                keep((i as u64, 0), None, false, row_h, 0.0, &|| self.board.draw_line(p, i, (0.0, width), 0.0, |song| res.jacket(song), res.jacket_badges.as_ref()).map(|_| None))?;
            }
        } else {
            let list = self.listed().0;
            for b in visible(list, area, p.s) {
                let it = &list.items[b.index];
                if b.whole() && it.feats_alpha() == 1.0 {
                    let above = b.y - b.top;
                    keep((it.id as u64, 0), Some(&it.look), false, b.bottom - b.top, above, &|| {
                        let loose = self.draw_list_row(p, res, &it.look, (left, above, right), (1.0, 1.0))?;
                        Ok(Some(side::Loose { base: loose.base - above, ..loose }))
                    })?;
                }
            }
        }
        kept.rows.retain(|key, _| seen.contains(key));
        Ok(())
    }

    /// 내용을 기록함, `whole`이 아니면 `Mover`를 빼고 검색바는 따로
    unsafe fn record_page(&self, p: &Paint, res: &Res, blob: Option<(ID2D1Geometry, bool)>, whole: bool) -> Result<(ID2D1CommandList, Option<ID2D1CommandList>)> {
        let (dc, s) = (&p.g.dc, p.s);
        // 기록하는 중엔 또 기록할 수 없어서 줄부터 따로
        let bare = if self.is_bare() { Some(self.record_bare(p)?) } else { None };
        let mut layers = match blob {
            Some(blob) => Some(self.layers(p, res, blob)?),
            None => None,
        };
        let listed = |draw: &dyn Fn() -> Result<()>| -> Result<ID2D1Image> {
            let list = gfx::record(dc, || {
                bare.iter().for_each(|(panel, lift)| show_panel(p, panel, gfx::pt(0.0, *lift)));
                draw()
            });
            list?.cast()
        };
        let all_rows = |whole| listed(&|| if self.on_board() { self.draw_board(p, res, whole) } else { self.draw_rows(p, res, whole) });
        let edge = self.edge_rect().filter(|_| layers.is_some());
        // 장마다 흐리면 비싸서 멈춘 그림의 바 밑은 `Mover`까지 같이 흐린 채 멈춰 둠
        let frozen = if edge.is_some() && !whole { Some(all_rows(true)?) } else { None };
        self.movers.borrow_mut().clear();
        let matches = if self.on_matches() { Some(listed(&|| self.draw_matches(p, res))?) } else { None };
        let rows = if self.on_board() || self.on_list() {
            Some(all_rows(whole)?)
        } else if self.on_stats() && bare.is_some() {
            Some(listed(&|| Ok(()))?)
        } else {
            None
        };
        // 검색바 밑을 흐릴 때 창 밖의 픽셀까지 써서 창 아래로 벗어난 글자도 그려야 함
        // 글자 기준선이 창 아래로 18 DIP 넘게 내려가면 빛이 바뀌어도 화면 차이는 255단계 중 1단계 이하
        let limit = self.list_rect().bottom + p.px(18.0);
        self.movers.borrow_mut().retain(|m| matches!(m.what, Moving::Tier(_)) || m.at.1 < limit);
        if let (Some(l), Some(area), Some(rows)) = (&mut layers, edge, frozen.as_ref().or(rows.as_ref())) {
            l.edge = Some((area, self.soften_edge(p, rows, area)?));
        }
        let body = match (&self.song, &rows) {
            (Some(song), _) => Some(gfx::record(dc, || self.draw_song(p, res, song))?.cast()?),
            (None, Some(rows)) => Some(gfx::record(dc, || self.draw_list(p, rows, layers.as_ref().filter(|_| whole)))?.cast()?),
            _ => None,
        };
        let over = if let Some(Hit::Kinds(part)) = self.over() { Some(part) } else { None };
        let toggle = self.switch_rect(AUTO);
        let kinds = record_panel(p, self.kinds.panel(toggle, s), || self.kinds.draw(p, over))?;
        let judges = record_panel(p, self.kinds.judges(toggle, s), || self.kinds.draw_judges(p, over))?;
        let over = if let Some(Hit::Names(part)) = self.over() { Some(part) } else { None };
        let names = record_panel(p, self.names.panel(self.switch_rect(HIDE), s), || self.names.draw(p, over))?;
        let chooser = record_panel(p, self.chooser_rect().map(|r| (r, self.chooser.value())), || self.draw_chooser(p))?;
        let page = gfx::record(dc, || {
            self.draw_page(p, body.as_ref(), matches.as_ref())?;
            [kinds, judges, names, chooser].iter().flatten().for_each(|panel| show_panel(p, panel, gfx::pt(0.0, 0.0)));
            Ok(())
        })?;
        let field = match &layers {
            Some(l) if !whole => Some(gfx::record(dc, || self.draw_field(p, l))?),
            _ => None,
        };
        Ok((page, field))
    }

    fn draw_window(&self, p: &Paint, page: &ID2D1Image) -> Result<()> {
        let (g, dc) = (p.g, &p.g.dc);
        unsafe {
            dc.Clear(Some(&TINT));
            // 제목 줄과 메뉴가 한 판, 내용은 그보다 어둡게 들어감
            let (bar, frame) = (self.px(BAR_H), g.brush(white(FILL_FRAME))?);
            dc.FillRectangle(&rect(0.0, 0.0, g.size.0, bar), &frame);
            dc.FillRectangle(&rect(0.0, bar, self.menu_w(), g.size.1), &frame);
            dc.FillRectangle(&rect(0.0, bar - self.px(1.0), g.size.0, bar), &g.brush(white(FILL_HOVER))?);
            self.draw_menu(p)?;
            dc.DrawImage(page, None, None, D2D1_INTERPOLATION_MODE_LINEAR, D2D1_COMPOSITE_MODE_SOURCE_OVER);
            self.draw_bar(p)
        }
    }

    /// `Mover`만 움직인 프레임, 창 전체를 다시 그리면 CPU를 두 배 넘게 씀
    /// 저장한 그림을 못 쓰면 false, 부른 쪽이 다 그림
    fn paint_movers(&mut self) -> bool {
        if self.still.is_none() {
            self.still = self.keep_still().unwrap_or_default();
        }
        let (Some(still), Some(res)) = (&self.still, &self.res) else { return false };
        let p = Paint { g: &res.gfx, f: &res.fonts, s: res.scale };
        let (g, dc) = (p.g, &p.g.dc);
        let draw = || unsafe {
            let movers = {
                let _home = Retarget(dc, dc.GetTarget()?);
                gfx::record(dc, || self.movers.borrow().iter().try_for_each(|m| self.draw_mover(&p, res, m)))?
            };
            let d = gfx::Drawing::begin(dc, &windows_numerics::Matrix3x2::identity());
            let lay = |image: &ID2D1Bitmap1, at: Option<*const D2D_RECT_F>| dc.DrawBitmap(image, at, 1.0, D2D1_INTERPOLATION_MODE_NEAREST_NEIGHBOR, None, None);
            lay(&still.under, None);
            popup::draw_scrolled(dc, &movers.cast()?, self.list_rect(), (p.px(lay::PAD), 0.0))?;
            if let Some((bar, at)) = &still.over {
                lay(bar, Some(at));
            }
            d.end()?;
            g.present()
        };
        draw().is_ok()
    }

    /// 목록 위에 메뉴가 떠 있으면 `Mover`가 그 위로 올라와서 None
    fn keep_still(&mut self) -> Result<Option<Still>> {
        let (bar, s) = (self.full_field(), self.scale);
        if self.chooser_rect().is_some() || self.on_board() && self.board.menu.button.shown().is_some() || self.filter.menu(bar, s).is_some() || self.filter.beside(bar, s).is_some() {
            return Ok(None);
        }
        // 목록 위쪽 흐려지는 띠에서 줄 강조에 덧그리면 섞는 순서가 달라 조금 밝아짐
        let faint = self.list_rect().top + self.px(lay::PAD);
        let high = |m: &Mover| if matches!(m.what, Moving::Name(_) | Moving::Perfect) { m.at.1 - self.px(NAME_H) } else { m.at.1 };
        if (self.has_picks() || matches!(self.hover, Some(Hit::Row(_)))) && self.movers.borrow().iter().any(|m| high(m) < faint) {
            return Ok(None);
        }
        let blob = self.lay_field()?;
        let Some(res) = &self.res else { return Ok(None) };
        let p = Paint { g: &res.gfx, f: &res.fonts, s: res.scale };
        let (g, dc) = (p.g, &p.g.dc);
        let (page, field) = unsafe {
            let _home = Retarget(dc, dc.GetTarget()?);
            self.record_page(&p, res, blob, false)?
        };
        let page = page.cast()?;
        let Some(under) = g.cache_bitmap(g.size, || self.draw_window(&p, &page))? else { return Ok(None) };
        let Some(field) = field else { return Ok(Some(Still { under, over: None })) };
        let at = self.field_area(&p);
        let over = g.cache_bitmap((at.right - at.left, at.bottom - at.top), || {
            unsafe { dc.DrawImage(&field, Some(&gfx::pt(-at.left, -at.top)), None, D2D1_INTERPOLATION_MODE_LINEAR, D2D1_COMPOSITE_MODE_SOURCE_OVER) };
            Ok(())
        })?;
        Ok(over.map(|over| Still { under, over: Some((over, at)) }))
    }

    fn draw_mover(&self, p: &Paint, res: &Res, m: &Mover) -> Result<()> {
        match m.what {
            Moving::Tier(art) => {
                if let Some(Some(sheet)) = res.tiers.get(&art) {
                    tier::draw(p.g, sheet, tier::frame(self.turn), m.at, p.px(tier::SIZE), m.alpha);
                }
                Ok(())
            }
            Moving::Name(judge) => side::draw_judge(p, judge, m.at, m.alpha, self.band / LIT_SECS),
            Moving::Perfect => board::draw_perfect(p, m.at, self.band / LIT_SECS),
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

    fn touch(&self, hit: Hit) -> Touch {
        if self.down == Some(hit) && self.lit(hit) { Touch::Down } else { self.lit(hit).into() }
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
            g.fill_between((icon, icon.filled()), alpha_step(self.fills[i].value()), (x + size / 2.0, (r.top + r.bottom) / 2.0), size, ink)?;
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
            filter::draw_choice(p, filter::nth_row(i, filter::MENU_W, p.s), name, on, self.lit(Hit::Group(i)))?;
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
            let usable = self.usable(hit);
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
        if let Some((r, text)) = self.update_button() {
            let checking = self.look.version.install == Install::Downloading;
            let lit = !checking && self.lit(Hit::Update);
            let ink = if lit { TEXT } else if self.active { SUB } else { DISABLED };
            let mut live = self.live.borrow_mut();
            // 움직이는 줄만 다시 그리려고 바탕을 만들 때 같은 프레임을 한 번 더 그림
            if !live.update.drawn_at(self.frame) { live.update.show(&text, checking && !self.resting, 0, self.frame); }
            let appearing = live.update.appearing();
            if appearing.is_some() || !live.update.changing() { live.update_slide.snap(r.left); }
            let left = live.update_slide.value();
            if lit {
                filter::highlight(p, D2D_RECT_F { left, ..r }, FILL_HOVER * appearing.map_or(1.0, |(_, alpha)| alpha))?;
            }
            let size = p.px(DOWNLOAD_SIZE);
            let x = left + p.px(lay::PAD) + size / 2.0;
            live.update_slide.go(r.left, SWAP.wait + SWAP.secs, SWAP_EASE);
            let cy = p.px(BAR_H) / 2.0;
            if let Some((_, alpha)) = appearing {
                if let Some(image) = &live.update_icon {
                    show_panel(p, &(image.clone(), alpha * ink.a), gfx::pt(x, cy));
                }
            } else {
                g.fill_icon(Icon::Download, x, cy, size, &g.brush(ink)?)?;
            }
            let pen = Pen { g, font: &p.f.item, scale: p.s, tones: &[ink], width: r.right - p.px(lay::PAD), align: Align::Right };
            unsafe { live.update.draw(&pen, gfx::pt(0.0, live_text::centered_top(&pen, (0.0, p.px(BAR_H)))?))? };
        } else {
            self.live.borrow_mut().update.empty(self.frame);
        }
        Ok(())
    }

    unsafe fn layers(&self, p: &Paint, res: &Res, (blob, apart): (ID2D1Geometry, bool)) -> Result<Layers> {
        let dc = &p.g.dc;
        let r = self.field();
        let field_bar = (blob, (r.top, r.bottom));
        let kept = res.rolled.borrow();
        // 뜨고 지는 동안엔 바째 줄어들고 흐려져서 그대로 옮길 수 없음
        let plate = kept.as_ref().and_then(|kept| kept.plate.as_ref()).filter(|(last, _)| *last == field_bar && !self.rise().moving()).and_then(|(_, image)| image.clone());
        if !self.on_recent() {
            let over = if let Some(Hit::Sift(part)) = self.over() { Some(part) } else { None };
            let menu = &self.board.menu;
            let panels = menu.panels(self.full_field(), p.s).into_iter().filter_map(|(panel, r, alpha)| record_panel(p, Some((r, alpha)), || menu.draw(panel, p, over)).transpose());
            return Ok(Layers { edge: None, bar: field_bar, plate, button: None, picks: None, panels: panels.collect::<Result<_>>()? });
        }
        let over = if let Some(Hit::Filter(part)) = self.over() { Some(part) } else { None };
        let button = if apart {
            let (x, y, rx, ry) = self.filter.button.beads.shape(0, true, p.s);
            Some((p.g.factory.CreateEllipseGeometry(&gfx::ellipse(x, y, rx, ry))?.cast()?, (y - ry, y + ry)))
        } else {
            None
        };
        let bar = self.full_field();
        let live = &mut *self.live.borrow_mut();
        let picks = if self.picks.alpha() > 0.0 {
            let over = if let Some(Hit::Picks(part)) = self.over() { Some(part) } else { None };
            let content = gfx::record(dc, || self.picks.draw(p, self.wide_field(), over, (&mut live.picked, self.frame)))?.cast()?;
            Some((content, self.picks.alpha()))
        } else {
            None
        };
        let menu = record_panel(p, self.filter.menu(bar, p.s), || self.filter.draw_menu(p, over, (&mut live.count, self.frame)))?;
        let beside = self.filter.beside(bar, p.s);
        let side = beside.map_or(Ok(None), |(f, shown)| record_panel(p, Some(shown), || self.filter.draw_beside(f, p, over)))?;
        Ok(Layers { edge: None, bar: field_bar, plate, button, picks, panels: [menu, side].into_iter().flatten().collect() })
    }

    /// 강조할 칸, 다른 칸을 누르고 있으면 없음
    fn over(&self) -> Option<Hit> {
        self.hover.filter(|&hit| self.lit(hit))
    }

    /// 검색바와 그 옆에서 버튼을 고르는 판의 바탕
    fn draw_field_plate(&self, g: &Gfx, bar: &Field) -> Result<()> {
        draw_plate(g, bar)?;
        if self.has_modes() {
            let r = self.modes_rect();
            draw_plate(g, &(capsule(g, r)?, (r.top, r.bottom)))?;
        }
        Ok(())
    }

    /// 다 보이는 마지막 줄 밑에서 창 아래 끝까지, 바가 뜨고 사라지는 만큼 같이 보임
    fn edge_rect(&self) -> Option<D2D_RECT_F> {
        (self.bar().is_some() && self.rise().alpha() > 0.0).then(|| D2D_RECT_F { top: self.bar_row().top - self.px(lay::PAD), ..self.content_rect() })
    }

    /// 바탕까지 불투명하게 흐림, 줄만 흐리면 밑의 또렷한 글이 그대로 비침
    unsafe fn soften_edge(&self, p: &Paint, rows: &ID2D1Image, area: D2D_RECT_F) -> Result<ID2D1Image> {
        let (dc, blur) = (&p.g.dc, EDGE_BLUR * p.s);
        // 3배 밖은 번져 와도 안 보임
        let out = (blur * 3.0).ceil();
        let ground = rect(area.left - out, area.top - out, area.right + out, area.bottom + out);
        let flat = gfx::record(dc, || {
            dc.PushAxisAlignedClip(&ground, D2D1_ANTIALIAS_MODE_ALIASED);
            dc.FillRectangle(&ground, &p.g.brush(TINT)?);
            dc.DrawImage(rows, None, None, D2D1_INTERPOLATION_MODE_LINEAR, D2D1_COMPOSITE_MODE_SOURCE_OVER);
            dc.PopAxisAlignedClip();
            Ok(())
        })?;
        gfx::blurred(dc, &flat.cast()?, blur)?.GetOutput()
    }

    fn draw_edge(&self, p: &Paint, (area, soft): &(D2D_RECT_F, ID2D1Image)) -> Result<()> {
        let (dc, shown) = (&p.g.dc, self.rise().alpha());
        let ramp = |to: f32, color: D2D1_COLOR_F| -> Result<ID2D1Brush> {
            // 곧게 진해지면 시작하는 자리가 선처럼 보임
            let stops: [_; 6] = std::array::from_fn(|i| {
                let t = i as f32 / 5.0;
                D2D1_GRADIENT_STOP { position: t, color: with_alpha(color, to * t * t * (3.0 - 2.0 * t)) }
            });
            dc.gradient(&stops, gfx::pt(0.0, area.top), gfx::pt(0.0, area.top + p.px(EDGE_RAMP)))?.cast()
        };
        unsafe {
            let mask = ramp(shown, white(1.0))?;
            dc.PushLayer(&gfx::fade_layer(*area, &mask), None);
            dc.DrawImage(soft, Some(&gfx::pt(area.left, area.top)), Some(area), D2D1_INTERPOLATION_MODE_LINEAR, D2D1_COMPOSITE_MODE_SOURCE_OVER);
            dc.PopLayer();
            dc.FillRectangle(area, &ramp(EDGE_DIM * shown, TINT)?);
        }
        Ok(())
    }

    /// 검색바와 녹아 붙은 선택 막대와 필터 버튼, 그 밑의 띠
    /// 바와 버튼이 한 모양이라 바에 호버 밝기를 넣으면 버튼까지 같이 깜빡임, 곡 검색 바처럼 안 넣음
    fn draw_field(&self, p: &Paint, l: &Layers) -> Result<()> {
        let (g, dc, r, whole) = (p.g, &p.g.dc, self.field(), self.full_field());
        let half = (r.bottom - r.top) / 2.0;
        // 튀는 바와 튀거나 밀려난 버튼은 자리 밖으로 조금 나감
        let area = self.field_area(p);
        let still = windows_numerics::Matrix3x2::identity();
        let button = || -> Result<()> {
            if let Some(opener) = self.opener() {
                let lit = self.lit(Hit::Filter(Part::Button)) || self.lit(Hit::Sift(board_filter::Part::Button));
                opener.beads.draw(g, 0, Icon::Filter, lit || opener.open, p.s)?;
            }
            Ok(())
        };
        let rise = self.rise();
        let alpha = rise.alpha();
        if let Some(edge) = &l.edge {
            self.draw_edge(p, edge)?;
        }
        if let Some(circle) = &l.button {
            draw_plate(g, circle)?;
            button()?;
        }
        if alpha == 0.0 {
            return Ok(());
        }
        let right = if l.button.is_some() { self.wide_field().right } else { whole.right };
        let at = rise.shrink(((whole.left + right) / 2.0, (whole.top + whole.bottom) / 2.0));
        if alpha < 1.0 {
            unsafe { dc.PushLayer(&D2D1_LAYER_PARAMETERS1 { contentBounds: area, ..gfx::layer(alpha, None) }, None) };
        }
        unsafe { dc.SetTransform(&at) };
        match &l.plate {
            Some((image, at)) => unsafe { dc.DrawBitmap(image, Some(at), 1.0, D2D1_INTERPOLATION_MODE_NEAREST_NEIGHBOR, None, None) },
            None => self.draw_field_plate(g, &l.bar)?,
        }
        if l.button.is_none() {
            button()?;
        }
        g.fill_icon(Icon::Search, r.left + half, r.top + half, p.px(CELL_ICON), &g.brush(SUB)?)?;
        self.find().draw(p, r, self.field_text(), side::SEARCH_HINT, self.caret())?;
        if self.has_modes() {
            popup::draw_segments_on_plate(g, p.f, self.modes_rect(), &Mode::ALL.map(Mode::label), self.board.tabs.ends(), FIELD_H / 2.0, p.s)?;
        }
        l.picks.iter().for_each(|panel| show_panel(p, panel, gfx::pt(0.0, 0.0)));
        unsafe { dc.SetTransform(&still) };
        if alpha < 1.0 {
            unsafe { dc.PopLayer() };
        }
        Ok(())
    }

    /// 제목과 내용, 먼저 기록한 그림은 최근 플레이의 판이면 `matches`, 다른 목록과 곡 화면이면 `body`
    fn draw_page(&self, p: &Paint, body: Option<&ID2D1Image>, matches: Option<&ID2D1Image>) -> Result<()> {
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
        // 이름과 그 아래 설명, `end`는 오른쪽 버튼이나 토글의 왼쪽 끝
        let label = |name: &str, line: &mut LiveText, (note, lit): (&str, bool), top: f32, end: f32| -> Result<()> {
            let span = (x, end - p.px(12.0));
            p.text_line(name, &f.item_bold, (p.px(top - 2.0), p.px(20.0)), &text_b, span)?;
            line.show(note, lit, 0, self.frame);
            let pen = Pen { g, font: &f.sub, scale: p.s, tones: &[FAINT], width: span.1 - span.0, align: Align::Left };
            unsafe { line.draw(&pen, gfx::pt(x - BEARING, p.px(top + 20.0))) }
        };
        for i in self.switches() {
            let switch = SWITCHES[i];
            let (note, on) = self.look.switches[i];
            let r = self.switch_rect(i);
            label(switch.name(), &mut live.switches[i], (note, false), self.switch_top(i), r.left)?;
            if let Some(r) = self.info_rect(i) {
                p.draw_info(r, self.hover == Some(Hit::Info(i)))?;
            }
            // 스크린샷과 닉네임 가리기는 보는 앞에서 잠기고 풀려서 위 토글의 색과 같이 섞어 바꿈
            let above = |row: usize| alpha_step(self.toggles[row].values().1);
            let usable = match switch {
                Switch::Screenshots => above(AUTO),
                Switch::HideNames => above(AUTO) * above(SHOTS),
                _ => on.is_some() as u8 as f32,
            };
            let live = || popup::draw_toggle(g, r, self.toggles[i].values(), self.lit(Hit::Switch(i)), p.s);
            if usable == 1.0 {
                live()?;
            } else if usable == 0.0 {
                popup::draw_toggle_off(g, r, p.s)?;
            } else {
                gfx::faded(&g.dc, 1.0 - usable, Some(r), || popup::draw_toggle_off(g, r, p.s))?;
                gfx::faded(&g.dc, usable, Some(r), live)?;
            }
            if i == AUTO {
                // 마우스를 올려 둔 채 연결이 끊기면 못 누르는데 강조만 남음
                let lit = self.look.switches[AUTO].1 == Some(true) && self.lit(Hit::Kinds(kind_menu::Part::Button));
                self.kinds.draw_button(p, r, &kind_menu::label(self.look.kinds, self.look.hard_max), lit, self.toggles[i].values().1)?;
            }
            if i == HIDE {
                let lit = on == Some(true) && self.lit(Hit::Names(kind_menu::Part::Button));
                self.names.draw_button(p, r, kind_menu::names_label(self.look.names), lit, self.toggles[i].values().1 * usable)?;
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
        if let Some(top) = self.version_top() {
            let r = self.button_at(top);
            let VersionLine { note, checking, install, .. } = &self.look.version;
            label("버전", &mut live.version, (note, *checking && !self.resting), top, r.left)?;
            let newer = *install != Install::Unknown;
            let name = if newer { install.button() } else { "업데이트 확인" };
            popup::draw_button_or_off(g, &f.item, r, name, install.enabled().then(|| self.touch(Hit::Version(newer))), p.s)?;
        }
        for i in self.switches() {
            if let (Some(tip), Some(r)) = (SWITCHES[i].tip(), self.info_rect(i)) {
                // 첫 줄은 위에 띄우면 제목 줄을 덮음
                p.draw_tip(tip, r, i == self.switches().start, self.tips[i].value())?;
            }
        }
        if self.on_link() {
            let (r, top) = (self.my_page_button(), Self::line_top(0));
            let span = (x, r.left - p.px(12.0));
            p.text_line("마이페이지", &f.item_bold, (p.px(top - 2.0), p.px(20.0)), &text_b, span)?;
            let l = g.layout("V-Archive 내 페이지로 이동", &f.sub, (span.1 - span.0).max(0.0), p.px(20.0))?;
            unsafe { g.dc.DrawTextLayout(gfx::pt(x - BEARING, p.px(top + 20.0)), &l, &g.brush(FAINT)?, D2D1_DRAW_TEXT_OPTIONS_NONE) };
            popup::draw_button(g, &f.item, r, "열기", self.touch(Hit::MyPage), p.s)?;
            self.look.link.draw(p, (&self.sheet(), lay::ROW_H), (&mut live.link, self.frame), |b| self.touch(Hit::Link(b)))?;
        }
        if self.tabbed() {
            self.played.tabs.draw(p, self.tabs_rect(), &mut live.played, self.frame)?;
        }
        if self.on_stats() {
            let over = if let Some(Hit::Stats(part)) = self.over() { Some(part) } else { None };
            self.stats.draw(p, (self.content_rect(), self.tabs_rect()), over, (&mut live.stats, self.frame))?;
        }
        if let Some(matches) = matches {
            self.draw_scrolled(p, matches)?;
        }
        // 왼쪽 메뉴를 접고 펴는 동안에도 내용은 제 자리 안에만 그림
        if let Some(body) = body {
            unsafe {
                g.dc.PushAxisAlignedClip(&self.content_rect(), D2D1_ANTIALIAS_MODE_ALIASED);
                g.dc.DrawImage(body, None, None, D2D1_INTERPOLATION_MODE_LINEAR, D2D1_COMPOSITE_MODE_SOURCE_OVER);
                g.dc.PopAxisAlignedClip();
            }
        }
        Ok(())
    }

    fn draw_song(&self, p: &Paint, res: &Res, song: &SongPage) -> Result<()> {
        let over = if let Some(Hit::Song(part)) = self.over() { Some(part) } else { None };
        song.draw(p, &res.note_fonts, self.song_area(), (res.jacket(song.chart.song), res.badges.as_ref()), over, self.touch(Hit::Song(song_page::Part::Flat)), self.caret())?;
        song.scroll.draw(p.g)
    }

    /// 내린 그림과 그 막대
    fn draw_scrolled(&self, p: &Paint, rows: &ID2D1Image) -> Result<()> {
        unsafe { popup::draw_scrolled(&p.g.dc, rows, self.list_rect(), (p.px(lay::PAD), 0.0))? };
        self.scroll().map_or(Ok(()), |scroll| scroll.draw(p.g))
    }

    fn draw_list(&self, p: &Paint, rows: &ID2D1Image, layers: Option<&Layers>) -> Result<()> {
        // 줄은 떠 있는 검색바 뒤를 지나 창 아래 끝까지 이어짐, 여기서 끝을 투명하게 자르면 바 밑에서 끊겨 보임
        self.draw_scrolled(p, rows)?;
        if let Some(l) = layers {
            self.draw_field(p, l)?;
            l.panels.iter().for_each(|panel| show_panel(p, panel, gfx::pt(0.0, 0.0)));
        }
        Ok(())
    }

    /// 기록이 없는 까닭
    fn empty_text(&self) -> &str {
        if self.on_matches() {
            if self.tabbed() { "플레이한 판 없음" } else { "설정에서 최근 플레이를 켜면 사용 가능" }
        } else if self.on_board() {
            self.board.empty_text()
        } else if self.on_plays() {
            if self.played.rise.on { popup::NO_MATCH } else { "플레이한 곡 없음" }
        } else if let (why, None) = self.look.switches[AUTO] {
            why
        } else if self.on_stats() {
            if self.look.switches[AUTO].1 == Some(true) { "플레이한 판 없음" } else { "설정에서 자동 성과 등록을 켜면 사용 가능" }
        } else if self.rise.on {
            popup::NO_MATCH
        } else if !self.alone || self.filter.filter.day.is_some() {
            auto_record::NO_UPLOADS
        } else {
            NONE_TODAY
        }
    }

    /// 빈 자리의 글, 바뀌는 동안 비켜난 만큼 흐리게
    unsafe fn record_bare(&self, p: &Paint) -> Result<Bare> {
        let [shown, lift] = &self.bare;
        // 곡선 끝값은 1에 아주 조금 못 미쳐서 다 들어와도 살짝 번짐
        let at = if shown.done() { shown.target() } else { shown.value() };
        let image = popup::soften(p.g, SWAP.blur * (1.0 - at) * p.s, || match self.notice.filter(|_| self.has_notice()) {
            Some(notice) => self.draw_notice(p, notice),
            None => popup::draw_centered(p.g, &p.f.item, self.list_rect(), self.empty_text(), SUB),
        })?;
        Ok(((image, alpha_step(at)), if lift.done() { 0.0 } else { lift.value() * p.s }))
    }

    fn light_row(&self, p: &Paint, top: f32, bottom: f32, fill: f32) -> Result<()> {
        let area = self.list_rect();
        light(p, rect(area.left + p.px(lay::PAD), top, area.right - p.px(lay::PAD), bottom), fill)
    }

    /// 마우스가 올라가거나 누른 줄의 밝기
    fn row_fill(&self, id: RowId) -> Option<f32> {
        match self.touch(Hit::Row(id)) {
            Touch::Off => None,
            Touch::Over => Some(FILL_HOVER),
            Touch::Down => Some(FILL_SELECTED),
        }
    }

    fn hover_row(&self, p: &Paint, id: Option<RowId>, top: f32, bottom: f32, alpha: f32) -> Result<()> {
        id.and_then(|id| self.row_fill(id)).map_or(Ok(()), |fill| self.light_row(p, top, bottom, fill * alpha))
    }

    /// `whole`이 아니면 `Mover`는 자리만 적어 둠
    fn draw_board(&self, p: &Paint, res: &Res, whole: bool) -> Result<()> {
        let (area, row_h, rolled) = (self.list_rect(), p.px(lay::ROW_H), res.rolled.borrow());
        for (i, y) in self.board.seen(area, self.list_top(), self.scale) {
            for (half, chart) in self.board.charts(i).enumerate() {
                if let Some(fill) = self.row_fill(RowId::Cell(chart)) {
                    light(p, board::cell_rect((area.left, area.right), half, (y, y + row_h), p.s), fill)?;
                }
            }
            match rolled.as_ref().and_then(|kept| kept.row((i as u64, 0), None, false)) {
                Some(baked) => baked.draw(p.g, area.left, y),
                None => self.board.draw_line(p, i, (area.left, area.right), y, |song| res.jacket(song), res.jacket_badges.as_ref())?,
            }
            // 위로 다 넘어간 글까지 넣으면 안 보이는 빛 때문에 계속 그림
            for at in self.board.perfects(p, i, (area.left, area.right), y)?.into_iter().filter(|at| at.1 > area.top) {
                let rate = Mover { what: Moving::Perfect, at, alpha: 1.0 };
                if whole {
                    self.draw_mover(p, res, &rate)?;
                }
                self.movers.borrow_mut().push(rate);
            }
        }
        Ok(())
    }

    /// `whole`이 아니면 `Mover`는 자리만 적어 둠
    fn draw_rows(&self, p: &Paint, res: &Res, whole: bool) -> Result<()> {
        let (g, area, list) = (p.g, self.list_rect(), self.listed().0);
        // 이어서 고른 줄은 한 덩어리, 접히며 흐려지는 줄이 섞여도 남는 줄의 강조는 그대로
        let mut picks: Vec<(Band, f32)> = Vec::new();
        for b in visible(list, area, p.s).filter(|b| list.items[b.index].picked) {
            let alpha = list.items[b.index].alpha();
            match picks.last_mut().filter(|(last, _)| last.index + 1 == b.index) {
                Some((last, most)) => (last.index, last.bottom, *most) = (b.index, b.bottom, most.max(alpha)),
                None => picks.push((b, alpha)),
            }
        }
        for (b, alpha) in picks {
            self.light_row(p, b.top, b.bottom, FILL_SELECTED * alpha)?;
        }
        for b in visible(list, area, p.s) {
            let it = &list.items[b.index];
            self.hover_row(p, row_id(it), b.top, b.bottom, it.alpha())?;
            let row = &it.look;
            let alpha = alpha_step(it.alpha());
            let emblem = row.art().filter(|art| matches!(res.tiers.get(art), Some(Some(_))));
            // 그림이 위아래로 가려졌으면 곡 줄이 보여도 안 돌림
            let seen = b.y > area.top && b.y - p.px(lay::ROW_H) < area.bottom;
            // 재킷이 위 글과 같은 세로선에 오게 줄 강조 여백만큼 왼쪽에서 시작
            let (left, right) = (area.left + p.px(lay::PAD), area.right - p.px(lay::INSET));
            b.clipped(&g.dc, (area.left, area.right), || {
                let rolled = res.rolled.borrow();
                let baked = rolled.as_ref().filter(|_| b.whole() && it.feats_alpha() == 1.0).and_then(|kept| kept.row((it.id as u64, 0), Some(row), false));
                let loose = match baked.and_then(|baked| Some((baked, baked.loose?))) {
                    Some((baked, at)) => {
                        baked.draw(g, area.left, b.y);
                        side::Loose { name: area.left + at.name, base: b.y + at.base, ..at }
                    }
                    None => self.draw_list_row(p, res, row, (left, b.y, right), (alpha, it.feats_alpha()))?,
                };
                if self.on_plays() {
                    self.draw_ago((it.id as u64, Some(it.chart())), |ago| side::draw_gain(p, (ago, self.frame), row, right, loose, alpha))?;
                }
                // 위로 다 넘어간 이름까지 넣으면 안 보이는 빛 때문에 계속 그림
                let name = row.judge.filter(|_| loose.base > area.top).map(|judge| Mover { what: Moving::Name(judge), at: (loose.name, loose.base), alpha });
                let emblem = emblem.filter(|_| seen).map(|art| Mover { what: Moving::Tier(art), at: side::emblem_at(p, left, b.y), alpha: it.feats_alpha() });
                for m in name.into_iter().chain(emblem) {
                    if whole {
                        self.draw_mover(p, res, &m)?;
                    }
                    self.movers.borrow_mut().push(m);
                }
                Ok(())
            })?;
        }
        Ok(())
    }

    /// 위쪽이 `y`인 곡 줄과 거기 붙는 줄들, `alphas`는 곡 줄과 붙는 줄들의 불투명도
    /// 최근 플레이의 지난 시간은 숫자가 굴러서 따로 그림
    fn draw_list_row(&self, p: &Paint, res: &Res, row: &RowLook, (left, y, right): (f32, f32, f32), (alpha, feats): (f32, f32)) -> Result<side::Loose> {
        let loose = side::draw_row_live(p, (res.jacket(row.song), res.badges.as_ref()), (left, y, right), row, alpha, self.on_plays())?;
        let emblem = row.art().is_some_and(|art| matches!(res.tiers.get(&art), Some(Some(_))));
        side::draw_feats(p, emblem, left, y, right, row, feats)?;
        Ok(loose)
    }

    fn draw_notice(&self, p: &Paint, notice: DataNotice) -> Result<()> {
        let (g, f, area) = (p.g, p.f, self.list_rect());
        let (top, place) = self.notice_place(notice);
        let install = self.look.version.install;
        let (title, note, button) = notice.text(install);
        let live = &mut self.live.borrow_mut().notice;
        // 쉴 땐 빛 띠 때문에 창을 계속 다시 그리지 않음
        live.put(title, notice == DataNotice::Loading && !self.resting, 0, self.frame);
        let pen = Pen { g, font: &f.title, scale: p.s, tones: &[TEXT], width: area.right - area.left, align: Align::Center };
        unsafe { live.draw(&pen, gfx::pt(area.left, top))? };
        popup::draw_centered(g, &f.sub, rect(area.left, top + p.px(NOTICE_SUB), area.right, top + p.px(NOTICE_H)), note, SUB)?;
        if let (Some(name), Some(r)) = (button, place) {
            let lit = (notice != DataNotice::Outdated || install.enabled()).then(|| self.touch(Hit::Notice));
            popup::draw_button_or_off(g, &f.item_bold, r, name, lit, p.s)?;
        }
        Ok(())
    }

    /// 최근 플레이의 지난 시간 글, 분이 바뀌면 숫자만 구름
    fn draw_ago<T>(&self, row: (u64, Option<Chart>), draw: impl FnOnce(&mut LiveText) -> Result<T>) -> Result<T> {
        let mut live = self.live.borrow_mut();
        let ago = live.agos.entry(row).or_insert_with(|| LiveText::new(SWAP).own_widths());
        // 쉴 땐 창을 여러 번 그리지 않게 글만 바로 바꿈
        if self.resting {
            ago.still();
        }
        draw(ago)
    }

    fn draw_matches(&self, p: &Paint, res: &Res) -> Result<()> {
        let (g, area) = (p.g, self.list_rect());
        for (m, y) in self.seen_matches() {
            gfx::faded(&g.dc, self.match_alpha(y), Some(area), || self.draw_ago((m.at, None), |ago| self.draw_match(p, res, m, y, ago)))?;
        }
        Ok(())
    }

    fn draw_match(&self, p: &Paint, res: &Res, m: &MatchLook, y: f32, ago: &mut LiveText) -> Result<()> {
        let (g, f, area) = (p.g, p.f, self.list_rect());
        let (left, right) = (area.left + p.px(lay::PAD), area.right - p.px(lay::INSET));
        let band = (y, p.px(CELL));
        ago.show(&m.ago, false, 0, self.frame);
        let x = area.left + p.px(lay::INSET);
        let pen = Pen { g, font: &f.item_bold, scale: p.s, tones: &[TEXT], width: right - x, align: Align::Left };
        unsafe { ago.draw(&pen, gfx::pt(x - BEARING, live_text::centered_top(&pen, band)?))? };
        let beside = x + unsafe { ago.room(&pen)? } + p.px(lay::CHIP_GAP);
        p.text_line(if m.mine { "플레이" } else { "관전" }, &f.sub, band, &g.brush(FAINT)?, (beside, right))?;
        for (i, (r, id, look, banned)) in self.match_rows(m, y).enumerate() {
            if r.bottom > area.top && r.top < area.bottom {
                self.hover_row(p, id, r.top, r.bottom, 1.0)?;
                let ban = if Some(m.at) == self.played.newest { self.played.bans[i] } else { Presence::new(banned as u8 as f32) };
                // 제외 표시가 나타나는 동안은 구운 그림과 달라서 직접 그림
                match res.rolled.borrow().as_ref().filter(|_| !ban.moving()).and_then(|kept| kept.row((m.at, i), look, banned)) {
                    Some(baked) => baked.draw(g, area.left, r.top),
                    None => draw_pick(p, res, look, ban, (left, r.top, right))?,
                }
            }
        }
        Ok(())
    }
}

/// 줄 강조
fn light(p: &Paint, r: D2D_RECT_F, fill: f32) -> Result<()> {
    unsafe { p.g.dc.FillRoundedRectangle(&rounded(r, p.px(lay::PANEL_R - lay::PAD)), &p.g.brush(white(alpha_step(fill)))?) };
    Ok(())
}

fn row_id(it: &side::Item) -> Option<RowId> {
    it.look.open.map(|chart| RowId::Item(it.id, chart))
}

/// 판의 곡 한 줄, 제외한 곡은 줄을 흐리게 하고 재킷에 제외 표시
fn draw_pick(p: &Paint, res: &Res, look: Option<&RowLook>, ban: Presence, (left, y, right): (f32, f32, f32)) -> Result<()> {
    let (scale, alpha, _) = ban.icon_look();
    let (g, slot, a) = (p.g, popup::jacket_slot(p.s, left, y), 1.0 - (1.0 - DISABLED.a) * alpha);
    if let Some(look) = look {
        side::draw_row(p, (res.jacket(look.song), None), left, y, right, look, a)?;
    } else {
        popup::draw_cover(g, None, &slot, a)?;
        let ink = g.brush(white(alpha_step(FAINT.a * a)))?;
        p.draw_row_text(left, y, right, ("인식 실패", 0.0), "마우스 등에 가려졌거나 새로 나온 곡이에요", None, (&ink, &ink))?;
    }
    if alpha > 0.0 {
        let (r, k) = (slot.rect, (slot.rect.right - slot.rect.left) / CROSS_VIEW * scale);
        unsafe {
            g.dc.SetTransform(&windows_numerics::Matrix3x2 { M11: k, M12: 0.0, M21: 0.0, M22: k, M31: (r.left + r.right) / 2.0, M32: (r.top + r.bottom) / 2.0 });
            g.dc.FillGeometry(&res.cross, &g.brush(with_alpha(CROSS_INK, alpha_step(alpha)))?, None);
            g.dc.SetTransform(&windows_numerics::Matrix3x2::identity());
        }
    }
    Ok(())
}

/// 제외 표시의 두 획, 가운데가 (0, 0)
fn cross(factory: &ID2D1Factory1) -> Result<ID2D1PathGeometry1> {
    // 한쪽 끝에서 한 바퀴 도는 차례
    let outline = [(-1.0, -1.0, true), (1.0, -1.0, false), (1.0, 1.0, true), (-1.0, 1.0, false)].into_iter().flat_map(|(sx, sy, inward)| {
        let mut side = CROSS.map(|(x, h)| (x * sx, h * sy));
        if inward {
            side.reverse();
        }
        side
    });
    let k = std::f32::consts::FRAC_1_SQRT_2;
    unsafe {
        let path = factory.CreatePathGeometry()?;
        let sink = path.Open()?;
        sink.SetFillMode(D2D1_FILL_MODE_WINDING);
        for turn in [k, -k] {
            let points: Vec<_> = outline.clone().map(|(x, y)| gfx::pt(k * x - turn * y, turn * x + k * y)).collect();
            sink.BeginFigure(points[0], D2D1_FIGURE_BEGIN_FILLED);
            sink.AddLines(&points[1..]);
            sink.EndFigure(D2D1_FIGURE_END_CLOSED);
        }
        sink.Close()?;
        Ok(path)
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

impl Made {
    /// 등록 내역만 바뀌었으면 보이던 `shown` 그대로, 날이나 검색 조건이 바뀌었으면 기다리지 않음
    fn held(self, shown: Self) -> Self {
        if (Self { serial: shown.serial, ..self }) == shown { shown } else { self }
    }
}

/// 친 글, 검색바와 곡 화면의 키워드와 메모 줄마다 따로
#[derive(Default)]
pub(crate) struct Find {
    pub search: Search,
    /// 찾는 글이 정해짐, 다음 `refresh`에서 다시 찾음
    pub refind: bool,
    text_scroll: Cell<f32>,
}

impl Find {
    /// 목록에 걸 글을 지금 친 글로 정함
    fn commit(&mut self) {
        self.refind |= self.search.commit();
    }

    /// `hint`는 비었을 때의 안내 글
    pub fn draw(&self, p: &Paint, bar: D2D_RECT_F, at: (f32, f32), hint: &str, caret: bool) -> Result<()> {
        let fit = |caret_x, end, room| popup::fit_scroll(self.text_scroll.get(), caret_x, end, room);
        self.text_scroll.set(p.draw_input(bar, at, hint, (&self.search.edit, &self.search.preedit), caret, fit)?);
        Ok(())
    }
}

/// 최근 플레이 화면에 보이는 것
struct PlayedView {
    made: PlayedMade,
    /// 고른 칸, 다른 화면에 다녀오거나 창을 닫았다 열어도 그대로
    tab: usize,
    /// 쌓인 판과 곡 수가 붙음
    tabs: CountTabs<{ TABS.len() }>,
    matches: Vec<MatchLook>,
    /// 다른 화면에 가 있음
    away: bool,
    /// 가장 최근 판의 시각, 새로 쌓인 판을 가림
    newest: Option<u64>,
    /// 같은 판을 이어 읽으며 제외가 늘어나는 건 맨 앞 판뿐
    bans: [Presence; 5],
    /// 판을 내린 자리
    scroll: Scroll,
    list: List,
    find: Find,
    rise: Rise,
}

impl PlayedView {
    fn new() -> Self {
        Self {
            made: PlayedMade::default(),
            tab: 0,
            tabs: CountTabs::new(TABS),
            matches: Vec::new(),
            away: false,
            newest: None,
            bans: [Presence::new(0.0); 5],
            scroll: Scroll::new(),
            list: List::new(),
            find: Find::default(),
            rise: Rise::new(),
        }
    }

    fn follow_bans(&mut self, watched: bool) {
        let Some(m) = self.matches.first() else { return };
        for (ban, (_, on)) in self.bans.iter_mut().zip(&m.songs) {
            if watched && self.newest == Some(m.at) {
                ban.go(*on);
            } else {
                *ban = Presence::new(*on as u8 as f32);
            }
        }
    }

    fn step(&mut self, dt: f32) {
        self.rise.step(dt);
        self.list.step(dt);
        self.scroll.step(dt);
        self.tabs.step(dt);
        self.bans.iter_mut().for_each(|ban| ban.step(dt));
    }

    fn moving(&self) -> bool {
        self.list.moving() || self.scroll.moving() || self.tabs.moving() || self.bans.iter().any(Presence::moving)
    }
}

/// 최근 플레이 화면을 만든 조건, 하나라도 달라지면 다시 만듦
#[derive(PartialEq, Default)]
struct PlayedMade {
    serial: usize,
    on: bool,
    tab: usize,
    find_rev: u32,
    /// 지난 시간 글, 판과 곡마다 바뀌는 때가 달라서 글로 견줌
    times: Vec<String>,
}

/// 판 하나에 그릴 것
struct MatchLook {
    at: u64,
    ago: String,
    mine: bool,
    /// 밴픽에 나온 곡과 내가 제외했는지, 못 읽은 곡은 None
    songs: [(Option<RowLook>, bool); 5],
}

fn capsule(g: &Gfx, r: D2D_RECT_F) -> Result<ID2D1Geometry> {
    unsafe { g.factory.CreateRoundedRectangleGeometry(&rounded(r, (r.bottom - r.top) / 2.0))? }.cast()
}

/// 바가 있는 화면에서 먼저 기록해 두는 그림, `bar`는 바와 선택 막대와 필터 버튼이 녹아 붙은 모양
struct Layers {
    /// 바 밑의 띠와 거기 비칠 흐린 줄
    edge: Option<(D2D_RECT_F, ID2D1Image)>,
    bar: Field,
    /// 굴리는 동안 `bar` 대신 쓰는 그림
    plate: Option<Plate>,
    /// `bar`에서 빠져 따로 떠 있는 필터 버튼
    button: Option<Field>,
    /// 선택 막대의 내용
    picks: Option<Panel>,
    /// 필터 메뉴와 옆 판들, 뒤가 위에 뜸
    panels: Vec<Panel>,
}

/// 목록 위에 떠 있는 판의 모양과 테두리 선의 위와 아래
type Field = (ID2D1Geometry, (f32, f32));

fn draw_plate(g: &Gfx, (shape, light): &Field) -> Result<()> {
    unsafe {
        g.dc.FillGeometry(shape, &g.brush(TINT)?, None);
        g.dc.FillGeometry(shape, &g.brush(white(FILL_FRAME))?, None);
    }
    gfx::draw_rim(g, shape, *light)
}

/// 빈 자리의 글과 아래로 비켜난 거리
type Bare = (Panel, f32);

/// 그림과 불투명도
type Panel = (ID2D1Image, f32);

/// 메뉴와 옆 판, 바탕까지 한 그림으로 만들어 통째로 흐려짐, `draw`는 판 왼쪽 위가 (0, 0)
unsafe fn record_panel(p: &Paint, shown: Option<(D2D_RECT_F, f32)>, draw: impl FnOnce() -> Result<()>) -> Result<Option<Panel>> {
    let Some((r, alpha)) = shown else { return Ok(None) };
    let image = gfx::record(&p.g.dc, || {
        p.draw_over(r, filter::RADIUS)?;
        p.g.dc.SetTransform(&windows_numerics::Matrix3x2::translation(r.left, r.top));
        draw()
    })?;
    Ok(Some((image.cast()?, alpha)))
}

/// 제자리에서 `away`만큼 비켜서
fn show_panel(p: &Paint, (image, alpha): &Panel, away: windows_numerics::Vector2) {
    let dc = &p.g.dc;
    gfx::faded(dc, *alpha, None, || unsafe { dc.DrawImage(image, Some(&away), None, D2D1_INTERPOLATION_MODE_LINEAR, D2D1_COMPOSITE_MODE_SOURCE_OVER) });
}

fn visible(list: &List, area: D2D_RECT_F, s: f32) -> impl Iterator<Item = side::Band> + '_ {
    list.shown(area.top + (lay::PAD * s).round(), (lay::ROW_H * s).round(), (area.top, area.bottom))
}

/// 곡 제목과 그 채보의 레벨, 층수
fn about(chart: Chart, song: Option<&Song>) -> (String, Option<u8>, Option<f32>) {
    // 새 곡이 나온 뒤에 친 기록을 옛 곡 데이터로 열 수 있음, 데이터를 받으면 폴더가 바뀌어 다시 만듦
    let Some(song) = song else { return (popup::unknown_song(chart.song), None, None) };
    (song.name.clone(), song.level(chart.mode, chart.diff), song.floor(chart.mode, chart.diff))
}

/// 최근 플레이의 곡 줄, `ends`는 채보의 층수를 받아 난이도 앞에 쓸 층수와 난이도 아래 글을 정함
fn played_row(chart: Chart, songs: &HashMap<SongId, &Song>, ends: impl Fn(Option<f32>) -> (Option<f32>, String)) -> RowLook {
    let song = songs.get(&chart.song).copied();
    let (title, level, floor) = about(chart, song);
    let (floor, end) = ends(floor);
    let mut look = RowLook::plain(chart, (title, song.map_or_else(String::new, |s| s.composer.clone())), level, floor, end);
    look.open = song.map(|_| chart);
    look
}

/// 등록 기록 한 줄, 앞은 줄 번호
fn row(done: &auto_record::Done, songs: &HashMap<SongId, &Song>) -> (usize, side::Row, RowLook) {
    let state = done.failed.clone().map_or(RowState::Pending, RowState::Failed);
    let row = side::Row::Score { entry: done.entry.clone(), state };
    let chart = done.entry.chart;
    let song = songs.get(&chart.song).copied();
    let (title, level, floor) = about(chart, song);
    let mut look = RowLook::of(&row, title, level, floor);
    look.open = song.map(|_| chart);
    look.judge = auto_record::glow(done.entry.judge);
    look.feats = done.feats.clone();
    (done.id, row, look)
}

/// 보이는 동안 앱 상태를 따라감 (주기 타이머와 창에서 무언가 바꾼 뒤)
pub(crate) fn sync(a: &mut App) {
    a.client.save_memo(&mut a.popup);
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
        Switch::HideNames if popup.toggle_value(Toggle::AutoRecord) && popup.screenshots => ("닉네임을 가린 사진을 한 장 더 저장", Some(popup.hide_names)),
        Switch::HideNames => ("자동 성과 스크린샷을 켜면 사용 가능", None),
        Switch::BanPick => ("버서스와 래더에서 곡마다 행이봇 상수와 BPM을 표시", Some(popup.ban_pick)),
        Switch::Played => ("친 곡과 버서스에서 나온 곡을 기록", Some(popup.played)),
        Switch::Broadcast => ("화면에 보이는 계정 정보를 가림", Some(popup.broadcast)),
        Switch::Animate => ("플레이 중에도 앱 창의 움직임을 계속 재생", Some(popup.animate)),
        Switch::RandomToast => ("무작위로 고른 곡을 알림으로 표시", Some(popup.random_toast)),
        Switch::LowToast => ("알림을 게임 화면 아래쪽에 표시", Some(popup.low_toast)),
        Switch::Autostart => ("로그인하면 트레이에서 바로 시작", Some(tray::autostart_on())),
        Switch::CloseToTray => ("창을 닫아도 트레이에서 계속 실행", Some(popup.close_to_tray)),
    });
    let look = Look {
        nickname: popup.member_label().to_owned(),
        switches,
        kinds: popup.auto_kinds,
        names: popup.hidden_names,
        hard_max: popup.auto_hard_max,
        link: link::Look::new(popup),
        version: a.updates.version_line(auto_record::blocks_update(a)),
        notice: a.updates.data_notice,
        folded: popup.menu_folded,
    };
    a.client.update(look);
    if let Some(page) = &mut a.client.song {
        let id = page.chart.song;
        if a.popup.song(id).is_some_and(|song| page.tell(song, a.popup.dlc_name(song), Mode::ALL.map(|mode| a.popup.records.song(id, mode)), |mode, diff| a.popup.library().memo(id, mode, diff))) {
            a.client.wake();
            // 내용이 이제야 채워져서 멈춘 커서 밑에 누를 것이 생겼을 수 있음
            a.client.look_again();
        }
    }
    let resting = !a.popup.animate && crate::game_front();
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
    let any = a.auto.done(member).next().is_some();
    if !any {
        // 필터 버튼도 없어져서 고른 날에서 못 돌아옴, 접히던 줄은 마저 접히게 같은 목록으로 둠
        a.client.filter.set_open(false);
        (a.client.filter.filter.day, a.client.made.filter.day) = (None, None);
    }
    let made = Made { serial: a.auto.serial, member, find_rev: a.popup.find_rev, filter: a.client.filter.filter, today };
    let made = if a.auto.held { made.held(a.client.made) } else { made };
    // 곡 데이터를 새로 받으면 폴더가 달라짐, 제목과 재킷이 바뀌었을 수 있음
    let dir = a.popup.jacket_dir();
    let moved = a.client.jacket_dir != dir;
    if moved {
        a.client.jacket_dir = dir.to_owned();
    }
    if moved || a.client.made != made || a.client.find.refind {
        let App { client: c, auto, popup, .. } = a;
        c.wake();
        // 다른 회원의 목록이나 찾은 결과는 처음부터 보이고 줄도 바로 바뀜
        let still = c.made.member == member && !c.find.refind;
        let midnight = c.made.today != today && made.filter.day.is_none();
        let same = still && c.made.filter == made.filter && !midnight;
        let watched = still && c.on_screen() && c.on_recent();
        // 줄을 비우기 전에, 겹쳐 사라질 옛 화면의 티어가 마지막으로 다 그린 때로 되돌아가지 않게 함
        if midnight && watched && c.still.is_some() {
            c.paint();
        }
        // 층수나 특성이 바뀌면 쓸던 사이에 줄이 끼거나 빠질 수 있음
        if !same || moved {
            c.end_swipe();
        }
        if !same {
            c.list.renew();
        }
        c.made = made;
        let kept = || auto.done(member).filter(|d| made.filter.keeps(&d.entry));
        c.filter.marks = kept().map(|d| d.day).collect();
        // 쌓여도 하루치만 만듦
        let day = made.filter.day.unwrap_or(today);
        let shown = || kept().filter(|d| d.day == day);
        let has = auto.done(member).any(|d| d.day == day);
        if c.rise.on && !has && c.page == Page::Recent {
            c.end_search();
        }
        c.find.refind = false;
        c.filter.today = today;
        c.filter.count = shown().filter(|d| d.failed.is_none()).count();
        if midnight {
            // 열린 메뉴도 옛 화면에 담겨 목록과 같이 겹쳐 사라짐
            c.filter.reset();
            if watched {
                c.swap.swap();
            }
        }
        // 처음 생긴 버튼은 바에서 나오고, 먼저 있던 버튼은 그대로 있음
        if c.rise.go(has, watched && !midnight) && !c.alone {
            c.filter.button.beads.reset();
        }
        if !has {
            c.alone = any;
        }
        c.find.search.run(popup, popup.mode_choice, shown().map(|d| d.entry.chart.song));
        let songs = popup.songs().iter().map(|s| (s.id, s)).collect();
        let rows: Vec<_> = shown().filter(|d| c.find.search.keeps(d.entry.chart)).map(|d| row(d, &songs)).collect();
        let row_h = c.px(lay::ROW_H);
        c.list.merge(rows, same && watched, row_h);
        // 못 보냈던 줄이 지워지면 끝이 당겨짐
        let end = c.scroll_end();
        c.list.fit(end);
        // 찾은 줄은 움직임 없이 바로 바뀜
        c.lay_bars();
        c.look_again();
        if let Some(res) = c.res.as_mut().filter(|_| moved) {
            res.jackets.clear();
            res.rolled.take();
        }
    }
    let App { client: c, auto, played, popup, .. } = a;
    if moved {
        c.played.made = PlayedMade::default();
        c.board.stale = true;
        c.stats.forget();
    }
    c.follow_played(played, popup, varchive::now());
    let row_h = c.px(lay::ROW_H);
    let turned = c.on_board() && c.board.follow(popup, ROWS, row_h)
        || c.on_stats() && c.stats.follow(auto, member, today, popup.songs());
    if turned {
        c.wake();
        if let Some(res) = &c.res {
            res.rolled.take();
        }
        c.lay_bars();
        c.look_again();
    }
}

pub(crate) fn open_version(a: &mut App) {
    a.client.go(Page::Settings, GROUPS.len() - 1);
    open(a);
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
    crate::update_activated(a);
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
        Hit::Info(_) | Hit::Scroll | Hit::Picks(pick_bar::Part::Body) | Hit::Chooser => {}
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
                crate::save_failed(a, "등록 내역 삭제 실패");
            }
        }
        Hit::Tab(tab) if a.client.on_stats() => a.client.stats.pick(tab),
        Hit::Tab(tab) => a.client.pick_tab(tab),
        Hit::Mode(mode) => {
            let row_h = a.client.px(lay::ROW_H);
            a.client.board.choose(mode, row_h);
        }
        Hit::Sift(part) => a.client.board.press(part),
        Hit::Stats(part) => a.client.stats.press(part),
        Hit::Row(id) => a.client.open_row(id),
        Hit::Song(song_page::Part::Note(song_notes::Part::Remove(i))) => a.client.remove_word(&mut a.popup, i),
        Hit::Song(part) => return a.client.song.as_mut().and_then(|song| song.press(part)).map(After::Open),
        Hit::MyPage => return Some(After::Open(format!("{}/mypage", varchive::SITE))),
        Hit::Switch(i) => match SWITCHES[i] {
            Switch::Popup(toggle) => crate::flip(a, toggle),
            Switch::Screenshots => {
                flip(a, |p| &mut p.screenshots);
                auto_record::sync(a);
            }
            Switch::HideNames => flip(a, |p| &mut p.hide_names),
            Switch::BanPick => flip(a, |p| &mut p.ban_pick),
            Switch::Played => {
                flip(a, |p| &mut p.played);
                played::switched(a);
            }
            Switch::Broadcast => flip(a, |p| &mut p.broadcast),
            Switch::Animate => flip(a, |p| &mut p.animate),
            Switch::RandomToast => flip(a, |p| &mut p.random_toast),
            Switch::LowToast => {
                flip(a, |p| &mut p.low_toast);
                a.toast.follow(&a.popup);
            }
            Switch::Autostart => tray::toggle_autostart(),
            Switch::CloseToTray => flip(a, |p| &mut p.close_to_tray),
        },
        Hit::Kinds(part) => {
            if let Some(i) = a.client.kinds.press(part) {
                crate::flip_kind(a, i);
            }
        }
        Hit::Names(part) => {
            if let Some(i) = a.client.names.press(part) {
                a.popup.hidden_names[i] ^= true;
                crate::save_settings(a);
            }
        }
        Hit::Folder => match shots::open_dir() {
            Ok(dir) => return Some(After::Open(dir.to_string_lossy().into_owned())),
            Err(e) => eprintln!("스크린샷 폴더를 만들지 못함 {e}"),
        },
        Hit::Update if a.client.look.version.install != Install::Ready => a.client.go(Page::Settings, GROUPS.len() - 1),
        Hit::Update | Hit::Version(true) => return crate::replace::start(a, false),
        Hit::Version(false) => {
            a.updates.ask();
            crate::start_update(a);
        }
        Hit::Link(button) => return crate::press_link(a, button, a.client.hwnd),
        Hit::Notice if a.client.look.notice == Some(DataNotice::Outdated) => return crate::replace::start(a, false),
        Hit::Notice => crate::retry_data(a),
    }
    None
}

/// 한글 조합 중에도 Esc와 화살표는 창에서 처리하고 자모와 Backspace는 입력기에 맡김
fn key(w: &mut Window, key: VIRTUAL_KEY) -> VIRTUAL_KEY {
    // 잡은 채로 화면을 바꾸면 목록이 줄 중간에 섬
    if w.down == Some(Hit::Scroll) {
        w.release();
        w.wake();
    }
    let Some(real) = (key == VK_PROCESSKEY).then(|| popup::ime_key(w.hwnd, false)).flatten() else { return key };
    w.finish();
    real
}

thread_local! {
    /// 계정 메뉴가 떠 있음, 앱을 빌린 중에도 봐야 해서 따로 둠
    static PICKING: Cell<bool> = const { Cell::new(false) };
    /// 배율마다 만들어 둔 아이콘 ([`bar_icon`])
    static BAR_ICONS: RefCell<Vec<(isize, HICON)>> = const { RefCell::new(Vec::new()) };
}

/// 배율이 `dpi`인 작업 표시줄에 딱 맞는 exe 아이콘, 창에 달아 둔 걸 그대로 쓰면 줄이느라 흐려짐
/// 받아 간 쪽이 언제까지 쓰는지 몰라서 지우지 않고 다시 씀
pub(crate) fn bar_icon(dpi: isize) -> Option<HICON> {
    BAR_ICONS.with_borrow_mut(|made| {
        if let Some(&(_, icon)) = made.iter().find(|(d, _)| *d == dpi) {
            return Some(icon);
        }
        // 배율 100%에서 24픽셀
        let icon = sys::exe_icon(dpi as i32 / 4)?;
        made.push((dpi, icon));
        Some(icon)
    })
}

/// 여기서 연 메뉴에 밀린 것뿐이라 창을 앞에 있는 모습으로 둠, 안 그러면 여닫을 때마다 그림자가 깜빡임
pub(crate) fn holds_frame(msg: u32, wp: WPARAM) -> bool {
    msg == WM_NCACTIVATE && wp.0 == 0 && PICKING.get()
}

/// 누른 것을 바로 처리하게 내줌, 메모를 못 쓰면 누른 것이 풀려서 안 넘어가고 까닭이 보임
fn take_press(a: &mut App) -> Option<Hit> {
    if !a.client.unsaved.is_empty() {
        sync(a);
    }
    let hit = a.client.down;
    a.client.release();
    hit
}

// 이 둘 때문에 windows 크레이트 기능을 하나 더 켜지 않으려고 값만 적음
const APPCOMMAND_BROWSER_BACKWARD: u32 = 1;
const APPCOMMAND_BROWSER_FORWARD: u32 = 2;

pub(crate) fn message(a: &mut App, msg: u32, wp: WPARAM, lp: LPARAM) -> (Option<LRESULT>, Option<After>) {
    let w = &mut a.client;
    let mut pressed = None;
    match msg {
        WM_CLOSE => close(a),
        // Alt나 F10만 누르면 안 보이는 창 메뉴로 들어가서 다음 키까지 화면이 멈춤, Alt + Space는 그대로 둠
        WM_SYSCOMMAND if wp.0 & 0xFFF0 == SC_KEYMENU as usize && lp.0 == 0 => return (Some(LRESULT(0)), None),
        WM_NCHITTEST => {
            let at = sys::mouse_in(w.hwnd, lp);
            let bar = at.1 < w.px(BAR_H) && w.bar_hit(at).is_none() && w.content_hit(at).is_none();
            return (Some(LRESULT(if bar { HTCAPTION } else { HTCLIENT } as isize)), None);
        }
        WM_ACTIVATE => {
            w.active = (wp.0 & 0xFFFF) as u32 != WA_INACTIVE;
            if !w.active {
                w.close_menus(None);
                w.rest_memo();
            }
            w.wake();
            // 검색창에서 고치던 메모부터 저장해야 이어 누른 칸에 옛 글이 안 들어감
            if w.active {
                a.popup.save_memo();
            }
            sync(a);
            return (None, None);
        }
        WM_DPICHANGED => {
            let r = unsafe { &*(lp.0 as *const RECT) };
            let size = w.rescale(sys::monitor_work_area(sys::monitor_for_rect(r)));
            w.resize((r.left, r.top), size);
        }
        // 창을 끄는 동안엔 프레임이 안 돌아서 페이드 중이던 것도 반쯤 흐려진 채 멈춤
        WM_NCLBUTTONDOWN => {
            w.close_notes();
            // 저장하기 전에 그리면 끄는 내내 고치기 전 메모가 보임
            sync(a);
            a.client.reset_menus();
            a.client.paint();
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
        WM_SETCURSOR if (lp.0 & 0xFFFF) as u32 == HTCLIENT && w.down.or(w.hover).is_some_and(Hit::types) => unsafe {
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
            w.list_find().commit();
            sync(a);
            return (Some(LRESULT(0)), None);
        }
        WM_TIMER if wp.0 == TIMER_HOLD => {
            let _ = unsafe { KillTimer(Some(w.hwnd), TIMER_HOLD) };
            a.auto.held = false;
            sync(a);
            return (Some(LRESULT(0)), None);
        }
        WM_MOUSEMOVE if w.swipe.is_some() => {
            let (at, slop) = (sys::mouse_at(lp), w.px(popup::DRAG_START));
            if w.swipe.as_mut().is_some_and(|s| s.moved(at.1, slop)) {
                w.swipe_at(at.1);
            }
            w.point(at);
        }
        WM_MOUSEMOVE if w.down.is_some_and(Hit::types) => w.place_caret(sys::mouse_at(lp).0, true),
        WM_MOUSEMOVE if w.down == Some(Hit::Scroll) => {
            let y = sys::mouse_at(lp).1;
            let stepped = w.stepped().map(|(scroll, ..)| scroll.drag(y));
            if stepped.unwrap_or_else(|| w.listed_mut().scroll.drag(y)) {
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
            w.board.menu.left();
            w.kinds.left();
        }
        WM_RBUTTONDOWN | WM_RBUTTONDBLCLK if w.down.is_none() => w.begin_swipe(sys::mouse_at(lp)),
        WM_RBUTTONUP if w.swipe.is_some() => {
            w.release();
            w.follow(sys::mouse_at(lp));
        }
        WM_LBUTTONDOWN | WM_LBUTTONDBLCLK | WM_LBUTTONUP if w.swipe.is_some() => {}
        WM_LBUTTONDBLCLK if w.drops_second(w.hit(sys::mouse_at(lp))) => {}
        WM_LBUTTONDOWN | WM_LBUTTONDBLCLK => {
            w.wake();
            w.down = w.hit(sys::mouse_at(lp)).filter(|&h| h != Hit::Account || !a.menu.just_left());
            w.missed = w.down.is_none();
            w.fleeting = matches!(w.down, Some(Hit::Picks(_) | Hit::Row(_) | Hit::Song(song_page::Part::Mode(_) | song_page::Part::Diff(_) | song_page::Part::Memo(_) | song_page::Part::Note(song_notes::Part::Remove(_)))));
            match w.down {
                Some(Hit::Filter(Part::Button)) => w.filter.button.hold(sys::mouse_at(lp), w.hwnd),
                Some(Hit::Sift(board_filter::Part::Button)) => w.board.menu.button.hold(sys::mouse_at(lp), w.hwnd),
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
            match w.down {
                Some(Hit::Song(song_page::Part::Note(song_notes::Part::Type(field)))) => w.write_note(field),
                Some(Hit::Song(song_page::Part::Note(_)) | Hit::Scroll) => {}
                _ => w.close_notes(),
            }
            if w.typing && w.song.is_none() || w.down == Some(Hit::Search) {
                w.finish();
                w.focus(false);
            }
            if w.down.is_some_and(Hit::types) {
                w.place_caret(sys::mouse_at(lp).0, unsafe { GetKeyState(VK_SHIFT.0 as i32) } < 0);
            }
            if w.down == Some(Hit::Scroll) {
                w.press_bar(sys::mouse_at(lp).1);
            }
            if w.down.is_some_and(|hit| w.chooses(hit)) {
                pressed = take_press(a);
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
        // 마우스 옆 버튼을 떼면 제목 줄 위에서도 윈도우가 이걸로 바꿔 보냄
        WM_APPCOMMAND => {
            // 위쪽 네 비트는 보낸 장치라 뺌
            let hit = match (lp.0 >> 16) as u32 & 0xFFF {
                APPCOMMAND_BROWSER_BACKWARD => Hit::Back,
                APPCOMMAND_BROWSER_FORWARD => Hit::Forward,
                // 음량 같은 다른 명령은 윈도우에 맡김
                _ => return (None, None),
            };
            if w.press_side(hit) {
                pressed = take_press(a);
            }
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
                Some(Hit::Sift(part)) => part != board_filter::Part::Button,
                hit => matches!(hit, Some(Hit::Group(_) | Hit::Chooser)),
            };
            // 칸을 고른 커서가 손잡이 위에 남아 있어도 굴러감
            if w.scroll().is_some() && side::inside(&w.content_rect(), at) && !over_menu {
                w.scroll_by((wp.0 >> 16) as i16 as i32);
            }
        }
        WM_IME_STARTCOMPOSITION | WM_IME_COMPOSITION | WM_IME_ENDCOMPOSITION => {
            if !w.can_type() {
                popup::cancel_rate_ime(w.hwnd, msg, lp);
                return (Some(LRESULT(0)), None);
            }
            let hwnd = w.hwnd;
            match w.find_mut().search.ime(hwnd, msg, lp) {
                Some(true) => w.typed(),
                Some(false) => w.focus(true),
                None => {}
            }
            if let Some(p) = w.pen() {
                let (r, (x, _), Find { search, text_scroll, .. }) = (w.field(), w.field_text(), w.find());
                popup::place_ime(w.hwnd, x - text_scroll.get() + p.input_x(&search.text(), search.edit.caret()), r.top, r.bottom - r.top);
            }
        }
        // 칸을 누르지 않고 바로 쳐도 찾음, 검색창처럼
        WM_CHAR if w.can_type() => {
            if w.find_mut().search.char(wp.0 as u32) {
                w.typed();
            }
        }
        WM_KEYDOWN => match key(w, VIRTUAL_KEY(wp.0 as u16)) {
            key if w.note_key(&mut a.popup, key, lp.0 >> 30 & 1 != 0) => sync(a),
            VK_ESCAPE if w.filter.back() || w.kinds.back() || w.names.back() || w.board.menu.back() || std::mem::take(&mut w.choosing) => {
                w.release();
                w.wake();
            }
            VK_ESCAPE if w.song.is_some() => pressed = Some(Hit::Back),
            VK_ESCAPE if w.has_picks() => {
                w.release();
                w.pick_all(false);
            }
            VK_ESCAPE if w.typing || w.find().search.changed() || !w.find().search.text().is_empty() => {
                w.end_search();
                sync(a);
            }
            VK_ESCAPE => w.hide(),
            key if w.can_type() && w.edit_key(key) => {}
            VK_UP | VK_DOWN if w.filter.button.open || w.board.menu.button.open || w.kinds.open || w.names.open || w.choosing => {}
            key @ (VK_UP | VK_DOWN) if !w.typing => {
                pressed = w.beside(key == VK_DOWN);
            }
            VK_V if w.on_link() && unsafe { GetKeyState(VK_CONTROL.0 as i32) } < 0 => {
                // 누르고 있어도 한 번만
                pressed = (lp.0 >> 30 & 1 == 0).then_some(Hit::Link(link::Button::Paste));
            }
            _ => return (None, None),
        },
        _ => return (None, None),
    }
    let after = pressed.and_then(|hit| press(a, hit));
    if pressed.is_some() || !a.client.unsaved.is_empty() {
        sync(a);
    }
    // 이 메시지만 처리했으면 1로 답해야 함
    (Some(LRESULT((msg == WM_APPCOMMAND) as isize)), after)
}
