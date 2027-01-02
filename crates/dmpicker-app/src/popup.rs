//! 검색창: 너비 540 px 고정, 알림과 같은 반투명 판, 호버하면 나오는 필터·히스토리·톱니 버튼,
//! 결과 자리에 뜨는 설정·히스토리 시트, 한글 IME, 키보드·마우스

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use unicode_segmentation::UnicodeSegmentation;
use windows::core::{Interface, Result, BOOL};
use windows::Win32::Foundation::{HWND, LPARAM, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
pub(crate) use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::Input::Ime::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

use dmpicker_search::{Diff, Mode};

use crate::anim::{open_scale, Ease, Spring, Tween, OPEN, OPEN_FADE, OPEN_KICK};
use crate::beam::{Beam, Kind};
use crate::blob;
use crate::catalog::{chart_text, Catalog, DlcPack, Song};
use crate::edit::{clean_paste, Editor};
use crate::gfx::{
    self, alpha_step, circle, color, record, rect, rounded, rrect, white, with_alpha, Drawing, Gfx, Retarget, BEARING, CARET, DISABLED,
    FAINT, FAVORITE, FILL_HOVER, FILL_OVER, FILL_PRESSED, FILL_SELECTED, FILL_STRONG, FILL_TRACK, SUB, TEXT, TINT,
};
use crate::hotkey::Hotkey;
use crate::live_text::{self, Align, LiveText, Pen, SWAP};
use crate::icons::Icon;
use crate::link;
use crate::playlist::{self, Entry, Failure, Library, Pattern, Playlist, Recent, Reply};
use crate::scroll::{Scroll, Span};
use crate::sys;
use crate::update::{DataNotice, Install};
use crate::varchive::upload::RATE_ARROW;
use crate::{record_filter, varchive};

mod filter;
mod presets;
mod reorder;

const LIMIT: usize = 50;
/// 채보 메모와 키워드 하나의 최대 길이 (화면 글자), 메모는 어느 창에서나 한 줄에 다 보임
pub(crate) const MEMO_LIMIT: usize = 30;
pub(crate) const KEYWORD_LIMIT: usize = 15;
pub(crate) const KEYWORD_LONG: &str = "키워드 하나에 15자까지";
/// 검색창 시트에서 칩이 놓이는 폭
const KEYWORDS_W: f32 = lay::W - lay::INSET * 2.0;
pub(crate) const KEYWORD_HINT: &str = "추가할 키워드";
const MEMO_HINT: &str = "메모";
/// 키워드나 메모를 적어 둔 게 없음
pub(crate) const NOTHING_YET: &str = "아직 없음";
pub(crate) const NO_MATCH: &str = "일치하는 곡 없음";
const NO_HIDDEN_SONGS: &str = "숨긴 곡 없음";
const EXCLUDE_TITLE: &str = "검색 제외";
const DONE_LABEL: &str = "완료";
pub(crate) const SCAN_REQUIRED: &str = "곡 목록 인식 필요";
pub(crate) const LIST_MISMATCH: &str = "곡 목록과 화면 불일치";
pub(crate) const START_SCAN: &str = "목록 인식 시작";
pub(crate) const RESCAN: &str = "다시 인식";
const IDENTITY: windows_numerics::Matrix3x2 = windows_numerics::Matrix3x2::identity();
pub(crate) const TIMER_CARET: usize = 2;
pub(crate) const CARET_BLINK_MS: u32 = 530;
const TIMER_FOCUS: usize = 3; // 포커스를 잃은 뒤, 캡처 도구가 가져간 게 아니면 닫음
pub(crate) const TIMER_SEARCH: usize = 4; // 입력이 멈추면 입력한 글로 검색
/// 입력이 이만큼 멈춰야 결과를 바꿈
/// 단어를 치면서 거치는 덜 조합된 글자마다 목록이 통째로 바뀌지 않게
const SEARCH_DELAY_MS: u32 = 180;
/// 열기: 띄울 때 0에서 1로 (살짝 튐), 알림과 같음
pub(crate) const OPEN_SPRING: Spring = Spring::new(0.0, OPEN.0, OPEN.1);
/// 선택 강조 위치: 임계 감쇠라 넘치지 않고 줄까지 미끄러짐
pub(crate) const SEL_SPRING: Spring = Spring::new(0.0, 900.0, 60.0);
/// 닫기: 흐려지는 동안 검색창 전체가 바 가운데 쪽으로 이만큼 줄어듦
pub(crate) const CLOSE_SCALE: f32 = 0.95;
pub(crate) const CLOSE_SECS: f32 = 0.16;
const INFO_ICON: f32 = 14.0;
pub(crate) const TIP_H: f32 = 28.0;
/// 단축키를 못 받은 이유를 보여 주는 시간
const HOTKEY_NOTE_SECS: f32 = 2.0;
/// 세그먼트 손잡이 양 끝 스프링 (`SegThumb`), 가는 쪽 앞 끝은 0.3초·튐 0.2, 뒤 끝은 0.42초·튐 0.3
/// 뒤 끝이 늦게 따라와서 가는 동안 늘어났다 내려앉음
const SEG_LEAD: (f32, f32) = (439.0, 33.5);
const SEG_TRAIL: (f32, f32) = (224.0, 20.9);
/// 토글 노브 (stiffness, damping), 한 칸의 1할쯤 넘쳤다 돌아옴
const KNOB_SPRING: (f32, f32) = (685.0, 30.4);
/// 토글 색은 노브보다 짧게 따로, 눌렸던 노브도 이걸로 돌아옴
pub(crate) const QUICK_SECS: f32 = 0.18;
/// 유리 효과를 켜고 끄는 시간 (알림 포함), 판 전체가 바뀌어서 토글처럼 빠르면 몇 단계로 끊겨 보임
pub(crate) const GLASS_SECS: f32 = 0.4;
/// 누른 채 세로로 이만큼 넘게 움직여야 끌기
pub(crate) const DRAG_START: f32 = 4.0;
pub(crate) const QUICK_EASE: Ease = Ease(0.16, 1.0, 0.3, 1.0);
/// 토글을 누르는 동안 노브가 천천히 세로로 눌려 캡슐이 됨 (가로는 그대로)
const PRESS_Y: f32 = 10.0 / 12.0;
const PRESS_SECS: f32 = 0.42;
const PRESS_EASE: Ease = Ease(0.33, 1.0, 0.68, 1.0);
/// 뽑은 기록 초기화: 이보다 짧으면 짧게 누른 것, 게이지는 여기서부터 차서 보통 클릭엔 안 보임
const CLEAR_TAP_SECS: f32 = 0.25;
/// 이만큼 누르고 있으면 전부 지움
const CLEAR_HOLD_SECS: f32 = 1.2;
/// 한 프레임에 셀 수 있는 누른 시간
const CLEAR_STEP_MAX: f32 = 0.05;
/// 게이지가 빠지는 시간 (초), 다시 누를 때 새 게이지와 안 겹치게 `CLEAR_TAP_SECS`를 안 넘김
const CLEAR_GAUGE_SECS: f32 = 0.25;
/// 꾹 누르면 `초기화` 앞에 붙는 말
const CLEAR_ALL_WORD: &str = "전체 ";
/// 닫기: 판이 이 불투명도까지 흐려질 때쯤 글과 줄은 이미 사라짐
const CLOSE_TEXT_GONE: f32 = 0.5;
/// 패널 페이드, 높이는 그동안 바 아래에서 펼쳐지고 접힘 (`panel_h`)
pub(crate) const SHEET_IN_SECS: f32 = 0.22;
pub(crate) const SHEET_OUT_SECS: f32 = 0.16;
/// 판 높이가 멈췄다고 보는 차 (px), 0에서 펼 때 0.56초에 멈춤
/// 스프링 기준 0.01이면 0.85초까지 그리고 끝 0.35초는 0.25 px도 안 남은 움직임
pub(crate) const PANEL_REST: f32 = 0.1;
/// 판 높이 스프링 (stiffness, damping), 줄 접기 (`RowFold`)도 같은 걸 써서 시트를 바꿀 때와 같은 빠르기로 움직임
pub(crate) const PANEL_SPRING: (f32, f32) = (330.0, 29.0);
/// 줄이 빠지며 흐려지는 시간
const ROW_FADE_SECS: f32 = 0.15;
/// 목록·설정·검색 제외 스크롤 스프링 (stiffness, damping)
pub(crate) const SCROLL_SPRING: (f32, f32) = (600.0, 46.0);
/// 겹쳐 바꾸는 시간 (`Crossfade`), 길면 두 화면의 글이 겹쳐 보임
pub(crate) const SWAP_SECS: f32 = 0.12;
/// 즐겨찾기 별 (`StarMotion`): 색과 채움은 켤 때도 끌 때도 이 시간에 바뀜, 눌림과 점 튀기는 켤 때만
const STAR_FILL_SECS: f32 = 0.15;
/// 눌림: 앞 30 %에 이 배율까지 줄었다 나머지에 돌아옴, 구간마다 넘쳤다 돌아옴
const STAR_POP: f32 = 0.82;
const STAR_POP_SECS: f32 = 0.35;
const STAR_POP_EASE: Ease = Ease(0.34, 1.96, 0.64, 1.0);
/// 튀는 점이 나타나고 멀어지는 곡선 (`Spark::at`)
const SPARK_EASE: Ease = Ease(0.0, 0.0, 0.58, 1.0);
/// 같은 자리 아이콘 바꾸기 (`IconSwap`): 옛 아이콘은 반 크기로 줄며 번지고 흐려지며 빠지고
/// 새 아이콘은 조금 뒤 반 크기로 번진 채 들어와 커지며 또렷해짐
const ICON_SWAP_MIN: f32 = 0.5;
/// 옛 아이콘이 30 %쯤 빠졌을 때 새 아이콘이 출발함
pub(crate) const ICON_SWAP_WAIT: f32 = 0.05;
/// 다 빠졌을 때 흐림 표준편차 (DIP), 채보 칸도 같음
pub(crate) const ICON_SWAP_BLUR: f32 = 3.0;
/// 들어온 게 멈췄다고 보는 차, 아이콘 배율로 0.05 %라 멈출 때 맞춰도 안 보임
const ICON_SWAP_REST: f32 = 1e-3;
/// 채보 칸 나타나고 사라지기 (`cond_shown`), 칸 오른쪽 가운데 기준으로 이 배율까지 줄며 번지고 흐려짐
const COND_FADE_MIN: f32 = 0.9;

/// 바 오른쪽 버튼 순서 (`Beads::circle`), 나올 땐 앞 번호부터
const BEAD_FILTER: usize = 0;
const BEAD_HISTORY: usize = 1;
const BEAD_GEAR: usize = 2;
/// 버튼 사이 시차: 나올 땐 필터, 히스토리, 톱니 순으로 하나씩, 들어갈 땐 거꾸로
pub(crate) const BEAD_STAGGER: Duration = Duration::from_millis(70);
/// 커서가 들어오고 나간 뒤 버튼이 움직이기까지
const BEAD_HOVER: Duration = Duration::from_millis(100);
const BEAD_LEAVE: Duration = Duration::from_millis(400);
/// 버튼 나오기 스프링, 누른 버튼도 이걸로 돌아옴
const BEAD_SPRING: (f32, f32) = (300.0, 17.0);
/// 마우스로 누르는 동안 버튼 배율
const BEAD_PRESS: f32 = 1.08;
/// 누를 때 부푸는 스프링 (0.2초·튐 0.2)
const BEAD_PRESS_IN: (f32, f32) = (987.0, 50.3);
/// 짧게 눌렀다 떼도 이만큼은 부푼 뒤 돌아옴 (누름 진행 75 %)
const BEAD_PRESS_SHOWN: f32 = 1.0 + (BEAD_PRESS - 1.0) * 0.75;
/// 나오고 들어가는 동안 가로 속도 (DIP/초)만큼 가로로 늘어남, 0.16 x tanh(속도 / 600)
const BEAD_STRETCH_SPEED: f32 = 600.0;
const BEAD_STRETCH_MAX: f32 = 0.16;
/// 늘어남이 목표를 따라가는 스프링 (0.2초·튐 0.25), 멈추면 한 번 출렁이며 원으로 돌아옴
const BEAD_STRETCH: (f32, f32) = (987.0, 47.1);
/// 누름·늘어남이 멈췄다고 보는 차, 스프링 기준 0.01이면 반지름이 0.2 DIP라 멈출 때 맞추면 튐
const BEAD_REST: f32 = 1e-3;
/// 바와 버튼들을 녹여 붙이는 폭 (DIP, `blob`), 쉬는 간격과 같아서 쉴 땐 원래 모양 그대로
const BLOB_K: f32 = lay::BTN_GAP;

/// 설정 시트 키보드 포커스 (`kb_focus`), 화살표로 오가는 위에서 아래 순서
const FOCUS_MODE: usize = 0;
const FOCUS_DIFF: usize = 1;
const FOCUS_EXCLUDE: usize = 2;
const FOCUS_RESCAN: usize = 3;
const FOCUS_HOTKEY: usize = 4;
const FOCUS_KEEP: usize = 5;
const FOCUS_AUTO_RECORD: usize = 8;

/// 세그먼트 컨트롤 (`seg`) 자리
const SEG_MODE: usize = 0;
const SEG_DIFF: usize = 1;
const SEG_HISTORY: usize = 2;
const SEG_EXCLUDE: usize = 3;
const SEG_SORT: usize = 4;
const SEG_PLAY: usize = 5;
const SEG_KEYWORD: usize = 6;
const SEG_MEMO_MODE: usize = 7;
const SEG_MEMO_DIFF: usize = 8;

/// 논리 (96 dpi) 레이아웃, 검색창 전체 너비는 늘 `W`
pub(crate) mod lay {
    pub const W: f32 = 540.0;
    pub use crate::gfx::MARGIN; // 그림자 자리
    pub const BAR_H: f32 = 46.0;
    pub const BAR_R: f32 = 23.0;
    /// 바 왼쪽 아이콘 가운데와 입력 글 시작, 바 왼쪽 끝에서
    pub const LEAD_X: f32 = 24.0;
    pub const TEXT_X: f32 = 46.0;
    pub const BTN_GAP: f32 = 8.0;
    pub const BEADS: usize = 3; // 필터, 히스토리, 톱니 버튼 (하나당 바가 54 줄어듦)
    pub const GAP: f32 = 8.0; // 바와 패널 사이
    pub const PANEL_R: f32 = 20.0;
    pub const PAD: f32 = 8.0;
    pub const INSET: f32 = 16.0; // 패널 내용 안쪽 여백 (16 정렬선)
    pub const ROW_H: f32 = 48.0;
    pub const ROWS: usize = 6;
    pub const LEVEL_W: f32 = 60.0; // 줄 오른쪽 끝의 레벨 칸
    pub const PLAYLIST_LEVEL_W: f32 = 72.0; // 줄마다 모드가 다를 수 있는 목록은 모드까지, 가장 긴 "8B · MX 15"가 약 66
    pub const SETTINGS_H: f32 = 510.0; // 맨 아래 줄(464..494) 아래 16
    /// 제목과 설명 두 줄에 오른쪽 컨트롤이 있는 묶음끼리의 간격
    pub const LINE_H: f32 = 54.0;
    /// 설정 시트 휠 한 칸, 내 곡 목록부터 아래 묶음끼리의 간격
    pub const SETTINGS_WHEEL: f32 = LINE_H;
    /// 결과 줄 수 한도 기준 높이
    pub const CONTENT_H: f32 = 402.0;
    /// 탭 아래 끝, 제목·요약은 다른 시트 첫 줄 띠(위 8, 높이 48)에 두고 탭은 그 아래 8부터 높이 32
    pub const EXCLUDE_TOP: f32 = PAD + ROW_H + GAP + TAB_H;
    pub const TAB_H: f32 = 32.0;
    pub const DLC_ROW_H: f32 = 40.0;
    /// DLC 6.6줄, 곡 5.5줄이라 아래에 더 있는 줄이 걸쳐 보임
    pub const EXCLUDE_LIST_H: f32 = 264.0;
    /// 줄이 없을 때 목록 자리, 문구는 이 띠 가운데
    pub const EXCLUDE_EMPTY_H: f32 = 120.0;
    /// 설정 세그먼트 트랙 모서리, 히스토리·검색 제외 탭은 줄 강조와 같은 12
    pub const SEG_R: f32 = 9.0;
    pub const TOGGLE_W: f32 = 42.0;
    pub const TOGGLE_H: f32 = 24.0;
    pub const KNOB: f32 = 18.0; // 둘레 3
    pub const CARD_H: f32 = 84.0;
    pub const CARD_BTN_W: f32 = 112.0;
    /// 글 버튼, 모서리는 키워드 칩과 같음
    pub const BUTTON_H: f32 = 30.0;
    pub const BUTTON_R: f32 = 8.0;
    /// 줄 끝 버튼의 가장 좁은 폭
    pub const BUTTON_W: f32 = 88.0;
    /// 재킷과 글 사이
    pub const JACKET_GAP: f32 = 10.0;
    /// 줄 (`ROW_H`) 안에서 제목과 아랫줄의 위쪽
    pub const TITLE_Y: f32 = 6.67;
    pub const SUB_Y: f32 = 26.67;
    /// 키워드 칩, 줄 사이·칩 사이가 같음
    pub const CHIP_H: f32 = 28.0;
    pub const CHIP_GAP: f32 = 6.0;
    pub const COND_W: f32 = 52.0; // 오른쪽 여백 8까지
    /// 필터 시트: 맨 아래 기록 상태 세그먼트 (254..286) 아래 16
    pub const FILTER_H: f32 = 302.0;
    /// 결과 줄 배지, 재킷 오른쪽 아래에 걸침 (배지 오른쪽은 재킷 오른쪽 + 6, 아래는 재킷 아래 + 4)
    pub const BADGE: f32 = 18.0;
    /// 아랫줄 레이트 뒤에 붙는 배지 한 변
    pub const RATE_BADGE: f32 = 16.0;
    pub const TEXT_FADE: f32 = 16.0; // 입력 칸 글이 가려진 쪽 가장자리를 흐리는 최대 폭
    /// 아이콘 상자, 256 단위 경로를 이 크기로 줄여 그림 (선 굵기 약 1.25)
    pub const ICON: f32 = 20.0;
    /// 키워드 칩 ×만 작게, 굵은 ×라 선 굵기 약 1
    pub const CHIP_X: f32 = 11.0;
    pub const PANEL_MAX: f32 = PAD * 2.0 + ROW_H * ROWS as f32; // 304
    /// 히스토리 맨 위 탭 띠: 위 8 + 세그먼트 32, 그 아래 8은 줄 목록의 PAD (6줄이면 344)
    pub const TABS_H: f32 = PAD + TAB_H;
    /// 뽑은 기록 맨 위 띠: 위 8 + 무작위 줄 + 라벨 (위 8, 줄 높이 16), 그 아래 8은 줄 목록의 PAD
    /// 첫 줄은 패널 위 88에서 시작
    pub const ROLLS_HEAD_H: f32 = PAD + ROW_H + 8.0 + 16.0;
    /// 키워드 칩 줄 한도, 더 줄이면 이미 넣어 둔 여덟째 줄 칩이 안 보임
    pub const CHIP_LINES: usize = 8;
    /// 플레이리스트 결과 아래 칸의 글 줄 높이와 줄 수 한도, 넘는 코멘트는 말줄임
    pub const NOTE_LINE: f32 = 19.0;
    pub const NOTE_LINES: usize = 5;
    /// 아래 칸 위아래 여백, 줄 높이 안 여백까지 더하면 글자 위아래가 16으로 같음 (= 양옆)
    pub const FOOT_PAD: f32 = 12.0;
}

#[derive(Clone)]
pub(crate) struct Fonts {
    pub input: IDWriteTextFormat,
    pub placeholder: IDWriteTextFormat,
    /// 창 제목, 곡 제목과 크기가 같고 덜 굵음
    pub page: IDWriteTextFormat,
    pub title: IDWriteTextFormat,
    pub sub: IDWriteTextFormat,
    pub item: IDWriteTextFormat,
    pub item_bold: IDWriteTextFormat,
    item_regular: IDWriteTextFormat,
    pub small: IDWriteTextFormat,
}

impl Fonts {
    pub fn new(g: &Gfx, s: f32) -> Result<Self> {
        Ok(Self {
            input: g.ui_format(18.0 * s, DWRITE_FONT_WEIGHT_NORMAL)?,
            placeholder: g.ui_format(17.0 * s, DWRITE_FONT_WEIGHT_NORMAL)?,
            page: g.ui_format(15.0 * s, DWRITE_FONT_WEIGHT_MEDIUM)?,
            title: g.ui_format(15.0 * s, DWRITE_FONT_WEIGHT_SEMI_BOLD)?,
            sub: g.ui_format(12.0 * s, DWRITE_FONT_WEIGHT_NORMAL)?,
            item: g.ui_format(13.0 * s, DWRITE_FONT_WEIGHT_MEDIUM)?,
            item_bold: g.ui_format(13.0 * s, DWRITE_FONT_WEIGHT_SEMI_BOLD)?,
            item_regular: g.ui_format(13.0 * s, DWRITE_FONT_WEIGHT_NORMAL)?,
            small: g.ui_format(11.0 * s, DWRITE_FONT_WEIGHT_SEMI_BOLD)?,
        })
    }

    /// 입력 글이 목록 글과 같은 크기 (`Paint::draw_input`), 작은 입력 칸만 있는 창
    pub fn with_small_input(self) -> Self {
        Self { input: self.item_regular.clone(), placeholder: self.item_regular.clone(), ..self }
    }

    /// 적어 둔 글을 제자리에서 고치는 칸, 치기 시작하거나 끝낼 때 글 굵기가 안 바뀜
    pub fn in_place(&self) -> Self {
        Self { input: self.item.clone(), ..self.clone() }
    }
}

struct Effects {
    plate_fx: gfx::PlateFx, // 모양 아래 그림자와 판
    erode: ID2D1Effect,
    ring: ID2D1Effect,
    rim_light: ID2D1Effect,
}

pub enum Action {
    None,
    /// 곡 id, 고른 채보가 있으면 모드와 난이도, 무작위 줄에서 뽑았는지
    Pick(u32, Option<(Mode, Diff)>, bool),
    /// 플레이리스트 id와 고른 채보, 무작위 줄에서 뽑았는지
    PlaylistPick(String, Pattern, bool),
    Hide,
    Scan,
    /// 곡 데이터를 바로 다시 받음
    Retry,
    /// 업데이트를 시작하거나 직접 받아야 하면 릴리즈 페이지를 엶
    Update,
    /// 모드·난이도·토글·필터 바뀜 (저장해야 함)
    Choice,
    /// 연결한 조회 토큰의 기록을 다시 받음
    RefreshRecords,
    /// 필터 시트에서 조회 토큰을 연결하거나 해제함
    Link(link::Button),
    /// 새 단축키를 받음, 등록해 보고 [`Popup::hotkey_result`]로 알려야 함
    Hotkey(Hotkey),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum View {
    Results,
    Settings,
    Filter,
    /// 설정에서 팩·곡별 검색을 켜거나 끔
    Exclude,
    /// 최근 고른 곡·플레이리스트, 즐겨찾기, 프리셋, 히스토리 버튼으로 엶
    History,
    /// 곡 하나의 키워드와 메모, 결과·히스토리 줄을 우클릭하거나 F2로 엶
    Keywords,
    /// 무작위 줄로 나온 곡, 결과·히스토리의 무작위 줄을 우클릭하거나 F2로 엶
    Rolls,
    /// 프리셋 하나의 이름과 삭제, 프리셋 줄을 우클릭하거나 F2·Delete로 엶
    Preset,
}

impl View {
    /// 입력 칸으로 시트 목록을 찾는 보기, 원래 입력·검색어는 `list_edit`에 보관
    fn searches_sheet(self) -> bool {
        matches!(self, Self::History | Self::Exclude)
    }
}

/// 히스토리 맨 위 탭, 세그먼트 칸 순서대로
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum HistoryTab {
    Recent,
    Favorites,
    Presets,
}

impl HistoryTab {
    const ALL: [Self; 3] = [Self::Recent, Self::Favorites, Self::Presets];
    const LABELS: [&'static str; 3] = ["최근", "즐겨찾기", "프리셋"];
}

/// 검색 제외 시트 탭, 세그먼트 칸 순서대로
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum ExcludeTab {
    Dlc,
    Songs,
}

impl ExcludeTab {
    const ALL: [Self; 2] = [Self::Dlc, Self::Songs];

    fn row_height(self) -> f32 {
        match self {
            Self::Dlc => lay::DLC_ROW_H,
            Self::Songs => lay::ROW_H,
        }
    }
}

/// 시트에 그리는 내용, 보이거나 나타나는 중에만 바뀌고 사라지는 동안엔 그대로 (`retarget_panel`)
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Sheet {
    Settings,
    Filter,
    /// 팩·곡의 검색 제외 목록
    Exclude,
    Card,
    /// 검색 결과 줄
    Results,
    /// 최근 고른 곡·플레이리스트, 즐겨찾기, 프리셋 줄
    History,
    /// 곡 줄과 키워드 칩 또는 메모
    Keywords,
    /// 무작위 줄과 나온 곡 줄
    Rolls,
    /// 프리셋 줄과 이름 안내
    Preset,
}

/// 결과 자리에 뜨는 안내 카드, 모두 같은 높이 (`CARD_H`)
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Card {
    /// 받아 둔 곡 데이터가 없어 받는 중, 버튼 없음
    Loading,
    /// 곡 데이터를 받지 못함
    Failed,
    /// 받은 곡 데이터 형식을 이 버전이 못 읽음
    Outdated,
    /// 첫 인식 전
    Scan,
    /// 곡 이동 중 화면이 저장된 목록과 달랐음
    Stale,
    /// 업데이트할 때까지 빈 입력마다 표시
    Update,
}

/// 키워드 시트 상태와 닫으면 돌아갈 보기·입력·줄·스크롤
struct KeywordEdit {
    /// `songs` 인덱스, 색인을 다시 만들어도 그대로
    song: usize,
    from: View,
    /// 시트를 열기 전 입력
    edit: Editor,
    /// 메모 탭에 있는 동안 보관하는 키워드 입력
    draft: Option<Editor>,
    /// 메모를 쓰는 채보
    chart: (Mode, Diff),
    row: Row,
    scroll: usize,
    /// 한 번 더 Backspace를 누르면 지울 칩
    remove: Option<usize>,
    /// 칩 아래 안내 문구 (입력 오류, 저장 실패)
    note: Option<&'static str>,
}

/// 시트 안에서 찾는 동안 원래 검색어와 결과 선택을 보관
struct SavedQuery {
    /// 열기 전 입력, 시트에선 입력 칸으로 그 시트 목록을 찾음
    edit: Editor,
    /// 원래 결과의 검색어, 그사이 키워드·모드·곡 목록이 바뀌면 비워서 돌아갈 때 다시 찾음
    searched: String,
    /// 고르던 결과 줄과 스크롤
    row: Option<(Row, usize)>,
}

/// 뽑은 기록 시트 상태와 닫으면 돌아갈 보기·입력·검색어
struct RollEdit {
    from: View,
    /// 열기 전 입력·검색어와 무작위 줄 자리, 닫으면 무작위 줄을 다시 고름
    saved: SavedQuery,
    /// 연 곳 목록의 줄, 이 안에서 나온 곡만 보여 줌
    /// 검색으로 좁혀도 초기화 범위는 이 목록 전체
    scope: Vec<Row>,
    /// 나온 곡 최근 순, 찾는 글이 있으면 맞는 줄만
    rows: Vec<Row>,
    /// 찾기 전 기록 수
    total: usize,
}

/// 결과 한 줄
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum Row {
    /// 곡 (`songs` 인덱스), 설정의 모드·난이도로 이동
    Song(usize),
    /// 조건 검색·플레이리스트의 패턴, 그 모드·난이도로 이동
    Chart(usize, Mode, Diff),
    /// 조건 검색·플레이리스트 결과 중 무작위 하나
    Random,
    /// 플레이리스트에서 고를 수 없는 항목 (`entries` 인덱스), 흐리게 보이기만 함
    Unavailable(usize),
    /// 히스토리의 플레이리스트 (`history_entries` 인덱스), 고르면 그 플레이리스트 결과를 엶
    Playlist(usize),
    /// 프리셋 탭 맨 위 "지금 검색 저장", 지금 검색이 저장 안 됐을 때만
    PresetSave,
    /// 프리셋 줄 (`presets` 자리)
    Preset(usize),
    /// 프리셋이 하나도 없을 때 안내 띠, 고를 수 없음
    PresetEmpty,
}

impl Row {
    fn song(self) -> Option<usize> {
        match self {
            Row::Song(i) | Row::Chart(i, ..) => Some(i),
            Row::Random | Row::Unavailable(_) | Row::Playlist(_) | Row::PresetSave | Row::Preset(_) | Row::PresetEmpty => None,
        }
    }

    /// 선택·호버·클릭이 되는 줄
    fn selectable(self) -> bool {
        !matches!(self, Row::Unavailable(_) | Row::PresetEmpty)
    }
}

/// 결과로 보고 있는 플레이리스트
struct PlaylistView {
    id: String,
    /// 받은 응답이나 사본, 둘 다 없으면 None
    data: Option<Playlist>,
    /// 줄 대신 보여 줄 실패 안내
    note: Option<&'static str>,
    /// 사본 없이 응답을 기다리는 동안 패널을 숨김
    waiting: bool,
    /// 사본 없이 응답을 기다리는 동안 고를 줄과 스크롤, 응답이 오면 그 줄을 고름
    restore: Option<(Row, usize)>,
}

/// 시스템 시간으로 시작하는 xorshift64
struct Rng(u64);

impl Rng {
    fn new() -> Self {
        let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos() as u64).unwrap_or(0);
        Self(t | 1)
    }

    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }
}

/// 별 버튼에서 튀는 점 하나, 켤 때마다 새로 뽑음
#[derive(Clone, Copy, Debug)]
struct Spark {
    /// 나가는 방향 (rad, 아래가 양수)
    angle: f32,
    /// 끝까지 가는 거리 (DIP)
    dist: f32,
    /// 출발 전 기다리는 시간과 나타났다 사라지는 시간 (초)
    delay: f32,
    secs: f32,
    /// 지름 (DIP)
    size: f32,
    /// 끝 배율
    end: f32,
}

impl Spark {
    /// 시작에서 `t`초 뒤의 (거리 비율, 배율, 불투명도), 안 보이면 None
    /// 앞 20 %에 나타나며 거리의 25 %까지, 나머지에 끝까지 가며 줄고 흐려짐
    fn at(&self, t: f32) -> Option<(f32, f32, f32)> {
        let u = (t - self.delay) / self.secs;
        if u <= 0.0 || u >= 1.0 {
            return None;
        }
        Some(if u < 0.2 {
            let k = SPARK_EASE.apply(u / 0.2);
            (0.25 * k, 0.4 + 0.6 * k, k)
        } else {
            let k = SPARK_EASE.apply((u - 0.2) / 0.8);
            (0.25 + 0.75 * k, 1.0 + (self.end - 1.0) * k, 1.0 - k)
        })
    }
}

/// 키워드 시트의 별 버튼 모션, 켜고 끌 때마다 지금 채움에서 새로 시작 (`toggle_sheet_favorite`)
struct StarMotion {
    at: Instant,
    /// 시작할 때 채움 (0 꺼짐 .. 1 켜짐), 목표는 `on`
    from: f32,
    on: bool,
    /// 켤 때만
    sparks: Vec<Spark>,
}

impl StarMotion {
    fn new(from: f32, on: bool, rng: &mut Rng) -> Self {
        let mut u = || (rng.next() >> 40) as f32 / (1u64 << 24) as f32;
        // 켤 때마다 점 8개를 둘레에 흩어 뽑음
        let sparks = if on {
            (0..8)
                .map(|i| Spark {
                    angle: (i as f32 * 45.0 + (u() * 2.0 - 1.0) * 16.0).to_radians(),
                    dist: 22.0 * (0.68 + u() * 0.5),
                    delay: u() * 0.07,
                    secs: 0.6 * (0.78 + u() * 0.44),
                    size: 2.8 * (0.6 + u() * 0.8),
                    end: 0.35 + u() * 0.4,
                })
                .collect()
        } else {
            Vec::new()
        };
        Self { at: Instant::now(), from, on, sparks }
    }

    /// 시작에서 흐른 시간 (초), 아래 값들은 이 시간 `t`로 셈
    fn elapsed(&self) -> f32 {
        self.at.elapsed().as_secs_f32()
    }

    /// 채움 0 .. 1, 끌 때도 같은 시간에 빠짐
    fn fill(&self, t: f32) -> f32 {
        let to = self.on as u8 as f32;
        self.from + (to - self.from) * Ease::OUT.apply((t / STAR_FILL_SECS).min(1.0))
    }

    /// 아이콘 배율, 켤 때만 눌렸다 돌아옴
    fn pop(&self, t: f32) -> f32 {
        let t = t / STAR_POP_SECS;
        if !self.on || t >= 1.0 {
            1.0
        } else if t < 0.3 {
            1.0 + (STAR_POP - 1.0) * STAR_POP_EASE.apply(t / 0.3)
        } else {
            STAR_POP + (1.0 - STAR_POP) * STAR_POP_EASE.apply((t - 0.3) / 0.7)
        }
    }

    /// 채움·눌림·점이 다 끝남
    fn done(&self, t: f32) -> bool {
        let pop = if self.on { STAR_POP_SECS } else { 0.0 };
        let sparks = self.sparks.iter().map(|s| s.delay + s.secs).fold(0.0, f32::max);
        t >= STAR_FILL_SECS.max(pop).max(sparks)
    }
}

/// 들어오고 빠지는 정도 0 .. 1 (`Handoff`, `cond_shown`, 제외 표시)
/// 열기 스프링이라 0과 1 사이를 0.15초에 지나고 들어올 땐 1을 10 % 넘었다 돌아옴
/// 도중에 반대로 바꿔도 그 자리·속도에서 이어감
#[derive(Clone, Copy)]
pub(crate) struct Presence(Spring);

impl Presence {
    pub(crate) fn new(v: f32) -> Self {
        Self(Spring::new(v, OPEN.0, OPEN.1))
    }

    pub(crate) fn go(&mut self, shown: bool) {
        self.0.target = shown as u8 as f32;
    }

    pub(crate) fn step(&mut self, dt: f32) {
        self.0.step(dt);
        // 0 아래로 넘쳐 출렁이는 동안은 안 보여서 거기서 멈춤
        if (self.0.target == 1.0 && self.0.settled_to(ICON_SWAP_REST)) || (self.0.target == 0.0 && self.0.value <= 0.0) {
            self.0.snap(self.0.target);
        }
    }

    pub(crate) fn value(&self) -> f32 {
        self.0.value
    }

    pub(crate) fn moving(&self) -> bool {
        self.0.value != self.0.target
    }

    /// (불투명도, 흐림 0 .. 1)
    fn look(&self) -> (f32, f32) {
        let a = self.0.value.clamp(0.0, 1.0);
        (a, 1.0 - a)
    }

    /// (배율, 불투명도, 흐림 0 .. 1), 배율은 스프링이 넘치는 만큼 그대로 둠
    pub(crate) fn icon_look(&self) -> (f32, f32, f32) {
        let (a, blur) = self.look();
        (ICON_SWAP_MIN + (1.0 - ICON_SWAP_MIN) * self.value(), a, blur)
    }
}

struct SwapPart<T> {
    item: T,
    shown: Presence,
    /// 들어오기 전 남은 시간 (초)
    wait: f32,
}

/// 마지막이 지금 그림이고 그 앞은 빠지는 중, 늘 하나 이상 있음
pub(crate) struct Handoff<T>(Vec<SwapPart<T>>);

impl<T> Handoff<T> {
    pub(crate) fn new(item: T) -> Self {
        Self(vec![SwapPart { item, shown: Presence::new(1.0), wait: 0.0 }])
    }

    fn leave(&mut self) {
        // 아직 출발 안 한 그림은 안 보였으니 그냥 버림
        self.0.retain(|s| s.wait <= 0.0);
        self.0.iter_mut().for_each(|s| s.shown.go(false));
    }

    pub(crate) fn push(&mut self, item: T, wait: f32) {
        self.leave();
        self.0.push(SwapPart { item, shown: Presence::new(0.0), wait });
    }

    pub(crate) fn current_mut(&mut self) -> &mut T {
        &mut self.0.last_mut().unwrap().item
    }

    pub(crate) fn look(&self) -> (f32, f32, f32) {
        self.0.last().unwrap().shown.icon_look()
    }

    pub(crate) fn step(&mut self, dt: f32) {
        for s in &mut self.0 {
            if s.wait > 0.0 {
                s.wait -= dt;
                if s.wait > 0.0 {
                    continue;
                }
                s.shown.go(true);
            }
            s.shown.step(dt);
        }
        let last = self.0.len().saturating_sub(1);
        let mut i = 0;
        self.0.retain(|s| {
            let keep = i == last || s.shown.value() > 0.0;
            i += 1;
            keep
        });
    }

    pub(crate) fn moving(&self) -> bool {
        self.0.len() > 1 || self.0.last().is_some_and(|s| s.wait > 0.0 || s.shown.moving())
    }

    /// 빠지는 것부터 (그림, 배율, 불투명도, 흐림 0 .. 1)
    pub(crate) fn parts(&self) -> impl Iterator<Item = (&T, f32, f32, f32)> + '_ {
        self.0.iter().filter(|s| s.shown.value() > 0.0).map(|s| {
            let (k, a, blur) = s.shown.icon_look();
            (&s.item, k, a, blur)
        })
    }
}

type IconSwap = Handoff<Icon>;

impl IconSwap {
    fn icon(&self) -> Icon {
        self.0.last().unwrap().item
    }

    fn go(&mut self, icon: Icon) {
        if self.icon() == icon {
            return;
        }
        // 빠지던 아이콘으로 되돌리면 그 자리에서 다시 들어옴
        if let Some(i) = self.0.iter().position(|s| s.item == icon) {
            let mut back = self.0.remove(i);
            self.leave();
            back.shown.go(true);
            self.0.push(back);
        } else {
            self.push(icon, ICON_SWAP_WAIT);
        }
    }

    /// 바뀌는 동안 번지게 그릴 그림, 다 바뀌었으면 비어 있어 부른 쪽이 지금 아이콘을 바로 그림
    /// 창에 그리는 중엔 기록할 수 없어서 그 전에 부름
    fn record(&self, g: &Gfx, (cx, cy): (f32, f32), size: f32, ink: D2D1_COLOR_F, s: f32) -> Result<Vec<ID2D1Image>> {
        if !self.moving() {
            return Ok(Vec::new());
        }
        let draw = |(&icon, k, a, b): (&Icon, f32, f32, f32)| unsafe {
            soften(g, ICON_SWAP_BLUR * s * b, || g.fill_icon(icon, cx, cy, size * k, &g.brush(with_alpha(ink, alpha_step(a)))?))
        };
        self.parts().map(draw).collect()
    }
}

/// 정렬 줄 화살표, 고른 칸에만 둠
/// 옛 칸은 누르면 바로 빠지고 새 칸은 손잡이가 절반 넘게 덮으면 들어옴, 지나가는 칸엔 안 뜸
struct SortArrows {
    chosen: usize,
    /// 칸마다 나타난 정도
    shown: [Presence; record_filter::Sort::ALL.len()],
    /// 칸마다 방향, 방향을 바꾸다 떠나도 그 칸에서 이어 바뀌며 빠짐
    swaps: [IconSwap; record_filter::Sort::ALL.len()],
}

impl SortArrows {
    fn new(chosen: usize, icon: Icon) -> Self {
        Self {
            chosen,
            shown: std::array::from_fn(|i| Presence::new((i == chosen) as u8 as f32)),
            swaps: std::array::from_fn(|_| IconSwap::new(icon)),
        }
    }

    fn go(&mut self, chosen: usize, icon: Icon) {
        self.chosen = chosen;
        // 안 보이는 칸은 들어올 때 방향이 바뀌는 모습이 안 보이게 바로 맞춤
        if self.shown[chosen].value() > 0.0 {
            self.swaps[chosen].go(icon);
        } else {
            self.swaps[chosen] = IconSwap::new(icon);
        }
    }

    fn step(&mut self, dt: f32, thumb: (f32, f32)) {
        for (i, (shown, swap)) in self.shown.iter_mut().zip(&mut self.swaps).enumerate() {
            swap.step(dt);
            shown.go(i == self.chosen && seg_cover(thumb, i) > 0.5);
            shown.step(dt);
        }
    }

    fn moving(&self) -> bool {
        self.shown.iter().any(Presence::moving) || self.swaps.iter().any(IconSwap::moving)
    }

    /// 칸에 그릴 화살표마다 (아이콘, 배율, 불투명도), 빠지는 것부터
    fn parts(&self, cell: usize) -> impl Iterator<Item = (Icon, f32, f32)> + '_ {
        let (k, look, _) = self.shown[cell].icon_look();
        self.swaps[cell].parts().map(move |(&icon, s, a, _)| (icon, k * s, look * a))
    }
}

/// 섞을 내용들과 비율 (합 1, 다 편 시트 자리, 변환 없음)
pub(crate) type Parts = Vec<(ID2D1CommandList, f32)>;
type BlobShapes = (Vec<blob::Shape>, Vec<blob::Shape>);

/// 버튼을 내보내는 바의 자리 (DIP): 버튼이 다 들어갔을 때 오른쪽 끝, 위쪽, 높이 (= 버튼 지름), 아이콘 크기
#[derive(Clone, Copy)]
pub(crate) struct Place {
    pub right: f32,
    pub top: f32,
    pub h: f32,
    pub icon: f32,
}

const BAR_PLACE: Place = Place { right: lay::MARGIN + lay::W, top: lay::MARGIN, h: lay::BAR_H, icon: lay::ICON };

/// 바에서 `v`만큼 나온 것의 내용이 보이는 정도, 거의 다 나와야 (진행 0.6부터) 보이고 눌림
pub(crate) fn emerged(v: f32) -> f32 {
    ((v - 0.6) / 0.3).clamp(0.0, 1.0)
}

/// 바 오른쪽 버튼 `N`개: 머무르면 바 끝에서 사슬처럼 짜내듯 하나씩 나오고 떠나면 거꾸로 들어감
/// 바와 녹아 붙은 한 덩어리 (`geometry`), 누르면 부풀고 움직이는 동안 가로로 늘어남
/// 검색창은 필터·히스토리·톱니, 성과 등록 창은 톱니 하나, 최근 등록은 한 번 나오면 안 들어가는 필터 하나와 줄을 고를 때 나오는 선택 막대
/// `T`는 누를 때의 보기
pub(crate) struct Beads<const N: usize, T> {
    pub place: Place,
    reveal: [Spring; N],                 // 버튼별 0 숨김 .. 1 표시, 튐
    out: bool,                           // 버튼들을 내보내는 중 (스프링은 시차를 두고 따라감)
    follow: [Option<(Instant, f32)>; N], // 버튼별로 시차 뒤에 움직일 때와 목표
    press: [Spring; N],                  // 버튼별 배율, 마우스로 누르는 동안 부풂
    pub(crate) down: Option<(usize, T)>,            // 마우스로 누르고 있는 버튼과 그때 보기, 보기가 바뀌면 놓음
    letgo: [bool; N],                    // 짧게 눌렀다 뗀 버튼, 누름이 75 %까지 보인 뒤 돌아감
    at: Option<(f32, f32)>,              // 버튼을 누른 채인 커서 자리 (px), 버튼이 움직여도 원 안인지 다시 봄
    stretch: [Spring; N],                // 버튼별 가로로 늘어난 정도, 가로 속도를 따라감
    pub(crate) nudge: Spring,            // 옆에서 튀어나온 막대에 밀려난 거리 (DIP), 그림만 밀리고 누르는 자리는 그대로
    icon_alpha: Tween,                   // 버튼 아이콘
    fills: [Tween; N],                   // 버튼별 아이콘이 채워진 정도
    hover_since: Option<Instant>,        // 드러내는 영역에 들어온 때
    leave_since: Option<Instant>,        // 판 밖으로 나간 때
    path: Option<(BlobShapes, ID2D1PathGeometry1)>, // 녹여 붙인 바+버튼들 경로와 그 모양들, 같으면 다시 안 만듦
}

impl<const N: usize, T: Copy + PartialEq> Beads<N, T> {
    pub(crate) fn new() -> Self {
        Self::at(BAR_PLACE)
    }

    pub(crate) fn at(place: Place) -> Self {
        Self {
            place,
            reveal: [Spring::new(0.0, BEAD_SPRING.0, BEAD_SPRING.1); N],
            out: false,
            follow: [None; N],
            press: [Spring::new(1.0, BEAD_SPRING.0, BEAD_SPRING.1); N],
            down: None,
            letgo: [false; N],
            at: None,
            stretch: [Spring::new(0.0, BEAD_STRETCH.0, BEAD_STRETCH.1); N],
            nudge: Spring::new(0.0, BEAD_STRETCH.0, BEAD_STRETCH.1),
            icon_alpha: Tween::new(0.0),
            fills: [Tween::new(0.0); N],
            hover_since: None,
            leave_since: None,
            path: None,
        }
    }

    /// 창을 새로 열 때: 다 들어간 채, 누름·머무름 없이 (만든 경로는 그대로 씀)
    pub(crate) fn reset(&mut self) {
        let path = self.path.take();
        *self = Self { path, ..Self::at(self.place) };
    }

    /// 머무름 없이 처음부터 다 나온 채
    pub(crate) fn snap_out(&mut self) {
        self.out = true;
        self.reveal.iter_mut().for_each(|r| r.snap(1.0));
        self.icon_alpha.snap(1.0);
    }

    /// `on`인 버튼의 아이콘을 채움, 앱 창 메뉴와 같은 시간에 같은 모양으로 바뀜
    pub(crate) fn fill(&mut self, on: [bool; N]) {
        for (fill, on) in self.fills.iter_mut().zip(on) {
            fill.go(on as u8 as f32, QUICK_SECS, Ease::STANDARD);
        }
    }

    pub(crate) fn snap_fill(&mut self, on: [bool; N]) {
        self.fills = on.map(|on| Tween::new(on as u8 as f32));
    }

    pub(crate) fn filled(&self) -> bool {
        self.fills.iter().all(Tween::done)
    }

    /// 그리기 장치를 버리면 경로도 버림
    pub(crate) fn drop_path(&mut self) {
        self.path = None;
    }

    /// 바가 버튼에 내준 진행, 버튼 하나당 1 (튀어도 조금만 넘침), 바 폭과 글이 돌아오는 거리가 같이 씀
    pub(crate) fn bar_reveal(&self) -> f32 {
        self.reveal.iter().map(|s| s.value.clamp(-0.15, 1.15)).sum()
    }

    /// 바가 버튼에 내준 폭 (px)
    pub(crate) fn bar_cut(&self, s: f32) -> f32 {
        ((self.place.h + lay::BTN_GAP) * s).round() * self.bar_reveal()
    }

    /// 버튼 `k`의 최종 (고정) 위치, 마지막 버튼이 바 오른쪽 끝이고 앞 버튼은 그 왼쪽으로 하나씩
    pub(crate) fn circle(&self, k: usize, s: f32) -> (f32, f32, f32) {
        let px = |v: f32| (v * s).round();
        let Place { right, top, h, .. } = self.place;
        let r = px(h) / 2.0;
        (px(right) - r - px(h + lay::BTN_GAP) * (N - 1 - k) as f32, px(top) + r, r)
    }

    /// 버튼 `k`가 지금 그려지는 위치, 사슬처럼 차례로 짜내듯 나와 살짝 넘침
    /// 맨 앞 버튼이 먼저 바 끝에서 나와 오른쪽 끝에 서고, 다음 버튼이 그 안에서 나올 때마다
    /// 앞 버튼들은 줄어드는 바를 따라 한 칸씩 왼쪽으로 비켜남 (들어갈 땐 거꾸로)
    pub(crate) fn now(&self, k: usize, s: f32) -> (f32, f32, f32) {
        let px = |v: f32| (v * s).round();
        let (gx, gy, rad) = self.circle(N - 1, s);
        let r = self.reveal.map(|s| s.value);
        let slide: f32 = r[k + 1..].iter().map(|v| v.clamp(-0.15, 1.15)).sum();
        let x = gx - (1.0 - r[0]) * px(self.place.h) * 0.65 - px(self.place.h + lay::BTN_GAP) * slide;
        (x, gy, rad * (0.55 + 0.45 * r[k].clamp(0.0, 1.2)))
    }

    /// 버튼 `k`의 아이콘이 보이는 정도, 바나 다른 버튼 속에 숨은 버튼은 0
    pub(crate) fn shown(&self, k: usize) -> f32 {
        emerged(self.reveal[k].value)
    }

    /// 버튼 `k`를 그리는 타원 (x, y, 가로 반지름, 세로 반지름), 움직이는 동안 가로로 늘어남 (넓이 그대로)
    /// `full`이면 누름 배율을 다 넣음, 아니면 1배까지만 (녹여 붙이는 모양, 부푼 만큼은 녹이지 않고 합쳐서 이웃과 안 이어짐)
    pub(crate) fn shape(&self, k: usize, full: bool, s: f32) -> (f32, f32, f32, f32) {
        let (x, y, r) = self.now(k, s);
        let p = self.press[k].value;
        let r = r * if full { p } else { p.min(1.0) };
        let st = 1.0 + self.stretch[k].value.max(0.0);
        (x + self.nudge.value * s, y, r * st, r / st)
    }

    /// 바 속에 다 숨은 버튼은 안 그림
    pub(crate) fn drawn(&self, k: usize) -> bool {
        self.reveal[k].value > 0.02
    }

    pub(crate) fn step_reveal(&mut self, dt: f32) {
        self.reveal.iter_mut().for_each(|r| r.step(dt));
    }

    /// 버튼 모양 한 걸음: 누름 배율, 가로 속도를 따라가는 늘어남
    /// 속도는 위치 차 대신 나오기 스프링 속도로 바로 셈, 프레임 간격이 흔들려도 잡음 없음
    pub(crate) fn step(&mut self, dt: f32, view: T, s: f32) {
        // 누른 채 키보드 등으로 보기가 바뀌면 놓음
        if self.down.is_some_and(|(_, v)| v != view) {
            self.release();
        }
        // 커서가 가만히 있어도 버튼이 움직여 누른 자리가 원 밖이 될 수 있음
        self.follow_press(s);
        self.nudge.step(dt);
        // `now`의 x를 시간으로 미분 (DIP/초), 앞 버튼은 뒤 버튼들이 나오는 만큼 왼쪽으로 비켜남
        let d = self.place.h;
        let lead = 0.65 * d * self.reveal[0].velocity;
        for k in 0..N {
            let slide: f32 = self.reveal[k + 1..].iter().filter(|s| (-0.15..=1.15).contains(&s.value)).map(|s| (d + lay::BTN_GAP) * s.velocity).sum();
            let v = lead - slide;
            // 끝이 꺾이지 않게 tanh로 포화
            self.stretch[k].target = BEAD_STRETCH_MAX * (v.abs() / BEAD_STRETCH_SPEED).tanh();
            self.stretch[k].step(dt);
            if self.letgo[k] && self.press[k].value >= BEAD_PRESS_SHOWN {
                self.letgo[k] = false;
                self.swell(k, false);
            }
            self.press[k].step(dt);
        }
    }

    /// 멈춘 스프링은 목표 값 그대로, 쉬는 버튼은 정확히 1배·0이라 정확한 원
    pub(crate) fn rest(&mut self) {
        self.reveal.iter_mut().for_each(Spring::land);
        for sp in self.press.iter_mut().chain(&mut self.stretch).chain([&mut self.nudge]) {
            sp.land_in(BEAD_REST);
        }
    }

    pub(crate) fn moving(&self) -> bool {
        self.waiting() || self.gliding()
    }

    /// 나오거나 들어갈 때를 기다리는 중 ([`Beads::update`]), 아직 움직이진 않음
    fn waiting(&self) -> bool {
        self.hover_since.is_some() || self.leave_since.is_some()
    }

    fn due(&self, now: Instant) -> bool {
        self.hover_since.is_some_and(|t| now - t >= BEAD_HOVER) || self.leave_since.is_some_and(|t| now - t >= BEAD_LEAVE)
    }

    fn gliding(&self) -> bool {
        self.reveal.iter().any(|r| !r.settled())
            || self.follow.iter().any(Option::is_some)
            || self.press.iter().chain(&self.stretch).chain([&self.nudge]).any(|s| !s.settled_to(BEAD_REST))
            || !self.icon_alpha.done()
            || !self.filled()
    }

    /// 모양 마스크에 녹여 붙일 바와 지금 그리는 버튼들, 1배 넘게 부푼 버튼은 녹이지 않고 그대로 합침 (px)
    /// 부푼 원을 경로 위에 따로 칠하면 가장자리 반투명 픽셀이 두 번 겹쳐 1배를 지날 때 테두리가 밝아짐
    pub(crate) fn shapes(&self, bar: D2D_RECT_F, s: f32) -> BlobShapes {
        let (hw, hh) = ((bar.right - bar.left) / 2.0, (bar.bottom - bar.top) / 2.0);
        let r = (bar.bottom - bar.top).min((lay::BAR_R * s).round() * 2.0) / 2.0;
        let bar = blob::Shape::Bar { cx: (bar.left + hw) as f64, hw: hw as f64, hh: hh as f64, r: r.min(hw) as f64 };
        let drawn = || (0..N).filter(|&k| self.drawn(k));
        let bead_ellipse = |k: usize, full: bool| {
            let (cx, _, rx, ry) = self.shape(k, full, s);
            blob::Shape::Ellipse { cx: cx as f64, rx: rx as f64, ry: ry as f64 }
        };
        let melted = std::iter::once(bar).chain(drawn().map(|k| bead_ellipse(k, false))).collect();
        let swollen = drawn().filter(|&k| self.press[k].value > 1.0).map(|k| bead_ellipse(k, true)).collect();
        (melted, swollen)
    }

    /// 녹여 붙인 바+버튼들 경로 (창 px), 모양이 지난 프레임과 같으면 그대로 씀
    pub(crate) fn geometry(&mut self, g: &Gfx, bar: D2D_RECT_F, s: f32) -> Result<ID2D1PathGeometry1> {
        self.geometry_with(g, bar, None, true, s)
    }

    /// `beside`는 바와 버튼 사이에 같이 녹여 붙일 모양, `joined`가 아니면 버튼은 뺌
    pub(crate) fn geometry_with(&mut self, g: &Gfx, bar: D2D_RECT_F, beside: Option<blob::Shape>, joined: bool, s: f32) -> Result<ID2D1PathGeometry1> {
        let mut shapes = self.shapes(bar, s);
        if !joined {
            shapes.0.truncate(1);
            shapes.1.clear();
        }
        shapes.0.extend(beside);
        if let Some((last, path)) = &self.path {
            if *last == shapes {
                return Ok(path.clone());
            }
        }
        let cy = self.circle(0, s).1;
        let parts = blob::outline(&shapes.0, &shapes.1, (BLOB_K * s) as f64, s as f64);
        // 떨어진 덩어리도 폭 0인 선으로 이어 한 도형으로 둠
        // 도형 수가 바뀌면 D2D가 가장자리를 다르게 다듬어서 버튼이 떨어지는 순간 바 반대쪽 끝까지 튐
        let line = parts.concat();
        let path = unsafe { g.factory.CreatePathGeometry()? };
        unsafe {
            let sink = path.Open()?;
            // 위쪽은 왼쪽에서 오른쪽으로, 아래쪽은 거꾸로 돌아와 닫음
            let top = line.iter().map(|&(x, t)| gfx::pt(x as f32, cy - t as f32));
            let bottom = line[1..line.len() - 1].iter().rev().map(|&(x, t)| gfx::pt(x as f32, cy + t as f32));
            let pts: Vec<_> = top.chain(bottom).collect();
            sink.BeginFigure(pts[0], D2D1_FIGURE_BEGIN_FILLED);
            sink.AddLines(&pts[1..]);
            sink.EndFigure(D2D1_FIGURE_END_CLOSED);
            sink.Close()?;
        }
        self.path = Some((shapes, path.clone()));
        Ok(path)
    }

    /// 유리 효과 마스크를 다시 그릴지 정하는 값: 버튼마다 녹이는 타원과 부푼 타원 (안 그린 버튼은 0)
    pub(crate) fn key(&self, s: f32) -> Vec<f32> {
        (0..N)
            .flat_map(|k| {
                let ((x, _, rx, ry), (_, _, fx, fy)) = (self.shape(k, false, s), self.shape(k, true, s));
                if self.drawn(k) { [x, rx, ry, fx, fy] } else { [0.0; 5] }
            })
            .collect()
    }

    /// 지금 자리의 원으로 판정한 버튼 (`nudge`는 뺌), 아이콘이 보이는 버튼만 (`shown`), 둘이 걸리면 가운데가 가까운 쪽
    pub(crate) fn hit(&self, (x, y): (f32, f32), s: f32) -> Option<usize> {
        (0..N)
            .filter_map(|k| {
                let (bx, by, br) = self.now(k, s);
                let d2 = (x - bx).powi(2) + (y - by).powi(2);
                (self.shown(k) > 0.0 && d2 <= br * br).then_some((d2, k))
            })
            .min_by(|a, b| a.0.total_cmp(&b.0))
            .map(|(_, k)| k)
    }

    /// 드러내는 영역: 바 오른쪽 부분 + 버튼들이 나오는 자리, `bar`는 지금 바
    pub(crate) fn zone(&self, bar: D2D_RECT_F, (x, y): (f32, f32), s: f32) -> bool {
        let px = |v: f32| (v * s).round();
        let (gx, _, gr) = self.circle(N - 1, s);
        let near = |k: usize| {
            let (bx, by, br) = self.circle(k, s);
            (x - bx).powi(2) + (y - by).powi(2) <= (br + px(6.0)).powi(2)
        };
        (y >= bar.top - px(6.0) && y <= bar.bottom + px(6.0) && x >= bar.left + (bar.right - bar.left) * 0.55 && x <= gx + gr + px(6.0))
            || (0..N).any(near)
    }

    /// 커서가 움직임: 드러내는 영역에 머무르면 나오고 (`update`), 영역 밖이어도 판 위 (`inside`)면 그대로
    /// 판 밖으로 나가 한동안 안 돌아오면 들어감
    pub(crate) fn track(&mut self, zone: bool, inside: bool) {
        if zone {
            self.leave_since = None;
            if !self.out && self.hover_since.is_none() {
                self.hover_since = Some(Instant::now());
            }
        } else {
            self.hover_since = None;
            if inside {
                self.leave_since = None;
            } else if self.out && self.leave_since.is_none() {
                self.leave_since = Some(Instant::now());
            }
        }
    }

    /// 커서가 창을 떠남
    pub(crate) fn left(&mut self) {
        self.hover_since = None;
        if self.out && self.leave_since.is_none() {
            self.leave_since = Some(Instant::now());
        }
    }

    /// 호버 머무름·떠남 시간 처리, 앞 버튼이 먼저 움직이고 다른 버튼은 하나씩 시차 뒤에 따라감
    /// `force`면 머무름과 상관없이 그쪽으로, 닫히는 동안엔 그대로
    /// 나가고 들어가기가 바뀌었으면 바뀐 쪽
    pub(crate) fn update(&mut self, now: Instant, force: Option<bool>, closing: bool) -> Option<bool> {
        for k in 0..N {
            if let Some((_, to)) = self.follow[k].filter(|&(at, _)| now >= at) {
                self.reveal[k].target = to;
                self.follow[k] = None;
            }
        }
        let mut want = self.out;
        if let Some(t) = self.hover_since {
            if now - t >= BEAD_HOVER {
                want = true;
                self.hover_since = None;
            }
        }
        if let Some(t) = self.leave_since {
            if now - t >= BEAD_LEAVE {
                want = false;
                self.leave_since = None;
            }
        }
        want = force.unwrap_or(want);
        if closing || want == self.out {
            return None;
        }
        self.out = want;
        let to = if want { 1.0 } else { 0.0 };
        for i in 0..N {
            let k = if want { i } else { N - 1 - i };
            if i == 0 {
                self.reveal[k].target = to;
                self.follow[k] = None;
            } else {
                self.follow[k] = Some((now + BEAD_STAGGER * i as u32, to));
            }
        }
        if want {
            self.icon_alpha.go_delayed(1.0, 0.09, 0.12, Ease::STANDARD);
        } else {
            self.icon_alpha.go(0.0, 0.05, Ease::STANDARD);
        }
        Some(want)
    }

    /// 버튼을 마우스로 누름, 떼거나 캡처를 잃거나 보기가 바뀔 때까지 부푼 채
    /// `view`는 누른 뒤의 보기, 누를 때 바로 바뀌는 보기를 넘겨야 바로 안 놓임
    pub(crate) fn press(&mut self, k: usize, at: (f32, f32), view: T, hwnd: HWND) {
        self.hold(k, view);
        self.at = Some(at);
        unsafe {
            SetCapture(hwnd);
        }
    }

    /// 누른 자리 없이 누른 채로, 버튼이 움직여도 다시 보지 않음
    pub(crate) fn hold(&mut self, k: usize, view: T) {
        self.down = Some((k, view));
        self.at = None;
        self.letgo[k] = false;
        self.swell(k, true);
    }

    /// 누른 채 움직임: 버튼 원 밖으로 나가면 1배로, 다시 들어오면 다시 부풂
    pub(crate) fn drag(&mut self, at: (f32, f32), s: f32) {
        if self.down.is_some() {
            self.at = Some(at);
            self.follow_press(s);
        }
    }

    /// 누른 자리가 지금 버튼 원 (누름 배율을 뺀 원래 크기) 안이면 부풀리고 밖이면 1배로
    fn follow_press(&mut self, s: f32) {
        let (Some((k, _)), Some((x, y))) = (self.down, self.at) else { return };
        let (bx, by, br) = self.now(k, s);
        let over = (x - bx).powi(2) + (y - by).powi(2) <= br * br;
        if over != (self.press[k].target > 1.0) {
            self.swell(k, over);
        }
    }

    /// 누른 버튼을 부풀리거나 나올 때와 같은 스프링으로 1배로 되돌림
    fn swell(&mut self, k: usize, on: bool) {
        let s = &mut self.press[k];
        if on {
            s.tune(BEAD_PRESS_IN);
            s.target = BEAD_PRESS;
        } else {
            s.tune(BEAD_SPRING);
            s.target = 1.0;
        }
    }

    /// 버튼에서 손을 뗌, 버튼 밖에서 떼도 돌아옴
    pub(crate) fn release(&mut self) {
        if self.down.is_some() {
            self.lost_capture();
            unsafe {
                let _ = ReleaseCapture();
            }
        }
    }

    /// 다른 데로 캡처를 뺏김: 안 바꾸고 놓음
    /// 짧게 눌렀으면 75 %까지 부푼 뒤 돌아감 (`step`), 커서가 밖이라 이미 돌아가는 중이면 그대로
    pub(crate) fn lost_capture(&mut self) {
        let Some((k, _)) = self.down.take() else { return };
        if self.press[k].target > 1.0 && self.press[k].value < BEAD_PRESS_SHOWN {
            self.letgo[k] = true;
        } else {
            self.swell(k, false);
        }
    }

    /// 버튼 `k`의 아이콘, 마우스를 올리거나 열려 있으면 (`lit`) 밝게, 바탕까지 칠하면 유리가 가려짐
    /// 누름만큼만 커지고 늘어나진 않음, 안 보이는 버튼은 안 그림
    pub(crate) fn draw(&self, g: &Gfx, k: usize, icon: Icon, lit: bool, s: f32) -> Result<()> {
        let ia = self.icon_alpha.value() * self.shown(k);
        if ia <= 0.01 {
            return Ok(());
        }
        let (bx, by, ..) = self.shape(k, true, s);
        let ink = with_alpha(if lit { TEXT } else { SUB }, ia);
        let size = (self.place.icon * s).round() * self.press[k].value;
        g.fill_between((icon, icon.filled()), alpha_step(self.fills[k].value()), (bx, by), size, ink)
    }
}

/// 겹쳐 바꾸기: 지난 프레임에 보인 그림과 새 내용을 같은 자리에서 섞음
/// 비율대로 더해서 양쪽에 같은 글자는 섞는 동안에도 진하기 그대로
/// 그대로 덮어 그리면 같은 글자도 중간에 옅어짐
pub(crate) struct Crossfade {
    /// 새 내용 비율 0 .. 1, 옛 그림은 나머지
    shown: Tween,
    /// 지난 프레임에 보인 내용들과 비율
    pub(crate) last: Parts,
    /// 옛 그림: 바꿀 때 보이던 내용들과 비율
    old: Parts,
}

impl Crossfade {
    pub(crate) fn new() -> Self {
        Self { shown: Tween::new(1.0), last: Vec::new(), old: Vec::new() }
    }

    /// 지난 프레임에 보인 그대로를 옛 그림으로 두고 새 내용은 0부터 섞어 넣음
    /// 한 프레임에 두 번 바뀌면 지난 그림은 이미 옛 그림이라 그대로 둠
    /// 옅은 내용부터 버린 합이 1/64 안일 때까지 버림
    /// 섞는 중에 연달아 바꿔도 몇 장만 남고, 남은 비율을 다시 나눠도 튐이 안 보임
    pub(crate) fn swap(&mut self) {
        if !self.last.is_empty() {
            let mut old = std::mem::take(&mut self.last);
            old.sort_by(|a, b| a.1.total_cmp(&b.1));
            let mut cut = 0.0;
            let faint = old.iter().take_while(|&&(_, a)| {
                cut += a;
                cut < 1.0 / 64.0
            });
            old.drain(..faint.count());
            let sum: f32 = old.iter().map(|&(_, a)| a).sum();
            old.iter_mut().for_each(|(_, a)| *a /= sum);
            self.old = old;
        }
        self.shown.snap(0.0);
        self.shown.go(1.0, SWAP_SECS, Ease::DECEL);
    }

    /// 겹치지 않고 지금 내용만 바로 다 보임
    pub(crate) fn reset(&mut self) {
        self.shown.snap(1.0);
        self.last.clear();
        self.old.clear();
    }

    pub(crate) fn animating(&self) -> bool {
        !self.shown.done()
    }

    pub(crate) fn level(&self) -> f32 {
        alpha_step(self.shown.value())
    }

    /// 새 내용이 반 넘게 보임, 그 전엔 옛 그림이 더 진해서 새 내용을 누르게 하지 않음
    pub(crate) fn fresh(&self) -> bool {
        self.shown.value() >= 0.5
    }

    pub(crate) fn retire(&mut self) {
        if self.shown.done() {
            self.old.clear();
        }
    }

    /// 이번 프레임에 보일 그림과 그 구성 (다음 `last`), 섞는 중이면 옛 내용들과 `now`를 비율대로 섞음
    /// 옛 그림이 없으면 빈 그림에서 나타남
    /// 섞는 효과는 프레임마다 새로 만듦, 섞은 줄 목록은 시트 옛 그림 안에 참조로 남아서 고쳐 쓰면 그것까지 바뀜
    pub(crate) unsafe fn compose(&self, g: &Gfx, now: ID2D1CommandList) -> Result<(ID2D1Image, Parts)> {
        let w = self.level();
        if w >= 1.0 {
            return Ok((now.cast()?, vec![(now, 1.0)]));
        }
        let mut parts = Vec::new();
        if w > 0.0 {
            parts.push((now, w));
        }
        if self.old.is_empty() {
            parts.push((record(&g.dc, || Ok(()))?, 1.0 - w));
        } else {
            parts.extend(self.old.iter().map(|(l, a)| (l.clone(), a * (1.0 - w))));
        }
        // 지금까지 섞은 것에 다음 장을 (그 장 비율 / 누적 비율)로 섞어 감
        let (mut out, mut sum): (ID2D1Image, f32) = (parts[0].0.cast()?, parts[0].1);
        for (l, a) in &parts[1..] {
            sum += a;
            out = cross_fade(g, &l.cast()?, &out, a / sum)?;
        }
        Ok((out, parts))
    }
}

/// `over`를 `w`만큼, `under`를 나머지만큼 섞음, 같은 자리의 불투명도도 비율대로라 도중에 옅어지지 않음
unsafe fn cross_fade(g: &Gfx, over: &ID2D1Image, under: &ID2D1Image, w: f32) -> Result<ID2D1Image> {
    let mix = g.effect(&CLSID_D2D1CrossFade)?;
    gfx::set_input_image(&mix, 0, over);
    gfx::set_input_image(&mix, 1, under);
    gfx::set_f32(&mix, D2D1_CROSSFADE_PROP_WEIGHT.0 as u32, w)?;
    mix.GetOutput()
}

/// 목록 `rows`를 `area` 위아래 끝에서 `top`, `bottom` px에 걸쳐 흐리게 잘라 그림
pub(crate) unsafe fn draw_scrolled(dc: &gfx::DrawContext, rows: &ID2D1Image, area: D2D_RECT_F, (top, bottom): (f32, f32)) -> Result<()> {
    let h = area.bottom - area.top;
    let stops = [(0.0, 0.0), (top / h, 1.0), (1.0 - bottom / h, 1.0), (1.0, 0.0)].map(|(position, a)| D2D1_GRADIENT_STOP { position, color: white(a) });
    let edge: ID2D1Brush = dc.gradient(&stops, gfx::pt(0.0, area.top), gfx::pt(0.0, area.bottom))?.into();
    dc.PushLayer(&gfx::fade_layer(area, &edge), None);
    dc.DrawImage(rows, None, None, D2D1_INTERPOLATION_MODE_LINEAR, D2D1_COMPOSITE_MODE_SOURCE_OVER);
    dc.PopLayer();
    Ok(())
}

/// `draw`를 기록해 표준편차 `blur` px로 흐린 그림, 0이면 기록한 그대로
/// 창에 그리는 중엔 타깃을 못 바꿔서 그 전에 부름
pub(crate) unsafe fn soften(g: &Gfx, blur: f32, draw: impl FnOnce() -> Result<()>) -> Result<ID2D1Image> {
    soften_image(g, &record(&g.dc, draw)?.cast()?, blur)
}

/// 흐림이 줄고 느는 동안 축소 단계가 바뀌며 튀지 않게 품질 우선
pub(crate) unsafe fn soften_image(g: &Gfx, image: &ID2D1Image, blur: f32) -> Result<ID2D1Image> {
    if blur <= 0.0 {
        return Ok(image.clone());
    }
    let fx = gfx::blurred(&g.dc, image, blur)?;
    gfx::set_u32(&fx, D2D1_GAUSSIANBLUR_PROP_OPTIMIZATION.0 as u32, D2D1_GAUSSIANBLUR_OPTIMIZATION_QUALITY.0 as u32)?;
    fx.GetOutput()
}

/// 무작위 줄이 뽑는 줄: 고를 수 있는 곡이나 패턴
fn picks(rows: &[Row]) -> impl Iterator<Item = Row> + '_ {
    rows.iter().copied().filter(|r| matches!(r, Row::Song(_) | Row::Chart(..)))
}

/// 무작위 줄로 뽑은 줄, 검색 조건을 바꾸거나 앱을 다시 켜도 이어짐 (`save_rolls`)
#[derive(Default)]
struct Rolls {
    /// 뽑은 줄과 뽑은 순번, 지금 결과를 다 뽑으면 그 결과의 것만 지움
    picked: HashMap<Row, u64>,
    /// 마지막으로 매긴 순번, 기록을 지워도 안 줄어듦
    order: u64,
    /// 직전에 뽑은 줄, 새 바퀴의 첫 뽑기에서 뺌
    last: Option<Row>,
}

impl Rolls {
    /// `rows`에 든 줄의 이력만 지움, 처음부터 다시 뽑으니 직전 줄도 잊음
    fn reset(&mut self, rows: &[Row]) {
        self.picked.retain(|p, _| !rows.contains(p));
        self.last = None;
    }

    /// `rows`에 든 뽑은 줄, 최근에 뽑은 것부터
    fn recent(&self, rows: &[Row]) -> Vec<Row> {
        let mut picked: Vec<_> = self.picked.iter().filter(|(row, _)| rows.contains(row)).collect();
        picked.sort_unstable_by_key(|(_, order)| std::cmp::Reverse(**order));
        picked.into_iter().map(|(&row, _)| row).collect()
    }

    /// 다음에 뽑을 수 있는 줄과 새 바퀴 여부, 이력은 안 바꿈
    /// 안 뽑은 줄이 없으면 새 바퀴라 직전 줄만 뺌 (줄이 하나뿐이면 그것)
    fn choices<'a>(&'a self, rows: &'a [Row]) -> (impl Iterator<Item = Row> + 'a, bool) {
        let restart = picks(rows).all(|r| self.picked.contains_key(&r));
        let skip = if restart && picks(rows).nth(1).is_some() { self.last } else { None };
        let choices = picks(rows).filter(move |&r| if restart { Some(r) != skip } else { !self.picked.contains_key(&r) });
        (choices, restart)
    }

    /// 남은 줄 중 하나, 다 뽑았으면 지금 결과의 이력만 비우고 다시 시작
    fn draw(&mut self, rows: &[Row], r: u64) -> Option<Row> {
        let (choices, restart) = self.choices(rows);
        let choices: Vec<Row> = choices.collect();
        if choices.is_empty() {
            return None;
        }
        if restart {
            self.reset(rows);
        }
        let row = choices[(r % choices.len() as u64) as usize];
        self.order += 1;
        self.picked.insert(row, self.order);
        self.last = Some(row);
        Some(row)
    }

    /// 저장할 값: 뽑은 줄마다 순번을 붙인 목록과 직전 줄, 줄은 `key`로 바꿔 씀
    fn json(&self, key: impl Fn(Row) -> Option<serde_json::Value>) -> serde_json::Value {
        let mut picked: Vec<_> = self.picked.iter().collect();
        picked.sort_unstable_by_key(|(_, order)| **order);
        let picked: Vec<_> = picked.into_iter().filter_map(|(&row, &order)| {
            let mut item = key(row)?;
            item["order"] = order.into();
            Some(item)
        }).collect();
        serde_json::json!({ "picked": picked, "last": self.last.and_then(&key) })
    }

    /// 저장한 값을 읽음, 못 읽거나 지금 곡 목록에 없는 줄은 버림
    fn from_json(value: &serde_json::Value, row: impl Fn(&serde_json::Value) -> Option<Row>) -> Self {
        let mut rolls = Self::default();
        for item in value["picked"].as_array().into_iter().flatten() {
            let (Some(r), Some(order)) = (row(item), item["order"].as_u64()) else { continue };
            rolls.picked.insert(r, order);
            rolls.order = rolls.order.max(order);
        }
        rolls.last = row(&value["last"]);
        rolls
    }

    /// 무작위 줄의 아랫줄: 뽑을 줄 수, 다음에 뽑을 수 있는 줄이 그보다 적으면 남은 수도
    fn note(&self, rows: &[Row], unit: &str) -> String {
        let n = picks(rows).count();
        let m = self.choices(rows).0.count();
        if m < n { format!("{n}{unit} 중 하나 ({m}{unit} 남음)") } else { format!("{n}{unit} 중 하나") }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Hit {
    None,
    Inside,
    /// 입력 칸: 누르면 캐럿을 옮기고 끌면 선택
    Text,
    Gear,
    Filter,
    /// 필터 시트의 컨트롤과 빈 결과의 필터 초기화 버튼, 쓸 수 있을 때만
    FilterControl(record_filter::Control),
    History,
    ModeSeg(usize),
    DiffSeg(usize),
    Rescan,
    /// 설정의 검색 제외 버튼, 첫 인식 전엔 안 걸림
    Exclude,
    ExcludeRow(usize),
    ExcludeButton(usize),
    DoneExclude,
    Hotkey,
    Toggle(Toggle),
    Info(Toggle),
    CardButton,
    Row(usize),
    /// 히스토리 맨 위 탭의 한 칸
    Tab(HistoryTab),
    MemoTab(bool),
    MemoMode(Mode),
    MemoDiff(Diff),
    /// 키워드 시트의 별 (즐겨찾기) 버튼
    Favorite,
    /// 검색 제외 시트 탭의 한 칸
    ExcludeTab(ExcludeTab),
    /// 키워드 시트의 완료 버튼
    Done,
    /// 뽑은 기록 시트의 초기화 버튼, 지울 기록이 있을 때만
    ClearRolls,
    /// 뽑은 기록 시트의 완료 버튼
    DoneRolls,
    /// i번째 키워드 칩의 × 버튼
    RemoveKeyword(usize),
    /// 프리셋 시트의 삭제 버튼
    PresetDelete,
    /// 프리셋 시트의 완료 버튼
    DonePreset,
    /// 넘치는 목록·시트의 스크롤 막대
    Scroll,
}

/// 설정 시트의 토글, 값이 `toggles`의 자리
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Toggle {
    KeepQuery,
    ShowDlc,
    Glass,
    AutoRecord,
}

impl Toggle {
    const ALL: [Self; 4] = [Self::KeepQuery, Self::ShowDlc, Self::Glass, Self::AutoRecord];

    /// 제목과 설명
    pub(crate) fn text(self) -> (&'static str, &'static str) {
        match self {
            Self::KeepQuery => ("검색어 유지", "다시 열 때 마지막 검색어 유지"),
            Self::ShowDlc => ("DLC 표시", "작곡가 옆에 DLC 이름 표시"),
            Self::Glass => ("유리 효과", "검색창 뒤로 게임 화면을 은은하게 표시"),
            Self::AutoRecord => ("자동 성과 등록", "리절트 기록을 V-Archive에 자동으로 등록"),
        }
    }

    pub(crate) fn tip(self) -> Option<&'static str> {
        match self {
            Self::ShowDlc => Some("간결한 화면을 위해 끄는 것을 권장"),
            Self::AutoRecord => Some("PC 사양에 따라 일부 기록이 등록되지 않을 수 있음"),
            Self::KeepQuery | Self::Glass => None,
        }
    }

    fn focused(focus: usize) -> Option<Self> {
        Self::ALL.get(focus.checked_sub(FOCUS_KEEP)?).copied()
    }
}

/// 토글 하나의 노브·색·눌림, 서로 다른 속도로 움직임
pub(crate) struct ToggleMotion {
    knob: Spring, // 노브 자리 0 끔 .. 1 켬 (살짝 넘침), 가는 중에 또 누르면 그 속도에서 이어감
    tint: Tween,  // 색 0 끔 .. 1 켬
    press: Tween, // 노브 세로 배율, 누르는 동안 줄어듦
}

impl ToggleMotion {
    pub(crate) fn new() -> Self {
        Self { knob: Spring::new(0.0, KNOB_SPRING.0, KNOB_SPRING.1), tint: Tween::new(0.0), press: Tween::new(1.0) }
    }

    pub(crate) fn snap(&mut self, on: bool) {
        let v = on as u8 as f32;
        self.knob.snap(v);
        self.tint.snap(v);
        self.press.snap(1.0);
    }

    pub(crate) fn go(&mut self, on: bool) {
        let v = on as u8 as f32;
        self.knob.target = v;
        self.tint.go(v, QUICK_SECS, QUICK_EASE);
    }

    pub(crate) fn press(&mut self) {
        self.press.go(PRESS_Y, PRESS_SECS, PRESS_EASE);
    }

    /// 노브가 원으로 돌아옴
    pub(crate) fn release(&mut self) {
        self.press.go(1.0, QUICK_SECS, QUICK_EASE);
    }

    pub(crate) fn step(&mut self, dt: f32) {
        if self.knob.settled_to(1e-3) {
            self.knob.snap(self.knob.target);
        } else {
            self.knob.step(dt);
        }
    }

    pub(crate) fn done(&self) -> bool {
        self.knob.settled_to(1e-3) && [self.tint, self.press].iter().all(|t| t.done())
    }

    /// `draw_toggle`에 넘길 지금 값
    pub(crate) fn values(&self) -> (f32, f32, f32) {
        (self.knob.value, self.tint.value(), self.press.value())
    }
}

/// 세그먼트 손잡이 양 끝 (칸 단위), 끝마다 따로 움직여 가는 쪽 끝이 먼저 감
/// 도중에 목표가 바뀌어도 지금 속도에서 이어감
#[derive(Clone, Copy)]
pub(crate) struct SegThumb {
    left: Spring,
    right: Spring,
}

impl SegThumb {
    pub(crate) fn new() -> Self {
        Self { left: Spring::new(0.0, SEG_LEAD.0, SEG_LEAD.1), right: Spring::new(1.0, SEG_LEAD.0, SEG_LEAD.1) }
    }

    pub(crate) fn snap(&mut self, at: f32) {
        self.left.snap(at);
        self.right.snap(at + 1.0);
    }

    /// 손잡이가 향하는 칸
    pub(crate) fn target(&self) -> f32 {
        self.left.target
    }

    /// 오른쪽으로 가면 오른쪽 끝이 앞
    pub(crate) fn go(&mut self, to: f32) {
        let (lead, trail) = if to > self.left.value { (&mut self.right, &mut self.left) } else { (&mut self.left, &mut self.right) };
        lead.tune(SEG_LEAD);
        trail.tune(SEG_TRAIL);
        self.left.target = to;
        self.right.target = to + 1.0;
    }

    /// 멈추면 목표 칸 그대로
    pub(crate) fn step(&mut self, dt: f32) {
        self.left.step(dt);
        self.right.step(dt);
        if self.settled() {
            self.snap(self.left.target);
        }
    }

    /// 넓은 탭은 한 칸이 400 px 가까이라 0.001칸까지 봄
    pub(crate) fn settled(&self) -> bool {
        self.left.settled_to(1e-3) && self.right.settled_to(1e-3)
    }

    pub(crate) fn ends(&self) -> (f32, f32) {
        (self.left.value, self.right.value)
    }
}

/// 글이 바뀐 이유, `requery`에서 씀
#[derive(Clone, Copy)]
enum Edit {
    /// 키 입력: 글자, 지우기, 조합 중인 글자
    Typed,
    /// IME가 완성된 글자를 넘김 (다음 글자 조합을 시작할 수도 있음)
    Result,
    /// IME가 조합을 끝냄, 조합 중이던 글자가 빠졌다가 결과로 바로 돌아올 수 있음
    Ended,
}

/// 물리 px 기준 설정 시트: 클릭 영역과 각 글줄의 위쪽
struct SettingsLayout {
    title: f32,
    labels: [f32; 2], // 모드·난이도 컨트롤 위
    mode: D2D_RECT_F,
    diff: D2D_RECT_F,
    list_title: f32,
    rescan: D2D_RECT_F,
    exclude: D2D_RECT_F,
    list_note: f32,
    hotkey_title: f32,
    hotkey: D2D_RECT_F, // 글 너비에 맞춘 버튼
    hotkey_note: f32,
    toggles: [ToggleRow; 4], // `Toggle::ALL` 순서
}

#[derive(Clone, Copy)]
struct ToggleRow {
    title: f32,
    toggle: D2D_RECT_F,
    note: f32,
}

impl SettingsLayout {
    /// 묶음마다 (위, 아래): 라벨·제목 위부터 컨트롤이나 설명 글 아래까지
    /// 시트를 자르는 자리와 포커스 스크롤이 씀
    fn groups(&self, note_h: f32) -> [(f32, f32); 8] {
        let [keep, dlc, glass, auto] = self.toggles.map(|t| (t.title, t.toggle.bottom.max(t.note + note_h)));
        [
            (self.labels[0], self.mode.bottom),
            (self.labels[1], self.diff.bottom),
            (self.list_title, self.rescan.bottom.max(self.list_note + note_h)),
            (self.hotkey_title, self.hotkey.bottom.max(self.hotkey_note + note_h)),
            keep,
            dlc,
            glass,
            auto,
        ]
    }
}

/// 물리 px 기준 키워드 시트: 클릭 영역과 각 글줄의 위쪽
struct KeywordLayout {
    /// 완료 버튼 왼쪽의 별 버튼
    fav: D2D_RECT_F,
    done: D2D_RECT_F,
    tabs: D2D_RECT_F,
    body_top: f32,
    memo: Option<String>,
    /// 메모 탭의 버튼 모드와 난이도 칸
    charts: Option<(D2D_RECT_F, D2D_RECT_F)>,
    chips: Vec<(D2D_RECT_F, D2D_RECT_F)>, // 칩과 그 안의 × 버튼, 창에 안 들어가는 칩은 빠짐
    note: f32,
    height: f32,
}

/// 물리 px 기준 뽑은 기록 시트: 맨 위 무작위 줄의 두 버튼과 라벨 줄 위쪽, 줄 목록은 `list_top`부터
struct RollLayout {
    /// 완료 버튼 왼쪽의 초기화 버튼
    clear: D2D_RECT_F,
    /// 안 넓어진 초기화 버튼, 글은 늘 이 가운데
    reset: D2D_RECT_F,
    /// 앞에 붙는 `전체`의 왼쪽 끝
    word_x: f32,
    done: D2D_RECT_F,
    label: f32,
}

/// 뽑은 기록 시트의 초기화 버튼
/// 짧게 누르면 연 곳 목록의 기록만, 꾹 누르면 게이지가 차고 전부 지움
struct ClearButton {
    /// 누르고 있는 시간 (초), 그린 프레임만큼만 셈
    /// 시계로 재면 앱이 잠깐 멈춘 사이의 짧은 클릭이 전부 지우기가 됨
    held: Option<f32>,
    /// 누른 사이 지울 기록이 바뀌었으면 짧게 눌러도 안 지움
    tap: bool,
    /// 다시 눌러도 직전 게이지는 남은 시간만큼 빠짐
    drain: Option<(f32, f32)>,
    /// 시트가 겹쳐 바뀌는 동안은 1보다 크게 두고 1부터 옅어짐
    fade: f32,
    /// 넓어진 정도, `전체`가 다 들어가면 1이고 스프링이라 살짝 넘기도 함
    grow: Spring,
}

impl ClearButton {
    fn new() -> Self {
        let grow = Spring::new(0.0, PANEL_SPRING.0, PANEL_SPRING.1);
        Self { held: None, tap: false, drain: None, fade: 0.0, grow }
    }

    fn press(&mut self) {
        self.held = Some(0.0);
        self.tap = true;
    }

    fn release(&mut self) -> Option<f32> {
        let held = self.held.take()?;
        if held > CLEAR_TAP_SECS {
            self.drain = Some((Self::charge(held), 1.0));
        }
        Some(held)
    }

    fn charge(held: f32) -> f32 {
        ((held - CLEAR_TAP_SECS) / (CLEAR_HOLD_SECS - CLEAR_TAP_SECS)).clamp(0.0, 1.0)
    }

    fn smooth(t: f32) -> f32 {
        t * t * (3.0 - 2.0 * t)
    }

    fn gauge(&self) -> f32 {
        if self.fade > 0.0 {
            return Self::smooth(self.fade.min(1.0));
        }
        let draining = self.drain.map_or(0.0, |(from, left)| from * Self::smooth(left));
        draining.max(Self::charge(self.held.unwrap_or_default()))
    }

    fn word_alpha(&self) -> f32 {
        self.grow.value.clamp(0.0, 1.0).powi(2)
    }

    /// 게이지가 다 찬 프레임을 한 번 그린 뒤에 지움
    fn step(&mut self, dt: f32) -> bool {
        let dt = dt.min(CLEAR_STEP_MAX);
        let full = self.held.is_some_and(|held| held >= CLEAR_HOLD_SECS);
        if let Some(held) = &mut self.held {
            *held += dt;
        }
        if let Some((_, left)) = &mut self.drain {
            *left -= dt / CLEAR_GAUGE_SECS;
            if *left <= 0.0 {
                self.drain = None;
            }
        }
        // 시트가 겹쳐 바뀌는 동안 줄면 옛 버튼과 왼쪽 끝이 어긋남
        let swapping = self.fade > 1.0;
        self.fade = (self.fade - dt / CLEAR_GAUGE_SECS).max(0.0);
        self.grow.target = if swapping || self.held.is_some_and(|held| held >= CLEAR_TAP_SECS) { 1.0 } else { 0.0 };
        self.grow.step(dt);
        self.grow.land_in(1e-3);
        // 쉬는 폭보다 좁아지면 왼쪽 끝을 누르던 커서가 버튼 밖이 됨
        if self.grow.value < 0.0 {
            self.grow.snap(0.0);
        }
        full
    }

    fn moving(&self) -> bool {
        self.held.is_some() || self.drain.is_some() || self.fade > 0.0 || self.grow.value != 0.0 || self.grow.velocity != 0.0
    }
}

/// 물리 px 기준 프리셋 시트: 맨 위 프리셋 줄의 두 버튼과 안내 글 줄 위쪽
struct PresetLayout {
    /// 완료 버튼 왼쪽의 삭제 버튼
    delete: D2D_RECT_F,
    done: D2D_RECT_F,
    note: f32,
    height: f32,
}

/// 물리 px 기준 필터 시트: 클릭 영역과 각 글줄의 위쪽, 설정 시트와 같은 리듬 (라벨 + 세그먼트, 두 줄 묶음 + 오른쪽 컨트롤)
struct FilterLayout {
    title: f32,
    reset: D2D_RECT_F,
    sort_label: f32,
    sort: D2D_RECT_F,
    archive_title: f32,
    archive_note: f32,
    /// 조회 토큰 버튼 (연결 전엔 붙여넣기, 뒤엔 연결 해제)과 연결 뒤에만 있는 새로고침
    token: D2D_RECT_F,
    refresh: Option<D2D_RECT_F>,
    rate_title: f32,
    rate_note: f32,
    /// 숫자 칸 둘과 그 사이 "~" 자리
    lower: D2D_RECT_F,
    tilde: D2D_RECT_F,
    upper: D2D_RECT_F,
    play_label: f32,
    play: D2D_RECT_F,
}

enum ExcludeKind {
    Dlc(DlcPack),
    Song(usize),
}

impl ExcludeKind {
    fn song(&self) -> Option<usize> {
        match self {
            Self::Song(i) => Some(*i),
            Self::Dlc(_) => None,
        }
    }
}

struct ExcludeRow {
    kind: ExcludeKind,
    motion: ToggleMotion,
    removal: Option<RowFold>,
}

/// 줄 하나가 접히는 모션, 검색 제외 줄과 프리셋 탭의 빈 목록 안내 띠, 성과 등록 줄이 같이 씀
/// 높이는 판 스프링이라 판이 줄을 따라가도 시트를 바꿀 때와 같은 빠르기, 불투명도는 `ROW_FADE_SECS` 동안 고르게
#[derive(Clone, Copy, Debug)]
pub(crate) struct RowFold {
    /// 높이 1 다 폄 .. 0 접힘
    height: Spring,
    pub alpha: f32,
}

impl RowFold {
    pub fn new() -> Self {
        let mut height = Spring::new(1.0, PANEL_SPRING.0, PANEL_SPRING.1);
        height.target = 0.0;
        Self { height, alpha: 1.0 }
    }

    /// 접지 않고 흐려지기만, 마지막 줄이 같은 자리의 빈 목록 안내로 바뀔 때
    fn fade_out() -> Self {
        Self { height: Spring::new(1.0, PANEL_SPRING.0, PANEL_SPRING.1), alpha: 1.0 }
    }

    pub fn step(&mut self, dt: f32) {
        self.height.step(dt);
        self.alpha = (self.alpha - dt / ROW_FADE_SECS).max(0.0);
    }

    pub fn height(self) -> f32 {
        self.height.value.max(0.0)
    }

    pub fn done(self) -> bool {
        self.height.settled_to(1e-3) && self.alpha == 0.0
    }
}

/// 떠 있는 동안 내용이 바뀌는 글줄, 그리는 자리에서 그 프레임의 내용을 넘기고 바로 그림
/// 목록 부분이 통째로 겹쳐 바뀌는 검색 제외 탭은 상태마다 따로 둬서 글이 또 움직이지 않음
struct Live {
    card: [LiveText; 2],
    /// 검색 제외 요약, 탭마다
    exclude: [LiveText; 2],
    /// 설정 시트에서 바뀔 수 있는 설명
    notes: [LiveText; 4],
    /// 설정 시트 머리 줄 오른쪽 곡 데이터 상태
    status: LiveText,
    /// 필터 시트 기록 상태
    archive: LiveText,
    rate: [LiveText; 2],
    rolls: LiveText,
}

impl Live {
    fn new() -> Self {
        let t = || LiveText::new(SWAP);
        Live { card: [t(), t()], exclude: [t(), t()], notes: [t(), t(), t(), t()], status: t(), archive: t(), rate: [t(), t()], rolls: t() }
    }

    fn all(&mut self) -> impl Iterator<Item = &mut LiveText> {
        let Live { card, exclude, notes, status, archive, rate, rolls } = self;
        card.iter_mut().chain(exclude.iter_mut()).chain(notes.iter_mut()).chain([status, archive]).chain(rate.iter_mut()).chain([rolls])
    }
}

pub struct Popup {
    pub hwnd: HWND,
    gfx: Option<Gfx>,
    scale: f32,
    pub visible: bool,
    closing: bool, // 닫기 애니메이션 중 (창은 아직 보이고 입력은 무시)
    catalog: Catalog,
    /// 고를 수 있는 곡 id (저장된 목록), `None`이면 첫 인식 전이라 검색을 막음
    owned: Option<HashSet<u32>>,
    /// 곡 이동 중 화면이 저장된 목록과 달랐음 (다른 계정, 새 곡)
    stale: bool,
    /// 받아 둔 곡 데이터가 없을 때의 상태 (앱이 넘겨줌)
    data_notice: Option<DataNotice>,
    /// 새 버전 안내 설명, true면 한 번만 보이는 형식 안내
    version_notice: Option<(String, bool)>,
    install: Install,
    /// 형식 안내 카드를 그림, 앱이 꺼내서 기록 (`take_schema_seen`)
    schema_seen: bool,
    /// 설정 시트 머리 줄 문구, true면 새 버전 안내라 조금 밝게
    status_line: Option<(String, bool)>,
    /// 카드 시트에 그리는 카드, 시트처럼 보이거나 나타나는 중에만 바뀜
    card_now: Option<Card>,
    /// 검색창 단축키 (앱이 등록하고 저장함)
    pub hotkey: Hotkey,
    /// 새 단축키를 기다리는 중이면 Some(대기 동안 떼어 둔 IME 입력 컨텍스트)
    hotkey_wait: Option<HIMC>,
    /// 새 조합을 못 받은 이유와 그때
    hotkey_note: Option<(&'static str, Instant)>,
    pub mode_choice: Mode,
    /// 같은 글로도 찾은 결과가 달라질 수 있을 때마다 늘어남 (키워드, 기본 모드)
    pub find_rev: u32,
    pub diff_choice: Diff,
    /// 최근 고른 곡·플레이리스트와 사본, 즐겨찾기
    library: Library,
    /// 플레이리스트 주소를 검색했을 때만 Some
    playlist: Option<PlaylistView>,
    /// 받아 올 플레이리스트 id, 앱이 꺼내서 작업 스레드로 넘김 (`take_playlist_request`)
    playlist_request: Option<String>,
    /// 다시 열 때 지난 검색어와 결과 선택을 남김 (앱이 불러오고 저장함)
    pub keep_query: bool,
    /// 결과 아랫줄에 DLC도 표시 (앱이 불러오고 저장함)
    pub show_dlc: bool,
    /// 판 뒤로 흐린 게임 화면을 비침 (앱이 불러오고 저장함), 못 쓰는 PC에서도 값은 그대로 둠
    pub glass: bool,
    pub auto_record: bool,
    /// 마지막으로 연결한 회원, 다른 회원으로 바뀌면 자동 등록을 끔
    pub auto_member: Option<u64>,
    /// 자동 등록할 종류 (`auto_record::Kind` 차례), 버서스와 래더는 노말 판정만
    pub auto_kinds: [bool; crate::auto_record::Kind::ALL.len()],
    pub auto_hard_max: bool,
    /// 윈도우 11이라 켤 수 있음 (`sys::glass_supported`)
    glass_ok: bool,
    /// 열 때 읽은 `sys::glass_paused`, 그동안은 설정이 켜져 있어도 판만 그림
    glass_paused: Option<sys::GlassPause>,
    /// 열 때 흐림 층이 없었음 (만들기 실패), 그동안 토글을 막음
    glass_failed: bool,
    /// 결과 보기에서 닫을 때 고른 줄과 스크롤, 다음 열기에서만 씀
    kept_row: Option<(Row, usize)>,
    /// 입력한 글, 캐럿과 선택 (조합 중인 글자는 `preedit`에 따로, 캐럿 자리에 그림)
    edit: Editor,
    preedit: String,
    /// WM_CHAR로 먼저 온 UTF-16 앞 조각 (뒤 조각과 합쳐 한 글자)
    high_surrogate: Option<u16>,
    /// 검색 결과
    results: Vec<Row>,
    result_query: String,
    filter_empty: bool,
    pub record_filter: record_filter::Options,
    pub records: varchive::Cache,
    pub account_path: Option<std::path::PathBuf>,
    pub account_no: Option<u64>,
    pub music_count: usize,
    /// 성과를 마지막으로 등록한 때 (유닉스 초), 한 번도 없으면 0
    pub music_uploaded_at: u64,
    pub music_tabs: usize,
    /// 클라이언트 창 왼쪽 메뉴를 접어 둠
    pub menu_folded: bool,
    /// 방송 모드, 계정 정보를 화면에서 가림 (`varchive::Private`)
    pub broadcast: bool,
    /// 게임이 앞에 있어도 클라이언트 창의 티어 그림과 빛 띠를 안 멈춤
    pub animate: bool,
    pub random_toast: bool,
    /// 알림을 게임 화면 아래쪽에 띄움
    pub low_toast: bool,
    /// 클라이언트 창을 닫아도 앱은 안 꺼짐
    pub close_to_tray: bool,
    /// 자동으로 등록한 판의 화면을 저장 (`shots`), 자동 성과 등록을 끄면 값만 남음
    pub screenshots: bool,
    /// 닉네임을 가린 사진도 저장, `hidden_names`는 나와 상대 차례
    pub hide_names: bool,
    pub hidden_names: [bool; 2],
    /// 밴픽 화면에 서열표 층수와, 고르는 곡의 패턴 특성을 표시 (`ban_pick`)
    pub ban_pick: bool,
    /// 밴픽에 나온 곡과 끝까지 친 곡을 클라이언트 창에 쌓음 (`played`)
    pub played: bool,
    filter_sheet: record_filter::FilterInput,
    filter_dirty: bool,
    /// 붙여넣은 글이 조회 토큰이 아니거나 고른 파일이 계정 파일이 아니었음, 시트를 닫거나 다른 버튼을 누르거나 잠시 지나면 원래 설명으로
    pub link_rejected: Option<(link::Button, Instant)>,
    /// 지난 프레임의 조회 토큰 연결 여부, 바뀌면 필터 시트의 버튼이 달라져서 겹쳐 바꿈
    filter_connected: bool,
    /// 결과가 BPM 조건 검색이라 아랫줄에 DLC 표시와 상관없이 BPM
    bpm_rows: bool,
    /// 히스토리의 마지막 탭, 다시 열어도 그대로
    history_tab: HistoryTab,
    /// 히스토리 보기의 줄, 열 때마다 고른 탭의 목록으로 채움
    history: Vec<Row>,
    /// 표시 중인 항목 사본, 닫히는 동안 최근 기록이 재정렬돼도 그대로
    history_entries: Vec<Recent>,
    /// 히스토리 줄을 찾은 글, 히스토리를 나가 시트가 사라지는 동안에도 그대로
    history_query: String,
    presets: Vec<crate::presets::Preset>,
    preset_current: Option<crate::presets::Preset>,
    /// 첫 프리셋을 저장해 접히는 빈 목록 안내 띠와 저장 뒤 줄 수, 목록을 다시 채워 줄 수가 달라지면 안 씀
    preset_fold: Option<(RowFold, usize)>,
    /// 줄이 접히는 동안 판 빠르기 (px/s), 줄 모션을 버리면 판 스프링이 이어받음 (`step_row_motion`)
    row_panel_speed: Option<f32>,
    preset_edit: Option<presets::PresetEdit>,
    /// 히스토리·검색 제외 보기에서만 Some, 히스토리에서 연 시트도 포함
    list_edit: Option<SavedQuery>,
    /// `selected`·`scroll`이 가리키는 목록 (결과, 히스토리, 뽑은 기록), 보이는 목록이 바뀔 때만 첫 줄로
    sel_of: Sheet,
    rng: Rng,
    /// 무작위 줄로 뽑은 이력
    rolls: Rolls,
    /// 뽑은 기록 파일 (`rolls.json`), 앱이 켤 때 정함 (시험에선 None이라 안 씀)
    rolls_path: Option<std::path::PathBuf>,
    /// 곡 목록을 받기 전에 읽은 뽑은 기록, 곡을 못 찾아 버리지 않게 목록이 들어오면 읽음
    rolls_pending: Option<serde_json::Value>,
    /// 지금 결과의 검색어, 검색이 입력을 따라잡으면 입력한 글과 같음
    /// 제자리에서 확정된 IME 글자는 아무것도 안 바꿈
    searched: String,
    /// 마지막으로 바뀐 때의 글, IME가 마지막으로 조합을 끝내기 전의 글 (다음 변경까지)
    /// 이걸로 새 입력과 그대로 확정된 글자를 구분함
    seen: String,
    ended: Option<String>,
    selected: usize,
    scroll: usize, // 처음 보이는 결과
    wheel_acc: i32, // 필터 레이트 칸에서 아직 칸으로 안 바꾼 휠 값
    view: View,
    pressed_in: (View, bool), // 마지막으로 누를 때의 보기, 끌 수 있는 줄이었는지
    sheet: Sheet,
    kb_focus: Option<usize>, // 설정 키보드 포커스 (`FOCUS_*`)
    settings_room: f32, // 패널 위에서 기준 영역 아래 16까지 px, 설정 시트가 더 길면 줄여서 스크롤
    settings_scroll_s: Scroll, // 설정 내용을 올린 px, 멈추면 정수
    settings_scrolling: bool, // 스크롤이 멈춘 프레임까지 참, 그동안 커서 아래 호버를 다시 봄
    toggle_down: Option<Toggle>, // 누른 토글 (떼면 바뀜)
    clear: ClearButton,
    row_down: Option<reorder::Grab>, // 떼면 고르고 움직이면 `reorder`로
    reorder: Option<reorder::Reorder>,
    exclude_rows: Vec<ExcludeRow>,
    exclude_tab: ExcludeTab,
    /// 닫히는 동안 원래 검색어로 돌아가도 빈 목록 문구는 유지함
    exclude_filtered: bool,
    exclude_focus: Option<usize>, // 화살표로 고른 줄, 마우스를 움직이면 풀림
    exclude_down: Option<usize>, // 누른 줄 (떼면 바뀜)
    space_held: bool, // 컨트롤을 누른 Space, 뗄 때까지 반복과 공백 글자를 버림 (그사이 연 입력 칸, 줄이 빠져 포커스가 없어진 뒤도)
    exclude_scroll_s: Scroll, // 끝 오프셋은 한 줄보다 작을 수 있어 px로 저장함
    keyword_edit: Option<KeywordEdit>,
    roll_edit: Option<RollEdit>,
    hover: Hit,
    // 애니메이션
    open_s: Spring,      // 띄울 때 0에서 1로 (살짝 튐)
    beads: Beads<{ lay::BEADS }, View>, // 필터, 히스토리, 톱니 버튼
    cond_shown: Presence,   // 바 채보 칸, 나타나고 사라질 때 번지며 줄어듦 (아이콘 바꾸기와 같은 빠르기)
    cond_text: String,      // 바 채보 칸 글, 사라지는 동안엔 마지막 글 그대로
    lead_swap: IconSwap,    // 입력 칸 앞 아이콘, 바뀌면 번지며 바뀜
    sort_arrow: SortArrows, // 정렬 방향 화살표, 방향을 바꾸면 옛 것은 줄며 빠지고 새 것이 커지며 들어옴
    live: std::cell::RefCell<Live>,
    /// 그린 프레임 번호, 글줄이 바로 앞 프레임에도 보였는지 앎 (`LiveText::show`)
    frame_no: u64,
    filter_keyed: bool,     // 필터 시트에서 키를 썼음, 그때만 포커스를 보여 줌 (누르거나 다시 열면 풂)
    panel_h: Spring,        // 보이는 패널의 높이, 내용이 바뀔 때만 움직임
    unfolding: bool,        // 사라졌거나 사라지던 판이 다시 펼쳐지는 중, 다 펼 때까지 아래 빈 곳도 판 자리
    shown: Tween,           // 패널 보임 0 .. 1, 나타나고 사라질 때의 페이드
    close: Tween,           // 닫는 동안 0에서 1로
    sel_y: Spring,          // 선택 강조 위쪽, 패널 px (높이는 한 줄)
    scroll_s: Scroll,       // 목록 오프셋 px, scroll x 줄 간격을 따라가고 막대를 끄는 동안엔 scroll이 따라옴
    seg: [SegThumb; 9],     // 세그먼트 손잡이, segment_choices 순서
    sheet_swap: Crossfade,  // 시트 내용, 보기나 카드가 바뀌면 겹쳐 바꿈
    exclude_hl: Option<Spring>, // 검색 제외 줄 강조 위쪽 (목록 맨 위에서), 줄을 옮기면 다른 목록 선택 강조처럼 미끄러짐
    list_swap: Crossfade,   // 탭은 제자리에 두고 아래 내용만 겹쳐 바꿈
    star: Option<StarMotion>, // 키워드 시트 별 버튼 모션, 시트를 닫으면 버림
    toggles: [ToggleMotion; Toggle::ALL.len()],
    tips: [Tween; Toggle::ALL.len()],
    tips_below: [bool; Toggle::ALL.len()], // 낮은 시트를 스크롤하면 아이콘 위에 자리가 없음
    glass_fade: Tween, // 유리 효과가 보이는 정도, 설정에서 바꾸면 천천히 바뀜
    in_zone: bool, // 커서가 버튼들을 드러내는 영역에 있음
    tracking: bool,
    shown_at: Instant,
    last: Instant,
    moving: bool, // 직전 프레임이 애니메이션 중이었음
    /// 멈춘 뒤 한 장을 더 그렸음, 막 멈춘 장과 그다음 장은 가장자리가 조금 다름
    rested: bool,
    caret_t0: Instant,
    text_scroll: f32, // 입력 칸을 가로로 민 거리 px, 캐럿이 보이게 (`render`)
    text_return: Option<(f32, f32)>, // 버튼이 들어가기 시작할 때의 (민 거리, 바 진행), 그동안 글이 바와 같이 돌아옴
    dragging: bool,   // 입력 칸을 누른 채 끄는 중 (선택)
    last_mouse: Option<(i32, i32)>, // 마지막 마우스 이동의 클라이언트 좌표
    // 리소스
    jackets: HashMap<u32, Option<ID2D1Bitmap1>>,
    /// 지금 배율로 줄이고 그림자를 깐 기록 배지 [MAX COMBO, PERFECT]와 둘레 여백 (px), 못 만들면 None
    badges: Option<Option<Badges>>,
    fonts: Option<Fonts>,
    fx: Option<Effects>,
    beams: Option<Beams>,
}

/// 합성기에 올렸으면 빛: 바와 시작 카드의 흰 빛, 무작위로 고르기 줄 아래를 오가는 여러 색 빛
struct Beams {
    bar: BarBeams,
    random: Beam,
}

/// 열 때 바 아래에서 한 번 피어오르는 빛, 시작 카드에서 버튼까지 흘러가는 빛과 그 빛이 닿은 버튼
/// 검색창과 성과 등록 카드가 같이 씀
pub(crate) struct BarBeams {
    open: Beam,
    card: Beam,
    button: Beam,
}

impl BarBeams {
    pub(crate) fn new(sc: &crate::scene::Scene, s: f32) -> Result<Self> {
        let px = |v: f32| v * s;
        Ok(Self {
            open: Beam::new(sc, Kind::Rise, px(lay::W), px(lay::BAR_H), px(lay::BAR_R), s)?,
            card: Beam::new(sc, Kind::Flow, px(lay::W), px(lay::CARD_H), px(lay::PANEL_R), s)?,
            button: Beam::new(sc, Kind::Touch, px(lay::CARD_BTN_W), px(lay::BUTTON_H), px(lay::BUTTON_R), s)?,
        })
    }

    /// 창을 열 때 바에 한 번
    pub(crate) fn play(&self) {
        if let Err(e) = self.open.play() {
            eprintln!("beams: {e:?}");
        }
    }

    /// 바와 그 아래 판 (판 자리, 시작 카드의 버튼 자리)에 맞춤, 수는 불투명도, 판 빛은 시작 카드 (`lit`)일 때만 켬
    /// 다른 내용으로 바뀌어 꺼지는 중에도 판을 따라가고 판이 없어지면 바로 끔
    pub(crate) fn place(&self, (bar, a): (D2D_RECT_F, f32), panel: Option<(D2D_RECT_F, D2D_RECT_F, f32)>, lit: bool) -> Result<()> {
        self.open.place(bar, a)?;
        let Some((panel, button, a)) = panel else {
            self.stop_card();
            return Ok(());
        };
        // 카드와 버튼을 따로 재면 하나만 처음부터 돌아 박자가 어긋남, 다 사라졌으면 둘 다 처음부터
        if self.card.gone() {
            self.stop_card();
        }
        if lit || !self.card.gone() {
            self.card.place(panel, a)?;
            // 판이 접히면 버튼은 판에 잘리지만 빛은 안 잘려서, 판 끝이 버튼에 닿기 전에 줄임
            let room = (panel.bottom - button.bottom) / ((button.bottom - button.top) / 2.0);
            self.button.place(button, a * room.clamp(0.0, 1.0))?;
        }
        self.card.set(lit)?;
        self.button.set(lit)
    }

    pub(crate) fn settle(&self) {
        self.open.settle();
        if self.card.gone() {
            self.stop_card();
        }
    }

    pub(crate) fn stop(&self) {
        self.open.stop();
        self.stop_card();
    }

    fn stop_card(&self) {
        self.card.stop();
        self.button.stop();
    }
}

/// 찾은 곡과 패턴 (곡 id), 이름으로 찾은 곡은 모든 패턴이 맞고 패턴 조건은 나온 패턴만 맞음
#[derive(Default, Debug)]
pub(crate) struct Found {
    songs: HashSet<u32>,
    charts: HashSet<(u32, Mode, Diff)>,
    /// 곡이든 패턴이든 하나라도 나온 곡
    touched: HashSet<u32>,
}

impl Found {
    /// 곡 줄은 그 곡이 어떻게든 나왔으면 맞음
    pub(crate) fn song(&self, id: u32) -> bool {
        self.touched.contains(&id)
    }

    pub(crate) fn chart(&self, id: u32, mode: Mode, diff: Diff) -> bool {
        self.songs.contains(&id) || self.charts.contains(&(id, mode, diff))
    }
}

/// 그릴 시트 (`sheet_geom`), 판정과 그리기가 같이 씀
struct SheetGeom {
    rect: D2D_RECT_F,
    /// 시트와 내용의 불투명도
    alpha: f32,
}

/// 결과와 히스토리 아래 칸, 높이와 줄 수 계산에 같이 씀
struct Foot {
    /// 고른 항목의 효과·목표 점수
    meta: Option<String>,
    /// 코멘트나 채보 메모, 없으면 플레이리스트 이름과 곡 수
    note: String,
    /// 이름과 곡 수만 보조색
    comment: bool,
    /// `note`의 줄 수, 최대 `NOTE_LINES`
    lines: usize,
}

impl Foot {
    /// 줄 목록 끝부터 패널 아래까지 (DIP): 위 12, 효과 줄 16 + 간격 4, 글 줄, 맨 아래 12
    fn height(&self) -> f32 {
        let meta = if self.meta.is_some() { 20.0 } else { 0.0 };
        lay::FOOT_PAD + meta + lay::NOTE_LINE * self.lines as f32 + lay::FOOT_PAD
    }
}

/// 아래 칸 `foot`을 빼고 시트 높이 기준(`CONTENT_H` 402)에 드는 줄 수, 아래 칸이 없으면 `ROWS`
/// 코멘트가 5줄에서 잘려서 효과 줄이 있어도 5줄은 남음
fn page_above(foot: Option<&Foot>) -> usize {
    let Some(foot) = foot else { return lay::ROWS };
    let room = lay::PANEL_MAX.max(lay::CONTENT_H) - lay::PAD - foot.height();
    ((room / lay::ROW_H) as usize).min(lay::ROWS)
}

fn s_to_u16(s: &str) -> usize {
    s.encode_utf16().count()
}

/// 레이아웃 `l`로 그린 글 `q`에서 x (첫 글자 왼쪽이 0)에 가장 가까운 글자 경계, 바이트 위치
fn hit_index(l: &IDWriteTextLayout, q: &str, x: f32) -> usize {
    let (mut trailing, mut inside) = (BOOL(0), BOOL(0));
    let mut m = DWRITE_HIT_TEST_METRICS::default();
    if unsafe { l.HitTestPoint(x, 1.0, &mut trailing, &mut inside, &mut m) }.is_err() {
        return 0;
    }
    let u = m.textPosition + if trailing.as_bool() { m.length } else { 0 };
    byte_at_u16(q, u as usize)
}

/// UTF-16 위치 `u`의 바이트 위치 (DirectWrite 위치를 글 위치로)
fn byte_at_u16(s: &str, u: usize) -> usize {
    let mut n = 0;
    for (i, c) in s.char_indices() {
        if n >= u {
            return i;
        }
        n += c.len_utf16();
    }
    s.len()
}

/// 레이아웃에서 글 `s`의 바이트 위치 `at` 자리의 x (첫 글자 왼쪽이 0)
/// 앞 글자의 오른쪽 끝으로 잼 (글 끝, 끝 공백도 됨)
fn text_x(l: &IDWriteTextLayout, s: &str, at: usize) -> f32 {
    let u = s_to_u16(&s[..at]) as u32;
    if u == 0 {
        return 0.0;
    }
    let (mut x, mut y) = (0.0, 0.0);
    let mut m = DWRITE_HIT_TEST_METRICS::default();
    let _ = unsafe { l.HitTestTextPosition(u - 1, true, &mut x, &mut y, &mut m) };
    x
}

/// 입력 칸 (왼쪽, 오른쪽) 가장자리를 흐릴 폭, 글이 가려진 쪽만 가려진 만큼 `max`까지, 캐럿을 넘어 들어오진 않음
/// `field`는 그라데이션을 까는 클립의 (왼쪽, 오른쪽) 끝, `text`는 글의 (왼쪽, 오른쪽) 끝
/// `caret`은 (조합 글자 앞, 뒤) x라 조합 중이면 조합 글자도 안 흐림, x는 모두 클라이언트 px
fn edge_fades(field: (f32, f32), text: (f32, f32), caret: (f32, f32), max: f32) -> (f32, f32) {
    let left = (field.0 - text.0).min(caret.0 - field.0);
    let right = (text.1 - field.1).min(field.1 - caret.1);
    (left.clamp(0.0, max), right.clamp(0.0, max))
}

/// 버튼이 들어가는 동안 입력 칸을 민 거리, 들어가기 시작할 때의 거리 `s0`를 바 진행 `r` (시작 `r0`)에 비례해 줄임
/// 바가 넘쳐 `r`이 0 아래로 가면 글도 같이 넘침, 캐럿 x `caret`이 보이는 폭 `room` 안에 오게 자름
fn return_scroll(s0: f32, r0: f32, r: f32, caret: f32, room: f32) -> f32 {
    (s0 * r / r0).clamp(caret - room, caret)
}

/// 정규화한 검색어 `q`가 이름에 들어 있음, 검색어가 초성만이면 이름의 초성으로도 봄
fn name_matches(name: &str, q: &str) -> bool {
    // 기호만 친 검색어는 정규화하면 비어서 어느 이름에나 들어 있음
    if q.is_empty() {
        return false;
    }
    let name = dmpicker_search::normalize(name);
    let initials = || name.chars().map(|c| dmpicker_search::hangul::chosung_of(c).unwrap_or(c)).collect::<String>();
    name.contains(q) || (q.chars().all(dmpicker_search::hangul::is_compat_consonant) && initials().contains(q))
}

fn inside(r: &D2D_RECT_F, x: f32, y: f32) -> bool {
    x >= r.left && x <= r.right && y >= r.top && y <= r.bottom
}

/// 세그먼트 컨트롤 `r`의 `n`칸 중 `x`에 있는 칸
pub(crate) fn segment_at(r: &D2D_RECT_F, x: f32, n: usize) -> usize {
    (((x - r.left) / (r.right - r.left)) * n as f32).clamp(0.0, (n - 1) as f32) as usize
}

pub(crate) fn window_top(anchor: &RECT, scale: f32) -> i32 {
    anchor.top + ((anchor.bottom - anchor.top) as f32 * 0.28) as i32 - (lay::MARGIN * scale).round() as i32
}

pub(crate) fn head_button_width(text_w: f32, scale: f32) -> f32 {
    (text_w + (28.0 * scale).round()).round()
}

pub(crate) fn head_button_rect(top: f32, right: f32, width: f32, scale: f32) -> D2D_RECT_F {
    let cy = top + (lay::PAD * scale).round() + (lay::ROW_H * scale).round() / 2.0;
    let half = (lay::BUTTON_H * 0.5 * scale).round();
    rect(right - width, cy - half, right, cy + half)
}

pub(crate) fn sheet_tabs_rect(panel: D2D_RECT_F, scale: f32) -> D2D_RECT_F {
    let pad = (lay::PAD * scale).round();
    let top = panel.top + ((lay::EXCLUDE_TOP - lay::TAB_H) * scale).round();
    rect(panel.left + pad, top, panel.right - pad, panel.top + (lay::EXCLUDE_TOP * scale).round())
}

impl Popup {
    pub fn new(hwnd: HWND, catalog: Catalog) -> Self {
        let now = Instant::now();
        Self {
            hwnd,
            gfx: None,
            scale: 1.0,
            visible: false,
            closing: false,
            catalog,
            owned: None,
            stale: false,
            data_notice: None,
            version_notice: None,
            install: Install::Unknown,
            schema_seen: false,
            status_line: None,
            card_now: None,
            hotkey: Hotkey::DEFAULT,
            hotkey_wait: None,
            hotkey_note: None,
            mode_choice: Mode::B4,
            find_rev: 0,
            diff_choice: Diff::NM,
            library: Library::default(),
            playlist: None,
            playlist_request: None,
            keep_query: true,
            show_dlc: false,
            glass: true,
            auto_record: false,
            auto_member: None,
            auto_kinds: [true; crate::auto_record::Kind::ALL.len()],
            auto_hard_max: true,
            glass_ok: sys::glass_supported(),
            glass_paused: None,
            glass_failed: false,
            kept_row: None,
            edit: Editor::default(),
            preedit: String::new(),
            high_surrogate: None,
            results: Vec::new(),
            result_query: String::new(),
            filter_empty: false,
            record_filter: record_filter::Options::default(),
            records: varchive::Cache::default(),
            account_path: None,
            account_no: None,
            music_count: 0,
            music_uploaded_at: 0,
            music_tabs: 0,
            menu_folded: false,
            broadcast: false,
            animate: true,
            random_toast: true,
            low_toast: false,
            close_to_tray: true,
            screenshots: false,
            hide_names: false,
            hidden_names: [true; 2],
            ban_pick: false,
            played: false,
            filter_sheet: record_filter::FilterInput::default(),
            filter_dirty: false,
            link_rejected: None,
            filter_connected: false,
            bpm_rows: false,
            history_tab: HistoryTab::Recent,
            history: Vec::new(),
            history_entries: Vec::new(),
            history_query: String::new(),
            presets: Vec::new(),
            preset_current: None,
            preset_fold: None,
            row_panel_speed: None,
            preset_edit: None,
            list_edit: None,
            sel_of: Sheet::Results,
            rng: Rng::new(),
            rolls: Rolls::default(),
            rolls_path: None,
            rolls_pending: None,
            searched: String::new(),
            seen: String::new(),
            ended: None,
            selected: 0,
            scroll: 0,
            wheel_acc: 0,
            view: View::Results,
            pressed_in: (View::Results, false),
            sheet: Sheet::Results,
            kb_focus: None,
            settings_room: f32::INFINITY,
            settings_scroll_s: Scroll::new(),
            settings_scrolling: false,
            toggle_down: None,
            clear: ClearButton::new(),
            row_down: None,
            reorder: None,
            exclude_rows: Vec::new(),
            exclude_tab: ExcludeTab::Dlc,
            exclude_filtered: false,
            exclude_focus: None,
            exclude_down: None,
            space_held: false,
            exclude_scroll_s: Scroll::new(),
            keyword_edit: None,
            roll_edit: None,
            hover: Hit::None,
            open_s: OPEN_SPRING,
            beads: Beads::new(),
            cond_shown: Presence::new(1.0),
            cond_text: String::new(),
            lead_swap: IconSwap::new(Icon::Search),
            sort_arrow: SortArrows::new(record_filter::Sort::Title as usize, Icon::SortUp),
            live: std::cell::RefCell::new(Live::new()),
            frame_no: 0,
            filter_keyed: false,
            panel_h: Spring::new(0.0, PANEL_SPRING.0, PANEL_SPRING.1),
            unfolding: false,
            shown: Tween::new(0.0),
            close: Tween::new(0.0),
            sel_y: SEL_SPRING,
            scroll_s: Scroll::new(),
            seg: [SegThumb::new(); 9],
            sheet_swap: Crossfade::new(),
            exclude_hl: None,
            list_swap: Crossfade::new(),
            star: None,
            toggles: Toggle::ALL.map(|_| ToggleMotion::new()),
            tips: [Tween::new(0.0); Toggle::ALL.len()],
            tips_below: [false; Toggle::ALL.len()],
            glass_fade: Tween::new(0.0),
            in_zone: false,
            tracking: false,
            shown_at: now,
            last: now,
            moving: false,
            rested: true,
            caret_t0: now,
            text_scroll: 0.0,
            text_return: None,
            dragging: false,
            last_mouse: None,
            jackets: HashMap::new(),
            badges: None,
            fonts: None,
            fx: None,
            beams: None,
        }
    }

    /// 닫힌 동안 새 목록으로 교체, 인덱스로 남긴 선택은 곡 id로 다시 찾음
    /// 고를 수 있는 곡 (`owned`)은 비우고 다음 열기 (`show`)에서 새로 받음
    pub fn replace_catalog(&mut self, next: Catalog) -> std::result::Result<(), Box<Catalog>> {
        if self.visible {
            return Err(Box::new(next));
        }
        self.restore_queries();
        let remap = |row| match row {
            Row::Song(i) => self.catalog.songs.get(i).and_then(|s| next.pick(s.id, None)).map(Row::Song),
            Row::Chart(i, mode, diff) => {
                let i = self.catalog.songs.get(i).and_then(|s| next.pick(s.id, None))?;
                next.songs.get(i)?.level(mode, diff).map(|_| Row::Chart(i, mode, diff))
            }
            Row::Random | Row::Unavailable(_) => Some(row),
            Row::Playlist(_) | Row::PresetSave | Row::Preset(_) | Row::PresetEmpty => None,
        };
        let kept_row = self.kept_row.and_then(|(row, scroll)| remap(row).map(|row| (row, scroll)));
        let restore = self.playlist.as_ref().and_then(|p| p.restore).and_then(|(row, scroll)| remap(row).map(|row| (row, scroll)));
        self.swap_catalog(next, None);
        self.kept_row = kept_row;
        if let Some(p) = &mut self.playlist {
            p.restore = restore;
        }
        self.view = View::Results;
        self.sheet = Sheet::Results;
        self.sel_of = Sheet::Results;
        self.fill_history();
        let query = self.query();
        self.results = if query.trim().is_empty() {
            Vec::new()
        } else if let Some(id) = playlist::id(&query) {
            self.playlist.as_ref().filter(|p| p.id == id).and_then(|p| p.data.as_ref())
                .map(|data| self.playlist_rows(data)).unwrap_or_default()
        } else {
            self.playlist = None;
            self.playlist_request = None;
            self.main_results(&query)
        };
        self.bpm_rows = self.catalog.parse_filter(&query).is_some_and(|f| f.bpm.is_some());
        self.searched.clear();
        self.reset_rows();
        self.panel_h.snap(0.0);
        self.shown.snap(0.0);
        self.sheet_swap.reset();
        self.list_swap.reset();
        self.hover = Hit::None;
        Ok(())
    }

    /// 받아 둔 곡 데이터가 없던 첫 받기, 열려 있어도 바로 새 목록으로 바꾸고 치던 검색어로 다시 찾음
    /// 빈 목록이라 옮길 선택·재킷이 없음, `owned`는 새 제목으로 다시 계산한 이번 열기의 고를 수 있는 곡
    pub fn fill_catalog(&mut self, next: Catalog, owned: Option<HashSet<u32>>) {
        self.restore_roll_query();
        self.swap_catalog(next, owned);
        self.kept_row = None;
        // 히스토리·검색 제외 시트 뒤에 숨은 원래 검색도 돌아갈 때 새 목록으로 다시 찾음
        if let Some(saved) = &mut self.list_edit {
            saved.searched.clear();
        }
        self.fill_history();
        self.searched.clear();
        if self.view == View::Exclude {
            self.fill_exclude();
        } else {
            self.search_now();
        }
        self.retarget_panel();
    }

    /// 곡 목록을 바꿈, 뽑은 기록은 곡 번호가 바뀌어도 새 목록에서 곡 id로 다시 찾음
    /// 빈 목록으로는 사라진 곡을 알 수 없어 기록 정리를 미룸
    fn swap_catalog(&mut self, mut next: Catalog, owned: Option<HashSet<u32>>) {
        let rolls = self.rolls_pending.take().unwrap_or_else(|| self.rolls.json(|row| self.roll_key(row)));
        next.inherit(&mut self.catalog);
        self.catalog = next;
        self.owned = owned;
        // 같은 곡의 재킷이 달라졌을 수 있음
        self.jackets.clear();
        if self.catalog.songs.is_empty() {
            self.rolls_pending = Some(rolls);
            self.rolls = Rolls::default();
            return;
        }
        self.rolls = Rolls::from_json(&rolls, |item| self.roll_row(item));
        let ids: HashSet<_> = self.catalog.songs.iter().map(|song| song.id).collect();
        self.library.recent.retain(|entry| match entry {
            Recent::Song(id) => ids.contains(id),
            Recent::Playlist { .. } => true,
        });
    }

    /// 업데이트 상태, 다시 그려야 하면 true
    /// 받아 둔 곡 데이터가 없을 때의 안내, 새 버전 안내 설명, 설정 머리 줄
    pub fn set_updates(&mut self, data: Option<DataNotice>, version: Option<(String, bool)>, status: Option<(String, bool)>, install: Install) -> bool {
        if (data, &version, &status, install) == (self.data_notice, &self.version_notice, &self.status_line, self.install) {
            return false;
        }
        self.data_notice = data;
        self.version_notice = version;
        self.install = install;
        self.status_line = status;
        if self.visible {
            self.retarget_panel();
            self.snap_card();
            if self.sheet == Sheet::Card {
                self.rehover();
            }
        }
        true
    }

    /// 지난번 꺼낸 뒤 형식 안내 카드를 그렸는지
    pub fn take_schema_seen(&mut self) -> bool {
        std::mem::take(&mut self.schema_seen)
    }

    pub fn has_recognition(&self) -> bool {
        self.owned.is_some()
    }

    fn px(&self, v: f32) -> f32 {
        (v * self.scale).round()
    }

    fn win_size(&self) -> (i32, i32) {
        let w = lay::MARGIN * 2.0 + lay::W;
        let h = lay::MARGIN * 2.0 + lay::BAR_H + lay::GAP + lay::PANEL_MAX.max(lay::SETTINGS_H);
        (self.px(w) as i32, self.px(h) as i32)
    }

    /// 열려 있고 입력을 받는 중 (닫기 애니메이션 중엔 false)
    pub fn is_open(&self) -> bool {
        self.visible && !self.closing
    }

    /// 이름표에 그릴 닉네임, 연결 전이면 빈 글
    pub(crate) fn member_label(&self) -> &str {
        self.records.member_name().map_or("", |name| name.shown(self.broadcast))
    }

    /// 검색어: 입력한 글의 캐럿 자리에 조합 중인 글자를 끼움
    fn query(&self) -> String {
        with_preedit(&self.edit, &self.preedit)
    }

    /// 지난 프레임까지 움직였으면 한 장 더 그림, 안 그러면 쉰 시간이 다음 움직임의 첫 걸음에 들어감
    pub fn animating(&self) -> bool {
        self.visible && (self.moving || self.beads.waiting() || self.in_motion())
    }

    /// 버튼이 나오거나 들어갈 때를 기다리기만 함, 지난 프레임이 그대로라 안 그려도 됨
    pub fn idling(&self) -> bool {
        !self.moving && self.beads.waiting() && !self.beads.due(Instant::now()) && !self.in_motion()
    }

    fn in_motion(&self) -> bool {
        self.visible
            && (!self.open_s.settled()
                || self.shown_at.elapsed().as_secs_f32() < OPEN_FADE
                || self.beads.gliding()
                || self.sort_arrow.moving()
                || self.cond_shown.moving()
                || self.lead_swap.moving()
                || !self.panel_h.settled_to(PANEL_REST)
                || !self.shown.done()
                || (self.shown.target() <= 0.0 && self.panel_h.value != 0.0) // 다 사라진 뒤 높이 정리 (`render`)
                || self.closing
                || !self.sel_y.settled()
                || self.scroll_s.moving()
                || self.seg.iter().any(|t| !t.settled())
                || self.sheet_swap.animating()
                || self.exclude_hl.is_some_and(|s| !s.settled_to(PANEL_REST))
                || self.list_swap.animating()
                || self.star.as_ref().is_some_and(|m| !m.done(m.elapsed()))
                || self.toggles.iter().any(|t| !t.done())
                || self.clear.moving()
                || self.tips.iter().any(|t| !t.done())
                || !self.glass_fade.done()
                || self.exclude_scroll_s.moving()
                || self.settings_scroll_s.moving()
                || self.settings_scrolling
                || self.exclude_rows.iter().any(|r| r.removal.is_some() || !r.motion.done())
                || self.preset_fold.is_some()
                || self.reorder.as_ref().is_some_and(reorder::Reorder::moving)
                || self.live.borrow_mut().all().any(|t| t.moving(self.frame_no)))
    }

    /// 결과 대신 보여 주는 안내 카드
    /// 곡 데이터가 없거나 첫 인식 전이면 검색어가 있어도 보임, 나머지는 검색어가 비었을 때만
    /// 곡 데이터, 첫 인식 전, 목록이 다름, 새 버전 순
    fn card(&self) -> Option<Card> {
        if self.view != View::Results {
            return None;
        }
        match self.data_notice {
            Some(DataNotice::Loading) => return Some(Card::Loading),
            Some(DataNotice::Failed) => return Some(Card::Failed),
            Some(DataNotice::Outdated) => return Some(Card::Outdated),
            None => {}
        }
        // 인식한 목록이 없으면 찾아도 갈 수 없어서 검색어가 있어도 인식부터
        if self.owned.is_none() {
            Some(Card::Scan)
        } else if !self.searched.trim().is_empty() {
            None
        } else if self.stale {
            Some(Card::Stale)
        } else {
            self.version_notice.as_ref().map(|_| Card::Update)
        }
    }

    /// 카드의 (제목, 설명, 버튼), 버튼이 없으면 글만
    fn card_text(&self, card: Card) -> (&'static str, &str, Option<&'static str>) {
        match card {
            Card::Loading => DataNotice::Loading.text(self.install),
            Card::Failed => DataNotice::Failed.text(self.install),
            Card::Outdated => DataNotice::Outdated.text(self.install),
            Card::Scan => (SCAN_REQUIRED, crate::driver::READ_NOTE, Some(START_SCAN)),
            Card::Stale => (LIST_MISMATCH, "계정이나 DLC가 바뀌었다면 다시 읽어 주세요", Some(RESCAN)),
            Card::Update => self.install.card("업데이트 가능", self.version_notice.as_ref().map(|(text, _)| text.as_str()).unwrap_or_default()),
        }
    }

    fn card_enabled(&self, card: Card) -> bool {
        match card {
            Card::Loading => false,
            Card::Outdated | Card::Update => self.install.enabled(),
            _ => true,
        }
    }

    /// 카드 버튼을 누르거나 Enter
    fn card_action(&self) -> Action {
        match self.card() {
            Some(Card::Scan | Card::Stale) => Action::Scan,
            Some(Card::Failed) => Action::Retry,
            Some(Card::Outdated | Card::Update) if self.install.enabled() => Action::Update,
            _ => Action::None,
        }
    }

    /// 형식 안내 카드가 이번 프레임에 보이는지, 기록은 `presented`에서
    fn schema_card_visible(&self) -> bool {
        self.version_notice.as_ref().is_some_and(|(_, schema)| *schema)
            && self.sheet == Sheet::Card
            && self.card_now == Some(Card::Update)
            && self.sheet_geom().alpha > 0.0
            && self.panel_h.value > 0.0
            && alpha_step(self.sheet_swap.shown.value()) > 0.0
    }

    // ---------------------------------------------------------------- 열기 / 닫기

    fn glass_now(&self) -> bool {
        self.glass_ok && self.glass && self.glass_paused.is_none()
    }

    /// 유리 효과를 쉴 때인지 다시 봄, 설정을 보여 주는 창을 열 때
    pub(crate) fn check_glass(&mut self) {
        self.glass_paused = sys::glass_paused();
    }

    /// 설정을 못 쓰는 동안 저장값은 그대로 두고 설명만 바꿈
    fn toggle_unavailable(&self, toggle: Toggle) -> Option<&'static str> {
        match toggle {
            Toggle::KeepQuery | Toggle::ShowDlc => return None,
            Toggle::AutoRecord => return (!self.records.matches_account(self.account_no)).then_some(crate::auto_record::NEEDS_LINK),
            Toggle::Glass => {}
        }
        if !self.glass_ok {
            return Some("Windows 11에서 사용 가능");
        }
        match self.glass_paused {
            Some(sys::GlassPause::Transparency) => Some("Windows 투명 효과를 켜면 사용 가능"),
            Some(sys::GlassPause::Power) => Some("절전 모드를 끄면 사용 가능"),
            Some(sys::GlassPause::Unavailable) => Some("지금은 사용할 수 없음"),
            None if self.glass_failed => Some("지금은 사용할 수 없음"),
            None => None,
        }
    }

    pub fn sync_auto_record(&mut self) {
        let toggle = Toggle::AutoRecord;
        if self.toggle_unavailable(toggle).is_some() {
            if self.kb_focus == Some(FOCUS_AUTO_RECORD) {
                self.kb_focus = None;
            }
            if self.toggle_down == Some(toggle) {
                self.release_toggle();
            }
        }
        let on = self.toggle_value(toggle);
        let motion = &mut self.toggles[toggle as usize];
        if motion.tint.target() != on as u8 as f32 {
            motion.snap(on);
        }
        if self.view == View::Settings {
            self.rehover();
        }
    }

    /// 멈춘 스프링은 목표 값 그대로, 판 가장자리가 정수 px에 와야 1 px 테두리가 한 줄로 선명함
    /// 움직이는 동안엔 안 맞춤, 맞추면 1 px씩 계단처럼 튐
    /// 버튼 배율·늘어남도 멈추면 정확히 1배·0이라 쉬는 버튼은 정확한 원
    fn rest_on_pixels(&mut self) {
        self.open_s.land();
        self.sel_y.land();
        self.panel_h.land_in(PANEL_REST);
        self.beads.rest();
    }

    /// 판 뒤 흐림이 보이는 정도 (0..1), 흐림 층을 못 만들었으면 0
    fn glass_mix(&self) -> f32 {
        glass_level(self.gfx.as_ref(), &self.glass_fade)
    }

    /// (숨긴) 창을 게임 위에 크기 맞춰 놓고 그 모니터용 그리기 리소스를 만듦
    /// 못 만들면 false
    fn prepare(&mut self) -> bool {
        let (anchor, scale) = crate::toast::anchor();
        if (scale - self.scale).abs() > 0.01 || self.gfx.as_ref().is_none_or(Gfx::lost) {
            self.scale = scale;
            self.drop_gfx();
        }
        let (w, h) = self.win_size();
        let cx = (anchor.left + anchor.right) / 2;
        let x = cx - w / 2;
        let y = window_top(&anchor, self.scale);
        self.settings_room = (anchor.bottom - y) as f32 - self.panel_top() - self.px(lay::INSET);

        unsafe {
            let _ = SetWindowPos(self.hwnd, Some(HWND_TOPMOST), x, y, w, h, SWP_NOACTIVATE);
        }
        if self.gfx.is_none() {
            match Gfx::new(self.hwnd, w as u32, h as u32, gfx::MAX_FPS, Some((0, self.glass_ok))) {
                Ok(g) => self.gfx = Some(g),
                Err(e) => {
                    eprintln!("gfx init failed: {e:?}");
                    return false;
                }
            }
            if let Err(e) = self.init_resources() {
                eprintln!("init_resources failed: {e:?}");
                self.drop_gfx();
                return false;
            }
        }
        true
    }

    /// 그리기 리소스를 다 버림, 다음 `prepare`에서 새로 만듦
    fn drop_gfx(&mut self) {
        self.beams = None;
        self.gfx = None;
        self.fonts = None;
        self.fx = None;
        self.beads.drop_path();
        self.live.get_mut().all().for_each(LiveText::unbind);
        self.jackets.clear();
        self.badges = None;
        self.sheet_swap.reset();
        self.list_swap.reset();
    }

    /// 그리기 리소스를 시작할 때 미리 만들어 첫 열기가 기다리지 않게 함
    pub fn warm_up(&mut self) {
        self.prepare();
    }

    /// 검색창을 띄움, `owned`는 보이는 목록에서 고를 수 있는 곡 (첫 인식 전엔 None)
    /// `stale`이면 곡 이동 중 화면이 저장된 목록과 달랐음
    pub fn show(&mut self, owned: Option<HashSet<u32>>, stale: bool) {
        self.check_glass();
        self.restore_queries();
        if !self.prepare() {
            return;
        }
        self.glass_failed = self.gfx.as_ref().is_some_and(|g| !g.has_glass());
        if let Some(g) = &self.gfx {
            g.retune(self.hwnd); // 게임이 (그래서 우리도) 다른 모니터로 옮겼을 수 있음
        }
        self.owned = owned;
        self.stale = stale;
        self.version_notice = None; // 이번 열기의 안내는 앱이 연 뒤 정함 (`set_updates`)

        self.dragging = false;
        self.kb_focus = None;
        self.hover = Hit::None;
        self.closing = false;
        self.close.snap(0.0);
        self.open_s = OPEN_SPRING;
        self.open_s.target = 1.0;
        self.open_s.velocity = OPEN_KICK;
        self.shown_at = Instant::now();
        self.beads.reset();
        self.filter_keyed = false;
        self.panel_h.snap(0.0);
        // 닫기 전 접히던 줄의 판 빠르기가 새로 여는 판에 더해지지 않게
        self.row_panel_speed = None;
        self.shown.snap(0.0);
        self.reset_query();
        self.retarget_panel();
        self.snap_card();
        self.snap_segments();
        self.snap_filter_motion();
        self.snap_bar_swaps();
        self.toggle_down = None;
        self.clear = ClearButton::new();
        for toggle in Toggle::ALL {
            self.toggles[toggle as usize].snap(self.toggle_value(toggle));
        }
        self.glass_fade.snap(self.glass_now() as u8 as f32);
        self.in_zone = false;
        self.tracking = false;
        self.last_mouse = None;
        self.visible = true;
        self.last = Instant::now();
        self.caret_t0 = Instant::now();
        if let Err(e) = self.render() {
            eprintln!("render error (show): {e:?}");
        }
        if !self.visible {
            return; // 그리다 장치가 사라져 숨김 (`render`), 안 보이는 창이 포커스를 가져가지 않게
        }
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_SHOW);
            let _ = SetForegroundWindow(self.hwnd);
            let _ = SetFocus(Some(self.hwnd));
            SetTimer(Some(self.hwnd), TIMER_CARET, CARET_BLINK_MS, None);
        }
        if let Some(b) = &self.beams {
            b.bar.play();
        }
    }

    /// 다 사라진 빛의 움직임을 멈춤 (주기 타이머에서 부름)
    pub fn settle(&self) {
        if let Some(b) = &self.beams {
            b.bar.settle();
            b.random.settle();
        }
    }

    /// 애니메이션 없이 바로 숨김, 트레이 메뉴처럼 메시지 루프가 잠깐 멈출 때
    pub fn hide_now(&mut self) {
        self.hide();
        if self.visible {
            self.finish_hide();
        }
    }

    /// 닫기 애니메이션 시작: 바·버튼들·패널이 한 덩어리로 조금 줄며 그 자리에서 흐려짐
    /// 보이던 걸 그대로 보여주고 (커서 없음) 끝나면 `finish_hide` 실행
    pub fn hide(&mut self) {
        if !self.visible || self.closing {
            return;
        }
        self.save_memo();
        if self.view == View::Filter {
            self.finish_filter_input();
        }
        // 검색이 아직 새 글을 따라잡지 못했으면 지난 결과의 선택은 안 남김
        self.kept_row = if self.keep_query && self.view == View::Results && self.listing() && self.query() == self.searched {
            self.results.get(self.selected).copied().map(|row| (row, self.scroll))
        } else {
            None
        };
        self.closing = true;
        self.end_hotkey_wait();
        self.end_drag();
        self.cancel_row();
        self.release_scroll();
        self.release_toggle();
        self.beads.release();
        self.notify_composition(CPS_CANCEL); // 조합 중이던 글자는 숨겨질 때까지 그려 둠
        unsafe {
            let _ = KillTimer(Some(self.hwnd), TIMER_CARET);
            let _ = KillTimer(Some(self.hwnd), TIMER_FOCUS);
            let _ = KillTimer(Some(self.hwnd), TIMER_SEARCH);
        }
        self.beads.hover_since = None;
        self.beads.leave_since = None;
        self.close.go(1.0, CLOSE_SECS, Ease::DECEL);
        if self.gfx.is_none() {
            self.finish_hide();
        }
    }

    fn finish_hide(&mut self) {
        self.closing = false;
        self.visible = false;
        self.reorder = None;
        // 못 읽은 재킷은 다음에 열 때 다시 읽음
        self.jackets.retain(|_, jacket| jacket.is_some());
        if let Some(b) = &self.beams {
            b.bar.stop();
            b.random.stop();
        }
        self.restore_queries();
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_HIDE);
        }
    }

    // ---------------------------------------------------------------- 리소스

    fn init_resources(&mut self) -> Result<()> {
        let g = self.gfx.as_ref().unwrap();
        let s = self.scale;
        self.fonts = Some(Fonts::new(g, s)?);

        // 테두리 선 = 모양 - 물리 1 px 깎은 모양
        let erode = g.effect(&CLSID_D2D1Morphology)?;
        gfx::set_u32(&erode, D2D1_MORPHOLOGY_PROP_MODE.0 as u32, D2D1_MORPHOLOGY_MODE_ERODE.0 as u32)?;
        gfx::set_u32(&erode, D2D1_MORPHOLOGY_PROP_WIDTH.0 as u32, 3)?;
        gfx::set_u32(&erode, D2D1_MORPHOLOGY_PROP_HEIGHT.0 as u32, 3)?;
        let ring = g.effect(&CLSID_D2D1Composite)?;
        gfx::set_u32(&ring, D2D1_COMPOSITE_PROP_MODE.0 as u32, D2D1_COMPOSITE_MODE_DESTINATION_OUT.0 as u32)?;
        gfx::set_input_effect(&ring, 1, &erode)?;
        let rim_light = g.effect(&CLSID_D2D1AlphaMask)?;
        gfx::set_input_effect(&rim_light, 1, &ring)?;

        self.fx = Some(Effects { plate_fx: gfx::PlateFx::new(g, s)?, erode, ring, rim_light });

        // 빛을 못 만들면 빛 없이 그대로
        let beams = g.scene().map(|sc| -> Result<Beams> {
            let px = |v: f32| v * s;
            Ok(Beams {
                bar: BarBeams::new(sc, s)?,
                random: Beam::new(sc, Kind::Line, px(lay::W - 2.0 * lay::PAD), px(lay::ROW_H), px(lay::PANEL_R - lay::PAD), s)?,
            })
        });
        self.beams = beams.and_then(|b| b.inspect_err(|e| eprintln!("beams: {e:?}")).ok());
        Ok(())
    }

    fn jacket(&mut self, id: u32) -> Option<ID2D1Bitmap1> {
        if let Some(b) = self.jackets.get(&id) {
            return b.clone();
        }
        let bmp = self.gfx.as_ref().and_then(|g| load_jacket(g, &self.catalog.jacket_dir, id));
        self.jackets.insert(id, bmp.clone());
        bmp
    }

    /// 재킷 파일 폴더, 성과 등록 창이 자기 그래픽 장치로 따로 읽음
    pub(crate) fn jacket_dir(&self) -> &std::path::Path {
        &self.catalog.jacket_dir
    }

    /// 배율마다 한 번만 만듦
    fn badge_bitmaps(&mut self) -> Option<Badges> {
        if let Some(b) = &self.badges {
            return b.clone();
        }
        let made = self.gfx.as_ref().and_then(|g| badge_bitmaps(g, lay::BADGE, self.scale));
        self.badges = Some(made.clone());
        made
    }

    // ---------------------------------------------------------------- 위치 계산

    fn bar_rect(&self) -> D2D_RECT_F {
        let m = self.px(lay::MARGIN);
        let w = self.px(lay::W) - self.beads.bar_cut(self.scale);
        let h = self.px(lay::BAR_H);
        gfx::scaled(rect(m, m, m + w, m + h), open_scale(self.open_s.value))
    }

    fn panel_top(&self) -> f32 {
        self.px(lay::MARGIN + lay::BAR_H + lay::GAP)
    }

    /// 그릴 시트: 바 아래 제자리에서 지금 높이까지, 나타나고 사라질 땐 시트와 내용이 같이 흐려짐
    /// 불투명도는 1/64 단위 (`alpha_step`)
    fn sheet_geom(&self) -> SheetGeom {
        let top = self.panel_top();
        SheetGeom { rect: rect(self.px(lay::MARGIN), top, self.px(lay::MARGIN + lay::W), top + self.panel_h.value.max(0.0)), alpha: alpha_step(self.shown.value()) }
    }

    /// 보여 줄 게 있으면 그 높이로 나타나고 (다 사라져 있었으면 높이 0에서 펼쳐짐) 시트 내용을 바꿈
    /// 없으면 내용을 그대로 둔 채 접히며 사라짐, 다 사라지면 높이 0 (`render`)
    /// 나타나다 사라지거나 그 반대로 바뀌어도 지금 불투명도·높이·속도에서 이어짐
    /// 보기나 카드가 바뀌면 반 넘게 보이던 시트는 겹쳐 바꾸고 (`Crossfade`) 반도 안 보였으면 한 프레임에 바꿈, 높이는 같이 움직임
    fn retarget_panel(&mut self) {
        let to = self.panel_target();
        if to <= 0.0 {
            self.shown.go(0.0, SHEET_OUT_SECS, Ease::DECEL);
            self.panel_h.target = 0.0;
            self.unfolding = false;
            return;
        }
        // 사라지던 중이든 다 사라졌든 다시 나타나면 다 펼 때까지 아래 빈 곳도 판 자리, 0에서 펴는 건 다 사라졌을 때만
        if self.shown.target() <= 0.0 {
            self.unfolding = true;
            if self.shown.done() {
                self.panel_h.snap(0.0);
            }
        } else if self.panel_h.settled_to(PANEL_REST) {
            self.unfolding = false; // 다 편 뒤엔 보기를 바꿔 커져도 그려진 데까지만
        }
        self.panel_h.target = to;
        self.shown.go(1.0, SHEET_IN_SECS, Ease::DECEL);
        let sheet = self.sheet_now();
        if matches!(sheet, Sheet::Results | Sheet::History | Sheet::Rolls) && sheet != self.sel_of {
            self.sel_of = sheet;
            self.reset_rows();
        }
        let card = if sheet == Sheet::Card { self.card() } else { self.card_now };
        if sheet != self.sheet || card != self.card_now {
            if self.sheet_geom().alpha >= 0.5 {
                self.sheet_swap.swap();
            } else {
                self.sheet_swap.reset();
            }
            // 탭을 바꾸며 섞이던 줄 목록은 옛 시트 그림에 같이 들어 있음
            self.list_swap.reset();
        }
        self.card_now = card;
        self.sheet = sheet;
    }

    /// 안내 카드는 창과 같이 한 번에 뜸, 열면서 아래로 펼쳐지지 않음
    /// 앱이 연 뒤에 정하는 안내 (`set_updates`)도 창이 막 나타나는 동안 오면 같음
    fn snap_card(&mut self) {
        if self.sheet_now() == Sheet::Card && self.shown_at.elapsed().as_secs_f32() < OPEN_FADE {
            self.panel_h.snap(self.panel_h.target);
            self.unfolding = false;
        }
    }

    /// 지금 보기가 시트에 그릴 내용
    fn sheet_now(&self) -> Sheet {
        match self.view {
            View::Rolls => Sheet::Rolls,
            View::Settings => Sheet::Settings,
            View::Filter => Sheet::Filter,
            View::Exclude => Sheet::Exclude,
            View::History => Sheet::History,
            View::Keywords => Sheet::Keywords,
            View::Preset => Sheet::Preset,
            View::Results if self.card().is_some() => Sheet::Card,
            View::Results => Sheet::Results,
        }
    }

    /// 시트 `s`의 줄
    fn rows_of(&self, s: Sheet) -> &[Row] {
        match s {
            Sheet::Rolls => self.roll_rows(),
            Sheet::History => &self.history,
            Sheet::Keywords | Sheet::Preset | Sheet::Filter => &[],
            _ => &self.results,
        }
    }

    /// 지금 보기의 줄, 키·마우스·높이 계산용 (그리기는 `sheet`의 줄)
    fn rows(&self) -> &[Row] {
        self.rows_of(self.sheet_now())
    }

    /// 채보 글 자리, 글은 `4B`처럼 짧아도 오른쪽 끝(16 정렬선)에 맞춤
    fn cond_rect(&self) -> D2D_RECT_F {
        let bar = self.bar_rect();
        let cy = (bar.top + bar.bottom) / 2.0;
        let right = bar.right - self.px(lay::INSET);
        rect(right - self.px(lay::COND_W - lay::PAD), cy - self.px(15.0), right, cy + self.px(15.0))
    }

    /// 바에 채보 "4B · HD"가 보임, 키워드·프리셋 이름 입력 중·뽑은 기록과 결과 화면의 플레이리스트 주소엔 안 보임
    /// 주소는 검색을 기다리지 않고 지금 글로 봄, 붙여 넣는 순간 입력 칸도 같이 넓어져 글이 나중에 안 튐
    /// 모드를 적은 검색어는 같은 정보가 두 번 보이지 않게 채보 칸을 숨김
    fn shows_cond(&self) -> bool {
        match self.view {
            View::Keywords | View::Rolls | View::Preset => false,
            View::Results if playlist::id(self.edit.text()).is_some() => false,
            View::Results | View::History | View::Filter | View::Settings => !self.cond_label().is_empty(),
            View::Exclude => true,
        }
    }

    /// 입력 칸 오른쪽 끝, 채보가 안 보이면 그 자리까지 써서 채보 글 끝과 같은 16 정렬선
    /// 채보 칸이 나타나고 사라지는 동안엔 그만큼만 움직임, 한 번에 넓히면 사라지는 채보 글과 입력 글이 겹침
    fn text_right(&self) -> f32 {
        let (cond, end) = (self.cond_rect().left - self.px(8.0), self.bar_rect().right - self.px(16.0));
        end + (cond - end) * self.cond_shown.value().clamp(0.0, 1.0)
    }

    fn text_origin(&self) -> (f32, f32) {
        let b = self.bar_rect();
        (b.left + self.px(lay::TEXT_X), b.top)
    }

    pub(crate) fn library(&self) -> &Library {
        &self.library
    }

    pub(crate) fn library_mut(&mut self) -> &mut Library {
        &mut self.library
    }

    /// 곡의 키워드를 고쳐 저장, 못 하면 이유
    pub(crate) fn change_keywords(&mut self, song: u32, change: impl FnOnce(&mut Vec<String>)) -> std::result::Result<(), &'static str> {
        // 곡 화면을 연 채 그 곡이 없는 데이터로 바뀔 수 있음, 된 것으로 치면 친 글이 사라짐
        let Some(i) = self.catalog.songs.iter().position(|s| s.id == song) else { return Err(crate::keywords::SAVE_FAILED) };
        let mut words = self.catalog.songs[i].user_keys.clone();
        change(&mut words);
        self.find_rev += 1;
        self.catalog.save_keywords(i, words)
    }

    /// 동명곡 구분에는 검색에서 숨긴 곡도 필요함
    pub(crate) fn songs(&self) -> &[Song] {
        &self.catalog.songs
    }

    pub(crate) fn song(&self, id: u32) -> Option<&Song> {
        self.songs().iter().find(|s| s.id == id)
    }

    pub(crate) fn dlc_name<'a>(&'a self, song: &'a Song) -> &'a str {
        self.catalog.dlc_name(song)
    }

    /// 지금 스크롤한 자리, 그리기·판정이 같이 씀
    fn settings_layout(&self) -> SettingsLayout {
        self.settings_layout_at(self.panel_top() - self.settings_scroll_s.drawn())
    }

    fn settings_layout_at(&self, top: f32) -> SettingsLayout {
        let (l, r) = (self.px(lay::MARGIN + lay::INSET), self.px(lay::MARGIN + lay::W - lay::INSET));
        let y = |v: f32| top + self.px(v);
        // 제목은 다른 시트 첫 줄의 곡 제목 자리 (위 8 띠 안 6.67), 검색 제외로 겹쳐 바꿀 때 "검색" 글자가 그대로
        // 그 아래는 글자 기준 한 리듬 (글자는 텍스트 박스보다 ~2 아래): 라벨에서 컨트롤까지 8,
        // 컨트롤에서 다음 라벨까지 16, 묶음 사이 24 (구분선 없이 따로 묶음), 맨 아래 버튼 아래는 오른쪽 여백과 같은 16
        SettingsLayout {
            title: y(lay::PAD + lay::TITLE_Y),
            labels: [y(52.0), y(118.0)],
            mode: rect(l, y(72.0), r, y(104.0)),
            diff: rect(l, y(138.0), r, y(170.0)),
            list_title: y(192.0),
            rescan: rect(r - self.px(lay::BUTTON_W), y(194.0), r, y(224.0)), // 두 줄 묶음의 가운데
            exclude: rect(r - self.px(lay::BUTTON_W * 2.0 + 8.0), y(194.0), r - self.px(lay::BUTTON_W + 8.0), y(224.0)),
            list_note: y(212.0),
            // 단축키도 따로 묶음 (목록에서 24), 버튼은 글 좌우로 14, 다시 인식 버튼보다 좁진 않게
            hotkey_title: y(246.0),
            hotkey: rect(r - head_button_width(self.measure(&self.hotkey_text(), |f| &f.item), self.scale).max(self.px(lay::BUTTON_W)), y(248.0), r, y(278.0)),
            hotkey_note: y(266.0),
            // 같은 두 줄 묶음이 54마다 (묶음 사이 24), 토글은 제목에서 2 아래 30 높이 버튼 줄 가운데
            toggles: [300.0, 354.0, 408.0, 462.0].map(|v| ToggleRow {
                title: y(v),
                toggle: rect(r - self.px(lay::TOGGLE_W), y(v + 17.0 - lay::TOGGLE_H / 2.0), r, y(v + 17.0 + lay::TOGGLE_H / 2.0)),
                note: y(v + 20.0),
            }),
        }
    }

    fn info_rect(&self, toggle: Toggle, sl: &SettingsLayout) -> Option<D2D_RECT_F> {
        toggle.tip()?;
        let p = self.try_paint()?;
        let top = sl.toggles[toggle as usize].title;
        let line = unsafe { live_text::line_height(p.g, &p.f.item_bold) }.ok()?;
        Some(p.info_rect(toggle.text().0, self.px(lay::MARGIN) + self.px(lay::INSET), (top, line)))
    }

    /// 묶음 자리, 스크롤과 상관없이 시트 위 기준
    fn settings_groups(&self) -> [(f32, f32); 8] {
        // 설명 글줄 높이 14, 텍스트 상자의 아래 여백 제외
        self.settings_layout_at(0.0).groups(self.px(14.0))
    }

    /// 키보드 포커스 `focus`가 든 묶음, 다시 인식은 검색 제외와 같은 묶음
    fn settings_group(&self, focus: usize) -> (f32, f32) {
        self.settings_groups()[if focus <= FOCUS_EXCLUDE { focus } else { focus - 1 }]
    }

    /// 다 들어가면 다 편 높이, 아니면 묶음 가운데 절반 안에서 잘라 반쯤 보이는 줄로 아래가 더 있음을 알림
    /// 그 자리가 안 맞으면 위쪽 가장 가까운 묶음 가운데, 첫 묶음 가운데보다 줄이진 않음
    fn settings_height(&self) -> f32 {
        let full = self.px(lay::SETTINGS_H);
        if self.settings_room >= full {
            return full;
        }
        let groups = self.settings_groups();
        let room = self.settings_room.floor();
        let mut height = ((groups[0].0 + groups[0].1) / 2.0).floor();
        for (top, bottom) in groups {
            let quarter = (bottom - top) / 4.0;
            if room >= top + quarter && room <= bottom - quarter {
                return room.max(height);
            }
            let middle = ((top + bottom) / 2.0).floor();
            if middle <= room {
                height = middle;
            }
        }
        height
    }

    fn settings_scroll_max(&self) -> f32 {
        self.px(lay::SETTINGS_H) - self.settings_height()
    }

    /// 그리기·판정·시트 높이가 같이 씀
    fn keyword_layout(&self) -> KeywordLayout {
        let top = self.panel_top();
        let done = self.done_button();
        // 별 버튼은 완료 왼쪽 8에 30 x 30, 같은 줄 가운데
        let fav_r = done.left - self.px(8.0);
        let fav = rect(fav_r - self.px(30.0), done.top, fav_r, done.bottom);
        // 목록 줄이 없는 시트라 탭도 줄 강조(8)가 아니라 재킷·버튼·칩과 같은 16 정렬선
        let (l, r) = (self.px(lay::MARGIN + lay::INSET), self.px(lay::MARGIN + lay::W - lay::INSET));
        let band = self.sheet_tabs_rect();
        let tabs = rect(l, band.top, r, band.bottom);
        let memo = self.memo_tab().then(|| self.query());
        let charts = memo.is_some().then(|| {
            let (y, w) = (tabs.bottom + self.px(lay::GAP), ((r - l - self.px(lay::GAP)) / 2.0).round());
            (rect(l, y, l + w, y + self.px(lay::TAB_H)), rect(r - w, y, r, y + self.px(lay::TAB_H)))
        });
        let body_top = charts.map_or(tabs.bottom, |(c, _)| c.bottom) + self.px(lay::GAP);
        // 메모 탭에선 칩의 클릭 영역도 남기지 않음
        let words = self.keyword_song().filter(|_| memo.is_none()).map_or(&[][..], |s| &s.user_keys[..]);
        let chips = lay_chips(words, |w| self.measure(w, |f| &f.item), (l, r), body_top, self.scale);
        let end = chips.last().map_or(body_top + self.px(lay::CHIP_H), |(chip, _)| chip.bottom);
        let note = end + self.px(12.0);
        // 눈에 보이는 끝에서 판 아래까지 양옆과 같은 16
        // 바탕 없는 글은 줄 높이 안에 이미 8이 비어 있어서 8만 더함
        let bottom = if self.keyword_note().is_some() {
            note + self.px(16.0 + lay::INSET)
        } else {
            end + self.px(if chips.is_empty() { lay::GAP } else { lay::INSET })
        };
        KeywordLayout { fav, done, tabs, body_top, memo, charts, chips, note, height: bottom - top }
    }

    /// 시트 맨 위 줄의 글 버튼: 오른쪽 끝을 `right`에 맞추고 줄 가운데, 높이 30에 글 좌우로 14
    fn head_button(&self, right: f32, label: &str) -> D2D_RECT_F {
        let width = head_button_width(self.measure(label, |f| &f.item), self.scale);
        head_button_rect(self.panel_top(), right, width, self.scale)
    }

    /// 시트 맨 위 줄의 완료 버튼, 레벨 칸 자리
    fn done_button(&self) -> D2D_RECT_F {
        self.head_button(self.px(lay::MARGIN + lay::W) - self.px(lay::PAD) - self.px(8.0), DONE_LABEL)
    }

    /// 뽑은 기록 시트의 무작위 줄 오른쪽에 완료와 그 왼쪽 8에 초기화
    /// 라벨은 키워드 시트 탭의 위 끝에 맞춤
    /// 그리기와 판정이 같이 씀
    fn roll_layout(&self) -> RollLayout {
        let done = self.done_button();
        let reset = self.head_button(done.left - self.px(8.0), record_filter::RESET_LABEL);
        let word = self.measure(CLEAR_ALL_WORD, |f| &f.item);
        let pad = (reset.right - reset.left - self.measure(record_filter::RESET_LABEL, |f| &f.item)) / 2.0;
        // 오른쪽 끝과 초기화 글자는 누른 자리에 남겨 둠
        let mut clear = reset;
        clear.left -= word.round() * self.clear.grow.value;
        let word_x = reset.left + pad - word;
        RollLayout { clear, reset, word_x, done, label: self.panel_top() + self.px(lay::PAD + lay::ROW_H + 8.0) }
    }

    /// 프리셋은 키워드 시트의 별 자리에 삭제 버튼, 탭 자리에 안내 글 한 줄
    /// 그리기·판정·시트 높이가 같이 씀
    fn preset_layout(&self) -> PresetLayout {
        let top = self.panel_top();
        let done = self.done_button();
        let delete = self.head_button(done.left - self.px(8.0), presets::DELETE_LABEL);
        // 안내 글 줄 높이 16, 맨 아래 여백은 양옆과 같은 16
        let note = top + self.px(lay::PAD + lay::ROW_H + 8.0);
        let height = note + self.px(16.0) + self.px(lay::INSET) - top;
        PresetLayout { delete, done, note, height }
    }

    /// 필터 시트: 제목 줄은 설정 시트 제목 자리, 초기화는 다른 시트 맨 위 줄의 글 버튼
    /// 기록 줄 버튼은 설정의 다시 인식과 같은 88, 새로고침은 정사각형, 숫자 칸은 버튼과 같은 30 높이
    fn filter_layout(&self) -> FilterLayout {
        let top = self.panel_top();
        let (l, r) = (self.px(lay::MARGIN + lay::INSET), self.px(lay::MARGIN + lay::W - lay::INSET));
        let y = |v: f32| top + self.px(v);
        let connected = self.records.connected();
        let (token, refresh) = if connected {
            (rect(r - self.px(lay::BUTTON_H + 8.0 + lay::BUTTON_W), y(128.0), r - self.px(lay::BUTTON_H + 8.0), y(158.0)), Some(rect(r - self.px(lay::BUTTON_H), y(128.0), r, y(158.0))))
        } else {
            (rect(r - self.px(lay::BUTTON_W), y(128.0), r, y(158.0)), None)
        };
        let field = |right: f32| rect(right - self.px(56.0), y(182.0), right, y(212.0));
        FilterLayout {
            title: y(lay::PAD + lay::TITLE_Y),
            reset: self.head_button(r, record_filter::RESET_LABEL),
            sort_label: y(52.0),
            sort: rect(l, y(72.0), r, y(104.0)),
            archive_title: y(126.0),
            archive_note: y(146.0),
            token,
            refresh,
            rate_title: y(180.0),
            rate_note: y(200.0),
            lower: field(r - self.px(72.0)),
            tilde: rect(r - self.px(72.0), y(182.0), r - self.px(56.0), y(212.0)),
            upper: field(r),
            play_label: y(234.0),
            play: rect(l, y(254.0), r, y(286.0)),
        }
    }

    /// 필터 시트에서 (`x`, `y`)의 컨트롤, 쓸 수 없는 컨트롤은 None
    fn filter_hit(&self, x: f32, y: f32) -> Option<record_filter::Control> {
        use record_filter::{Bound, Control, Play, Sort};
        let fl = self.filter_layout();
        let control = if inside(&fl.reset, x, y) {
            Control::Reset
        } else if inside(&fl.sort, x, y) {
            Control::Sort(Sort::ALL[segment_at(&fl.sort, x, Sort::ALL.len())])
        } else if inside(&fl.token, x, y) {
            Control::Token
        } else if fl.refresh.is_some_and(|r| inside(&r, x, y)) {
            Control::Refresh
        } else if inside(&fl.lower, x, y) {
            Control::Rate(Bound::Lower)
        } else if inside(&fl.upper, x, y) {
            Control::Rate(Bound::Upper)
        } else if inside(&fl.play, x, y) {
            Control::Play(Play::ALL[segment_at(&fl.play, x, Play::ALL.len())])
        } else {
            return None;
        };
        self.filter_enabled(control).then_some(control)
    }

    /// 필터로 다 걸러진 결과 판: 문구 (줄 상자 높이)와 필터 초기화 버튼을 사이 12로 묶어 120 띠 세로 가운데
    /// (문구 위쪽, 버튼), 그리기와 판정이 같이 씀
    fn filter_empty_layout(&self) -> (f32, D2D_RECT_F) {
        let line = self.try_paint().and_then(|p| unsafe { live_text::line_height(p.g, &p.f.item) }.ok()).unwrap_or(0.0);
        let total = line + self.px(12.0) + self.px(30.0);
        let text_top = self.panel_top() + ((self.px(lay::EXCLUDE_EMPTY_H) - total) / 2.0).round();
        let w = head_button_width(self.measure(filter::FILTER_RESET_LABEL, |f| &f.item), self.scale);
        let cx = self.px(lay::MARGIN + lay::W / 2.0);
        let top = text_top + (line + self.px(12.0)).round();
        (text_top, rect((cx - w / 2.0).round(), top, (cx - w / 2.0).round() + w, top + self.px(30.0)))
    }

    /// 위쪽이 `y`인 줄 끝 버튼, 레벨 칸 자리에 세로 가운데
    /// 즐겨찾기 무작위 줄의 필터 초기화
    fn row_button(&self, y: f32, label: &str) -> D2D_RECT_F {
        let right = self.px(lay::MARGIN + lay::W) - self.px(lay::PAD) - self.px(8.0);
        let w = head_button_width(self.measure(label, |f| &f.item), self.scale);
        let cy = y + self.px(lay::ROW_H) / 2.0;
        rect(right - w, cy - self.px(15.0), right, cy + self.px(15.0))
    }

    /// 히스토리 탭 (세그먼트): 패널 안쪽 8에 높이 32, 양 끝이 줄 강조와 같음
    fn tabs_rect(&self) -> D2D_RECT_F {
        let top = self.panel_top();
        let (l, r) = (self.px(lay::MARGIN) + self.px(lay::PAD), self.px(lay::MARGIN + lay::W) - self.px(lay::PAD));
        rect(l, top + self.px(lay::PAD), r, top + self.px(lay::TABS_H))
    }

    /// 시트 `s`의 줄 목록 위 띠 높이, 히스토리는 탭, 뽑은 기록은 무작위 줄과 라벨
    fn head_h(&self, s: Sheet) -> f32 {
        match s {
            Sheet::History => self.px(lay::TABS_H),
            Sheet::Rolls => self.px(lay::ROLLS_HEAD_H),
            _ => 0.0,
        }
    }

    /// 시트 `s`의 첫 줄 위쪽 (패널 위에서), 히스토리·뽑은 기록은 위 띠 아래
    fn list_top(&self, s: Sheet) -> f32 {
        self.head_h(s) + self.px(lay::PAD)
    }

    /// 단축키 버튼 글, 새 조합을 기다리는 중이면 안내
    fn hotkey_text(&self) -> String {
        if self.hotkey_wait.is_some() {
            "새 단축키 입력".into()
        } else {
            self.hotkey.label()
        }
    }

    /// `font`로 쓴 `text`의 너비, 끝 공백 포함 (글꼴이 아직 없으면 0)
    fn measure(&self, text: &str, font: impl Fn(&Fonts) -> &IDWriteTextFormat) -> f32 {
        self.try_paint().map_or(0.0, |p| p.measure(text, font(p.f)))
    }

    fn card_button(&self) -> D2D_RECT_F {
        card_button(self.px(lay::MARGIN + lay::W - lay::INSET), self.panel_top(), self.scale)
    }

    /// 캐럿 x (조합 중이면 조합 글자의 앞), IME 후보 창을 여기에 둠
    fn caret_x(&self) -> f32 {
        let (x0, _) = self.text_origin();
        x0 - self.text_scroll + self.try_paint().map_or(0.0, |p| p.input_x(&self.query(), self.edit.caret()))
    }

    /// 입력 칸의 `x` (클라이언트 px)에 가장 가까운 글자 경계, 검색어의 바이트 위치
    fn text_index(&self, x: f32) -> usize {
        let (tx, _) = self.text_origin();
        self.try_paint().map_or(0, |p| p.input_index(&self.query(), x - tx + self.text_scroll))
    }

    /// 입력 칸 커서 모양 (I 빔)을 쓸 때, 필터 시트 레이트 칸도 글 입력 칸
    pub fn wants_ibeam(&self) -> bool {
        self.is_open() && (self.dragging || matches!(self.hover, Hit::Text | Hit::FilterControl(record_filter::Control::Rate(_))))
    }

    /// 아래 칸을 빼고 한 번에 보이는 줄 수
    /// 스크롤·키 이동·마우스 판정이 씀, 높이와 그리기는 그 시트의 아래 칸으로 `page_above`를 바로 부름
    fn page(&self) -> usize {
        page_above(self.foot_of(self.sheet_now()).as_ref())
    }

    fn visible_rows(&self) -> usize {
        self.rows().len().min(self.page())
    }

    /// 지금 보기의 패널 높이, 보여 줄 게 없으면 0 (줄이 없으면 문구 한 줄)
    fn panel_target(&self) -> f32 {
        match self.sheet_now() {
            Sheet::Filter => self.px(lay::FILTER_H),
            Sheet::Settings => self.settings_height(),
            // 줄이 넘치면 판 끝까지, 모두 들어가면 마지막 줄 아래 8을 남김
            Sheet::Exclude => self.px(lay::EXCLUDE_TOP) + self.px(lay::PAD) + self.exclude_list_h() + self.exclude_bottom_pad(),
            Sheet::Keywords => self.keyword_layout().height,
            Sheet::Preset => self.preset_layout().height,
            Sheet::Card => self.px(lay::CARD_H),
            Sheet::Results if self.playlist_waiting() => 0.0,
            _ if !self.listing() => 0.0,
            // 필터로 다 걸러지면 줄 자리 대신 문구와 필터 초기화 버튼, 검색 제외 창 빈 목록과 같은 높이
            Sheet::Results if self.filter_empty_state(Sheet::Results) => self.px(lay::EXCLUDE_EMPTY_H),
            // 프리셋은 빈 목록 안내 띠가 더 높고 첫 프리셋을 저장하는 동안엔 그 띠가 접히는 만큼
            Sheet::History if self.history_tab == HistoryTab::Presets => {
                self.head_h(Sheet::History) + self.px(lay::PAD) + self.preset_list_h() + self.px(lay::PAD)
            }
            s => {
                // 고른 줄의 코멘트나 메모에 따라 높이도 달라짐
                // 히스토리·뽑은 기록은 줄 목록 위에 띠
                let foot = self.foot_of(s);
                let n = self.rows().len().min(page_above(foot.as_ref()));
                self.head_h(s) + self.px(lay::PAD + lay::ROW_H * n.max(1) as f32 + foot.map_or(lay::PAD, |f| f.height()))
            }
        }
    }

    /// 검색어를 지워 결과가 사라지는 동안에도 아래 칸은 그대로 둠
    fn foot_of(&self, s: Sheet) -> Option<Foot> {
        let data = match s {
            Sheet::Results => self.playlist_data(),
            Sheet::History => None,
            _ => return None,
        };
        let row = *self.rows_of(s).get(self.selected)?;
        // 효과·목표와 코멘트는 플레이리스트 결과에서 고를 수 있는 항목을 골랐을 때만
        let entry = match row {
            Row::Chart(..) if data.is_some() => self.playlist_entry(self.selected),
            _ => None,
        };
        let meta = entry.and_then(|e| {
            let effect = e.effect.as_deref().filter(|t| !t.trim().is_empty());
            // 목표 점수는 소수점 뒤 0 없이 (100, 99.5, 99.25)
            let target = e.target_score.map(|t| format!("목표 {t}%"));
            match (effect, target) {
                (Some(effect), Some(target)) => Some(format!("{effect}  ·  {target}")),
                (Some(effect), None) => Some(effect.to_owned()),
                (None, target) => target,
            }
        });
        let comment = entry.and_then(|e| e.note.as_deref()).map(str::trim).filter(|n| !n.is_empty())
            .or_else(|| {
                let (mode, diff) = self.row_chart(row)?;
                self.library.memo(self.catalog.songs[row.song()?].id, mode, diff)
            });
        let note = match comment {
            Some(text) => text.to_owned(),
            None => {
                let data = data?;
                format!("{}  ·  {}곡", data.name, data.entries.len())
            }
        };
        let lines = self.note_lines(&note);
        Some(Foot { meta, note, comment: comment.is_some(), lines })
    }

    fn note_lines(&self, text: &str) -> usize {
        let lines = self.note_layout(text, lay::NOTE_LINES).and_then(|l| {
            let mut m = DWRITE_TEXT_METRICS::default();
            unsafe { l.GetMetrics(&mut m) }.ok().map(|_| m.lineCount as usize)
        });
        lines.unwrap_or_else(|| text.lines().count()).clamp(1, lay::NOTE_LINES)
    }

    /// 가려진 줄도 줄 수에 들어가서 높이와 말줄임에 같은 한도를 씀
    fn note_layout(&self, text: &str, limit: usize) -> Option<IDWriteTextLayout> {
        let (g, f) = (self.gfx.as_ref()?, self.fonts.as_ref()?);
        let (l, r) = (self.px(lay::MARGIN + lay::INSET), self.px(lay::MARGIN + lay::W - lay::INSET));
        let lh = lay::NOTE_LINE * self.scale;
        // 반 줄 여유를 둬야 소수점 오차로 마지막 줄이 안 잘림
        let layout = g.layout(text, &f.item, r - l, lh * (limit as f32 + 0.5)).ok()?;
        unsafe {
            // 캐시된 레이아웃이라 처음 한 번만 바꿈 (형식은 한 줄, 줄 간격은 글꼴 기본)
            if layout.GetWordWrapping() != DWRITE_WORD_WRAPPING_EMERGENCY_BREAK {
                // 버퍼가 줄 수보다 작으면 첫 줄도 안 채워 줌
                let mut n = 0;
                let _ = layout.GetLineMetrics(None, &mut n);
                let mut m = vec![DWRITE_LINE_METRICS::default(); n.max(1) as usize];
                layout.GetLineMetrics(Some(&mut m), &mut n).ok()?;
                layout.SetLineSpacing(DWRITE_LINE_SPACING_METHOD_UNIFORM, lh, m[0].baseline + (lh - m[0].height) / 2.0).ok()?;
                layout.SetWordWrapping(DWRITE_WORD_WRAPPING_EMERGENCY_BREAK).ok()?;
            }
        }
        Some(layout)
    }

    /// 고른 줄이 보이게 스크롤을 맞춤, 아래 칸 높이가 바뀌어 보이는 줄 수가 달라져도 빈 자리 없이
    fn fit_scroll(&mut self) {
        let page = self.page();
        let max = self.rows().len().saturating_sub(page);
        let s = self.scroll.min(self.selected.min(max)).max((self.selected + 1).saturating_sub(page));
        if s != self.scroll {
            self.set_scroll(s);
        }
    }

    fn hit(&self, x: f32, y: f32) -> Hit {
        if self.scroller().held() {
            return Hit::Scroll;
        }
        if self.row_down.is_some() || self.holding_row() {
            return Hit::Inside;
        }
        if let Some(k) = self.beads.hit((x, y), self.scale) {
            return [Hit::Filter, Hit::History, Hit::Gear][k];
        }
        let bar = self.bar_rect();
        if inside(&bar, x, y) {
            return if x < self.text_right() { Hit::Text } else { Hit::Inside };
        }
        // 그려진 대로 판정: 반 넘게 보이기 전이나 사라지기 시작한 뒤엔 줄·버튼을 못 누름
        // 다시 펼쳐지는 동안 아직 안 보이는 아래쪽은 다 편 자리까지 아무 일 없음, 펼쳐질 자리를 눌러도 안 닫힘
        let sg = self.sheet_geom();
        if !inside(&sg.rect, x, y) {
            let full = rect(sg.rect.left, sg.rect.top, sg.rect.right, sg.rect.top + self.panel_h.target.max(0.0));
            return if self.unfolding && inside(&full, x, y) { Hit::Inside } else { Hit::None };
        }
        if sg.alpha < 0.5 || self.shown.target() <= 0.0 {
            return Hit::Inside;
        }
        if self.scroller().over((x, y)) {
            return Hit::Scroll;
        }
        if self.view == View::Exclude {
            if inside(&self.done_button(), x, y) {
                return Hit::DoneExclude;
            }
            let r = self.sheet_tabs_rect();
            if inside(&r, x, y) {
                return Hit::ExcludeTab(ExcludeTab::ALL[segment_at(&r, x, ExcludeTab::ALL.len())]);
            }
            return self.exclude_at(x, y).map_or(Hit::Inside, |i| {
                if self.exclude_rows[i].kind.song().is_some() && inside(&self.exclude_control_rect(i), x, y) {
                    Hit::ExcludeButton(i)
                } else {
                    Hit::ExcludeRow(i)
                }
            });
        }
        if self.view == View::Keywords {
            let kl = self.keyword_layout();
            if inside(&kl.fav, x, y) {
                return Hit::Favorite;
            }
            if inside(&kl.done, x, y) {
                return Hit::Done;
            }
            if inside(&kl.tabs, x, y) {
                return Hit::MemoTab(segment_at(&kl.tabs, x, 2) == 1);
            }
            if let Some((mode, diff)) = kl.charts {
                if inside(&mode, x, y) {
                    return Hit::MemoMode(Mode::ALL[segment_at(&mode, x, 4)]);
                }
                if inside(&diff, x, y) {
                    return Hit::MemoDiff(Diff::ALL[segment_at(&diff, x, 4)]);
                }
            }
            // × 버튼은 작아서 칩 오른쪽 끝까지, 위아래는 칩 높이만큼
            if let Some(i) = kl.chips.iter().position(|(c, b)| inside(&rect(b.left, c.top, c.right, c.bottom), x, y)) {
                return Hit::RemoveKeyword(i);
            }
            return Hit::Inside;
        }
        if self.view == View::Preset {
            let pl = self.preset_layout();
            if inside(&pl.delete, x, y) {
                return Hit::PresetDelete;
            }
            if inside(&pl.done, x, y) {
                return Hit::DonePreset;
            }
            return Hit::Inside;
        }
        // 이 목록이 비어도 꾹 누르면 다른 목록의 기록을 지울 수 있음
        if self.view == View::Rolls {
            let rl = self.roll_layout();
            if self.can_clear_rolls() && inside(&rl.clear, x, y) {
                return Hit::ClearRolls;
            }
            if inside(&rl.done, x, y) {
                return Hit::DoneRolls;
            }
        }
        if self.view == View::Settings {
            // 더 긴 시트에서 판이 줄어드는 동안에도 그림은 보이는 칸까지만이라 그 아래는 안 눌림
            if y >= self.panel_top() + self.settings_height() {
                return Hit::Inside;
            }
            let sl = self.settings_layout();
            if inside(&sl.mode, x, y) {
                return Hit::ModeSeg(segment_at(&sl.mode, x, Mode::ALL.len()));
            }
            if inside(&sl.diff, x, y) {
                return Hit::DiffSeg(segment_at(&sl.diff, x, Diff::ALL.len()));
            }
            if self.owned.is_some() && inside(&sl.exclude, x, y) {
                return Hit::Exclude;
            }
            if inside(&sl.rescan, x, y) {
                return Hit::Rescan;
            }
            if inside(&sl.hotkey, x, y) {
                return Hit::Hotkey;
            }
            if let Some(toggle) = Toggle::ALL.into_iter().find(|&t| self.info_rect(t, &sl).is_some_and(|r| inside(&info_zone(r, self.scale), x, y))) {
                return Hit::Info(toggle);
            }
            for (row, toggle) in sl.toggles.iter().zip(Toggle::ALL) {
                if self.toggle_unavailable(toggle).is_some() {
                    continue;
                }
                if inside(&toggle_zone(row.toggle, self.scale), x, y) {
                    return Hit::Toggle(toggle);
                }
            }
            return Hit::Inside;
        }
        if self.view == View::Filter {
            // 연결하거나 해제하면 아직 보이는 버튼 자리에 다른 버튼이 있음
            if !self.sheet_swap.fresh() {
                return Hit::Inside;
            }
            return self.filter_hit(x, y).map_or(Hit::Inside, Hit::FilterControl);
        }
        if let Some(card) = self.card() {
            if self.card_enabled(card) && inside(&self.card_button(), x, y) {
                return Hit::CardButton;
            }
            return Hit::Inside;
        }
        // 필터로 다 걸러졌을 때의 필터 초기화: 결과 판 가운데, 즐겨찾기는 무작위 줄 자리
        let sheet = self.sheet_now();
        if self.filter_empty_state(sheet) {
            let button = match sheet {
                Sheet::Results if self.listing() => Some(self.filter_empty_layout().1),
                Sheet::History => self.rows().iter().position(|r| *r == Row::Random).and_then(|i| {
                    let top = self.panel_top() + self.list_top(sheet);
                    let row_y = top + self.px(lay::ROW_H) * i as f32 - self.scroll_s.value;
                    let visible = row_y >= top - 0.5 && row_y + self.px(lay::ROW_H) <= top + self.px(lay::ROW_H) * self.visible_rows() as f32 + 0.5;
                    visible.then(|| self.row_button(row_y, filter::FILTER_RESET_LABEL))
                }),
                _ => None,
            };
            if button.is_some_and(|b| inside(&b, x, y)) {
                return Hit::FilterControl(record_filter::Control::Reset);
            }
        }
        if self.view == View::History {
            let r = self.tabs_rect();
            if inside(&r, x, y) {
                return Hit::Tab(HistoryTab::ALL[segment_at(&r, x, HistoryTab::ALL.len())]);
            }
        }
        // 검색어를 지운 뒤 사라지는 줄은 호버·클릭 대상 아님
        // 스크롤 중엔 줄이 아직 `scroll` 위치가 아니라 그려진 위치에 있음
        // 첫 프리셋을 저장해 빈 목록 안내 띠가 접히는 동안엔 안 받음
        if self.listing() && !self.preset_rows_moving() {
            if let Some(i) = self.row_at(y, self.scroll_s.value).and_then(|i| self.drawn_row(i, y)) {
                return Hit::Row(i);
            }
        }
        Hit::Inside
    }

    /// 목록이 `off` px 스크롤됐을 때 내용 자리 `y`의 결과 줄 (없으면 None)
    fn row_at(&self, y: f32, off: f32) -> Option<usize> {
        let pitch = self.px(lay::ROW_H);
        let s = self.sheet_now();
        let top = self.panel_top() + self.list_top(s);
        if y < top || y >= top + pitch * self.visible_rows() as f32 {
            return None;
        }
        Some(((y - top + off) / pitch) as usize).filter(|&i| i < self.rows().len())
    }

    // ---------------------------------------------------------------- 상태 변경

    /// `i`번째 줄의 시트를 엶, 곡 줄은 키워드, 무작위 줄은 뽑은 기록, 프리셋 줄은 프리셋 시트
    /// 다른 줄이나 설정·안내 카드에선 안 엶
    fn open_row_sheet(&mut self, i: usize) -> bool {
        if !matches!(self.sheet_now(), Sheet::Results | Sheet::History) || !self.listing() {
            return false;
        }
        let Some(&row) = self.rows().get(i) else { return false };
        if row == Row::Random {
            self.open_rolls();
            return true;
        }
        if let Row::Preset(index) = row {
            self.open_preset_sheet(index);
            return true;
        }
        let Some(song) = row.song() else { return false };
        self.finish_input();
        let Some(chart) = self.row_chart(row) else { return false };
        self.seg[SEG_MEMO_MODE].snap(chart.0.index() as f32);
        self.seg[SEG_MEMO_DIFF].snap(chart.1.index() as f32);
        self.keyword_edit = Some(KeywordEdit {
            song,
            chart,
            from: self.view,
            edit: std::mem::take(&mut self.edit),
            row,
            scroll: self.scroll,
            draft: None,
            remove: None,
            note: None,
        });
        self.clear_input();
        self.view = View::Keywords;
        self.seg[SEG_KEYWORD].snap(0.0);
        self.hover = Hit::None;
        self.retarget_panel();
        true
    }

    /// 무작위 줄의 뽑은 기록 시트를 엶, 열기 전 입력·검색어는 보관하고 입력 칸으로 나온 곡을 찾음
    fn open_rolls(&mut self) {
        self.finish_input();
        self.roll_edit = Some(RollEdit {
            from: self.view,
            scope: self.random_scope(self.sheet_now()),
            saved: SavedQuery {
                edit: std::mem::take(&mut self.edit),
                searched: std::mem::take(&mut self.searched),
                row: Some((Row::Random, self.scroll)),
            },
            rows: Vec::new(),
            total: 0,
        });
        self.clear_input();
        self.view = View::Rolls;
        self.fill_rolls();
        self.retarget_panel();
        self.hover = Hit::None;
    }

    /// 뽑은 기록 줄: 연 곳 목록에서 나온 곡, 최근 순
    /// 입력한 글이 있으면 그중 맞는 줄만
    fn fill_rolls(&mut self) {
        let Some(r) = &self.roll_edit else { return };
        let mut rows = self.rolls.recent(&r.scope);
        let total = rows.len();
        let q = self.query();
        if !q.trim().is_empty() {
            let id = |i: usize| self.catalog.songs[i].id;
            let ids: HashSet<_> = rows.iter().filter_map(|r| r.song()).map(id).collect();
            let found = self.find_ids(&q, &ids, self.mode_choice);
            rows.retain(|r| match *r {
                Row::Song(i) => found.song(id(i)),
                Row::Chart(i, mode, diff) => found.chart(id(i), mode, diff),
                _ => false,
            });
        }
        let r = self.roll_edit.as_mut().unwrap();
        r.rows = rows;
        r.total = total;
        self.reset_rows();
    }

    fn roll_rows(&self) -> &[Row] {
        self.roll_edit.as_ref().map_or(&[], |r| &r.rows)
    }

    /// 검색에 맞는 줄 수와 검색 전 기록 수
    fn roll_counts(&self) -> (usize, usize) {
        self.roll_edit.as_ref().map_or((0, 0), |r| (r.rows.len(), r.total))
    }

    /// 라벨 줄 오른쪽 곡 수, 찾는 중이면 맞는 수도
    /// 기록이 없으면 찾는 중이어도 "0곡"
    fn roll_count_text(&self) -> String {
        let (n, total) = self.roll_counts();
        if self.searched.trim().is_empty() || total == 0 { format!("{total}곡") } else { format!("{n} / {total}곡") }
    }

    /// 시트 맨 위 무작위 줄의 아랫줄, 연 곳 목록의 무작위 줄과 같은 문구
    fn roll_note(&self) -> String {
        let Some(r) = &self.roll_edit else { return String::new() };
        let note = self.playlist_random_note(&r.scope).filter(|_| r.from == View::Results);
        note.unwrap_or_else(|| self.rolls.note(&r.scope, "개"))
    }

    fn roll_empty_text(&self) -> Option<&'static str> {
        match self.roll_counts() {
            (_, 0) => Some("아직 나온 곡 없음"),
            (0, _) => Some("나온 곡 중에 맞는 곡 없음"),
            _ => None,
        }
    }

    fn can_clear_rolls(&self) -> bool {
        !self.rolls.picked.is_empty()
    }

    /// 연 곳 목록에서 나온 기록을 지움, 찾는 글로 좁혀 안 보이는 것까지
    fn clear_rolls(&mut self) {
        let Some(r) = self.roll_edit.as_ref().filter(|r| r.total > 0) else { return };
        self.rolls.reset(&r.scope);
        self.rolls_cleared();
    }

    /// 다른 목록에서 나온 기록까지 전부 지움
    fn clear_all_rolls(&mut self) {
        self.rolls.picked.clear();
        self.rolls.last = None;
        self.rolls_cleared();
    }

    fn rolls_cleared(&mut self) {
        self.save_rolls();
        // 나온 곡 줄이 한 프레임에 비지 않게 겹쳐 바꿈
        self.sheet_swap.swap();
        self.fill_rolls();
        self.retarget_panel();
    }

    /// 열기 전 입력·검색어와 보기로 되돌리고 무작위 줄 자리를 돌려줌, 찾던 글은 버림
    /// 검색창을 닫거나 다시 열 때, 곡 목록이 바뀔 때도 불림, 찾던 글이 검색어로 남지 않게
    fn restore_roll_query(&mut self) -> Option<(Row, usize)> {
        let r = self.roll_edit.take()?;
        self.release_clear();
        let row = self.restore_saved_query(r.saved);
        self.view = r.from;
        row
    }

    /// 키워드·뽑은 기록·프리셋 시트를 닫고 원래 보기에서 열 때 고른 줄을 고름, 시트가 아니면 그대로
    fn close_row_sheet(&mut self) {
        let sheet = self.view;
        if !matches!(sheet, View::Keywords | View::Rolls | View::Preset) {
            return;
        }
        if !self.save_memo() {
            return;
        }
        // 시트에 쓰던 글의 조합 중인 글자는 원래 입력에 안 붙게 버림
        self.preedit.clear();
        self.notify_composition(CPS_CANCEL);
        let restored = match sheet {
            View::Keywords => self.restore_keyword_query(),
            View::Rolls => self.restore_roll_query(),
            _ => self.restore_preset_query(),
        };
        let Some((row, scroll)) = restored else { return };
        // 시트가 열린 동안 키워드·즐겨찾기나 플레이리스트 응답으로 히스토리가 바뀔 수 있음
        if self.view == View::History {
            self.fill_history();
        } else {
            // 바뀐 키워드로 다시 찾음, 플레이리스트 결과는 키워드와 상관없어서 다시 받지 않음
            if sheet == View::Keywords && playlist::id(&self.query()).is_none() {
                self.searched.clear();
            }
            // 시트를 열면 기다리던 검색이 꺼져서 친 글을 아직 안 찾았으면 지금 찾음
            self.search_now();
        }
        self.retarget_panel();
        self.restore_row(row, scroll);
        self.hover = Hit::None;
    }

    /// 키워드 시트의 곡 (키워드는 `user_keys`)
    fn keyword_song(&self) -> Option<&Song> {
        self.keyword_edit.as_ref().map(|k| &self.catalog.songs[k.song])
    }

    fn memo_tab(&self) -> bool {
        self.keyword_edit.as_ref().is_some_and(|k| k.draft.is_some())
    }

    /// 메모를 여는 채보, 목록에도 같은 채보의 메모가 보임
    fn row_chart(&self, row: Row) -> Option<(Mode, Diff)> {
        match row {
            Row::Chart(_, mode, diff) => Some((mode, diff)),
            Row::Song(song) => Some(self.memo_chart(song, self.mode_choice, self.diff_choice)),
            _ => None,
        }
    }

    /// 그 채보가 없는 곡이면 같은 버튼에서 가장 어려운 채보
    fn memo_chart(&self, song: usize, mode: Mode, diff: Diff) -> (Mode, Diff) {
        let has = |d: &Diff| self.catalog.songs[song].level(mode, *d).is_some();
        (mode, if has(&diff) { diff } else { Diff::ALL.into_iter().rev().find(has).unwrap_or(diff) })
    }

    /// 저장을 못 하면 쓰던 글이 남게 안 옮김
    fn set_memo_chart(&mut self, mode: Mode, diff: Diff) {
        let Some(k) = &self.keyword_edit else { return };
        let chart = self.memo_chart(k.song, mode, diff);
        if k.chart == chart || !self.save_memo() {
            return;
        }
        if let Some(k) = &mut self.keyword_edit {
            k.chart = chart;
        }
        self.set_sheet_input(self.memo_editor());
    }

    fn memo_editor(&self) -> Editor {
        let mut edit = Editor::new(MEMO_LIMIT);
        let memo = self.keyword_edit.as_ref().and_then(|k| self.library.memo(self.catalog.songs[k.song].id, k.chart.0, k.chart.1));
        edit.insert(memo.unwrap_or_default());
        edit
    }

    fn set_sheet_input(&mut self, edit: Editor) {
        self.clear_input();
        self.edit = edit;
        self.set_keyword_note(None);
        self.retarget_panel();
    }

    pub fn save_memo(&mut self) -> bool {
        let Some(k) = self.keyword_edit.as_ref().filter(|k| k.draft.is_some()) else { return true };
        let (id, (mode, diff)) = (self.catalog.songs[k.song].id, k.chart);
        self.complete_composition();
        if let Err(note) = self.library.set_memo(id, mode, diff, self.edit.text()) {
            self.set_keyword_note(Some(note));
            return false;
        }
        true
    }

    fn set_memo_tab(&mut self, memo: bool) {
        if self.memo_tab() == memo {
            return;
        }
        let edit = if memo {
            self.finish_input();
            let edit = self.memo_editor();
            let Some(k) = &mut self.keyword_edit else { return };
            k.draft = Some(std::mem::take(&mut self.edit));
            edit
        } else {
            if !self.save_memo() {
                return;
            }
            let Some(draft) = self.keyword_edit.as_mut().and_then(|k| k.draft.take()) else { return };
            draft
        };
        self.list_swap.swap();
        self.set_sheet_input(edit);
    }

    /// 키워드 시트의 곡이 즐겨찾기인지
    fn sheet_favorite(&self) -> bool {
        self.keyword_song().is_some_and(|s| self.library.is_favorite(s.id))
    }

    /// 키워드 시트의 곡을 즐겨찾기에 넣거나 빼고 지금 상태를 돌려줌, 저장 못 하면 이유를 보여 주고 별은 그대로
    /// 별 모션은 지금 보이는 채움에서 새로 시작, 켤 때마다 점을 새로 뽑음
    fn toggle_sheet_favorite(&mut self) -> bool {
        let Some(id) = self.keyword_song().map(|s| s.id) else { return false };
        let on = match self.library.toggle_favorite(id) {
            Ok(on) => {
                // 다른 안내와 지우려고 고른 칩은 그대로 둠
                if self.keyword_note() == Some(playlist::FAVORITES_SAVE_FAILED) {
                    self.set_keyword_note(None);
                }
                on
            }
            Err(note) => {
                self.set_keyword_note(Some(note));
                return self.library.is_favorite(id);
            }
        };
        let from = self.star.as_ref().map_or(!on as u8 as f32, |m| m.fill(m.elapsed()));
        self.star = Some(StarMotion::new(from, on, &mut self.rng));
        on
    }

    /// 별 버튼의 (채움 0 .. 1, 아이콘 배율), 모션이 없으면 지금 상태 그대로
    fn star_now(&self) -> (f32, f32) {
        match &self.star {
            Some(m) => {
                let t = m.elapsed();
                (m.fill(t), m.pop(t))
            }
            None => (self.sheet_favorite() as u8 as f32, 1.0),
        }
    }

    /// 한 번 더 Backspace를 누르면 지울 칩
    fn keyword_remove_mark(&self) -> Option<usize> {
        self.keyword_edit.as_ref().and_then(|k| k.remove)
    }

    fn keyword_note(&self) -> Option<&'static str> {
        self.keyword_edit.as_ref().and_then(|k| k.note)
    }

    /// 칩 아래 문구를 바꾸고 지울 칩 표시는 풂, 문구가 바뀌면 시트 높이도 따라감
    fn set_keyword_note(&mut self, note: Option<&'static str>) {
        let Some(k) = &mut self.keyword_edit else { return };
        k.remove = None;
        if std::mem::replace(&mut k.note, note) != note {
            self.retarget_panel();
        }
    }

    /// 입력 칸을 비움, 조합 중인 글자와 가로로 민 거리까지
    fn clear_input(&mut self) {
        self.edit.clear();
        self.preedit.clear();
        self.high_surrogate = None;
        self.seen.clear();
        self.ended = None;
        self.text_scroll = 0.0;
        self.input_changed();
    }

    /// 지금 입력을 보관하기 전에 하던 입력을 끝냄
    /// 조합 중인 글자는 확정해 같이 보관하고, 끌기·누른 토글·기다리던 검색은 멈춤
    fn finish_input(&mut self) {
        self.complete_composition();
        self.end_drag();
        self.release_toggle();
        unsafe {
            let _ = KillTimer(Some(self.hwnd), TIMER_SEARCH);
        }
    }

    /// `word`를 `song`의 키워드로 못 넣는 까닭
    pub(crate) fn keyword_problem(&self, song: &Song, word: &str, measure: impl Fn(&str) -> f32, s: f32) -> Option<&'static str> {
        let norm = dmpicker_search::normalize(word);
        if norm.is_empty() {
            return Some("글자나 숫자 필요");
        }
        if self.catalog.parse_filter(word).is_some() || self.catalog.has_syntax(word) {
            return Some("sc15나 bpm150 같은 조건 검색어는 키워드로 쓸 수 없음");
        }
        if song.user_keys.iter().any(|k| dmpicker_search::normalize(k) == norm) {
            return Some("이미 있는 키워드");
        }
        if word.graphemes(true).count() > KEYWORD_LIMIT {
            return Some(KEYWORD_LONG);
        }
        // 줄 한도를 넘은 칩은 안 보여서 ×로도 Backspace 표시로도 못 지움, 앱 창보다 좁은 검색창에 맞춤
        // 모니터 배율마다 반올림이 달라 줄이 다르게 바뀌어서 조금 더 좁게 봄
        let words = song.user_keys.iter().map(String::as_str).chain([word]);
        let full = chip_flow(words, measure, (0.0, ((KEYWORDS_W - lay::INSET) * s).round()), s).any(|(.., line)| line >= lay::CHIP_LINES);
        full.then_some("키워드를 더 넣을 수 없음")
    }

    /// 입력을 검사하고 저장, 되면 입력 칸만 비워 이어서 넣을 수 있게 함
    fn try_add_keyword(&mut self, input: &str) -> bool {
        let Some(song) = self.keyword_song() else { return false };
        let word = input.trim();
        let why = self.keyword_problem(song, word, |w| self.measure(w, |f| &f.item), self.scale);
        if why.is_some() {
            self.set_keyword_note(why);
            return false;
        }
        let saved = self.save_keywords(|words| words.push(word.to_owned()));
        if saved {
            self.clear_input();
        }
        saved
    }

    /// `i`번째 키워드를 지움
    fn delete_keyword(&mut self, i: usize) -> bool {
        self.save_keywords(|words| remove_word(words, i))
    }

    /// 키워드를 고쳐 저장, 못 하면 이유를 보여 주고 칩은 그대로
    fn save_keywords(&mut self, change: impl FnOnce(&mut Vec<String>)) -> bool {
        let Some(id) = self.keyword_song().map(|song| song.id) else { return false };
        let saved = self.change_keywords(id, change);
        // 히스토리 뒤에 숨은 원래 검색도 돌아갈 때 다시 찾음
        // 플레이리스트 결과는 키워드와 상관없어서 다시 받지 않음
        if let Some(h) = self.list_edit.as_mut().filter(|h| saved.is_ok() && playlist::id(h.edit.text()).is_none()) {
            h.searched.clear();
        }
        self.set_keyword_note(saved.err());
        self.retarget_panel();
        // 칩이 당겨지거나 새로 생겨 커서 아래 칩이 바뀔 수 있음
        self.rehover();
        saved.is_ok()
    }

    /// 빈 칸에서 두 번 눌러 마지막 칩 삭제, 누른 채 반복되는 키는 안 셈
    fn keyword_backspace(&mut self, repeat: bool) {
        if repeat {
            return;
        }
        if let Some(i) = self.keyword_remove_mark() {
            self.delete_keyword(i);
        } else if let Some(i) = self.keyword_song().and_then(|s| s.user_keys.len().checked_sub(1)) {
            self.set_keyword_note(None);
            if let Some(k) = &mut self.keyword_edit {
                k.remove = Some(i);
            }
        }
    }

    /// 열기 전 입력과 보기로 되돌림, 쓰던 키워드는 버림
    /// 검색창을 닫거나 다시 열 때도 불림, 쓰던 키워드가 검색어로 남지 않게
    fn restore_keyword_query(&mut self) -> Option<(Row, usize)> {
        let k = self.keyword_edit.take()?;
        self.star = None;
        self.clear_input();
        self.edit = k.edit;
        self.seen = self.edit.text().to_owned();
        self.view = k.from;
        Some((k.row, k.scroll))
    }

    /// 키워드·뽑은 기록·프리셋 시트를 여는 키와 키워드·뽑은 기록 시트 안의 키, 처리했으면 true
    /// 시트에서 입력 편집 키는 아래 공통 처리로 넘김, 프리셋 시트 안의 키는 `preset_key`
    fn keyword_key(&mut self, vk: VIRTUAL_KEY, ctrl: bool, alt: bool, shift: bool, repeat: bool) -> bool {
        // F2나 메뉴 키 (Apps, Shift+F10), 시트에선 F2만 닫음
        let open_key = !ctrl && !alt && ((!shift && matches!(vk, VK_F2 | VK_APPS)) || (shift && vk == VK_F10));
        if self.view == View::Rolls {
            if vk == VK_ESCAPE || (open_key && vk == VK_F2) {
                self.close_row_sheet();
                return true;
            }
            // 줄 이동·고르기도 공통 처리로 넘기고, 모드·난이도 단축키 (Alt)와 다른 여는 키만 막음
            return alt || open_key;
        }
        if self.view != View::Keywords {
            if open_key {
                self.open_row_sheet(self.selected);
            }
            return open_key;
        }
        let empty = !self.typed();
        // Backspace 사이에 다른 키를 누르면 지울 칩 표시를 풂
        if vk != VK_BACK || !empty {
            if let Some(k) = &mut self.keyword_edit {
                k.remove = None;
            }
        }
        // Ctrl+D는 별 버튼과 같음, 누른 채 반복되는 키는 안 셈
        if ctrl && !alt && !shift && vk == VIRTUAL_KEY(b'D' as u16) {
            if !repeat {
                self.toggle_sheet_favorite();
            }
        } else if vk == VK_ESCAPE || (open_key && vk == VK_F2) || (vk == VK_RETURN && self.memo_tab()) {
            self.close_row_sheet();
        } else if vk == VK_RETURN {
            self.complete_composition();
            let q = self.query();
            if q.trim().is_empty() {
                self.close_row_sheet();
            } else {
                self.try_add_keyword(&q);
            }
        } else if vk == VK_BACK && empty && !self.memo_tab() {
            self.keyword_backspace(repeat);
        } else {
            // 시트에선 입력 편집만, 모드 바꾸기·곡 고르기는 막음
            return alt || matches!(vk, VK_UP | VK_DOWN | VK_PRIOR | VK_NEXT | VK_APPS | VK_F10 | VK_F2);
        }
        true
    }

    /// 보여 줄 내용이 있으면 그 내용으로 바꾸고, 없으면 직전 내용 그대로 사라짐 (`retarget_panel`)
    /// 히스토리는 열 때마다 고른 탭으로 다시 채움, 키워드·뽑은 기록·프리셋 시트는 닫고 넘어감 (프리셋 이름은 저장 안 함)
    /// 히스토리에선 입력 칸으로 그 탭을 찾고, 나가면 원래 입력·결과·고른 줄로 돌아감
    fn set_view(&mut self, v: View) {
        let from_filter = self.view == View::Filter;
        if self.view == View::Filter && v != View::Filter {
            self.finish_filter_input();
            self.link_rejected = None;
            // 시트 컨트롤 호버가 남으면 같은 컨트롤을 쓰는 결과 쪽 [필터 초기화]가 커서 없이 밝음
            // 필터 버튼 호버는 남김, 버튼으로 닫는 동안 아이콘이 어두워지면 안 됨
            if matches!(self.hover, Hit::FilterControl(_)) {
                self.hover = Hit::None;
            }
        }
        if self.view == View::Exclude && v != View::Exclude {
            self.release_exclude();
        }
        self.close_row_sheet();
        // 메모를 저장 못 하면 시트가 안 닫힘
        if self.view == v || self.memo_tab() {
            return;
        }
        self.preset_fold = None;
        let from_list = self.view.searches_sheet();
        let restore = if from_list {
            // 찾던 글의 조합 중인 글자는 원래 검색어에 안 붙게 버림
            self.preedit.clear();
            self.notify_composition(CPS_CANCEL);
            self.restore_list_query()
        } else {
            None
        };
        if v.searches_sheet() {
            self.begin_list_search(restore);
        }
        self.release_scroll();
        self.scroller_mut().lay(None, false);
        // 필터에서 모은 휠 값이 다시 열 때까지 남지 않게
        self.wheel_acc = 0;
        self.view = v;
        self.end_hotkey_wait();
        if v == View::Settings {
            let scrolled = self.settings_scroll_s.value != 0.0;
            self.settings_scroll_s.reset();
            self.settings_scrolling = false;
            // 사라지던 안내가 맨 위로 돌아간 줄에서 번쩍이지 않게
            self.tips.iter_mut().for_each(|t| t.snap(0.0));
            // 내려 둔 채 나갔으면 커서 아래 컨트롤이 바뀌어서 호버를 다시 봄
            if scrolled {
                self.rehover();
            }
            // 히스토리를 다녀와도 포커스가 남음, 맨 위 칸에서 안 보이면 풂 (안 보이는 토글이 키로 바뀌지 않게)
            if self.kb_focus.is_some_and(|f| self.settings_group(f).1 > self.settings_height()) {
                self.kb_focus = None;
            }
        }
        if v == View::History {
            self.fill_history();
        } else if from_list || (from_filter && v == View::Results) {
            self.search_now();
        }
        if v == View::Results {
            self.kb_focus = None;
            // 키로 나간 경우: 커서가 떠날 때처럼 버튼들이 들어감
            if !self.in_zone {
                self.beads.left();
            }
        }
        self.retarget_panel();
        // 설정으로 가도 고르던 결과 줄이 남게 선택을 결과 목록 기준으로 되돌림
        // 히스토리 시트가 사라지기만 하면 강조가 탭 위로 튀지 않게 그대로 둠, 결과가 다시 나올 때 맞춤
        if from_list && !v.searches_sheet() && self.panel_target() > 0.0 {
            self.sel_of = Sheet::Results;
            self.reset_rows();
            if let Some((row, scroll)) = restore {
                self.restore_row(row, scroll);
            }
        }
        if v == View::Results && self.listing() {
            self.fit_scroll();
            self.scroll_s.snap(self.scroll_s.target);
            self.retarget_selection(true);
        }
    }

    /// 검색에서 뺀 팩 (앱이 불러오고 저장함)
    pub fn hidden_dlc(&self) -> &HashSet<String> {
        self.catalog.hidden_dlc()
    }

    /// 바뀌면 지금 결과·히스토리도 새 후보로 다시 만듦
    pub fn set_hidden_dlc(&mut self, hidden: HashSet<String>) {
        if self.catalog.hidden_dlc() == &hidden {
            return;
        }
        self.catalog.set_hidden_dlc(hidden);
        self.refresh_available();
    }

    pub fn hidden_songs(&self) -> &HashSet<u32> {
        self.catalog.hidden_songs()
    }

    pub fn set_hidden_songs(&mut self, hidden: HashSet<u32>) {
        if self.catalog.hidden_songs() == &hidden {
            return;
        }
        self.catalog.set_hidden_songs(hidden);
        self.refresh_available();
    }

    /// 검색어가 같아도 후보를 다시 계산함
    /// 플레이리스트는 다시 받지 않고 받아 둔 내용으로 줄만 다시 만듦
    fn refresh_available(&mut self) {
        let selected = self.rows().get(self.selected).copied();
        let scroll = self.scroll;
        let query = self.query();
        let result_query = self.list_edit.as_ref().map_or(query.as_str(), |h| h.edit.text()).to_owned();
        self.results = if result_query.trim().is_empty() {
            Vec::new()
        } else if playlist::id(&result_query).is_some() {
            self.playlist_data().map(|data| self.playlist_rows(data)).unwrap_or_default()
        } else {
            self.main_results(&result_query)
        };
        self.bpm_rows = self.catalog.parse_filter(&result_query).is_some_and(|f| f.bpm.is_some());
        self.fill_history();
        if !self.view.searches_sheet() {
            self.searched = query;
        }
        self.refill_rows(selected.filter(|row| self.rows().contains(row)).map(|row| (row, scroll)));
        self.retarget_panel();
    }

    /// 모든 곡의 팩, 게임 차례
    pub(crate) fn all_packs(&self) -> Vec<DlcPack> {
        self.catalog.dlc_packs(&self.songs().iter().map(|s| s.id).collect())
    }

    /// 고를 수 있는 곡이 든 팩, 첫 인식 전엔 없음
    fn owned_packs(&self) -> Vec<DlcPack> {
        self.owned.as_ref().map(|ids| self.catalog.dlc_packs(ids)).unwrap_or_default()
    }

    /// (지금 목록의 팩 수, 그중 꺼 둔 팩 수, 숨긴 곡 수), 찾는 글과 상관없이 전체 목록 기준
    /// 데이터에서 사라진 팩·곡은 설정에만 남기고 안내 숫자에선 뺌
    fn exclude_counts(&self) -> (usize, usize, usize) {
        // 그릴 때마다 세서 팩 이름은 안 만듦
        let packs: HashSet<&str> = self.owned.as_ref().map_or_else(HashSet::new, |ids| {
            self.catalog.songs.iter().filter(|s| ids.contains(&s.id)).map(|s| s.dlc_code.as_str()).collect()
        });
        let off = packs.iter().filter(|&&code| self.hidden_dlc().contains(code)).count();
        let songs = self.catalog.songs.iter().filter(|s| self.hidden_songs().contains(&s.id)).count();
        (packs.len(), off, songs)
    }

    fn exclude_note(&self) -> String {
        let (packs, off, songs) = self.exclude_counts();
        if self.owned.is_none() || (off == 0 && songs == 0) {
            "DLC 구매나 곡 해금 후 다시 인식".into()
        } else if off > 0 && off == packs {
            "모든 DLC 검색 제외".into()
        } else if off > 0 && songs > 0 {
            format!("DLC {off}개, 곡 {songs}개 검색 제외")
        } else if songs > 0 {
            format!("곡 {songs}개 검색 제외")
        } else {
            format!("DLC {off}개 검색 제외")
        }
    }

    fn exclude_summary(&self) -> String {
        let (total, off, songs) = self.exclude_counts();
        if self.exclude_tab == ExcludeTab::Songs {
            return if songs == 0 { NO_HIDDEN_SONGS.into() } else { format!("숨긴 곡 {songs}개") };
        }
        let on = total - off;
        if on == total {
            format!("{total}개 모두 검색")
        } else if on == 0 {
            format!("{total}개 모두 제외")
        } else {
            format!("{total}개 중 {on}개 검색")
        }
    }

    fn exclude_empty_text(&self) -> Option<(&'static str, Option<&'static str>)> {
        if self.exclude_rows.iter().any(|r| r.removal.is_none()) {
            return None;
        }
        match (self.exclude_tab, self.exclude_filtered) {
            (ExcludeTab::Songs, false) => Some((NO_HIDDEN_SONGS, Some("위 검색창에서 곡을 찾아 숨길 수 있어요"))),
            (ExcludeTab::Songs, true) => Some((NO_MATCH, None)),
            (ExcludeTab::Dlc, true) => Some(("일치하는 DLC 없음", None)),
            _ => None,
        }
    }

    /// 기다리던 검색을 끝내야 보관한 입력과 결과가 일치함
    fn open_exclude(&mut self) {
        if self.owned.is_none() || self.view == View::Exclude {
            return;
        }
        self.finish_input();
        self.search_now();
        self.set_view(View::Exclude);
        self.fill_exclude();
        self.hover = Hit::None;
    }

    /// 키로 열었으면 설정의 검색 제외 버튼에 포커스가 남음
    fn close_exclude(&mut self) {
        self.set_view(View::Settings);
        self.hover = Hit::None;
    }

    /// 검색 제외 시트에서 화살표로 고른 줄이 있으면 Space는 그 줄 토글, 없으면 찾는 글의 공백
    fn space_toggles_row(&self) -> bool {
        self.view == View::Exclude && self.exclude_focus.is_some()
    }

    fn space_presses_setting(&self) -> bool {
        self.view == View::Settings && self.kb_focus.is_some()
    }

    /// 잘못 붙여넣었다는 설명을 읽을 만큼 보였으면 지움, 지웠으면 참
    pub fn expire_rejected(&mut self, now: Instant) -> bool {
        let expired = self.link_rejected.is_some_and(|(_, at)| now.saturating_duration_since(at) >= link::REJECTED);
        if expired {
            self.link_rejected = None;
        }
        expired
    }

    /// 필터 시트에서 Space는 포커스가 있는 컨트롤을 누름
    fn space_presses_filter(&self) -> bool {
        self.view == View::Filter && self.filter_sheet.focus.is_some()
    }

    /// 처리하지 않은 편집 키는 입력 칸의 공통 처리로 넘김
    fn exclude_key(&mut self, vk: VIRTUAL_KEY, repeat: bool) -> Option<Action> {
        if self.view != View::Exclude {
            return None;
        }
        if matches!(vk, VK_UP | VK_DOWN | VK_RETURN | VK_SPACE) {
            self.search_now();
        }
        if vk == VK_SPACE && !repeat {
            self.space_held = self.space_toggles_row();
        }
        Some(match vk {
            VK_ESCAPE => {
                self.close_exclude();
                Action::None
            }
            VK_UP | VK_DOWN => {
                self.move_exclude(if vk == VK_UP { -1 } else { 1 });
                Action::None
            }
            VK_RETURN | VK_SPACE if vk == VK_RETURN || self.space_toggles_row() || self.space_held => {
                if repeat {
                    Action::None
                } else if let Some(i) = self.exclude_focus {
                    self.toggle_exclude(i)
                } else {
                    self.move_exclude(0);
                    Action::None
                }
            }
            VK_PRIOR | VK_NEXT => Action::None,
            _ => return None,
        })
    }

    /// 입력이 비었을 때만 방향키로 탭 이동
    fn arrow_tab(&mut self, right: bool) -> bool {
        match self.view {
            View::History => {
                let index = self.history_tab as usize;
                let next = if right {
                    (index + 1).min(HistoryTab::ALL.len() - 1)
                } else {
                    index.saturating_sub(1)
                };
                self.set_history_tab(HistoryTab::ALL[next]);
            }
            View::Exclude => self.set_exclude_tab(ExcludeTab::ALL[right as usize]),
            View::Keywords => self.set_memo_tab(right),
            _ => return false,
        }
        true
    }

    /// 탭은 제자리, 요약과 줄 목록만 겹쳐 바꾸고 높이는 같이 움직임 (히스토리 탭과 같음)
    fn set_exclude_tab(&mut self, tab: ExcludeTab) {
        if self.exclude_tab == tab {
            return;
        }
        self.preedit.clear();
        self.notify_composition(CPS_CANCEL);
        self.clear_input();
        self.exclude_tab = tab;
        self.list_swap.swap();
        self.fill_exclude();
    }

    fn exclude_on(&self, kind: &ExcludeKind) -> bool {
        match kind {
            ExcludeKind::Dlc(pack) => !self.hidden_dlc().contains(&pack.code),
            ExcludeKind::Song(i) => !self.hidden_songs().contains(&self.catalog.songs[*i].id),
        }
    }

    fn fill_exclude(&mut self) {
        self.release_exclude();
        let query = self.query();
        let q = query.trim();
        self.exclude_filtered = !q.is_empty();
        let kinds: Vec<_> = match self.exclude_tab {
            ExcludeTab::Dlc => {
                let q = q.to_lowercase();
                self.owned_packs().into_iter().filter(|p| p.name.to_lowercase().contains(&q)).map(ExcludeKind::Dlc).collect()
            }
            ExcludeTab::Songs => {
                let songs = if q.is_empty() {
                    let mut songs: Vec<_> = self.catalog.songs.iter().enumerate()
                        .filter(|(_, s)| self.hidden_songs().contains(&s.id)).map(|(i, _)| i).collect();
                    songs.sort_by_cached_key(|&i| self.catalog.songs[i].name.to_lowercase());
                    songs
                } else {
                    self.catalog.search_owned(q, LIMIT, self.owned.as_ref())
                };
                songs.into_iter().map(ExcludeKind::Song).collect()
            }
        };
        self.exclude_rows = kinds.into_iter().map(|kind| {
            let mut motion = ToggleMotion::new();
            motion.snap(self.exclude_on(&kind));
            ExcludeRow { kind, motion, removal: None }
        }).collect();
        self.searched = query;
        self.exclude_focus = None;
        // 옛 목록 줄 자리에서 미끄러져 오지 않게 새 줄에 바로 생김
        self.exclude_hl = None;
        self.exclude_scroll_s.reset();
        self.retarget_panel();
    }

    fn toggle_exclude(&mut self, i: usize) -> Action {
        // 입력이 아직 목록에 반영되지 않았으면 지난 줄을 바꾸지 않음
        if self.search_now() {
            return Action::None;
        }
        let Some(row) = self.exclude_rows.get(i).filter(|r| r.removal.is_none()) else { return Action::None };
        let on = match &row.kind {
            ExcludeKind::Dlc(pack) => self.catalog.toggle_dlc(&pack.code),
            ExcludeKind::Song(song) => {
                let id = self.catalog.songs[*song].id;
                self.catalog.toggle_song(id)
            }
        };
        let row = &mut self.exclude_rows[i];
        // 곡 줄은 버튼이라 노브 없이 글 밝기만 바뀜
        if matches!(row.kind, ExcludeKind::Song(_)) {
            row.motion.tint.go(on as u8 as f32, QUICK_SECS, QUICK_EASE);
        } else {
            row.motion.go(on);
        }
        self.fit_exclude_scroll(i);
        if self.exclude_tab == ExcludeTab::Songs && on && !self.exclude_filtered {
            if self.exclude_down == Some(i) {
                self.release_exclude();
            }
            let collapse = self.exclude_rows.iter().filter(|r| r.removal.is_none()).count() > 1;
            self.exclude_rows[i].removal = Some(if collapse { RowFold::new() } else { RowFold::fade_out() });
            if self.exclude_focus == Some(i) {
                self.exclude_focus = (i + 1..self.exclude_rows.len()).find(|&j| self.exclude_rows[j].removal.is_none())
                    .or_else(|| (0..i).rev().find(|&j| self.exclude_rows[j].removal.is_none()));
            }
            self.hover = Hit::Inside;
        }
        self.refresh_available();
        Action::Choice
    }

    /// 첫 화살표는 첫 컨트롤로, 못 쓰는 칸은 양쪽으로 건너뜀
    fn move_settings(&mut self, d: i32) {
        let Some(current) = self.kb_focus else {
            self.focus_settings(FOCUS_MODE);
            return;
        };
        let mut next = current as i32 + d;
        while (FOCUS_MODE as i32..=FOCUS_AUTO_RECORD as i32).contains(&next) {
            let focus = next as usize;
            if (focus == FOCUS_EXCLUDE && self.owned.is_none()) || Toggle::focused(focus).and_then(|t| self.toggle_unavailable(t)).is_some() {
                next += d;
                continue;
            }
            self.focus_settings(focus);
            break;
        }
    }

    /// 포커스 묶음이 보이는 칸을 벗어나면 위아래 16 여유를 두고 따라감
    fn focus_settings(&mut self, focus: usize) {
        self.kb_focus = Some(focus);
        self.settings_scroll_s.reveal(self.settings_group(focus), self.px(16.0), self.settings_height(), self.settings_scroll_max());
    }

    /// 멈추면 목표 정수 px에 딱 맞춤, 멈춘 프레임까지 움직인 걸로 쳐서 마지막 자리에서도 호버를 다시 봄
    fn step_settings_scroll(&mut self, dt: f32) {
        self.settings_scrolling = self.settings_scroll_s.step(dt);
    }

    /// 고른 줄이 보이게 스크롤
    fn move_exclude(&mut self, d: i32) {
        let active = |i: &usize| self.exclude_rows[*i].removal.is_none();
        let next = match self.exclude_focus {
            Some(i) if d > 0 => (i + 1..self.exclude_rows.len()).find(active).or(Some(i)),
            Some(i) if d < 0 => (0..i).rev().find(active).or(Some(i)),
            Some(i) => Some(i),
            None => (0..self.exclude_rows.len()).find(active),
        };
        let Some(i) = next else { return };
        self.exclude_focus = Some(i);
        self.hover = Hit::Inside;
        self.fit_exclude_scroll(i);
    }

    fn exclude_scroll_max(&self) -> f32 {
        (self.exclude_content_h() - self.exclude_list_h()).max(0.0).round()
    }

    fn fit_exclude_scroll(&mut self, i: usize) {
        let top = self.exclude_row_top(i);
        self.exclude_scroll_s.reveal((top, top + self.exclude_row_h(i)), 0.0, self.exclude_list_h(), self.exclude_scroll_max());
    }

    fn step_exclude_rows(&mut self, dt: f32) {
        if !self.exclude_rows.iter().any(|r| r.removal.is_some()) {
            return;
        }
        let before = self.panel_target();
        for row in &mut self.exclude_rows {
            if let Some(removal) = &mut row.removal {
                removal.step(dt);
            }
        }
        for i in (0..self.exclude_rows.len()).rev() {
            if self.exclude_rows[i].removal.is_some_and(RowFold::done) {
                self.exclude_rows.remove(i);
                let shifted = |at: Option<usize>| at.filter(|&j| j != i).map(|j| j - usize::from(j > i));
                self.exclude_focus = shifted(self.exclude_focus);
                self.exclude_down = shifted(self.exclude_down);
                self.hover = match self.hover {
                    Hit::ExcludeRow(j) => shifted(Some(j)).map_or(Hit::Inside, Hit::ExcludeRow),
                    Hit::ExcludeButton(j) => shifted(Some(j)).map_or(Hit::Inside, Hit::ExcludeButton),
                    hit => hit,
                };
            }
        }
        let end = self.exclude_scroll_max();
        self.exclude_scroll_s.target = self.exclude_scroll_s.target.min(end);
        self.exclude_scroll_s.value = self.exclude_scroll_s.value.min(end);
        if let Some(i) = self.exclude_focus {
            self.fit_exclude_scroll(i);
        }
        if self.view == View::Exclude && self.sheet == Sheet::Exclude {
            self.follow_rows(before, dt);
        }
    }

    /// 검색 제외·프리셋 줄 모션을 `dt`만큼
    /// 줄 모션을 버리면 (탭·보기 바꿈, 목록 다시 채움) 줄을 따라 움직이던 판 빠르기를 판 스프링이 이어받음, 안 그러면 판이 멈칫함
    fn step_row_motion(&mut self, dt: f32) {
        let carried = self.row_panel_speed.take();
        self.step_exclude_rows(dt);
        self.step_preset_motion(dt);
        if self.row_panel_speed.is_none() {
            self.panel_h.velocity += carried.unwrap_or(0.0);
        }
    }

    /// 줄이 접히는 만큼 판 높이를 같은 프레임에 옮김, `before`는 줄을 움직이기 전 판 목표
    /// 줄이 판 스프링으로 움직여서 판도 시트를 바꿀 때와 같은 빠르기, 판 스프링으로 한 번 더 쫓으면 늦어지고 판이 먼저 줄면 아래 줄이 잘림
    fn follow_rows(&mut self, before: f32, dt: f32) {
        let target = self.panel_target();
        self.panel_h.value += target - before;
        self.panel_h.target = target;
        self.row_panel_speed = Some(if dt > 0.0 { (target - before) / dt } else { 0.0 });
    }

    /// 내용이 스크롤로 움직이면 커서 아래를 다시 호버
    /// 검색 제외 목록은 화살표로 고른 동안 그대로, 설정은 스크롤한 뒤에만 (시트가 나타날 땐 커서를 움직여야 호버)
    fn refresh_scroll_hover(&mut self) {
        let follow = match self.view {
            View::Exclude => self.exclude_focus.is_none(),
            View::Settings => self.settings_scrolling,
            _ => false,
        };
        if follow {
            self.rehover();
        }
    }

    /// 커서는 그대로인데 아래 내용이 바뀜
    fn rehover(&mut self) {
        if let Some((x, y)) = self.last_mouse.filter(|_| self.tracking) {
            self.hover = self.hit(x as f32, y as f32);
        }
    }

    fn release_exclude(&mut self) {
        if let Some(i) = self.exclude_down.take() {
            if matches!(self.exclude_rows[i].kind, ExcludeKind::Dlc(_)) {
                self.exclude_rows[i].motion.release();
            }
            unsafe { let _ = ReleaseCapture(); }
        }
    }

    /// 탭 (세그먼트): 히스토리 탭처럼 양 끝이 줄 강조와 같음, 첫 줄 띠 아래 8에 높이 32, 바로 아래부터 줄 목록
    fn sheet_tabs_rect(&self) -> D2D_RECT_F {
        sheet_tabs_rect(self.sheet_geom().rect, self.scale)
    }

    /// 스크롤되는 목록은 판 끝에서 잘려야 안쪽에 빈 선이 생기지 않음
    fn exclude_clip(&self) -> D2D_RECT_F {
        let top = self.panel_top() + self.px(lay::EXCLUDE_TOP) + self.px(lay::PAD);
        let bottom = self.panel_top() + self.panel_h.value;
        rect(self.px(lay::MARGIN) + self.px(lay::PAD), top, self.px(lay::MARGIN + lay::W) - self.px(lay::PAD),
            if self.exclude_scroll_max() > 0.0 { bottom } else { (top + self.exclude_list_h()).min(bottom) })
    }

    fn exclude_row_h(&self, i: usize) -> f32 {
        self.px(self.exclude_tab.row_height()) * self.exclude_rows[i].removal.map_or(1.0, RowFold::height)
    }

    fn exclude_row_top(&self, i: usize) -> f32 {
        (0..i).map(|j| self.exclude_row_h(j)).sum()
    }

    fn exclude_content_h(&self) -> f32 {
        if self.exclude_rows.iter().all(|r| r.removal.is_some()) {
            0.0
        } else {
            self.exclude_row_top(self.exclude_rows.len())
        }
    }

    fn exclude_bottom_pad(&self) -> f32 {
        (self.px(lay::EXCLUDE_LIST_H) - self.exclude_content_h()).clamp(0.0, self.px(lay::PAD))
    }

    /// 다 편 패널에서 줄이 차지하는 높이, 최대 높이를 넘으면 스크롤 (줄이 없으면 빈 목록 문구 띠)
    fn exclude_list_h(&self) -> f32 {
        let height = self.exclude_content_h();
        if height == 0.0 { self.px(lay::EXCLUDE_EMPTY_H) } else { height.min(self.px(lay::EXCLUDE_LIST_H)) }
    }

    /// 강조할 검색 제외 줄: 화살표로 고른 줄, 없으면 커서 아래 줄 (지워지는 줄은 빼고)
    fn exclude_lit(&self) -> Option<usize> {
        let hovered = match self.hover {
            Hit::ExcludeRow(j) | Hit::ExcludeButton(j) => Some(j),
            _ => None,
        };
        let i = self.exclude_focus.or(hovered)?;
        self.exclude_rows.get(i).filter(|r| r.removal.is_none()).map(|_| i)
    }

    /// 검색 제외 줄 강조를 고른 줄로 보냄, 없다가 생기면 그 자리에 바로
    /// 위 줄이 접히는 동안엔 접힌 뒤 자리에서 기다림, 움직이는 줄을 쫓으면 아래로 내려갔다 돌아옴
    fn step_exclude_highlight(&mut self, dt: f32) {
        let row_h = self.px(self.exclude_tab.row_height());
        let rest_top = |i: usize| (0..i).filter(|&j| self.exclude_rows[j].removal.is_none()).count() as f32 * row_h;
        let top = self.exclude_lit().filter(|_| self.view == View::Exclude).map(rest_top);
        self.exclude_hl = top.map(|top| match self.exclude_hl {
            Some(mut s) => {
                s.target = top;
                s.step(dt);
                s
            }
            None => Spring { value: top, target: top, ..SEL_SPRING },
        });
    }

    /// 그리는 자리, 접히는 줄 아래도 글과 버튼이 따로 안 떨리게 정수 픽셀
    /// 접힌 높이와 스크롤을 따로 맞추면 둘이 같이 바뀔 때 1 px씩 되튐
    fn exclude_row_rect(&self, i: usize) -> D2D_RECT_F {
        let clip = self.exclude_clip();
        // 아래쪽도 다음 줄 위쪽과 같은 식이어야 소수 오차로 1 px 안 벌어짐
        let top = |i| (clip.top + self.exclude_row_top(i) - self.exclude_scroll_s.value).round();
        rect(clip.left, top(i), clip.right, top(i + 1))
    }

    fn exclude_control_rect(&self, i: usize) -> D2D_RECT_F {
        let row = self.exclude_row_rect(i);
        let right = self.px(lay::MARGIN + lay::W - lay::INSET);
        // 접히는 동안 버튼 글이 바탕과 따로 안 떨리게 옮긴 만큼만 맞춤
        let full = self.px(self.exclude_tab.row_height());
        let cy = row.top + full / 2.0 + ((row.bottom - row.top - full) / 2.0).round();
        let (w, half) = if self.exclude_rows[i].kind.song().is_some() {
            (self.px(lay::BUTTON_W), self.px(lay::BUTTON_H) / 2.0)
        } else {
            (self.px(lay::TOGGLE_W), self.px(lay::TOGGLE_H / 2.0))
        };
        rect(right - w, cy - half, right, cy + half)
    }

    /// 빠지는 줄은 누른 버튼 글자 그대로 흐려짐
    fn exclude_button_label(&self, i: usize) -> &'static str {
        let row = &self.exclude_rows[i];
        if row.removal.is_none() && self.exclude_on(&row.kind) { "숨기기" } else { "숨김 해제" }
    }

    fn exclude_empty_alpha(&self) -> f32 {
        1.0 - self.exclude_rows.iter().filter_map(|r| r.removal).map(|r| r.alpha).fold(0.0, f32::max)
    }

    fn exclude_bands(&self) -> impl Iterator<Item = (usize, D2D_RECT_F)> + '_ {
        let clip = self.exclude_clip();
        let mut offset = 0.0;
        (0..self.exclude_rows.len()).map(move |i| {
            let top = clip.top + offset - self.exclude_scroll_s.value;
            let height = self.exclude_row_h(i);
            offset += height;
            (i, rect(clip.left, top, clip.right, top + height))
        })
    }

    fn exclude_at(&self, x: f32, y: f32) -> Option<usize> {
        let clip = self.exclude_clip();
        // 아래 경계는 안 그린 다음 줄의 첫 픽셀이라 뺌
        if !inside(&clip, x, y) || y >= clip.bottom {
            return None;
        }
        self.exclude_bands().find_map(|(i, r)| {
            (self.exclude_rows[i].removal.is_none() && y >= r.top && y < r.bottom).then_some(i)
        })
    }

    /// 목록 자리에 걸치는 줄
    fn exclude_shown(&self) -> Vec<usize> {
        let clip = self.exclude_clip();
        self.exclude_bands().filter_map(|(i, r)| (r.bottom > clip.top && r.top < clip.bottom).then_some(i)).collect()
    }

    /// 머리: 제목·완료 버튼과 탭, 탭마다 바뀌는 요약과 줄 목록은 따로 그림 (`draw_exclude_list`)
    /// 16 정렬선의 글자는 설정 시트처럼 잉크를 맞춤, 설정과 겹쳐 바꿀 때 같은 "검색" 글자가 안 번짐
    fn draw_exclude_head(&self) -> Result<()> {
        let (g, f) = (self.gfx.as_ref().unwrap(), self.fonts.as_ref().unwrap());
        let done = self.done_button();
        let left = self.px(lay::MARGIN + lay::INSET);
        let title = g.layout(EXCLUDE_TITLE, &f.title, done.left - left, self.px(19.0))?;
        unsafe {
            g.dc.DrawTextLayout(gfx::pt(left - BEARING, self.panel_top() + self.px(lay::PAD + lay::TITLE_Y)), &title, &g.brush(TEXT)?, D2D1_DRAW_TEXT_OPTIONS_NONE);
        }
        draw_button(g, &f.item, done, DONE_LABEL, self.hover == Hit::DoneExclude, self.scale)?;
        draw_segments(g, f, self.sheet_tabs_rect(), &["DLC", "숨긴 곡"], self.seg[SEG_EXCLUDE].ends(), lay::PANEL_R - lay::PAD, self.scale)
    }

    /// 탭마다 바뀌는 요약과 줄 목록, 줄이 없으면 빈 목록 띠 가운데에 문구
    /// `shown`은 목록 자리에 걸치는 줄과 그 곡 재킷 (`exclude_shown`)
    fn draw_exclude_list(&self, shown: &[(usize, Option<ID2D1Bitmap1>)]) -> Result<()> {
        let (g, f) = (self.gfx.as_ref().unwrap(), self.fonts.as_ref().unwrap());
        let dc = &g.dc;
        let left = self.px(lay::MARGIN + lay::INSET);
        {
            let mut live = self.live.borrow_mut();
            let line = &mut live.exclude[(self.exclude_tab == ExcludeTab::Songs) as usize];
            line.show(&self.exclude_summary(), false, 0, self.frame_no);
            let pen = Pen { g, font: &f.sub, scale: self.scale, tones: &[FAINT], width: self.done_button().left - left - self.px(12.0), align: Align::Left };
            unsafe { line.draw(&pen, gfx::pt(left - BEARING, self.panel_top() + self.px(lay::PAD + lay::SUB_Y)))? };
        }
        let clip = self.exclude_clip();
        unsafe { dc.PushAxisAlignedClip(&clip, D2D1_ANTIALIAS_MODE_ALIASED) };
        let result = (|| -> Result<()> {
            if let Some((title, sub)) = self.exclude_empty_text() {
                unsafe { dc.PushLayer(&gfx::layer(self.exclude_empty_alpha(), None), None) };
                let result = self.draw_empty(clip, (title, sub));
                unsafe { dc.PopLayer() };
                result?;
            }
            // 강조는 줄마다 칠하지 않고 하나를 미끄러지게 그림 (`exclude_hl`)
            if let (Some(i), Some(hl)) = (self.exclude_lit(), self.exclude_hl) {
                let r = self.exclude_row_rect(i);
                // 줄에 붙은 뒤에는 그 줄을 그린 자리와 같음
                let top = (clip.top + hl.target - self.exclude_scroll_s.value).round() + hl.value - hl.target;
                unsafe { dc.FillRoundedRectangle(&rounded(rect(r.left, top, r.right, top + (r.bottom - r.top)), self.px(lay::PANEL_R - lay::PAD)), &g.brush(white(FILL_HOVER))?) };
            }
            for (i, jacket) in shown {
                let row = &self.exclude_rows[*i];
                if let Some(removal) = &row.removal {
                    if removal.alpha <= 0.0 { continue; }
                    unsafe {
                        dc.PushAxisAlignedClip(&self.exclude_row_rect(*i), D2D1_ANTIALIAS_MODE_ALIASED);
                        dc.PushLayer(&gfx::layer(removal.alpha, None), None);
                    }
                    let result = self.draw_exclude_row(*i, jacket.as_ref());
                    unsafe {
                        dc.PopLayer();
                        dc.PopAxisAlignedClip();
                    }
                    result?;
                } else {
                    self.draw_exclude_row(*i, jacket.as_ref())?;
                }
            }
            Ok(())
        })();
        unsafe { dc.PopAxisAlignedClip() };
        result?;
        self.exclude_scroll_s.draw(g)
    }

    /// 빈 목록 띠 가운데에 문구, 아랫줄이 있으면 두 줄 묶음을 가운데에 두고 사이 6
    fn draw_empty(&self, clip: D2D_RECT_F, (title, sub): (&str, Option<&str>)) -> Result<()> {
        let (g, f) = (self.gfx.as_ref().unwrap(), self.fonts.as_ref().unwrap());
        let (w, h) = (clip.right - clip.left, self.px(lay::EXCLUDE_EMPTY_H));
        let gap = self.px(6.0);
        let lines = [Some((title, &f.item, SUB)), sub.map(|s| (s, &f.sub, FAINT))];
        let mut placed = Vec::new();
        for (text, font, ink) in lines.into_iter().flatten() {
            let l = g.layout(text, font, w, h)?;
            let mut m = DWRITE_TEXT_METRICS::default();
            unsafe {
                l.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER)?;
                l.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_NEAR)?;
                l.GetMetrics(&mut m)?;
            }
            placed.push((l, m.height, ink));
        }
        let total = placed.iter().map(|(_, lh, _)| lh).sum::<f32>() + gap * (placed.len() - 1) as f32;
        let mut y = clip.top + ((h - total) / 2.0).round();
        for (l, lh, ink) in placed {
            unsafe { g.dc.DrawTextLayout(gfx::pt(clip.left, y), &l, &g.brush(ink)?, D2D1_DRAW_TEXT_OPTIONS_NONE) };
            y += lh + gap;
        }
        Ok(())
    }

    /// 켜진 줄은 결과 줄과 같은 색, 꺼 둔 줄은 글이 다 흐리고 곡 재킷은 반투명, 그 사이는 토글 색을 따라 섞음
    fn draw_exclude_row(&self, i: usize, jacket: Option<&ID2D1Bitmap1>) -> Result<()> {
        let (g, f) = (self.gfx.as_ref().unwrap(), self.fonts.as_ref().unwrap());
        let row = &self.exclude_rows[i];
        let r = self.exclude_row_rect(i);
        let on = alpha_step(row.motion.tint.value());
        let ink = |c: D2D1_COLOR_F| g.brush(white(FAINT.a + (c.a - FAINT.a) * on));
        let (title_b, sub_b, faint) = (ink(TEXT)?, ink(SUB)?, g.brush(FAINT)?);
        let control = self.exclude_control_rect(i);
        match &row.kind {
            ExcludeKind::Dlc(pack) => {
                let left = self.px(lay::MARGIN + lay::INSET);
                let count = format!("{}곡", pack.count);
                let count_w = self.measure(&count, |f| &f.sub).ceil();
                let name_w = self.measure(&pack.name, |f| &f.item_bold).ceil()
                    .min((control.left - self.px(24.0) - count_w - left).max(0.0));
                let count_x = left + name_w + self.px(8.0);
                self.text_line(&pack.name, &f.item_bold, r.top, r.bottom - r.top, &title_b, (left, left + name_w))?;
                self.text_line(&count, &f.sub, r.top, r.bottom - r.top, &faint, (count_x, count_x + count_w))?;
            }
            ExcludeKind::Song(s) => {
                let song = &self.catalog.songs[*s];
                if let Some(bmp) = jacket {
                    draw_jacket(g, bmp, &self.jacket_slot(r.top), 0.5 + 0.5 * on)?;
                }
                self.draw_row_text(r.top, control.left - self.px(16.0), &song.name, &song.composer, self.sub_tail(song, false).as_deref().map(|t| (t, 0)), (&title_b, &sub_b))?;
            }
        }
        if row.kind.song().is_some() {
            let pressed = self.exclude_focus == Some(i) || self.exclude_down == Some(i) || self.hover == Hit::ExcludeButton(i);
            draw_button(g, &f.item, control, self.exclude_button_label(i), pressed, self.scale)
        } else {
            let m = &row.motion;
            draw_toggle(g, control, m.values(), self.exclude_lit() == Some(i), self.scale)
        }
    }

    fn toggle_settings(&mut self) {
        self.set_view(if matches!(self.view, View::Settings | View::Exclude) { View::Results } else { View::Settings });
    }

    fn toggle_history(&mut self) {
        self.set_view(if self.view == View::History { View::Results } else { View::History });
    }

    /// 히스토리·검색 제외 시트 안에서 찾기 시작: 지금 입력·검색어·고른 결과 줄을 보관하고 입력 칸을 비움
    /// 조합 중인 글자는 원래 검색어에 넣어 둠
    fn begin_list_search(&mut self, restore: Option<(Row, usize)>) {
        self.finish_input();
        self.list_edit = Some(SavedQuery {
            edit: std::mem::take(&mut self.edit),
            searched: std::mem::take(&mut self.searched),
            // 다른 목록 시트로 넘어가도 처음 고른 결과 줄을 이어 감
            // 사본 없이 응답을 기다리는 플레이리스트면 응답 뒤에 고르려던 줄
            row: restore
                .or_else(|| self.playlist.as_ref().and_then(|p| p.restore))
                .or_else(|| self.results.get(self.selected).copied().map(|row| (row, self.scroll))),
        });
        self.clear_input();
    }

    /// 시트를 열기 전 입력·검색어·결과 선택으로 돌아감
    /// 검색창을 닫거나 다시 열 때도 불림, 찾던 글이 검색어로 남지 않게
    fn restore_list_query(&mut self) -> Option<(Row, usize)> {
        let h = self.list_edit.take()?;
        self.restore_saved_query(h)
    }

    /// 시트·히스토리에서 찾던 글을 다 버리고 원래 입력·검색어로 되돌림
    fn restore_queries(&mut self) {
        self.filter_sheet.rate_edit = None;
        // 히스토리에서 연 시트가 보관한 건 히스토리에서 찾던 글이라 먼저 되돌려야 원래 검색어가 남음
        self.restore_roll_query();
        self.restore_keyword_query();
        self.restore_preset_query();
        self.restore_list_query();
    }

    /// 보관한 입력·검색어로 되돌리고 그때 고르던 줄을 돌려줌
    fn restore_saved_query(&mut self, saved: SavedQuery) -> Option<(Row, usize)> {
        self.clear_input();
        self.edit = saved.edit;
        self.seen = self.edit.text().to_owned();
        self.searched = saved.searched;
        saved.row
    }

    /// 히스토리 탭을 바꾸면 목록과 선택을 처음부터 맞춤
    /// 탭은 제자리, 줄 목록만 겹쳐 바꾸고 높이는 같이 움직임
    fn set_history_tab(&mut self, tab: HistoryTab) {
        if self.history_tab == tab {
            return;
        }
        self.preset_fold = None;
        self.history_tab = tab;
        self.list_swap.swap();
        self.fill_history();
        self.retarget_panel();
    }

    /// 버튼이 열린 것으로 보이는 보기, 히스토리에서 연 키워드·뽑은 기록 시트는 히스토리 안의 한 단계라 히스토리
    /// 프리셋 시트는 늘 히스토리에서 엶
    fn bead_view(&self) -> View {
        if self.view == View::Exclude {
            return View::Settings;
        }
        if self.view == View::Preset {
            return View::History;
        }
        if let Some(r) = &self.roll_edit {
            return r.from;
        }
        match &self.keyword_edit {
            Some(k) if self.view == View::Keywords => k.from,
            _ => self.view,
        }
    }

    /// 새 단축키를 기다림 (설정 보기에서만, 거기선 조합 중인 글자가 없음)
    /// 한글 IME가 키를 가져가지 않게 그동안 입력 컨텍스트를 뗌
    fn start_hotkey_wait(&mut self) {
        if self.hotkey_wait.is_some() {
            return;
        }
        self.hotkey_wait = Some(unsafe { ImmAssociateContext(self.hwnd, HIMC::default()) });
        self.hotkey_note = None;
    }

    /// 기다림을 끝내고 입력 컨텍스트를 되돌림 (받음, 취소, 다른 데를 누름, 포커스를 잃음, 닫힘)
    fn end_hotkey_wait(&mut self) {
        if let Some(imc) = self.hotkey_wait.take() {
            unsafe {
                ImmAssociateContext(self.hwnd, imc);
            }
        }
        self.hotkey_note = None;
    }

    pub fn waiting_hotkey(&self) -> bool {
        self.hotkey_wait.is_some()
    }

    /// 기다리는 중 누른 조합: 받을 수 있으면 `Action::Hotkey`, 아니면 이유를 잠깐 보여 주고 계속 기다림
    /// 지금 단축키를 그대로 누르면 바꿀 것 없이 끝냄
    pub fn take_hotkey(&mut self, mods: HOT_KEY_MODIFIERS, vk: VIRTUAL_KEY) -> Action {
        match (Hotkey { mods, vk }).check() {
            Ok(k) if k == self.hotkey => {
                self.end_hotkey_wait();
                Action::None
            }
            Ok(k) => Action::Hotkey(k),
            Err(why) => {
                self.hotkey_note = Some((why, Instant::now()));
                Action::None
            }
        }
    }

    /// 새 단축키를 등록해 본 결과, 다른 프로그램이 쓰고 있으면 이유를 보여 주고 계속 기다림
    pub fn hotkey_result(&mut self, k: Hotkey, ok: bool) {
        if ok {
            self.hotkey = k;
            self.end_hotkey_wait();
        } else {
            self.hotkey_note = Some(("다른 프로그램이 쓰는 단축키", Instant::now()));
        }
    }

    /// 입력 글이나 캐럿을 바꾸면 바를 따라 돌아오던 동작을 끝내고 캐럿을 다시 보임
    fn input_changed(&mut self) {
        self.text_return = None;
        self.caret_t0 = Instant::now();
    }

    /// 입력한 글이 바뀜: 글은 바로 보이고 결과는 입력이 멈춘 뒤에 바뀜 (`queue_search`)
    fn requery(&mut self, edit: Edit) {
        self.input_changed();
        if self.view == View::History && self.history_tab == HistoryTab::Presets {
            self.seen = self.query();
            self.ended = None;
            // 공백만 쳤거나 찾아도 같은 줄이면 접히던 띠도 이어감
            // 줄이 바뀌면 버려야 줄을 따라가던 판 빠르기를 판 스프링이 이어받음
            if self.fill_history() {
                self.preset_fold = None;
            }
            self.retarget_panel();
            return;
        }
        if self.view == View::Filter {
            return;
        }
        // 키워드·프리셋 이름 입력은 검색하지 않음, 키워드는 안내 문구만 지움
        if matches!(self.view, View::Keywords | View::Preset) {
            self.set_keyword_note(None);
            return;
        }
        // 입력하면 글이 바뀌고, 그대로 확정된 글자는 글을 안 바꿈
        // IME가 먼저 조합을 끝낸 경우도 같음 (끝내기 전 글과 비교)
        let was = match (edit, self.ended.take()) {
            (Edit::Result, Some(before_end)) => before_end,
            _ => std::mem::take(&mut self.seen),
        };
        self.seen = self.query();
        let typing = match edit {
            Edit::Ended => {
                self.ended = Some(was);
                false
            }
            _ => self.seen != was,
        };
        if typing && self.view == View::Exclude {
            self.exclude_focus = None;
        }
        if typing && self.view == View::Settings {
            // 설정에서 입력하면 그 글로 결과 화면으로 돌아감
            // 설정이 쓰는 키로 확정된 글자나 아직 기다리는 검색이면 그대로 둠
            self.search_now();
            if !self.searched.is_empty() {
                self.set_view(View::Results);
            }
            return;
        }
        // 쳤다가 지웠거나 글자가 그대로 확정되면 결과와 선택 유지
        queue_search(self.hwnd, self.query() != self.searched);
    }

    /// 키로 다 지웠으면 결과를 기다리지 않고 바로 사라지게 함
    /// 글이 잠깐 비는 건 IME가 글자를 넘길 때뿐 (`requery`)
    fn fade_if_cleared(&mut self) {
        if self.query().is_empty() {
            self.search_now();
        }
    }

    /// 결과를 입력한 글에 맞춤, 입력이 멈출 때와 결과를 쓰기 전 (Enter, 화살표, 클릭, 휠)
    /// 바뀌었으면 true
    fn search_now(&mut self) -> bool {
        unsafe {
            let _ = KillTimer(Some(self.hwnd), TIMER_SEARCH);
        }
        if matches!(self.view, View::Keywords | View::Preset | View::Filter) {
            return false; // 키워드·프리셋·필터 시트에선 결과 그대로
        }
        let q = self.query();
        if q == self.searched {
            return false;
        }
        let was = (self.sheet, self.blank());
        // 히스토리에선 결과는 그대로 두고 그 탭 안에서만 찾음
        // 검색어를 지우면 사라지는 동안 지난 결과를 시트에 남겨 둠
        if self.view == View::Rolls {
            self.fill_rolls();
        } else if self.view == View::Exclude {
            self.fill_exclude();
        } else if self.view == View::History {
            self.fill_history();
        } else if !q.trim().is_empty() && self.owned.is_some() {
            if let Some(id) = playlist::id(&q) {
                self.begin_playlist(id);
            } else {
                self.playlist = None;
                self.playlist_request = None;
                self.results = self.main_results(&q);
            }
            self.bpm_rows = self.catalog.parse_filter(&q).is_some_and(|f| f.bpm.is_some());
            if self.sel_of == Sheet::Results {
                self.reset_rows();
            }
        }
        self.searched = q;
        self.retarget_panel();
        // 안내 글과 줄 목록이 서로 바뀌면 탭을 바꿀 때처럼 겹쳐 바꿈, 줄끼리는 바로
        if was != (self.sheet, self.blank()) && was.0 == self.sheet && self.sheet_geom().alpha >= 0.5 {
            match self.sheet {
                Sheet::History | Sheet::Exclude => self.list_swap.swap(),
                _ => self.sheet_swap.swap(),
            }
        }
        true
    }

    /// 히스토리, 플레이리스트 사본, 뽑은 기록을 `root`에서 읽음 (앱이 켤 때 부름)
    pub fn load_history(&mut self, root: std::path::PathBuf) {
        let path = root.join("rolls.json");
        let value = std::fs::read(&path).ok().and_then(|raw| serde_json::from_slice(&raw).ok()).unwrap_or_default();
        if self.catalog.songs.is_empty() {
            self.rolls_pending = Some(value);
        } else {
            self.rolls = Rolls::from_json(&value, |item| self.roll_row(item));
        }
        self.rolls_path = Some(path);
        self.library = Library::load(root);
    }

    /// 뽑은 줄을 저장할 때 쓰는 값, 곡 목록이 바뀌어도 맞게 곡 번호 대신 곡 id와 모드·난이도 이름
    fn roll_key(&self, row: Row) -> Option<serde_json::Value> {
        match row {
            Row::Song(s) => Some(serde_json::json!({ "song": self.catalog.songs.get(s)?.id })),
            Row::Chart(s, m, d) => Some(serde_json::json!({ "song": self.catalog.songs.get(s)?.id, "mode": m.label(), "diff": d.label() })),
            _ => None,
        }
    }

    fn roll_row(&self, item: &serde_json::Value) -> Option<Row> {
        let id = u32::try_from(item["song"].as_u64()?).ok()?;
        let s = self.catalog.songs.iter().position(|song| song.id == id)?;
        match (item.get("mode"), item.get("diff")) {
            (None, None) => Some(Row::Song(s)),
            (Some(m), Some(d)) => Some(Row::Chart(s, Mode::from_label(m.as_str()?)?, Diff::from_label(d.as_str()?)?)),
            _ => None,
        }
    }

    /// 뽑은 기록을 파일에 씀, 뽑거나 지울 때마다
    fn save_rolls(&self) {
        let Some(path) = &self.rolls_path else { return };
        let text = self.rolls.json(|row| self.roll_key(row)).to_string();
        if let Err(e) = sys::save_file(path, text.as_bytes()) {
            eprintln!("save rolls: {e}");
        }
    }

    /// 이동을 시작한 줄만 히스토리에 남김, 보고 있는 플레이리스트면 사본도 씀
    /// 곡 검색에서 고른 곡은 플레이리스트의 마지막 패턴을 안 바꿈
    pub fn remember_pick(&mut self, entry: Recent) {
        let shown = self.playlist.as_ref().filter(|p| entry.playlist_id() == Some(&p.id));
        self.library.remember(entry, shown.and_then(|p| p.data.as_ref()));
    }

    /// 검색은 요청만 남기고 작업 스레드는 앱이 시작함
    pub fn take_playlist_request(&mut self) -> Option<String> {
        self.playlist_request.take()
    }

    /// 플레이리스트 주소 검색: 받아 둔 내용이나 사본은 바로 보여 주고 없으면 응답까지 숨김
    /// 어느 쪽이든 새로 받아 오게 요청
    fn begin_playlist(&mut self, id: &str) {
        self.result_query.clear();
        self.filter_empty = false;
        let shown = self.playlist.take().filter(|p| p.id == id).and_then(|p| p.data);
        let data = shown.or_else(|| self.library.copies.get(id).cloned());
        self.results = data.as_ref().map(|p| self.playlist_rows(p)).unwrap_or_default();
        let waiting = data.is_none();
        self.playlist = Some(PlaylistView { id: id.into(), data, note: None, waiting, restore: None });
        self.playlist_request = Some(id.into());
    }

    /// 고를 수 있는 패턴이면 그 줄: 내 목록에 있는 곡이고 그 모드·난이도 패턴이 있음
    fn pattern_row(&self, p: Pattern) -> Option<Row> {
        let i = self.catalog.pick(p.title, self.owned.as_ref())?;
        self.catalog.songs[i].level(p.mode, p.diff).map(|_| Row::Chart(i, p.mode, p.diff))
    }

    /// 플레이리스트 순서대로 항목마다 한 줄, 고를 수 있는 줄이 있으면 맨 위에 무작위 줄
    fn playlist_rows(&self, data: &Playlist) -> Vec<Row> {
        let rows: Vec<Row> = data
            .entries
            .iter()
            .enumerate()
            .filter(|(_, e)| !self.hidden_songs().contains(&e.pattern.title))
            .map(|(i, e)| self.pattern_row(e.pattern).unwrap_or(Row::Unavailable(i)))
            .collect();
        let random = rows.iter().any(|r| r.selectable()).then_some(Row::Random);
        random.into_iter().chain(rows).collect()
    }

    /// 작업 스레드의 응답, 사본은 히스토리에 있는 플레이리스트만 갱신
    /// 지금 입력한 주소의 응답만 결과에 넣고, 고르던 줄을 새 목록에서 다시 고름
    pub fn playlist_reply(&mut self, reply: Reply) {
        match &reply.result {
            Ok(data) => self.library.update(data),
            Err(Failure::NotFound) => {
                self.library.forget(&reply.id);
                if self.view == View::History && self.history_tab == HistoryTab::Recent {
                    // 표시 중인 사본을 다시 만들면 뒤에 있던 플레이리스트의 번호가 달라짐
                    let gone = (0..self.history.len()).find(|&i| self.history_playlist(i).is_some_and(|(id, ..)| id == reply.id.as_str()));
                    if let Some(i) = gone {
                        let selected = self.history.get(self.selected).copied();
                        let scroll = self.scroll - usize::from(i < self.scroll);
                        self.history.remove(i);
                        self.refill_rows(selected.map(|row| (row, scroll)));
                        self.retarget_panel();
                    }
                }
                if let Some(p) = self.playlist.as_mut().filter(|p| p.id == reply.id) {
                    p.data = None;
                }
            }
            Err(_) => {}
        }
        // 히스토리·검색 제외나 키워드·뽑은 기록 시트 뒤에 숨은 검색도 이 플레이리스트면 결과를 바꿔 둠, 돌아갈 때 고르던 줄을 다시 고름
        let query = self.list_edit.as_ref().map(|h| &h.edit)
            .or_else(|| self.keyword_edit.as_ref().map(|k| &k.edit))
            .or_else(|| self.roll_edit.as_ref().map(|r| &r.saved.edit))
            .map_or_else(|| self.query(), |edit| edit.text().to_owned());
        if playlist::id(&query) != Some(reply.id.as_str()) {
            return;
        }
        let Some(p) = self.playlist.as_mut().filter(|p| p.id == reply.id) else { return };
        let restore = p.restore.or_else(|| {
            let row = self.results.get(self.selected).copied().filter(|r| r.selectable());
            row.filter(|_| self.sel_of == Sheet::Results).map(|r| (r, self.scroll))
        });
        match reply.result {
            Ok(data) => {
                self.results = self.playlist_rows(&data);
                self.playlist = Some(PlaylistView { id: reply.id, data: Some(data), note: None, waiting: false, restore: None });
            }
            Err(error) => {
                // 404면 위에서 내용을 지웠고, 그 밖의 실패는 사본이 있으면 그대로 보여 줌
                if error == Failure::NotFound {
                    self.results.clear();
                }
                p.note = p.data.is_none().then_some(error.note());
                p.waiting = false;
            }
        }
        if matches!(self.view, View::Keywords | View::Rolls | View::Preset) {
            return;
        }
        // 기다리는 동안 숨긴 패널은 아직 결과 시트가 아닐 수 있어 시트를 먼저 맞춘 뒤 줄을 고름
        self.retarget_panel();
        if self.sel_of == Sheet::Results {
            self.refill_rows(restore);
        }
    }

    /// 보관한 원래 입력은 버리고 `query`를 친 것처럼 결과로 엶
    fn open_results(&mut self, query: &str) {
        self.complete_composition();
        self.list_edit = None;
        self.clear_input();
        self.edit.insert(query);
        self.seen = self.query();
        self.view = View::Results;
        self.kb_focus = None;
        self.preset_fold = None;
        // 커서가 버튼 영역 밖이면 떠날 때처럼 버튼들이 들어감 (`set_view`와 같음)
        if !self.in_zone {
            self.beads.left();
        }
        self.searched.clear();
        self.search_now();
    }

    /// 히스토리의 플레이리스트 줄: 주소를 친 것처럼 결과로 열고 마지막으로 고른 패턴을 고름
    fn open_playlist_history(&mut self, i: usize) {
        let Some(Recent::Playlist { id, last }) = self.history_entries.get(i).cloned() else { return };
        self.open_results(&playlist::url(&id));
        if let Some(row) = self.pattern_row(last) {
            self.restore_row(row, 0);
        }
    }

    /// 보고 있는 플레이리스트의 받은 응답이나 사본
    fn playlist_data(&self) -> Option<&Playlist> {
        self.playlist.as_ref()?.data.as_ref()
    }

    /// 줄 자리에 보일 실패 안내, 사본으로 대신 보여 줄 수 있으면 None
    fn playlist_note(&self) -> Option<&'static str> {
        self.playlist.as_ref()?.note
    }

    /// 사본 없이 첫 응답을 기다리는 중, 그동안 결과 패널을 숨김
    fn playlist_waiting(&self) -> bool {
        self.playlist.as_ref().is_some_and(|p| p.waiting)
    }

    /// 플레이리스트 결과의 무작위 줄 아랫줄 (이름은 아래 설명 줄에 나옴)
    fn playlist_random_note(&self, rows: &[Row]) -> Option<String> {
        self.playlist_data()?;
        Some(self.rolls.note(rows, "곡"))
    }

    /// 줄마다 모드가 다를 수 있는 목록은 모드도 표시함
    /// 사라지는 동안에도 그리는 목록의 검색어를 사용함
    fn mode_levels(&self) -> bool {
        let many_modes = |q: &str| self.catalog.parse_filter(q).is_some_and(|f| f.modes.len() > 1);
        match self.sheet {
            Sheet::Results => self.playlist_data().is_some() || many_modes(&self.result_query),
            Sheet::History => many_modes(&self.history_query),
            Sheet::Rolls => true,
            _ => false,
        }
    }

    /// 줄 오른쪽 레벨 칸 너비 (DIP), 모드까지 쓰는 시트는 넓힘
    fn level_w(&self) -> f32 {
        if self.mode_levels() { lay::PLAYLIST_LEVEL_W } else { lay::LEVEL_W }
    }

    /// 줄 레벨 칸의 글과 서열표, 무작위 줄·히스토리의 플레이리스트 줄은 None
    /// 여러 모드를 담은 목록은 "4B · SC 15", 곡 줄은 설정 모드
    /// 고를 수 없는 줄도 항목의 패턴으로, 레벨을 모르면 "4B · SC"까지
    /// 그 밖엔 "SC 15", 그 모드·난이도 패턴이 없는 곡은 None
    fn level_text(&self, row: Row) -> Option<(String, Option<f32>)> {
        let (song, m, d) = match row {
            Row::Chart(i, m, d) => (Some(&self.catalog.songs[i]), m, d),
            Row::Song(i) => (Some(&self.catalog.songs[i]), self.mode_choice, self.diff_choice),
            Row::Unavailable(e) => {
                let p = self.playlist_data()?.entries.get(e)?.pattern;
                (self.unavailable_song(e), p.mode, p.diff)
            }
            Row::Random | Row::Playlist(_) | Row::PresetSave | Row::Preset(_) | Row::PresetEmpty => return None,
        };
        let mode = self.mode_levels().then_some(m);
        let level = song.and_then(|s| s.level(m, d));
        if mode.is_none() && level.is_none() {
            return None;
        }
        let floor = level.and_then(|_| song?.floor(m, d));
        Some((chart_text(mode, d, level), floor))
    }

    /// 결과 `i`번째 줄의 플레이리스트 항목, 무작위 줄은 None
    fn playlist_entry(&self, i: usize) -> Option<&Entry> {
        let data = self.playlist_data()?;
        match *self.results.get(i)? {
            Row::Unavailable(entry) => data.entries.get(entry),
            Row::Chart(song, mode, diff) => {
                let pattern = Pattern { title: self.catalog.songs[song].id, mode, diff };
                data.entries.iter().find(|e| e.pattern == pattern)
            }
            _ => None,
        }
    }

    /// 고를 수 없는 줄도 곡 이름을 표시
    fn playlist_row_name(&self, i: usize) -> Option<String> {
        Some(self.song_name(self.playlist_entry(i)?.pattern.title))
    }

    /// 곡 id의 이름, 곡 데이터에 없는 곡은 번호
    pub(crate) fn song_name(&self, id: u32) -> String {
        self.song(id).map_or_else(|| unknown_song(id), |s| s.name.clone())
    }

    /// 고를 수 없는 줄 `Row::Unavailable(e)`의 곡, 곡 데이터에 없으면 None (아랫줄 없이 빈 재킷 자리)
    fn unavailable_song(&self, e: usize) -> Option<&Song> {
        self.song(self.playlist_data()?.entries.get(e)?.pattern.title)
    }

    /// 곡 아랫줄에서 작곡가 뒤에 붙는 꼬리, BPM 조건 검색 결과는 늘 BPM, 아니면 DLC 표시를 켰을 때만 DLC
    fn sub_tail(&self, song: &Song, bpm: bool) -> Option<String> {
        if bpm {
            Some(format!("  ·  BPM {}", song.bpm))
        } else {
            self.show_dlc.then(|| format!("  ·  {}", self.catalog.dlc_name(song)))
        }
    }

    /// 히스토리 `row`번째 줄의 플레이리스트: 주소 id, 마지막으로 고른 패턴, 사본
    fn history_playlist(&self, row: usize) -> Option<(&str, Pattern, Option<&Playlist>)> {
        let Row::Playlist(i) = *self.history.get(row)? else { return None };
        let Some(Recent::Playlist { id, last }) = self.history_entries.get(i) else { return None };
        Some((id.as_str(), *last, self.library.copies.get(id)))
    }

    /// 히스토리 플레이리스트 줄의 제목과 아랫줄 (곡 수, 마지막으로 고른 곡)
    /// 사본이 없으면 이름 대신 id, 곡 수는 뺌
    fn history_playlist_text(&self, row: usize) -> Option<(String, String)> {
        let (id, last, copy) = self.history_playlist(row)?;
        let last = format!("마지막 {}", self.song_name(last.title));
        Some(match copy {
            Some(p) => (p.name.clone(), format!("{}곡  ·  {last}", p.entries.len())),
            None => (id.to_owned(), last),
        })
    }

    /// 검색어로 찾은 줄: 조건 검색이면 무작위 줄과 맞는 줄 전부, 아니면 잘 맞는 곡
    /// 레벨·서열표·패턴 특성 조건이 있으면 맞는 패턴마다, BPM·작곡가 조건만이면 곡 (설정의 모드·난이도로 이동)
    /// 히스토리에선 그 탭의 곡만 `owned`로 넘김
    fn find_in(&self, q: &str, owned: Option<&HashSet<u32>>) -> Vec<Row> {
        self.find_with(q, |q| self.catalog.search(q, LIMIT, owned), |f| self.catalog.filter(f, self.mode_choice, owned))
    }

    /// 이름 검색은 `by_name`, 조건 검색은 `by_filter`로 찾은 줄, 조건 검색이면 맨 앞에 무작위 줄
    fn find_with(
        &self,
        q: &str,
        by_name: impl FnOnce(&str) -> Vec<usize>,
        by_filter: impl FnOnce(&dmpicker_search::Filter) -> Vec<(usize, Option<(Mode, Diff)>)>,
    ) -> Vec<Row> {
        let Some(f) = self.catalog.parse_filter(q) else {
            // 특성·작곡가 조건을 치다 만 글은 엉뚱한 곡 이름 결과 대신 빈 목록
            if self.catalog.has_syntax(q) {
                return Vec::new();
            }
            return by_name(q).into_iter().map(Row::Song).collect();
        };
        let row = |(i, pattern)| match pattern {
            Some((mode, diff)) => Row::Chart(i, mode, diff),
            None => Row::Song(i),
        };
        let hits = by_filter(&f);
        let random = (!hits.is_empty()).then_some(Row::Random);
        random.into_iter().chain(hits.into_iter().map(row)).collect()
    }

    fn found(&self, rows: Vec<Row>) -> Found {
        let mut found = Found::default();
        for row in rows {
            let Some(i) = row.song() else { continue };
            let id = self.catalog.songs[i].id;
            found.touched.insert(id);
            match row {
                Row::Chart(_, mode, diff) => {
                    found.charts.insert((id, mode, diff));
                }
                _ => {
                    found.songs.insert(id);
                }
            }
        }
        found
    }

    /// 차례를 따로 정하는 목록 (최근 등록·성과 등록·뽑은 기록·성과표)을 곡 id `ids` 안에서 거름
    /// `mode`는 찾는 글에 버튼이 없을 때 조건을 볼 버튼
    /// 목록엔 검색에서 숨긴 곡도 있어서 같이 찾고, 검색창과 달리 그 글로 시작하는 제목이 있으면 약하게 맞은 곡은 뺌
    pub(crate) fn find_ids(&self, q: &str, ids: &HashSet<u32>, mode: Mode) -> Found {
        let songs = &self.catalog.songs;
        let rows = self.find_with(
            q,
            |q| self.catalog.search_list(q, ids),
            |f| f.find(songs, mode, |i| ids.contains(&songs[i].id)),
        );
        self.found(rows)
    }

    /// 히스토리 줄: 고른 탭에서 지금 목록에 있는 곡과 플레이리스트, 즐겨찾기는 곡이 있으면 맨 위에 무작위 줄
    /// 인식한 목록이 없으면 골라도 갈 수 없어서 프리셋 말고는 비움 (`empty_text`가 안내)
    /// 히스토리 보기에선 그중 입력한 글에 맞는 줄만
    /// 줄이 달라졌으면 참
    fn fill_history(&mut self) -> bool {
        self.history_query = if self.view == View::History { self.query() } else { String::new() };
        let owned = self.owned.as_ref();
        let before = std::mem::take(&mut self.history);
        self.history = match self.history_tab {
            HistoryTab::Recent | HistoryTab::Favorites if owned.is_none() => Vec::new(),
            HistoryTab::Recent => {
                self.history_entries.clone_from(&self.library.recent);
                self.history_entries
                    .iter()
                    .enumerate()
                    .filter_map(|(i, e)| match e {
                        Recent::Song(id) => self.catalog.pick(*id, owned).map(Row::Song),
                        Recent::Playlist { .. } => Some(Row::Playlist(i)),
                    })
                    .collect()
            }
            HistoryTab::Favorites => {
                let songs: Vec<Row> = self.library.favorites.iter().filter_map(|&id| self.catalog.pick(id, owned).map(Row::Song)).collect();
                let random = (!songs.is_empty()).then_some(Row::Random);
                random.into_iter().chain(songs).collect()
            }
            HistoryTab::Presets => self.preset_rows(),
        };
        if self.history_tab != HistoryTab::Presets && !self.history_query.trim().is_empty() {
            self.history = self.find_in_history(&self.history_query);
        }
        let changed = self.keep_reorder(before);
        if self.view == View::History {
            self.searched.clone_from(&self.history_query);
        }
        // 끌던 줄이 그대로면 보던 자리도 그대로
        if self.sel_of == Sheet::History && !self.holding_row() {
            self.reset_rows();
        }
        changed
    }

    /// 히스토리 줄 중 `q`에 맞는 줄: 곡은 결과 검색과 같은 규칙, 플레이리스트는 이름으로 찾아 곡 뒤에
    /// 조건 검색이면 곡만
    fn find_in_history(&self, q: &str) -> Vec<Row> {
        let ids: HashSet<u32> = self.history.iter().filter_map(|r| r.song()).map(|i| self.catalog.songs[i].id).collect();
        let mut rows = self.find_in(q, Some(&ids));
        if self.catalog.parse_filter(q).is_none() && !self.catalog.has_syntax(q) {
            let q = dmpicker_search::normalize(q);
            // 사본이 없는 플레이리스트는 줄에 보이는 id로
            let named = |i: usize| {
                self.history_playlist(i).is_some_and(|(id, _, copy)| name_matches(copy.map_or(id, |p| p.name.as_str()), &q))
            };
            rows.extend((0..self.history.len()).filter(|&i| named(i)).map(|i| self.history[i]));
        }
        rows
    }

    /// 다시 열 때 입력과 결과를 준비, 검색어 유지가 켜져 있으면 이번 목록에서 같은 줄을 찾음
    fn reset_query(&mut self) {
        // 닫을 때 조합 중이던 글자까지 보이던 그대로
        let kept = if self.keep_query { self.query() } else { String::new() };
        let row = self.kept_row.take().filter(|_| self.keep_query);
        self.clear_input();
        // 컨트롤을 누른 Space가 검색창을 닫으면 뗀 걸 못 받아서, 남은 깃발이 다음 공백 글자나 조합 중 Space를 가로챔
        self.space_held = false;
        self.results.clear();
        self.result_query.clear();
        self.filter_empty = false;
        self.sheet = Sheet::Results;
        // 닫히기 직전에 겹쳐 바꾸던 옛 내용이 새 결과 위에 남지 않게
        self.sheet_swap.reset();
        self.list_swap.reset();
        self.sel_of = Sheet::Results;
        self.searched.clear();
        self.reset_rows();
        self.view = View::Results;
        if !kept.is_empty() {
            self.edit.insert(&kept);
            self.edit.select_all();
            self.seen = kept;
            self.search_now();
            if let Some((row, scroll)) = row {
                self.restore_row(row, scroll);
            }
        }
    }

    /// 같은 줄을 다시 선택, 없으면 첫 줄, 스크롤은 선택 줄이 보이게만 맞춤
    fn restore_row(&mut self, row: Row, scroll: usize) {
        if self.view == View::Filter {
            // 필터 시트엔 줄이 없어서 뒤에 남은 결과에서 찾음
            self.selected = self.results.iter().position(|r| *r == row).unwrap_or(0);
            self.scroll = scroll.min(self.selected);
            self.scroll_s.snap(self.scroll as f32 * self.px(lay::ROW_H));
            return;
        }
        // 사본 없이 응답을 기다리는 플레이리스트는 줄이 아직 없어서 응답이 오면 다시 고름
        if self.view == View::Results {
            if let Some(p) = self.playlist.as_mut().filter(|p| p.data.is_none()) {
                p.restore = Some((row, scroll));
            }
        }
        self.selected = self.rows().iter().position(|r| *r == row).unwrap_or(0);
        self.scroll = scroll.min(self.rows().len().saturating_sub(self.page()));
        self.fit_scroll();
        // 막대를 잡고 있으면 줄 중간일 수 있음, 줄 수가 바뀌었으면 `lay`가 맞춤
        if !self.scroll_s.held() {
            self.scroll_s.snap(self.scroll as f32 * self.px(lay::ROW_H));
        }
        self.retarget_selection(true);
    }

    /// 보던 목록을 다시 채움, 보던 줄이 있으면 스크롤 막대도 그대로 둠
    fn refill_rows(&mut self, seen: Option<(Row, usize)>) {
        match seen {
            _ if self.holding_row() => {}
            Some((row, scroll)) => self.restore_row(row, scroll),
            None => self.reset_rows(),
        }
    }

    /// 새 결과: 첫 줄 선택, 맨 위부터, 강조도 바로 그 줄로
    fn reset_rows(&mut self) {
        self.selected = if self.sheet_now() == Sheet::History && self.history_tab == HistoryTab::Presets {
            self.history.iter().position(|row| matches!(row, Row::Preset(_)))
                .or_else(|| self.history.iter().position(|row| row.selectable())).unwrap_or(0)
        } else {
            0
        };
        self.scroll = 0;
        self.scroll_s.reset();
        self.retarget_selection(true);
    }

    /// 결과 줄을 고를 수 있음: 검색 결과·히스토리·뽑은 기록, 검색어를 지운 뒤 사라지는 중인 줄은 아님
    fn listing(&self) -> bool {
        !matches!(self.view, View::Keywords | View::Preset | View::Exclude | View::Filter) && (!self.searched.trim().is_empty() || matches!(self.view, View::History | View::Rolls))
    }

    /// 고르는 목록 (`sel_of`)의 `i`번째 줄 자리 위쪽, 패널 위에서
    fn row_y(&self, i: usize) -> f32 {
        self.list_top(self.sel_of) + self.px(lay::ROW_H) * i as f32
    }

    /// 강조를 선택된 줄 자리로 옮김, 높이는 그대로 미끄러짐
    fn retarget_selection(&mut self, snap: bool) {
        let top = self.row_y(self.selected.saturating_sub(self.scroll));
        if snap {
            self.sel_y.snap(top);
        } else {
            self.sel_y.target = top;
        }
    }

    /// 고를 줄이 있을 때만 (사라지는 시트는 그대로 둠)
    /// 고를 수 없는 줄은 건너뜀, 목표 너머에 고를 줄이 없으면 목표에서 지금 줄 쪽으로 가장 가까운 줄
    fn move_sel(&mut self, d: i32) {
        if !self.listing() || self.rows().is_empty() {
            return;
        }
        let rows = self.rows();
        // 카드 시트에선 히스토리 줄 번호가 남아 있을 수 있어 목록 안으로 줄여서 셈
        let cur = self.selected.min(rows.len() - 1);
        let target = (cur as i32 + d).clamp(0, rows.len() as i32 - 1) as usize;
        let ok = |i: &usize| rows[*i].selectable();
        let ns = if d >= 0 {
            (target..rows.len()).find(ok).or_else(|| (cur + 1..target).rev().find(ok))
        } else {
            (0..=target).rev().find(ok).or_else(|| (target + 1..cur).find(ok))
        };
        let Some(ns) = ns else { return };
        if ns == self.selected {
            return;
        }
        self.selected = ns;
        self.fit_scroll();
        self.retarget_selection(false);
    }

    /// 휠: 목록을 `d`줄 스크롤, 강조는 자기 자리를 지키거나 커서 아래 줄로 감
    /// 그래서 선택은 늘 강조가 보여주는 줄, 사라지는 시트는 그대로 둠
    fn scroll_by(&mut self, d: i32, cursor: (f32, f32)) {
        if !self.listing() || self.scroll_s.held() {
            return;
        }
        let max = self.rows().len().saturating_sub(self.page()) as i32;
        let ns = (self.scroll as i32 + d).clamp(0, max) as usize;
        if ns == self.scroll {
            return;
        }
        self.lift_row(cursor.1);
        let slot = self.selected.saturating_sub(self.scroll);
        self.set_scroll(ns);
        // 잡은 줄은 포인터 아래에 남고 목록만 지나감 (`step_reorder`)
        if self.holding_row() {
            return;
        }
        self.hover = self.hit(cursor.0, cursor.1);
        // 멈췄을 때 커서 아래에 오는 줄
        let under = match self.hover {
            Hit::Row(_) => self.row_at(cursor.1, self.scroll_s.target),
            // 옮기던 줄이 돌아가는 사이의 빈틈
            Hit::Inside if self.reorder.is_some() => self.row_at(cursor.1, self.scroll_s.target),
            _ => None,
        };
        self.select_near(under.unwrap_or(ns + slot));
        self.fit_scroll();
        self.retarget_selection(false);
    }

    /// 고른 줄이 보이는 줄 밖에 있음, 막대를 끄는 동안에만 생김
    fn selection_away(&self) -> bool {
        !(self.scroll..self.scroll + self.page()).contains(&self.selected)
    }

    /// 보이는 줄 안에서 `at`에 가장 가까운 고를 수 있는 줄, 없으면 지금 선택 그대로
    fn select_near(&mut self, at: usize) {
        let rows = self.rows();
        let shown = self.scroll..(self.scroll + self.page()).min(rows.len());
        if let Some(i) = shown.filter(|&i| rows[i].selectable()).min_by_key(|&i| i.abs_diff(at)) {
            self.selected = i;
        }
    }

    fn set_scroll(&mut self, s: usize) {
        // 막대를 잡은 동안엔 결과가 바뀌어도 손이 정한 자리 그대로
        if self.scroll_s.held() {
            return;
        }
        self.scroll = s;
        let top = s as f32 * self.px(lay::ROW_H);
        self.scroll_s.go(top, top);
    }

    // ---------------------------------------------------------------- 스크롤

    fn scroller(&self) -> &Scroll {
        match self.view {
            View::Settings => &self.settings_scroll_s,
            View::Exclude => &self.exclude_scroll_s,
            _ => &self.scroll_s,
        }
    }

    fn scroller_mut(&mut self) -> &mut Scroll {
        match self.view {
            View::Settings => &mut self.settings_scroll_s,
            View::Exclude => &mut self.exclude_scroll_s,
            _ => &mut self.scroll_s,
        }
    }

    /// 지금 보기에서 굴리는 자리, 다 편 시트 기준
    fn span(&self) -> Option<Span> {
        let (top, right) = (self.panel_top(), self.px(lay::MARGIN + lay::W));
        let (from, view, full) = match self.view {
            View::Settings => (0.0, self.settings_height(), self.px(lay::SETTINGS_H)),
            View::Exclude => (self.px(lay::EXCLUDE_TOP + lay::PAD), self.exclude_list_h(), self.exclude_content_h()),
            _ if self.listing() => (self.list_top(self.sheet_now()), self.px(lay::ROW_H) * self.page() as f32, self.px(lay::ROW_H) * self.rows().len() as f32),
            _ => return None,
        };
        let area = rect(right - self.px(lay::W), top + from, right, top + from + view);
        Some(Span::new(area, full, self.scale).in_plate(top, top + self.panel_target()))
    }

    /// 휠 한 칸
    fn scroll_row(&self) -> f32 {
        self.px(match self.view {
            View::Settings => lay::SETTINGS_WHEEL,
            View::Exclude => self.exclude_tab.row_height(),
            _ => lay::ROW_H,
        })
    }

    /// 마우스로 굴리면 키로 고른 컨트롤이 안 보이는 데로 가서 풂
    fn unfocus_scrolled(&mut self) {
        match self.view {
            View::Settings => self.kb_focus = None,
            View::Exclude => self.exclude_focus = None,
            _ => {}
        }
    }

    /// 휠과 막대의 빈 곳: 지금 보기를 `rows`칸 굴림
    fn scroll_view(&mut self, rows: i32, cursor: (f32, f32)) {
        if rows == 0 {
            return;
        }
        self.unfocus_scrolled();
        if !matches!(self.view, View::Settings | View::Exclude) {
            self.search_now();
            return self.scroll_by(rows, cursor);
        }
        let Some(span) = self.span() else { return };
        self.last_mouse = Some((cursor.0 as i32, cursor.1 as i32));
        let by = self.scroll_row() * rows as f32;
        let s = self.scroller_mut();
        s.go(s.target + by, span.end());
        self.refresh_scroll_hover();
    }

    /// 막대로 옮긴 만큼 첫 줄 번호와 선택도 따라감, 강조는 제 칸을 지킴
    fn follow_scroll(&mut self) {
        if self.listing() {
            let slot = self.selected.saturating_sub(self.scroll);
            self.scroll = (self.scroll_s.target / self.px(lay::ROW_H)).round() as usize;
            self.select_near(self.scroll + slot);
            self.retarget_selection(false);
        }
    }

    fn release_scroll(&mut self) {
        let row = self.scroll_row();
        if self.scroller_mut().release(row) {
            // 끄는 사이 다 들어가게 됐으면 맨 위로만 가고 고른 줄은 그대로임
            if self.span().is_some_and(|s| s.end() > 0.0) {
                self.follow_scroll();
            }
            // 고를 줄이 하나도 안 보이는 자리에서 놓으면 고른 줄까지 마저 감
            if self.listing() {
                self.fit_scroll();
                self.retarget_selection(false);
            }
            unsafe { let _ = ReleaseCapture(); }
        }
    }

    /// `i`번째 줄을 고름, 무작위 줄이면 하나를 뽑음, 히스토리의 플레이리스트 줄이면 그 결과를 엶
    fn choose(&mut self, i: usize) -> Action {
        if !self.listing() {
            return Action::None; // 검색어를 지운 뒤 남은 결과
        }
        let row = self.rows().get(i).copied();
        let random = row == Some(Row::Random);
        let row = if random { self.roll() } else { row };
        match row {
            Some(Row::PresetSave) => return self.save_preset(),
            Some(Row::Preset(index)) => return self.apply_preset(index),
            _ => {}
        }
        if let Some(Row::Playlist(recent)) = row {
            self.open_playlist_history(recent);
            return Action::None;
        }
        // 플레이리스트 결과에서 연 뽑은 기록의 줄도 플레이리스트 항목으로 고름
        let from = self.roll_edit.as_ref().map_or(self.view, |r| r.from);
        if from == View::Results {
            if let (Some(Row::Chart(s, mode, diff)), Some(p)) = (row, &self.playlist) {
                return Action::PlaylistPick(p.id.clone(), Pattern { title: self.catalog.songs[s].id, mode, diff }, random);
            }
        }
        match row {
            Some(Row::Song(s)) => Action::Pick(self.catalog.songs[s].id, None, random),
            Some(Row::Chart(s, m, d)) => Action::Pick(self.catalog.songs[s].id, Some((m, d)), random),
            _ => Action::None,
        }
    }

    /// 무작위 줄: 남은 줄 중 하나를 고르게 뽑음 (`Rolls`)
    fn roll(&mut self) -> Option<Row> {
        let rows = self.random_candidates(self.sheet_now());
        let row = self.rolls.draw(&rows, self.rng.next());
        if row.is_some() {
            self.save_rolls();
        }
        row
    }

    pub(crate) fn toggle_status(&self, toggle: Toggle) -> (&'static str, Option<bool>) {
        if let Some(why) = self.toggle_unavailable(toggle) {
            return (why, None);
        }
        let on = match toggle {
            Toggle::KeepQuery => self.keep_query,
            Toggle::ShowDlc => self.show_dlc,
            Toggle::Glass => self.glass,
            Toggle::AutoRecord => self.auto_record,
        };
        (toggle.text().1, Some(on))
    }

    pub(crate) fn toggle_value(&self, toggle: Toggle) -> bool {
        self.toggle_status(toggle).1.unwrap_or(false)
    }

    /// 토글 값을 바꿈, 노브와 색이 따로 움직임
    pub(crate) fn set_toggle(&mut self, toggle: Toggle, on: bool) {
        if self.toggle_unavailable(toggle).is_some() {
            return;
        }
        match toggle {
            Toggle::KeepQuery => self.keep_query = on,
            Toggle::ShowDlc => self.show_dlc = on,
            Toggle::Glass => self.glass = on,
            Toggle::AutoRecord => self.auto_record = on,
        }
        self.toggles[toggle as usize].go(on);
        self.glass_fade.go(self.glass_now() as u8 as f32, GLASS_SECS, Ease::STANDARD);
    }

    /// 토글에서 손을 뗌, 노브가 원으로 돌아옴
    fn release_toggle(&mut self) {
        self.release_exclude();
        self.release_clear();
        if let Some(toggle) = self.toggle_down.take() {
            self.toggles[toggle as usize].release();
            unsafe {
                let _ = ReleaseCapture();
            }
        }
    }

    /// 초기화에서 손을 뗌, 누르고 있던 시간을 돌려줌
    fn release_clear(&mut self) -> Option<f32> {
        let held = self.clear.release()?;
        unsafe {
            let _ = ReleaseCapture();
        }
        Some(held)
    }

    /// 꾹 누르는 게이지가 다 차면 떼기 전에 전부 지움
    fn step_clear(&mut self, dt: f32) {
        if !self.clear.moving() {
            return;
        }
        let width = self.clear.grow.value;
        let full = self.clear.step(dt);
        // 커서가 가만히 있어도 버튼이 줄거나 기록이 없어져 꺼지면 버튼 밖임
        if self.clear.held.is_some() || width != self.clear.grow.value {
            self.rehover();
            if self.hover != Hit::ClearRolls {
                self.release_clear();
            }
        }
        if full && self.clear.held.is_some() {
            self.finish_clear();
        }
    }

    fn finish_clear(&mut self) {
        self.release_clear();
        self.clear.drain = None;
        self.clear.fade = 1.0 + SWAP_SECS / CLEAR_GAUGE_SECS;
        self.clear_all_rolls();
        self.rehover();
    }

    fn press_bead(&mut self, k: usize, at: (f32, f32)) {
        self.beads.press(k, at, self.view, self.hwnd);
    }

    /// `SEG_` 번호 순서
    fn segment_choices(&self) -> [usize; 9] {
        // 시트가 닫히는 동안엔 손잡이가 제자리에 있음
        let memo = self.keyword_edit.as_ref().map(|k| (k.chart.0.index(), k.chart.1.index()));
        let (mode, diff) = memo.unwrap_or_else(|| (self.seg[SEG_MEMO_MODE].target() as usize, self.seg[SEG_MEMO_DIFF].target() as usize));
        [
            self.mode_choice.index(), self.diff_choice.index(), self.history_tab as usize, self.exclude_tab as usize,
            self.record_filter.effective_sort(&self.records).0 as usize, self.record_filter.play as usize, self.memo_tab() as usize,
            mode, diff,
        ]
    }

    /// 정렬 방향 화살표, 바뀌면 그쪽으로 움직임 (그릴 때마다 부름)
    fn sort_arrow_icon(&self) -> Icon {
        if self.record_filter.effective_sort(&self.records).1 == record_filter::Direction::Descending {
            Icon::SortDown
        } else {
            Icon::SortUp
        }
    }

    /// 정렬 화살표를 지금 칸과 방향으로 보냄
    /// 조회 토큰을 연결하거나 해제하면 버튼이 달라져서 시트를 겹쳐 바꿈
    fn retarget_filter_motion(&mut self) {
        self.sort_arrow.go(self.record_filter.effective_sort(&self.records).0 as usize, self.sort_arrow_icon());
        let connected = self.records.connected();
        if connected != self.filter_connected {
            self.filter_connected = connected;
            // 붙여넣기와 연결 해제는 같은 컨트롤이라 이전 버튼의 강조와 키 입력이 따라감
            use record_filter::Control::{Refresh, Token};
            if matches!(self.hover, Hit::FilterControl(Token | Refresh)) {
                self.hover = Hit::None;
            }
            if matches!(self.filter_sheet.focus, Some(Token | Refresh)) {
                self.filter_sheet.focus = None;
            }
            if self.sheet == Sheet::Filter && self.sheet_geom().alpha >= 0.5 {
                self.sheet_swap.swap();
            }
        }
    }

    fn snap_filter_motion(&mut self) {
        self.sort_arrow = SortArrows::new(self.record_filter.effective_sort(&self.records).0 as usize, self.sort_arrow_icon());
    }

    /// 입력 칸 앞 아이콘: 검색은 돋보기, 키워드 입력은 같은 자리에 #, 프리셋 이름은 책갈피
    fn lead_icon(&self) -> Icon {
        if self.view == View::Keywords {
            Icon::Keyword
        } else if self.view == View::Preset {
            Icon::Bookmark
        } else {
            Icon::Search
        }
    }

    /// 바 채보 칸 글, 바에 보이는 검색어에 실제로 적용될 모드·난이도
    /// 검색어가 채보를 정하면 빈 글, 검색 제외는 찾는 글이 따로라 설정 값
    fn cond_label(&self) -> String {
        let pattern = if matches!(self.view, View::Results | View::History | View::Filter | View::Settings) {
            crate::presets::QueryPattern::read(&self.catalog, &self.searched)
        } else {
            crate::presets::QueryPattern::Settings
        };
        pattern.label(self.mode_choice, self.diff_choice).unwrap_or_default()
    }

    /// 아이콘을 채울 버튼: 지금 연 것
    /// 필터는 조회 토큰을 연결하고 레이트·기록 상태 조건을 정해 두면 닫혀 있어도 채움
    /// 글자 검색처럼 조건을 안 쓰는 검색에서도 채움, 검색어마다 바꾸면 치는 동안 깜빡임
    fn filled_beads(&self) -> [bool; 3] {
        let open = self.bead_view();
        [open == View::Filter || self.filter_marked(), open == View::History, open == View::Settings]
    }

    /// 바 왼쪽 아이콘, 채보 칸, 버튼 아이콘의 채움을 지금 보기로 보내고 `dt`만큼 움직임, 한 프레임에 안 바뀜
    fn step_bar_swaps(&mut self, dt: f32) {
        self.lead_swap.go(self.lead_icon());
        self.lead_swap.step(dt);
        self.beads.fill(self.filled_beads());
        let shown = self.shows_cond();
        self.cond_shown.go(shown);
        self.cond_shown.step(dt);
        if shown {
            self.cond_text = self.cond_label();
        }
    }

    fn snap_bar_swaps(&mut self) {
        self.lead_swap = IconSwap::new(self.lead_icon());
        self.beads.snap_fill(self.filled_beads());
        self.cond_shown = Presence::new(self.shows_cond() as u8 as f32);
        self.cond_text = self.cond_label();
    }

    fn snap_segments(&mut self) {
        for (k, idx) in self.segment_choices().into_iter().enumerate() {
            self.seg[k].snap(idx as f32);
        }
    }

    /// 손잡이를 지금 선택으로 보냄, 가는 쪽 끝이 먼저 가서 늘어났다가 뒤 끝이 따라와 내려앉음
    /// 라벨 색도 손잡이를 따라감
    fn retarget_segments(&mut self) {
        for (k, idx) in self.segment_choices().into_iter().enumerate() {
            let to = idx as f32;
            if (self.seg[k].target() - to).abs() < 1e-3 {
                continue;
            }
            self.seg[k].go(to);
        }
    }

    fn cycle_mode(&mut self, d: i32) {
        let i = (self.mode_choice.index() as i32 + d).rem_euclid(4) as usize;
        self.set_mode(Mode::ALL[i]);
    }

    /// 모드를 정하지 않은 레벨·서열표·패턴 특성 조건 검색은 설정 모드의 패턴이라 다시 찾음
    fn set_mode(&mut self, m: Mode) {
        self.mode_choice = m;
        self.find_rev += 1;
        let uses_mode = |q: &str| self.catalog.parse_filter(q).is_some_and(|f| f.uses_mode_setting());
        // 히스토리·검색 제외 시트 뒤에 숨은 원래 검색은 돌아갈 때 다시 찾음
        if let Some(h) = self.list_edit.as_mut().filter(|h| uses_mode(&h.searched)) {
            h.searched.clear();
        }
        if uses_mode(&self.searched) && self.view != View::Filter {
            self.searched.clear();
            // 결과·설정 보기는 다시 찾으며 기록 줄까지 맞춰짐, 다른 보기는 아래에서 기록 줄만 다시 맞춤
            if self.search_now() && matches!(self.view, View::Results | View::Settings) {
                return;
            }
        }
        self.refresh_record_rows();
    }

    fn cycle_diff(&mut self, d: i32) {
        let i = (self.diff_choice.index() as i32 + d).rem_euclid(4) as usize;
        self.set_diff(Diff::ALL[i]);
    }

    /// 입력 칸에 글이 있음 (조합 중인 글자 포함)
    fn typed(&self) -> bool {
        !self.edit.text().is_empty() || !self.preedit.is_empty()
    }

    fn input_hint(&self) -> &'static str {
        match self.view {
            View::Exclude => match self.exclude_tab {
                ExcludeTab::Dlc => "DLC 찾기",
                ExcludeTab::Songs => "숨길 곡 찾기",
            },
            View::Rolls => "나온 곡에서 찾기",
            View::Keywords if self.memo_tab() => MEMO_HINT,
            View::Keywords => KEYWORD_HINT,
            View::Preset => "프리셋 이름",
            View::History if self.history_tab == HistoryTab::Presets => "프리셋에서 찾기",
            View::History if self.history_tab == HistoryTab::Favorites => "즐겨찾기에서 찾기",
            View::History => "최근 기록에서 찾기",
            _ => "곡, 작곡가, 디맥지지 플리",
        }
    }

    /// 줄 대신 안내 글이 보이는지와 거기 필터 초기화 버튼이 붙는지
    fn blank(&self) -> (bool, bool) {
        let empty = match self.sheet {
            Sheet::Settings => false, // 결과는 시트 뒤라 안 보임
            Sheet::Exclude => self.exclude_rows.is_empty(),
            Sheet::History if self.history_tab == HistoryTab::Presets => self.preset_empty_text().is_some(),
            sheet => self.rows_of(sheet).is_empty(),
        };
        (empty, self.filter_empty_state(self.sheet))
    }

    /// 줄이 없을 때 목록 자리 문구
    fn empty_text(&self) -> Option<&'static str> {
        match self.sheet {
            Sheet::Rolls => self.roll_empty_text(),
            Sheet::History if self.history_tab == HistoryTab::Presets => self.preset_empty_text(),
            Sheet::History if self.owned.is_none() => Some(SCAN_REQUIRED),
            Sheet::History if !self.history_query.trim().is_empty() => Some(if self.history_tab == HistoryTab::Favorites {
                "즐겨찾기에 맞는 곡 없음"
            } else {
                "최근 기록에 맞는 곡 없음"
            }),
            // 기록이나 즐겨찾기가 있는데 이 목록에 하나도 없을 때도 따로 알림
            Sheet::History if self.history_tab == HistoryTab::Favorites && self.library.favorites.is_empty() => {
                Some("우클릭 창에서 별을 누른 곡이 여기에 모여요")
            }
            Sheet::History if self.history_tab == HistoryTab::Favorites => Some("이 목록에 즐겨찾기한 곡 없음"),
            Sheet::History if self.library.recent.is_empty() => Some("아직 고른 곡 없음"),
            Sheet::History => Some("이 목록에서 고른 곡 없음"),
            // 응답을 기다리느라 결과가 비어 사라지는 중이면 문구 없이
            _ if self.playlist_waiting() => None,
            // 플레이리스트는 못 불러온 이유
            _ => Some(self.playlist_note().unwrap_or(NO_MATCH)),
        }
    }

    /// 버튼들의 호버 머무름·떠남 시간 처리, 앞 버튼이 먼저 움직이고 다른 버튼은 하나씩 시차 뒤에 따라감
    /// 설정·히스토리·필터 보기 (히스토리에서 연 키워드·뽑은 기록 시트 포함)에선 늘 나옴
    fn update_reveal(&mut self, now: Instant) {
        let open = matches!(self.bead_view(), View::Settings | View::History | View::Filter);
        // 들어갈 땐 지금 민 거리에서 바와 같이 돌아옴 (`return_scroll`)
        let r = self.beads.bar_reveal();
        let Some(want) = self.beads.update(now, open.then_some(true), self.closing) else { return };
        self.text_return = (!want && r > 0.0).then_some((self.text_scroll, r));
    }

    // ---------------------------------------------------------------- 입력

    /// 메시지를 처리했으면 Some(action)
    pub fn handle(&mut self, msg: u32, wp: WPARAM, lp: LPARAM) -> Option<(isize, Action)> {
        if self.view == View::Filter && cancel_rate_ime(self.hwnd, msg, lp) {
            return Some((0, Action::None));
        }
        match msg {
            WM_IME_STARTCOMPOSITION => {
                self.set_keyword_note(None);
                // 선택이 있으면 먼저 지우고 그 자리에서 조합 (검색은 이어 오는 조합 메시지가 함)
                self.edit.delete_selection();
                self.input_changed();
                self.place_candidate_window();
                Some((0, Action::None))
            }
            WM_IME_COMPOSITION => {
                let result = take_composition(self.hwnd, lp.0 as u32, &mut self.edit, &mut self.preedit);
                self.requery(if result { Edit::Result } else { Edit::Typed });
                self.place_candidate_window();
                Some((0, Action::None))
            }
            WM_IME_ENDCOMPOSITION => {
                if !self.preedit.is_empty() {
                    self.preedit.clear();
                    self.requery(Edit::Ended);
                }
                Some((0, Action::None))
            }
            WM_CHAR => {
                if self.view == View::Filter {
                    if let Some(ch) = char::from_u32(wp.0 as u32).filter(|c| c.is_ascii_digit() || *c == '.') {
                        self.filter_char(ch);
                    }
                    return Some((0, Action::None));
                }
                let c = wp.0 as u32;
                if c == 0x20 && (self.space_toggles_row() || self.space_held) {
                    return Some((0, Action::None));
                }
                if let Some(ch) = typed_char(&mut self.high_surrogate, c) {
                    self.edit.insert(ch.encode_utf8(&mut [0; 4]));
                    self.requery(Edit::Typed);
                }
                Some((0, Action::None))
            }
            WM_SYSCHAR => Some((0, Action::None)), // Alt+글자, 경고음 안 나게
            // 새 단축키를 기다리는 중: 수식 키만 누른 건 기다리고, Esc는 취소, 나머지는 조합으로 받음
            // Alt를 뗀 것도 여기서 끝내야 창 메뉴로 안 넘어감
            WM_KEYDOWN | WM_SYSKEYDOWN if self.hotkey_wait.is_some() => {
                // 이 키로 생긴 글자는 버림, 받은 단축키 뒤에 오는 공백 같은 게 검색어로 안 들어가게
                unsafe {
                    let _ = PeekMessageW(&mut MSG::default(), Some(self.hwnd), WM_CHAR, WM_CHAR, PM_REMOVE);
                }
                let vk = VIRTUAL_KEY(wp.0 as u16);
                let repeat = lp.0 & (1 << 30) != 0; // 누르고 있어 반복되는 입력
                let modifier = matches!(
                    vk,
                    VK_CONTROL | VK_LCONTROL | VK_RCONTROL | VK_MENU | VK_LMENU | VK_RMENU | VK_SHIFT | VK_LSHIFT | VK_RSHIFT | VK_LWIN | VK_RWIN
                );
                let act = if repeat || modifier {
                    Action::None
                } else if vk == VK_ESCAPE {
                    self.end_hotkey_wait();
                    Action::None
                } else {
                    let down = |k: VIRTUAL_KEY| unsafe { GetKeyState(k.0 as i32) } < 0;
                    let held = [(VK_CONTROL, MOD_CONTROL), (VK_MENU, MOD_ALT), (VK_SHIFT, MOD_SHIFT), (VK_LWIN, MOD_WIN), (VK_RWIN, MOD_WIN)];
                    let mods = held.iter().filter(|&&(k, _)| down(k)).fold(0, |a, (_, m)| a | m.0);
                    self.take_hotkey(HOT_KEY_MODIFIERS(mods), vk)
                };
                Some((0, act))
            }
            WM_SYSKEYUP if self.hotkey_wait.is_some() => Some((0, Action::None)),
            WM_KEYUP if wp.0 == VK_SPACE.0 as usize && self.space_held => {
                self.space_held = false;
                Some((0, Action::None))
            }
            WM_KEYDOWN | WM_SYSKEYDOWN => {
                // 잡은 채로 고르면 안 보이는 줄이 골라짐
                self.release_scroll();
                let mut vk = VIRTUAL_KEY(wp.0 as u16);
                if self.cancel_row() && vk == VK_ESCAPE {
                    return Some((0, Action::None));
                }
                if vk == VK_PROCESSKEY {
                    let space = self.space_held || self.space_toggles_row() || self.space_presses_setting() || self.space_presses_filter();
                    vk = ime_key(self.hwnd, space)?;
                    self.complete_composition();
                }
                let ctrl = unsafe { GetKeyState(VK_CONTROL.0 as i32) } < 0;
                // F10은 Alt 없이도 WM_SYSKEYDOWN으로 와서 메시지 종류 대신 Alt 눌림 비트(29)를 봄
                let alt = lp.0 & (1 << 29) != 0 || unsafe { GetKeyState(VK_MENU.0 as i32) } < 0;
                let shift = unsafe { GetKeyState(VK_SHIFT.0 as i32) } < 0;
                let repeat = lp.0 & (1 << 30) != 0;
                // F2·메뉴 키를 누르고 있으면 반복 입력이 시트를 열고 닫기를 되풀이해서 깜빡임
                // Enter는 시트를 닫거나 목록을 바꾼 뒤 반복 입력이 새 줄을 골라 곡 이동까지 감
                if repeat && matches!(vk, VK_F2 | VK_APPS | VK_F10 | VK_RETURN) {
                    return Some((0, Action::None));
                }
                // 컨트롤을 누른 Space는 뗄 때까지 반복을 버림
                // 새로 누르면 다시 정함, 잠깐 다른 창이 포커스를 가져가 뗀 걸 못 받았어도 다음 공백은 들어감
                if vk == VK_SPACE && repeat && self.space_held {
                    return Some((0, Action::None));
                }
                if vk == VK_SPACE && !repeat {
                    self.space_held = false;
                }
                if self.view == View::Filter {
                    // 붙여넣기를 누른 채로 첫 조회가 끝나도 다시 받지 않음
                    if repeat && ctrl && vk == VIRTUAL_KEY(0x56) && self.filter_sheet.rate_edit.is_none() {
                        return Some((0, Action::None));
                    }
                    // 숫자 칸 캐럿도 입력 칸처럼 치는 동안엔 켜진 채
                    self.filter_keyed = true;
                    self.caret_t0 = Instant::now();
                    if let Some(action) = self.filter_key(vk, ctrl, alt, shift) {
                        return Some((0, action));
                    }
                }
                if let Some(action) = self.preset_key(vk, ctrl, alt, shift) {
                    return Some((0, action));
                }
                if self.keyword_key(vk, ctrl, alt, shift, repeat) {
                    return Some((0, Action::None));
                }
                // 어디서나 되는 단축키
                if alt && vk == VIRTUAL_KEY(b'M' as u16) {
                    self.cycle_mode(if shift { -1 } else { 1 });
                    return Some((0, Action::Choice));
                }
                if alt && (vk == VK_LEFT || vk == VK_RIGHT) {
                    self.cycle_diff(if vk == VK_LEFT { -1 } else { 1 });
                    return Some((0, Action::Choice));
                }
                // 입력 중에는 캐럿 이동이 먼저임
                if !self.typed() && matches!(vk, VK_LEFT | VK_RIGHT) && self.arrow_tab(vk == VK_RIGHT) {
                    return Some((0, Action::None));
                }
                if vk == VK_TAB {
                    self.toggle_settings();
                    return Some((0, Action::None));
                }
                // 입력 칸 편집 단축키는 어느 보기에서나, 조합 중인 글자는 먼저 확정
                if ctrl && !shift && !alt && matches!(vk.0 as u8, b'A' | b'C' | b'X' | b'V') {
                    self.complete_composition();
                    if vk.0 as u8 != b'C' {
                        self.set_keyword_note(None);
                    }
                    self.edit_shortcut(vk.0 as u8);
                    return Some((0, Action::None));
                }
                if let Some(action) = self.exclude_key(vk, repeat) {
                    return Some((0, action));
                }
                // 뒤따르는 공백 글자를 안 버리면 검색어로 들어가 설정이 닫히거나 새로 연 시트 입력 칸에 들어감
                if vk == VK_SPACE && self.space_presses_setting() {
                    unsafe {
                        let _ = PeekMessageW(&mut MSG::default(), Some(self.hwnd), WM_CHAR, WM_CHAR, PM_REMOVE);
                    }
                    if repeat {
                        return Some((0, Action::None));
                    }
                    let act = self.settings_key(VK_RETURN);
                    // 검색 제외를 열었어도 누르고 있는 Space의 반복과 공백 글자는 뗄 때까지 그 입력 칸에 안 들어감
                    self.space_held = true;
                    return Some((0, act));
                }
                let act = if self.view == View::Settings && vk != VK_BACK { self.settings_key(vk) } else { self.list_key(vk, ctrl, shift) };
                Some((0, act))
            }
            WM_MOUSEMOVE => {
                let (x, y) = sys::mouse_at(lp);
                // 커서만 움직였으면 같은 그림이라 다시 안 그림
                self.on_mouse_move(x, y).then_some((0, Action::None))
            }
            WM_MOUSELEAVE => {
                self.tracking = false;
                self.in_zone = false;
                self.hover = Hit::None;
                self.beads.left();
                Some((0, Action::None))
            }
            WM_MOUSEWHEEL => {
                if self.view == View::Filter {
                    let (x, y) = sys::mouse_in(self.hwnd, lp);
                    return Some((0, self.filter_wheel(((wp.0 >> 16) as i16) as i32, x, y)));
                }
                // 한 칸에 한 줄, 정밀 휠과 터치패드는 모아서 칸으로 셈
                let d = ((wp.0 >> 16) as i16) as i32;
                if matches!(self.view, View::Results | View::History | View::Rolls | View::Exclude)
                    || (self.view == View::Settings && self.settings_scroll_max() > 0.0)
                {
                    let rows = self.scroller_mut().steps(d);
                    self.scroll_view(rows, sys::mouse_in(self.hwnd, lp));
                }
                Some((0, Action::None))
            }
            WM_RBUTTONUP => {
                let (x, y) = sys::mouse_at(lp);
                if let Hit::Row(i) = self.hit(x, y) {
                    self.open_row_sheet(i);
                }
                Some((0, Action::None))
            }
            WM_LBUTTONDOWN | WM_LBUTTONDBLCLK => {
                let (x, y) = sys::mouse_at(lp);
                // 첫 누름으로 목록이 바뀌면 (프리셋 적용, 필터 초기화) 두 번째 누름이 새 줄을 골라 곡 이동까지 감
                // 조회 토큰을 연결하면 붙여넣기 자리에 연결 해제와 새로고침이 옴
                // 카드의 릴리즈 페이지는 두 번 열림
                // 보기가 바뀌면 검색 제외 버튼 자리엔 DLC 줄이, 완료 버튼 자리엔 히스토리 탭이 오고 판이 줄면 창 밖이 되기도 함
                // 바의 버튼은 빠르게 열고 닫게 둠
                // 다른 자리는 보통 누름이라 토글·입력 칸·버튼은 그대로, 끌 수 있는 줄도 뗄 때 골라서 놓자마자 다시 잡을 수 있음
                use record_filter::Control::{Refresh, Reset, Token};
                let hit = self.hit(x, y);
                let grab = matches!(hit, Hit::Row(i) if self.reorderable(i));
                let (view, grabbed) = std::mem::replace(&mut self.pressed_in, (self.view, grab));
                let moved = view != self.view && y >= self.panel_top();
                let acts = match hit {
                    Hit::Row(_) => !(grab && grabbed),
                    // 풀린 줄이 접히면 다음 곡의 버튼이 같은 자리로 올라옴
                    Hit::ExcludeButton(_) => !self.exclude_filtered,
                    // 첫 누름이 판 밖이었으면 이미 닫혔음, 마지막 줄이 지워져 판이 줄면 그 자리가 판 밖이 됨
                    hit => matches!(hit, Hit::None | Hit::CardButton | Hit::RemoveKeyword(_) | Hit::FilterControl(Reset | Token | Refresh)),
                };
                if msg == WM_LBUTTONDBLCLK && (moved || acts) {
                    return Some((0, Action::None));
                }
                Some((0, self.on_click(x, y)))
            }
            WM_LBUTTONUP if self.dragging => {
                self.end_drag();
                Some((0, Action::None))
            }
            WM_LBUTTONUP if self.row_down.is_some() || self.holding_row() => {
                let (x, y) = sys::mouse_at(lp);
                Some((0, self.release_row(x, y)))
            }
            WM_LBUTTONUP if self.scroller().held() => {
                self.release_scroll();
                // 끄는 동안엔 호버를 안 봤음
                let (x, y) = sys::mouse_at(lp);
                self.on_mouse_move(x, y);
                Some((0, Action::None))
            }
            WM_LBUTTONUP if self.exclude_down.is_some() => {
                let (x, y) = sys::mouse_at(lp);
                let i = self.exclude_down.unwrap();
                let over = self.hit(x, y) == if self.exclude_tab == ExcludeTab::Songs { Hit::ExcludeButton(i) } else { Hit::ExcludeRow(i) };
                self.release_exclude();
                Some((0, if over { self.toggle_exclude(i) } else { Action::None }))
            }
            WM_LBUTTONUP if self.clear.held.is_some() => {
                let (x, y) = sys::mouse_at(lp);
                let over = self.hit(x, y) == Hit::ClearRolls;
                match self.release_clear() {
                    Some(held) if over && held < CLEAR_TAP_SECS && self.clear.tap => self.clear_rolls(),
                    Some(held) if over && held >= CLEAR_HOLD_SECS => self.finish_clear(),
                    _ => {}
                }
                self.rehover();
                Some((0, Action::None))
            }
            WM_LBUTTONUP if self.beads.down.is_some() => {
                self.beads.release();
                Some((0, Action::None))
            }
            WM_LBUTTONUP if self.toggle_down.is_some() => {
                let (x, y) = sys::mouse_at(lp);
                let toggle = self.toggle_down.unwrap();
                let over = self.hit(x, y) == Hit::Toggle(toggle);
                self.release_toggle();
                if over {
                    self.set_toggle(toggle, !self.toggle_value(toggle));
                    return Some((0, Action::Choice));
                }
                Some((0, Action::None))
            }
            // 키로 막대를 먼저 놓으면 끄는 동안 못 본 호버가 남음, 키로 고른 줄은 그대로 둠
            WM_LBUTTONUP => {
                let (x, y) = sys::mouse_at(lp);
                self.last_mouse = Some((x as i32, y as i32));
                let hover = self.hit(x, y);
                (std::mem::replace(&mut self.hover, hover) != hover).then_some((0, Action::None))
            }
            WM_CAPTURECHANGED => {
                self.dragging = false;
                self.cancel_row();
                if let Some(i) = self.exclude_down.take() {
                    self.exclude_rows[i].motion.release();
                }
                // 다른 데로 캡처를 뺏기면 안 바꾸고 놓음
                if let Some(toggle) = self.toggle_down.take() {
                    self.toggles[toggle as usize].release();
                }
                self.clear.release();
                self.beads.lost_capture();
                self.release_scroll();
                None
            }
            WM_ACTIVATE => {
                if (wp.0 & 0xFFFF) as u32 == WA_INACTIVE {
                    self.end_hotkey_wait();
                    // 바로 닫지 않음, 스크린샷 도구가 포커스를 가져갔을 수 있음
                    unsafe {
                        SetTimer(Some(self.hwnd), TIMER_FOCUS, 80, None);
                    }
                    return Some((0, Action::None));
                }
                unsafe {
                    let _ = KillTimer(Some(self.hwnd), TIMER_FOCUS);
                }
                None
            }
            WM_TIMER => {
                if wp.0 == TIMER_FOCUS {
                    let fg = unsafe { GetForegroundWindow() };
                    if fg == self.hwnd {
                        unsafe {
                            let _ = KillTimer(Some(self.hwnd), TIMER_FOCUS);
                        }
                    } else if !fg.0.is_null() && !sys::is_capture_tool(fg) {
                        unsafe {
                            let _ = KillTimer(Some(self.hwnd), TIMER_FOCUS);
                        }
                        return Some((0, Action::Hide));
                    }
                    return Some((0, Action::None));
                }
                if wp.0 == TIMER_SEARCH {
                    self.search_now();
                }
                Some((0, Action::None)) // 그리는 건 호출하는 쪽 (캐럿 깜빡임도)
            }
            _ => None,
        }
    }

    /// 설정 보기의 키, 포커스가 없으면 첫 컨트롤 기준
    fn settings_key(&mut self, vk: VIRTUAL_KEY) -> Action {
        let f = self.kb_focus.unwrap_or(FOCUS_MODE);
        if let Some(toggle) = Toggle::focused(f).filter(|_| matches!(vk, VK_LEFT | VK_RIGHT | VK_RETURN)) {
            if self.toggle_unavailable(toggle).is_some() {
                return Action::None;
            }
            self.focus_settings(f);
            let old = self.toggle_value(toggle);
            let on = if vk == VK_RETURN { !old } else { vk == VK_RIGHT };
            if old == on {
                return Action::None;
            }
            self.set_toggle(toggle, on);
            return Action::Choice;
        }
        match vk {
            VK_ESCAPE => {
                self.set_view(View::Results);
                Action::None
            }
            VK_UP => {
                self.move_settings(-1);
                Action::None
            }
            VK_DOWN => {
                // 처음 누른 화살표는 첫 컨트롤로
                self.move_settings(1);
                Action::None
            }
            VK_LEFT | VK_RIGHT => {
                let d = if vk == VK_LEFT { -1 } else { 1 };
                self.focus_settings(f);
                match f {
                    FOCUS_MODE => {
                        self.cycle_mode(d);
                        Action::Choice
                    }
                    FOCUS_DIFF => {
                        self.cycle_diff(d);
                        Action::Choice
                    }
                    _ => Action::None,
                }
            }
            VK_RETURN if f == FOCUS_EXCLUDE => {
                self.open_exclude();
                Action::None
            }
            VK_RETURN if f == FOCUS_RESCAN => Action::Scan,
            VK_RETURN if f == FOCUS_HOTKEY => {
                self.start_hotkey_wait();
                Action::None
            }
            _ => Action::None,
        }
    }

    /// 설정 밖 보기의 키와 설정의 Backspace: 줄 이동·고르기, 입력 칸 캐럿 이동과 지우기
    fn list_key(&mut self, vk: VIRTUAL_KEY, ctrl: bool, shift: bool) -> Action {
        if matches!(vk, VK_RETURN | VK_UP | VK_DOWN | VK_PRIOR | VK_NEXT) {
            self.search_now(); // 입력한 글에 맞는 결과로 동작함
        }
        match vk {
            // 프리셋 줄에선 Delete도 프리셋 시트를 엶, 찾는 중엔 입력 칸 글을 지움
            VK_DELETE if self.view == View::History && self.history_tab == HistoryTab::Presets && !self.typed() => {
                self.open_row_sheet(self.selected);
                Action::None
            }
            VK_ESCAPE if self.view == View::History => {
                self.set_view(View::Results);
                Action::None
            }
            VK_ESCAPE => Action::Hide,
            VK_RETURN if self.card().is_some() => self.card_action(),
            VK_RETURN => self.choose(self.selected),
            VK_UP => {
                self.move_sel(-1);
                Action::None
            }
            VK_DOWN => {
                self.move_sel(1);
                Action::None
            }
            VK_PRIOR => {
                self.move_sel(-(self.page() as i32));
                Action::None
            }
            VK_NEXT => {
                self.move_sel(self.page() as i32);
                Action::None
            }
            // 캐럿만 움직이면 다시 검색하지 않음, Ctrl은 단어 단위, Shift는 선택
            // 조합 중인 글자는 먼저 확정 (그래야 그 자리에 남음)
            VK_LEFT | VK_RIGHT | VK_HOME | VK_END => {
                self.complete_composition();
                move_caret(&mut self.edit, vk, ctrl, shift);
                self.input_changed();
                Action::None
            }
            // 조합 중 Backspace는 IME가 자모를 지움, Delete는 확정한 뒤 지움
            VK_BACK | VK_DELETE if vk == VK_DELETE || self.preedit.is_empty() => {
                self.complete_composition();
                // 지운 게 없으면 결과를 새로 기다리지 않음
                if erase(&mut self.edit, vk, ctrl) {
                    self.requery(Edit::Typed);
                    self.fade_if_cleared();
                }
                Action::None
            }
            _ => Action::None,
        }
    }

    /// 끄는 중이면 선택을 넓히고, 아니면 호버와 버튼들을 드러내는 영역, 줄 호버를 맞춤
    /// 그림이 달라질 수 있으면 true, 나머지 움직임은 [`Self::animating`]이 이어 그림
    fn on_mouse_move(&mut self, x: f32, y: f32) -> bool {
        if self.dragging {
            self.complete_composition(); // 위치는 조합 글자가 없는 글 기준
            self.edit.move_to(self.text_index(x), true);
            self.input_changed();
            return true;
        }
        if self.scroller_mut().drag(y) {
            self.follow_scroll();
            return true;
        }
        if self.drag_row(y) {
            return true;
        }
        let look = |p: &Self| (p.hover, p.in_zone, p.selected, p.scroll, p.exclude_focus);
        let before = look(self);
        self.point_at(x, y);
        // 누른 채 벗어나면 취소, 다시 들어와도 안 이어짐
        if self.hover != Hit::ClearRolls {
            self.release_clear();
        }
        look(self) != before || self.in_motion() || !self.rested
    }

    fn point_at(&mut self, x: f32, y: f32) {
        self.beads.drag((x, y), self.scale);
        if !self.tracking {
            sys::track_leave(self.hwnd);
            self.tracking = true;
        }
        self.hover = self.hit(x, y);
        self.in_zone = self.beads.zone(self.bar_rect(), (x, y), self.scale);
        self.beads.track(self.in_zone, self.hover != Hit::None);
        // Windows는 커서가 가만히 있어도 이동 메시지를 보냄 (띄운 뒤, 입력·스크롤 뒤)
        // 진짜 움직였을 때만 줄을 호버함, 아니면 선택이 커서 아래로 되돌아감
        let pos = (x as i32, y as i32);
        if self.last_mouse.replace(pos) == Some(pos) {
            return;
        }
        if self.view == View::Exclude {
            self.exclude_focus = None;
        }
        if let Hit::Row(i) = self.hover {
            // 스크롤 중 목록 밖으로 나가는 줄엔 강조 자리가 없음, 고를 수 없는 줄은 호버해도 그대로
            if i != self.selected && self.rows()[i].selectable() && (self.scroll..self.scroll + self.page()).contains(&i) {
                self.selected = i;
                // 아래 칸이 높아져 보이는 줄이 줄면 고른 줄이 가려질 수 있음
                self.fit_scroll();
                self.retarget_selection(false);
            }
        }
    }

    /// 왼쪽 버튼을 누른 자리의 동작
    fn on_click(&mut self, x: f32, y: f32) -> Action {
        let hit = self.hit(x, y);
        // 새 단축키를 기다리는 중 누르면 기다림을 끝냄, 단축키 버튼을 다시 누른 거면 그걸로 끝
        if self.hotkey_wait.is_some() {
            self.end_hotkey_wait();
            if hit == Hit::Hotkey {
                return Action::None;
            }
        }
        match hit {
            Hit::Filter => {
                self.toggle_filter();
                self.filter_keyed = false;
                self.press_bead(BEAD_FILTER, (x, y));
                Action::None
            }
            Hit::FilterControl(control) => {
                self.filter_keyed = false;
                let action = self.filter_control(control);
                // 결과·즐겨찾기의 필터 초기화는 안내·버튼이 줄로 바뀌어서 뽑은 기록 초기화처럼 겹쳐 바꿈
                // 필터 시트 안 컨트롤은 손잡이·칸 모션이 따로 있음
                if control == record_filter::Control::Reset && matches!(action, Action::Choice) {
                    match self.view {
                        View::Results => self.sheet_swap.swap(),
                        View::History => self.list_swap.swap(),
                        _ => {}
                    }
                }
                action
            }
            Hit::Text => {
                // 필터 시트에선 바가 글을 안 받아서 누르면 시트를 닫고 검색으로 돌아감, 치던 레이트는 닫을 때 확정
                if self.view == View::Filter {
                    self.toggle_filter();
                    self.filter_keyed = false;
                }
                // 조합 중인 글자는 확정하고, Shift를 누른 채면 선택을 넓힘
                // 고른 줄·설정 컨트롤은 풂, 커서를 안 움직이고 누르면 이동 메시지로는 안 풀려서 Space가 줄을 토글하거나 컨트롤을 누름
                self.exclude_focus = None;
                self.kb_focus = None;
                self.complete_composition();
                let shift = unsafe { GetKeyState(VK_SHIFT.0 as i32) } < 0;
                self.edit.move_to(self.text_index(x), shift);
                self.input_changed();
                self.dragging = true;
                unsafe {
                    SetCapture(self.hwnd);
                }
                Action::None
            }
            // 보기는 누를 때 바로 바뀌고 버튼은 뗄 때까지 부푼 채, 바뀐 보기를 기억해야 바로 안 놓임
            Hit::Gear => {
                self.toggle_settings();
                self.press_bead(BEAD_GEAR, (x, y));
                Action::None
            }
            Hit::History => {
                self.toggle_history();
                self.press_bead(BEAD_HISTORY, (x, y));
                Action::None
            }
            Hit::ModeSeg(i) => {
                self.set_mode(Mode::ALL[i]);
                self.kb_focus = None;
                Action::Choice
            }
            Hit::DiffSeg(i) => {
                self.set_diff(Diff::ALL[i]);
                self.kb_focus = None;
                Action::Choice
            }
            Hit::Exclude => {
                self.kb_focus = None;
                self.open_exclude();
                Action::None
            }
            Hit::DoneExclude => {
                self.close_exclude();
                Action::None
            }
            Hit::ExcludeTab(tab) => {
                self.set_exclude_tab(tab);
                Action::None
            }
            Hit::ExcludeRow(i) | Hit::ExcludeButton(i) if self.exclude_tab == ExcludeTab::Dlc || hit == Hit::ExcludeButton(i) => {
                self.exclude_focus = None;
                self.exclude_down = Some(i);
                // 곡 줄은 버튼이라 토글 노브 눌림이 없음
                if matches!(self.exclude_rows[i].kind, ExcludeKind::Dlc(_)) {
                    self.exclude_rows[i].motion.press();
                }
                unsafe { SetCapture(self.hwnd); }
                Action::None
            }
            Hit::Scroll => {
                match self.scroller_mut().press(y) {
                    0 => {
                        unsafe { SetCapture(self.hwnd); }
                        self.unfocus_scrolled();
                        self.follow_scroll();
                    }
                    d => {
                        let page = self.span().map_or(0.0, |s| s.view() / self.scroll_row()) as i32;
                        self.scroll_view(d * page, (x, y));
                    }
                }
                Action::None
            }
            Hit::Rescan => Action::Scan,
            Hit::CardButton => self.card_action(),
            Hit::Hotkey => {
                self.kb_focus = None;
                self.start_hotkey_wait();
                Action::None
            }
            // 누르는 동안 노브가 눌리고, 토글 위에서 떼면 바뀜
            Hit::Toggle(toggle) => {
                self.kb_focus = None;
                self.toggle_down = Some(toggle);
                self.toggles[toggle as usize].press();
                unsafe {
                    SetCapture(self.hwnd);
                }
                Action::None
            }
            Hit::Favorite => {
                self.toggle_sheet_favorite();
                Action::None
            }
            Hit::Tab(tab) => {
                self.set_history_tab(tab);
                Action::None
            }
            Hit::MemoTab(memo) => {
                self.set_memo_tab(memo);
                Action::None
            }
            Hit::MemoMode(mode) => {
                if let Some(diff) = self.keyword_edit.as_ref().map(|k| k.chart.1) {
                    self.set_memo_chart(mode, diff);
                }
                Action::None
            }
            Hit::MemoDiff(diff) => {
                if let Some((song, mode)) = self.keyword_edit.as_ref().map(|k| (k.song, k.chart.0)) {
                    // 없는 난이도는 흐린 칸이라 안 눌림
                    if self.catalog.songs[song].level(mode, diff).is_some() {
                        self.set_memo_chart(mode, diff);
                    }
                }
                Action::None
            }
            Hit::Done | Hit::DoneRolls => {
                self.close_row_sheet();
                Action::None
            }
            // 짧게 누른 건지 꾹 누르는 건지 아직 몰라서 여기선 안 지움
            Hit::ClearRolls => {
                // 입력 칸을 끌다 놓은 뒤에는 마지막 이동 좌표가 누른 자리와 다를 수 있음
                self.point_at(x, y);
                self.clear.press();
                unsafe {
                    SetCapture(self.hwnd);
                }
                Action::None
            }
            Hit::RemoveKeyword(i) => {
                self.delete_keyword(i);
                Action::None
            }
            Hit::PresetDelete => self.delete_sheet_preset(),
            Hit::DonePreset => self.save_preset_name(),
            // 예전 검색어 결과가 보이던 줄을 누르면 대신 지금 결과를 띄움
            Hit::Row(_) if self.search_now() => Action::None,
            Hit::Row(i) if self.reorderable(i) => {
                self.press_row(i, y);
                Action::None
            }
            Hit::Row(i) if self.rows()[i].selectable() => {
                self.selected = i;
                self.choose(i)
            }
            Hit::None => Action::Hide,
            // 필터 시트 빈 곳이나 바의 채보 칸 자리를 누르면 치던 레이트를 확정하고 포커스를 풂
            // 포커스가 남으면 숫자 키가 다시 그 칸을 엶
            Hit::Inside if self.view == View::Filter => {
                let changed = self.commit_rate();
                self.filter_sheet.focus = None;
                self.filter_changed(changed)
            }
            _ => Action::None,
        }
    }

    /// IME에 조합을 끝내라고 (CPS_COMPLETE) 또는 버리라고 (CPS_CANCEL) 알림
    fn notify_composition(&self, how: NOTIFY_IME_INDEX) {
        notify_composition(self.hwnd, how);
    }

    /// 조합 중인 글자를 캐럿 자리에 확정, 조합이 없으면 아무것도 안 함
    fn complete_composition(&mut self) {
        if finish_composition(self.hwnd, &mut self.edit, &mut self.preedit) {
            self.requery(Edit::Result);
        }
    }

    /// 입력 칸 편집 단축키 Ctrl+`A`·`C`·`X`·`V`, 바뀐 글은 다시 찾음
    fn edit_shortcut(&mut self, letter: u8) {
        match clipboard_key(self.hwnd, &mut self.edit, letter) {
            Some(true) => {
                self.requery(Edit::Typed);
                self.fade_if_cleared();
            }
            Some(false) => self.input_changed(),
            None => {}
        }
    }

    fn end_drag(&mut self) {
        if std::mem::take(&mut self.dragging) {
            unsafe {
                let _ = ReleaseCapture();
            }
        }
    }

    fn place_candidate_window(&self) {
        place_ime(self.hwnd, self.caret_x(), self.text_origin().1, self.px(lay::BAR_H));
    }

    // ---------------------------------------------------------------- 그리기

    /// 한 프레임 그림, 그래픽 장치가 사라졌으면 (`gfx::device_lost`) 바로 숨기고 리소스를 버림
    /// 다음 열기의 `prepare`가 새로 만듦
    pub fn render(&mut self) -> Result<()> {
        let r = self.draw_frame();
        if r.is_err() {
            self.moving = false; // 끝난 움직임을 계속 다시 그리지 않음
        }
        if r.as_ref().is_err_and(gfx::device_lost) {
            self.hide_now();
            self.drop_gfx();
        }
        r
    }

    /// 빛을 그린 자리에 맞춤, 카드·무작위 줄은 보이면 켜고 아니면 끔
    /// 닫힐 때 줄어드는 변환과 페이드도 같이
    fn place_beams(
        &self,
        b: &Beams,
        shrink: &windows_numerics::Matrix3x2,
        bar: D2D_RECT_F,
        open_t: f32,
        panel: Option<(D2D_RECT_F, f32)>,
        lit: bool,
        random: Option<(D2D_RECT_F, f32)>,
    ) -> Result<()> {
        if let Some(sc) = self.gfx.as_ref().and_then(Gfx::scene) {
            sc.set_transform(shrink)?;
        }
        b.bar.place((bar, open_t), panel.map(|(at, a)| (at, self.card_button(), open_t * a)), lit)?;
        if let Some((at, a)) = random {
            b.random.place(at, open_t * a)?;
        }
        b.random.set(random.is_some())
    }

    fn paint(&self) -> Paint<'_> {
        self.try_paint().unwrap()
    }

    /// 그리기 자원이 아직 없으면 None
    fn try_paint(&self) -> Option<Paint<'_>> {
        Some(Paint { g: self.gfx.as_ref()?, f: self.fonts.as_ref()?, s: self.scale })
    }

    /// 위쪽이 `y`인 줄의 재킷 자리, 줄 강조는 판 안쪽 8
    fn jacket_slot(&self, y: f32) -> D2D1_ROUNDED_RECT {
        jacket_slot(self.scale, self.px(lay::MARGIN) + self.px(lay::PAD), y)
    }

    /// 결과·히스토리·뽑은 기록·키워드·검색 제외의 곡 줄과 무작위 줄이 같이 씀 (`Paint::draw_row_text`)
    fn draw_row_text(&self, y: f32, right: f32, title: &str, sub: &str, tail: Option<(&str, usize)>, brushes: (&ID2D1SolidColorBrush, &ID2D1SolidColorBrush)) -> Result<(f32, f32)> {
        self.paint().draw_row_text(self.px(lay::MARGIN) + self.px(lay::PAD), y, right, (title, 0.0), sub, tail, (brushes.0, brushes.1))
    }

    /// 위쪽이 `y`인 무작위로 고르기 줄: 재킷 자리에 셔플 아이콘, 제목과 아랫줄 `note`는 `right` 왼쪽 8까지
    /// 결과·히스토리 목록의 무작위 줄과 뽑은 기록 맨 위 줄이 같이 씀
    fn draw_random_row(&self, y: f32, right: f32, note: &str) -> Result<()> {
        let g = self.gfx.as_ref().unwrap();
        self.draw_slot_icon(y, Icon::Random)?;
        self.draw_row_text(y, right - self.px(8.0), "무작위로 고르기", note, None, (&g.brush(TEXT)?, &g.brush(SUB)?))?;
        Ok(())
    }

    /// `초기화`는 안 움직이고 버튼이 넓어진 자리에 `전체`만 나타남
    fn draw_clear_button(&self, rl: &RollLayout) -> Result<()> {
        let (g, f, s) = (self.gfx.as_ref().unwrap(), self.fonts.as_ref().unwrap(), self.scale);
        let r = rl.clear;
        let on = self.can_clear_rolls();
        if on {
            draw_button_fill(g, r, self.hover == Hit::ClearRolls, s)?;
        } else {
            draw_button_off_fill(g, r, s)?;
        }
        let shown = self.clear.word_alpha();
        let gauge = self.clear.gauge();
        let ink = if on { TEXT } else { DISABLED };
        let (edge, fill, inner) = if self.clear.fade > 0.0 {
            // 다 지운 뒤에는 글을 한 번만 그리고 색을 이음
            // 두 색의 글을 겹쳐 흐리면 바탕과 비슷해지는 순간 글자 테두리만 남음
            let k = alpha_step(gauge);
            let at = |a: f32, b: f32| a + (b - a) * k;
            let v = at(ink.r, TINT.r);
            (r.right, with_alpha(TEXT, k), color(v, v, v, at(ink.a, TINT.a)))
        } else {
            (r.left + (r.right - r.left) * gauge, TEXT, TINT)
        };
        for (ink, left, right, fill) in [(ink, edge, r.right, None), (inner, r.left, edge, Some(fill))] {
            if left >= right {
                continue;
            }
            unsafe { g.dc.PushAxisAlignedClip(&rect(left, r.top, right, r.bottom), D2D1_ANTIALIAS_MODE_PER_PRIMITIVE) };
            let drawn = (|| -> Result<()> {
                if let Some(fill) = fill {
                    unsafe { g.dc.FillRoundedRectangle(&rounded(r, (lay::BUTTON_R * s).round()), &g.brush(fill)?) };
                }
                draw_centered(g, &f.item, rl.reset, record_filter::RESET_LABEL, ink)?;
                if shown > 0.0 {
                    // 가운데 맞춤은 끝 공백을 안 세서 그만큼 밀림
                    let l = g.layout(CLEAR_ALL_WORD, &f.item, r.right - r.left, r.bottom - r.top)?;
                    unsafe {
                        l.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
                        let brush = g.brush(ink)?;
                        brush.SetOpacity(shown);
                        g.dc.DrawTextLayout(gfx::pt(rl.word_x, r.top), &l, &brush, D2D1_DRAW_TEXT_OPTIONS_NONE);
                        brush.SetOpacity(1.0);
                    }
                }
                Ok(())
            })();
            unsafe { g.dc.PopAxisAlignedClip() };
            drawn?;
        }
        Ok(())
    }

    /// 재킷 자리에 곡 대신 아이콘: 옅은 채움 가운데에 글자색 아이콘 (무작위 줄, 히스토리의 플레이리스트·프리셋·저장 줄)
    fn draw_slot_icon(&self, y: f32, icon: Icon) -> Result<()> {
        let g = self.gfx.as_ref().unwrap();
        let slot = self.jacket_slot(y);
        unsafe { g.dc.FillRoundedRectangle(&slot, &g.brush(white(FILL_HOVER))?) };
        let r = slot.rect;
        g.fill_icon(icon, (r.left + r.right) / 2.0, (r.top + r.bottom) / 2.0, self.px(lay::ICON), &g.brush(TEXT)?)
    }

    /// 시트의 라벨·빈 칸 문구·안내 문구는 줄 높이 안 가운데, 잉크가 16 정렬선에 맞음
    /// `l0`·`r0`은 패널 안쪽 16 정렬선
    fn text_line(&self, text: &str, font: &IDWriteTextFormat, top: f32, h: f32, b: &ID2D1SolidColorBrush, (l0, r0): (f32, f32)) -> Result<()> {
        self.paint().text_line(text, font, (top, h), b, (l0, r0))
    }

    /// 설정 시트 (다 편 시트 자리), `l0`·`r0`은 패널 안쪽 16 정렬선
    fn draw_settings(&self, (l0, r0): (f32, f32)) -> Result<()> {
        let (g, f) = (self.gfx.as_ref().unwrap(), self.fonts.as_ref().unwrap());
        let dc = &g.dc;
        let s = self.scale;
        let (text_b, sub_b) = (g.brush(TEXT)?, g.brush(SUB)?);
        let l0t = l0 - BEARING; // 글자 x, 잉크가 16 정렬선에 맞음
        let sl = self.settings_layout();
        unsafe {
            let title = "검색 설정";
            let t = g.layout(title, &f.title, self.px(200.0), self.px(19.0))?;
            dc.DrawTextLayout(gfx::pt(l0t, sl.title), &t, &text_b, D2D1_DRAW_TEXT_OPTIONS_NONE);
            // 머리 줄 오른쪽: 곡 데이터 상태, 새 버전이 있으면 그 안내를 조금 밝게
            // 오른쪽 정렬선에 붙이고 제목 오른쪽 12 앞에서 말줄임, 글자 기준선은 제목과 같음
            if let Some((line, bright)) = &self.status_line {
                let left = l0t + self.measure(title, |f| &f.title) + self.px(12.0);
                let st = g.layout(line, &f.sub, (r0 - left).max(0.0), self.px(18.0))?;
                let mut live = self.live.borrow_mut();
                live.status.show(line, false, *bright as u8, self.frame_no);
                let pen = Pen { g, font: &f.sub, scale: s, tones: &[FAINT, SUB], width: (r0 - left).max(0.0), align: Align::Right };
                live.status.draw(&pen, gfx::pt(left, sl.title + baseline(&t) - baseline(&st)))?;
            }
            // 화살표로 바꾸는 컨트롤은 (한 번 쓴 뒤로) 테두리 없이 라벨 밝기로만 표시
            for (focus, label, y) in [(FOCUS_MODE, "버튼 모드", sl.labels[0]), (FOCUS_DIFF, "난이도", sl.labels[1])] {
                let ll = g.layout(label, &f.sub, self.px(200.0), self.px(18.0))?;
                let lb = if self.kb_focus == Some(focus) { &text_b } else { &sub_b };
                dc.DrawTextLayout(gfx::pt(l0t, y), &ll, lb, D2D1_DRAW_TEXT_OPTIONS_NONE);
            }
            draw_segments(g, f, sl.mode, &Mode::ALL.map(Mode::label), self.seg[SEG_MODE].ends(), lay::SEG_R, s)?;
            draw_segments(g, f, sl.diff, &Diff::ALL.map(Diff::label), self.seg[SEG_DIFF].ends(), lay::SEG_R, s)?;
            let note_b = g.brush(FAINT)?;
            let lt = g.layout("내 곡 목록", &f.item_bold, self.px(200.0), self.px(20.0))?;
            dc.DrawTextLayout(gfx::pt(l0t, sl.list_title), &lt, &text_b, D2D1_DRAW_TEXT_OPTIONS_NONE);
            let label = if self.owned.is_some() { RESCAN } else { "목록 인식" };
            draw_button(g, &f.item, sl.rescan, label, matches!(self.hover, Hit::Rescan) || self.kb_focus == Some(FOCUS_RESCAN), s)?;
            let lit = self.owned.is_some().then(|| self.hover == Hit::Exclude || self.kb_focus == Some(FOCUS_EXCLUDE));
            draw_button_or_off(g, &f.item, sl.exclude, EXCLUDE_TITLE, lit, s)?;
            // 설명 줄은 내용이 바뀌면 숫자는 굴리고 글은 바꿈 (`Live`)
            let note_pen = |width: f32| Pen { g, font: &f.sub, scale: s, tones: &[FAINT, TEXT], width, align: Align::Left };
            {
                let mut live = self.live.borrow_mut();
                live.notes[0].show(&self.exclude_note(), false, 0, self.frame_no);
                live.notes[0].draw(&note_pen(sl.exclude.left - self.px(12.0) - l0), gfx::pt(l0t, sl.list_note))?;
            }
            // 단축키: 새 조합을 기다리는 동안 버튼이 눌린 채, 못 받으면 아랫줄에 잠깐 이유
            let ht = g.layout("검색창 단축키", &f.item_bold, self.px(200.0), self.px(20.0))?;
            dc.DrawTextLayout(gfx::pt(l0t, sl.hotkey_title), &ht, &text_b, D2D1_DRAW_TEXT_OPTIONS_NONE);
            let waiting = self.hotkey_wait.is_some();
            draw_button(g, &f.item, sl.hotkey, &self.hotkey_text(), waiting || self.hover == Hit::Hotkey || self.kb_focus == Some(FOCUS_HOTKEY), s)?;
            // 받을 수 없는 키를 누르면 잠깐 그 이유를 밝게
            let (note, tone) = match self.hotkey_note.filter(|(_, at)| at.elapsed().as_secs_f32() < HOTKEY_NOTE_SECS) {
                Some((why, _)) => (why, 1),
                None if waiting => ("Esc로 취소", 0),
                None => ("선곡 화면에서 검색창을 여는 키", 0),
            };
            {
                let mut live = self.live.borrow_mut();
                live.notes[1].show(note, false, tone, self.frame_no);
                live.notes[1].draw(&note_pen(sl.hotkey.left - self.px(12.0) - l0), gfx::pt(l0t, sl.hotkey_note))?;
            }
            let infos = Toggle::ALL.map(|t| self.info_rect(t, &sl));
            // 토글 줄은 같은 모양: 제목, 토글 왼쪽 12까지 설명, 버튼 줄 가운데 토글
            for (ToggleRow { title: title_y, toggle: r, note: note_y }, toggle) in sl.toggles.into_iter().zip(Toggle::ALL) {
                let tl = g.layout(toggle.text().0, &f.item_bold, self.px(200.0), self.px(20.0))?;
                dc.DrawTextLayout(gfx::pt(l0t, title_y), &tl, &text_b, D2D1_DRAW_TEXT_OPTIONS_NONE);
                if let Some(r) = infos[toggle as usize] {
                    self.paint().draw_info(r, self.hover == Hit::Info(toggle))?;
                }
                let (note, on) = self.toggle_status(toggle);
                if matches!(toggle, Toggle::Glass | Toggle::AutoRecord) {
                    let mut live = self.live.borrow_mut();
                    let line = &mut live.notes[toggle as usize];
                    line.show(note, false, 0, self.frame_no);
                    line.draw(&note_pen(r.left - self.px(12.0) - l0), gfx::pt(l0t, note_y))?;
                } else {
                    let nl = g.layout(note, &f.sub, r.left - self.px(12.0) - l0, self.px(18.0))?;
                    dc.DrawTextLayout(gfx::pt(l0t, note_y), &nl, &note_b, D2D1_DRAW_TEXT_OPTIONS_NONE);
                }
                let m = &self.toggles[toggle as usize];
                if on.is_none() {
                    draw_toggle_off(g, r, s)?;
                } else {
                    draw_toggle(g, r, m.values(), self.hover == Hit::Toggle(toggle) || self.kb_focus == Some(FOCUS_KEEP + toggle as usize), s)?;
                }
            }
        }
        self.settings_scroll_s.draw(g)
    }

    /// 떠 있는 안내 판을 얹은 설정 시트, 판이 비쳐서 그 자리의 글은 빼고 그림
    /// 뜨는 동안엔 판이 없는 시트와 비율대로 섞음, 따로 흐려 겹치면 잠깐 뒤가 더 비쳐 깜빡여 보임
    unsafe fn draw_tips(&self, mut sheet: ID2D1CommandList) -> Result<ID2D1CommandList> {
        let (p, sl) = (self.paint(), self.settings_layout());
        let (g, dc) = (p.g, &p.g.dc);
        let draw = |image: &ID2D1Image| dc.DrawImage(image, None, None, D2D1_INTERPOLATION_MODE_LINEAR, D2D1_COMPOSITE_MODE_SOURCE_OVER);
        for (i, toggle) in Toggle::ALL.into_iter().enumerate() {
            let shown = alpha_step(self.tips[i].value());
            let (Some(tip), Some(icon)) = (toggle.tip().filter(|_| shown > 0.0), self.info_rect(toggle, &sl)) else { continue };
            let r = p.tip_rect(tip, icon, self.tips_below[i]);
            let all: ID2D1Geometry = g.factory.CreateRectangleGeometry(&rect(0.0, 0.0, g.size.0, g.size.1))?.cast()?;
            let hole: ID2D1Geometry = g.factory.CreateRoundedRectangleGeometry(&rounded(r, self.px(lay::BUTTON_R)))?.cast()?;
            let around: ID2D1Geometry = g.factory.CreateGeometryGroup(D2D1_FILL_MODE_ALTERNATE, &[Some(all), Some(hole)])?.cast()?;
            let page: ID2D1Image = sheet.cast()?;
            let tipped = record(dc, || {
                dc.PushLayer(&gfx::layer(1.0, Some(&around)), None);
                draw(&page);
                dc.PopLayer();
                p.draw_tip_plate(tip, r)
            })?;
            sheet = if shown < 1.0 {
                let mix = cross_fade(g, &tipped.cast()?, &page, shown)?;
                record(dc, || {
                    draw(&mix);
                    Ok(())
                })?
            } else {
                tipped
            };
        }
        Ok(sheet)
    }

    /// 필터 시트 (다 편 시트 자리), `l0`·`r0`은 패널 안쪽 16 정렬선
    /// 조회 토큰이 없으면 기록 칸 (정렬의 레이트, 레이트, 기록 상태)이 흐리고 안 눌림
    fn draw_filter(&self, (l0, r0): (f32, f32), now: Instant) -> Result<()> {
        use record_filter::{Bound, Control, Play, Sort};
        let (g, f) = (self.gfx.as_ref().unwrap(), self.fonts.as_ref().unwrap());
        let dc = &g.dc;
        let s = self.scale;
        let l0t = l0 - BEARING;
        let fl = self.filter_layout();
        let rows = self.filter_rows();
        let sort_control = Control::Sort(Sort::Title);
        let play_control = Control::Play(Play::All);
        let sort_row = &rows[sort_control.row()];
        let archive_row = &rows[Control::Token.row()];
        let rate_row = &rows[Control::Rate(Bound::Lower).row()];
        let play_row = &rows[play_control.row()];
        let on = if self.records.connected() { 1.0 } else { 0.0 };
        let ink = |c: D2D1_COLOR_F| g.brush(white(DISABLED.a + (c.a - DISABLED.a) * on));
        let text_b = g.brush(TEXT)?;
        // 키로 옮긴 포커스만 보여 줌, 세그먼트 줄은 설정 시트처럼 라벨 밝기로
        let focus = self.filter_sheet.focus.filter(|_| self.filter_keyed);
        let lit = |c: Control| self.hover == Hit::FilterControl(c) || focus == Some(c);
        let label = |text: &str, font: &IDWriteTextFormat, top: f32, right: f32, b: &ID2D1SolidColorBrush| -> Result<()> {
            let l = g.layout(text, font, (right - l0).max(0.0), self.px(20.0))?;
            unsafe {
                dc.DrawTextLayout(gfx::pt(l0t, top), &l, b, D2D1_DRAW_TEXT_OPTIONS_NONE);
            }
            Ok(())
        };
        let row_label = |control: Control| {
            if focus.is_some_and(|c| c.row() == control.row()) {
                TEXT
            } else {
                SUB
            }
        };
        unsafe {
            label(rows[Control::Reset.row()].label, &f.title, fl.title, r0, &text_b)?;
            let reset = self.filter_enabled(Control::Reset).then(|| lit(Control::Reset));
            draw_button_or_off(g, &f.item, fl.reset, record_filter::RESET_LABEL, reset, s)?;

            label(sort_row.label, &f.sub, fl.sort_label, r0, &g.brush(row_label(sort_control))?)?;
            let sort = Segments {
                cells: sort_row.choices.iter().map(|c| (c.text.as_str(), if c.control == Control::Sort(Sort::Rate) { on } else { 1.0 })).collect(),
                thumb: self.seg[SEG_SORT].ends(),
                thumb_a: 1.0,
                arrows: Some(&self.sort_arrow),
                tails: &[],
            };
            draw_segment_set(g, f, fl.sort, &sort, lay::SEG_R, s)?;

            // 기록 줄: 설정의 내 곡 목록 줄과 같은 두 줄 묶음
            label(archive_row.label, &f.item_bold, fl.archive_title, r0, &text_b)?;
            let (status, note_right) = (self.filter_status(), fl.token.left - self.px(12.0));
            {
                // 받는 동안 빛 띠가 지나감
                let mut live = self.live.borrow_mut();
                let line = &mut live.archive;
                line.show(&status, self.records.loading && self.link_rejected.is_none(), 0, self.frame_no);
                let pen = Pen { g, font: &f.sub, scale: s, tones: &[FAINT], width: (note_right - l0).max(0.0), align: Align::Left };
                line.draw(&pen, gfx::pt(l0t, fl.archive_note))?;
            }
            draw_button(g, &f.item, fl.token, &archive_row.choices[0].text, lit(Control::Token), s)?;
            if let Some(r) = fl.refresh {
                draw_refresh_button(g, r, self.filter_enabled(Control::Refresh).then(|| lit(Control::Refresh)), s)?;
            }

            label(rate_row.label, &f.item_bold, fl.rate_title, r0, &ink(TEXT)?)?;
            label("기록 없는 패턴은 제외", &f.sub, fl.rate_note, fl.lower.left - self.px(12.0), &ink(FAINT)?)?;
            for (i, (bound, r, hint)) in [(Bound::Lower, fl.lower, "최소"), (Bound::Upper, fl.upper, "최대")].into_iter().enumerate() {
                self.draw_rate_field(r, bound, &rate_row.choices[i].text, hint, lit(Control::Rate(bound)), now)?;
            }
            let tl = g.layout_centered("~", &f.item, fl.tilde.right - fl.tilde.left, fl.tilde.bottom - fl.tilde.top)?;
            dc.DrawTextLayout(gfx::pt(fl.tilde.left, fl.tilde.top), &tl, &ink(FAINT)?, D2D1_DRAW_TEXT_OPTIONS_NONE);

            label(play_row.label, &f.sub, fl.play_label, r0, &ink(row_label(play_control))?)?;
            let play = Segments {
                cells: play_row.choices.iter().map(|c| (c.text.as_str(), on)).collect(),
                thumb: self.seg[SEG_PLAY].ends(),
                thumb_a: on,
                arrows: None,
                tails: &[],
            };
            draw_segment_set(g, f, fl.play, &play, lay::SEG_R, s)?;
        }
        Ok(())
    }

    fn caret_visible(&self, now: Instant) -> bool {
        caret_on(self.caret_t0, now)
    }

    /// 레이트 숫자 칸: 버튼과 같은 30 높이·모서리 8, 비면 "최소"·"최대"를 흐리게
    /// 고치는 중이면 진한 채움에 캐럿 (선택은 입력 칸처럼 밝은 띠), 조회 토큰이 없으면 누를 수 없는 버튼 색
    fn draw_rate_field(&self, r: D2D_RECT_F, bound: record_filter::Bound, value: &str, hint: &str, lit: bool, now: Instant) -> Result<()> {
        let (g, f) = (self.gfx.as_ref().unwrap(), self.fonts.as_ref().unwrap());
        let dc = &g.dc;
        let connected = self.records.connected();
        let on = if connected { 1.0 } else { 0.0 };
        let editing = self.filter_sheet.rate_edit.as_ref().filter(|e| e.bound == bound).map(|e| &e.edit);
        let fill = if connected && (editing.is_some() || lit) {
            FILL_STRONG
        } else {
            FILL_TRACK + (FILL_SELECTED - FILL_TRACK) * on
        };
        let h = r.bottom - r.top;
        unsafe {
            dc.FillRoundedRectangle(&rounded(r, self.px(lay::BUTTON_R)), &g.brush(white(fill))?);
            let Some(edit) = editing else {
                // 휠로 바꾸면 숫자가 구름, 빈 칸 안내 글은 가장 흐리게
                let mut live = self.live.borrow_mut();
                let line = &mut live.rate[matches!(bound, record_filter::Bound::Upper) as usize];
                line.show(if value.is_empty() { hint } else { value }, false, value.is_empty() as u8, self.frame_no);
                let tones = [white(DISABLED.a + (TEXT.a - DISABLED.a) * on), DISABLED];
                let pen = Pen { g, font: &f.item, scale: self.scale, tones: &tones, width: r.right - r.left, align: Align::Center };
                return line.draw(&pen, gfx::pt(r.left, r.top + (h - live_text::line_height(g, &f.item)?) / 2.0));
            };
            self.paint().draw_field(r, edit, self.caret_visible(now) && !self.closing)
        }
    }

    fn draw_keyword_head(&self, song: &Song, jacket: Option<&ID2D1Bitmap1>, kl: &KeywordLayout) -> Result<()> {
        let (g, f) = (self.gfx.as_ref().unwrap(), self.fonts.as_ref().unwrap());
        let dc = &g.dc;
        let s = self.scale;
        let (text_b, sub_b) = (g.brush(TEXT)?, g.brush(SUB)?);
        let icon_box = self.px(lay::ICON);
        let ct = self.panel_top();
        unsafe {
            // 곡 줄: 결과 줄과 같은 재킷·제목·아랫줄 (선택 강조 없음), 레벨 칸 자리에 별과 완료 버튼
            let y = ct + self.px(lay::PAD);
            if let Some(bmp) = jacket {
                draw_jacket(g, bmp, &self.jacket_slot(y), 1.0)?;
            }
            self.draw_row_text(y, kl.fav.left - self.px(8.0), &song.name, &song.composer, self.sub_tail(song, false).as_deref().map(|t| (t, 0)), (&text_b, &sub_b))?;
            draw_button(g, &f.item, kl.done, DONE_LABEL, self.hover == Hit::Done, s)?;
            // 별 버튼: 완료와 같은 바탕에 별, 꺼지면 테두리만 글자색, 켜지면 테두리도 노랑으로 바뀌고 노랑 채움을 겹침 (`StarMotion`)
            // 켤 땐 가운데를 중심으로 눌렸다 돌아오고 버튼 가운데에서 점이 튐
            draw_button_fill(g, kl.fav, self.hover == Hit::Favorite, s)?;
            let (sx, sy) = ((kl.fav.left + kl.fav.right) / 2.0, (kl.fav.top + kl.fav.bottom) / 2.0);
            let (on, pop) = self.star_now();
            let on = alpha_step(on);
            let mix = |a: f32, b: f32| a + (b - a) * on;
            let ink = color(mix(TEXT.r, FAVORITE.r), mix(TEXT.g, FAVORITE.g), mix(TEXT.b, FAVORITE.b), mix(TEXT.a, FAVORITE.a));
            g.fill_icon(Icon::StarOff, sx, sy, icon_box * pop, &g.brush(ink)?)?;
            if on > 0.0 {
                g.fill_icon(Icon::StarOn, sx, sy, icon_box * pop, &g.brush(with_alpha(FAVORITE, on))?)?;
            }
            if let Some(m) = &self.star {
                let t = m.elapsed();
                for sp in &m.sparks {
                    let Some((reach, scale, a)) = sp.at(t) else { continue };
                    let (dx, dy) = (sp.angle.cos() * sp.dist * reach * s, sp.angle.sin() * sp.dist * reach * s);
                    dc.FillEllipse(&circle(sx + dx, sy + dy, sp.size / 2.0 * scale * s), &g.brush(with_alpha(FAVORITE, alpha_step(a)))?);
                }
            }
        }
        draw_segments(g, f, kl.tabs, &["키워드", "메모"], self.seg[SEG_KEYWORD].ends(), lay::SEG_R, s)
    }

    fn draw_keywords(&self, song: &Song, kl: &KeywordLayout, (l0, r0): (f32, f32)) -> Result<()> {
        let (g, f) = (self.gfx.as_ref().unwrap(), self.fonts.as_ref().unwrap());
        let h = self.px(lay::CHIP_H);
        if kl.memo.as_ref().map_or(song.user_keys.is_empty(), String::is_empty) {
            self.text_line(NOTHING_YET, &f.item_regular, kl.body_top, h, &g.brush(FAINT)?, (l0, r0))?;
        }
        if let Some((mode, diff)) = kl.charts {
            draw_segments(g, f, mode, &Mode::ALL.map(Mode::label), self.seg[SEG_MEMO_MODE].ends(), lay::SEG_R, self.scale)?;
            let now = self.keyword_edit.as_ref().map_or(self.mode_choice, |k| k.chart.0);
            let cells = Diff::ALL.map(|d| (d.label(), if song.level(now, d).is_some() { 1.0 } else { 0.0 })).to_vec();
            let seg = Segments { cells, thumb: self.seg[SEG_MEMO_DIFF].ends(), thumb_a: 1.0, arrows: None, tails: &[] };
            draw_segment_set(g, f, diff, &seg, lay::SEG_R, self.scale)?;
        }
        if let Some(text) = &kl.memo {
            let count = memo_count(text);
            let end = r0 - self.measure(&count, |f| &f.sub).ceil() - self.px(lay::INSET);
            self.text_line(text, &f.item, kl.body_top, h, &g.brush(TEXT)?, (l0, end))?;
            draw_right(g, &f.sub, (kl.body_top, h), r0, &count, SUB)?;
        }
        let over = if let Hit::RemoveKeyword(i) = self.hover { Some(i) } else { None };
        self.paint().draw_chips(&kl.chips, &song.user_keys, self.keyword_remove_mark(), over)?;
        if let Some(message) = self.keyword_note() {
            self.text_line(message, &f.sub, kl.note, self.px(16.0), &g.brush(SUB)?, (l0, r0))?;
        }
        Ok(())
    }

    /// 바 채보 칸 글을 불투명도 `alpha`로, 사라지는 동안에도 마지막 글 그대로 (`cond_text`)
    /// `scaled`면 줄여 그리는 중
    fn draw_cond(&self, alpha: f32, scaled: bool) -> Result<()> {
        let (g, f) = (self.gfx.as_ref().unwrap(), self.fonts.as_ref().unwrap());
        let cr = self.cond_rect();
        unsafe {
            let cl = g.layout(&self.cond_text, &f.small, self.px(lay::COND_W) * 2.0, cr.bottom - cr.top)?;
            cl.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
            let mut m = DWRITE_TEXT_METRICS::default();
            cl.GetMetrics(&mut m)?;
            let text_x = cr.right - m.width;
            // 줄이는 동안 글자를 픽셀 줄에 맞추면 기준점과 따로 놀아 0.5 px쯤 아래로 밀림
            // 안 맞추되 맞춰 그렸을 때의 기준선 자리에서 시작해서 처음에 안 튐
            let (top, opt) = if scaled {
                let base = cr.top + m.top + baseline(&cl);
                (cr.top + base.round() - base, D2D1_DRAW_TEXT_OPTIONS_NO_SNAP)
            } else {
                (cr.top, D2D1_DRAW_TEXT_OPTIONS_NONE)
            };
            g.dc.DrawTextLayout(gfx::pt(text_x, top), &cl, &g.brush(with_alpha(SUB, alpha))?, opt);
        }
        Ok(())
    }

    /// 검색 바 입력 칸 (`Paint::draw_input`), 캐럿이 칸 안에 오게 민 거리를 돌려줌, 부르는 쪽이 `text_scroll`에 넣음
    /// 버튼이 들어가는 동안엔 글이 바와 같이 돌아오고 (`return_scroll`), 다 들어가 멈추면 원래대로
    fn draw_input(&self, bar: D2D_RECT_F, now: Instant) -> Result<f32> {
        let (tx, _) = self.text_origin();
        // 필터 시트에선 글자가 입력 칸에 안 들어감, 숫자 칸 캐럿은 그 칸에
        let typing = self.view != View::Filter;
        let caret = self.caret_visible(now) && typing && !self.closing;
        let fit = |caret_x, end, room| match self.text_return {
            Some((s0, r0)) => return_scroll(s0, r0, self.beads.bar_reveal(), caret_x, room),
            None => fit_scroll(self.text_scroll, caret_x, end, room),
        };
        self.paint().draw_input(bar, (tx, self.text_right() - tx), self.input_hint(), (&self.edit, &self.preedit), caret, fit)
    }

    fn draw_frame(&mut self) -> Result<()> {
        if self.gfx.is_none() || self.fonts.is_none() || self.fx.is_none() {
            return Ok(());
        }
        let now = Instant::now();
        // 쉬다가 (커서 깜빡임만) 다시 움직이면 첫 걸음은 지난번부터 흐른 시간이 아니라 한 프레임
        let dt = if self.moving { (now - self.last).as_secs_f32() } else { 1.0 / gfx::MAX_FPS as f32 };
        self.last = now;
        self.frame_no += 1;
        self.live.get_mut().all().for_each(|t| t.step(dt));
        if let Some(g) = &self.gfx {
            for t in self.live.borrow_mut().all() {
                unsafe { t.prepare(g)? };
            }
        }
        self.update_reveal(now);
        self.sel_y.step(dt);
        self.step_row_motion(dt);
        self.step_clear(dt);
        let (span, over) = (self.span(), self.hover == Hit::Scroll);
        if self.scroller_mut().lay(span, over) {
            self.follow_scroll();
        }
        self.scroll_s.step(dt);
        self.step_reorder(dt);
        self.exclude_scroll_s.step(dt);
        self.step_settings_scroll(dt);
        self.refresh_scroll_hover();
        for (i, toggle) in Toggle::ALL.into_iter().enumerate() {
            let on = self.hover == Hit::Info(toggle);
            // 뜰 때 스크롤이 멈출 자리로 정함, 움직이는 동안 반대쪽으로 안 튐
            if on && self.tips[i].target() == 0.0 {
                let room = self.px(lay::CHIP_GAP) + self.px(TIP_H);
                let sl = self.settings_layout_at(self.panel_top() - self.settings_scroll_s.target);
                self.tips_below[i] = self.info_rect(toggle, &sl).is_some_and(|r| r.top - room < self.panel_top());
            }
            crate::recent_filter::fade(&mut self.tips[i], on);
        }
        self.step_exclude_highlight(dt);
        self.retarget_segments();
        self.seg.iter_mut().for_each(|s| s.step(dt));
        self.toggles.iter_mut().chain(self.exclude_rows.iter_mut().map(|r| &mut r.motion)).for_each(|t| t.step(dt));
        self.retarget_filter_motion();
        self.sort_arrow.step(dt, self.seg[SEG_SORT].ends());
        self.step_bar_swaps(dt);
        self.retarget_panel();
        self.open_s.step(dt);
        self.beads.step_reveal(dt);
        self.beads.step(dt, self.view, self.scale);
        self.panel_h.step(dt);
        self.rest_on_pixels();
        if self.shown.target() <= 0.0 && self.shown.done() {
            self.panel_h.snap(0.0); // 다 사라짐, 접히다 남은 높이도 정리
        }
        if self.closing && self.close.done() {
            self.finish_hide();
            return Ok(());
        }

        // 화면에 그릴 결과: 스크롤 중 미끄러져 들어오거나 끄는 줄에 비켜나는 줄까지
        let pitch = self.px(lay::ROW_H);
        let listed = matches!(self.sheet, Sheet::Results | Sheet::History | Sheet::Rolls);
        let n_rows = self.rows_of(self.sheet).len();
        let foot = self.foot_of(self.sheet);
        let n_page = n_rows.min(page_above(foot.as_ref()));
        let shown: Vec<usize> = if listed {
            let end = pitch * n_page as f32;
            let seen = |y: f32| y > -pitch && y < end;
            // 옮기는 줄이 없으면 다 제 칸에 있음, 조건 검색은 만 줄 가까이 나옴
            let first = (self.scroll_s.value / pitch) as usize;
            let near = if self.reorder.is_some() { 0..n_rows } else { first..n_rows.min(first + n_page + 1) };
            near.filter(|&i| seen(self.row_top(i))).collect()
        } else {
            Vec::new()
        };
        // 고를 수 없는 줄도 곡 데이터에 있는 곡이면 재킷
        let ids: Vec<Option<u32>> = shown
            .iter()
            .map(|&j| match self.rows_of(self.sheet)[j] {
                Row::Unavailable(e) => self.unavailable_song(e).map(|s| s.id),
                row => row.song().map(|i| self.catalog.songs[i].id),
            })
            .collect();
        let jackets: Vec<Option<ID2D1Bitmap1>> = ids.iter().map(|id| id.and_then(|id| self.jacket(id))).collect();
        let kw_jacket = self.keyword_song().map(|s| s.id).and_then(|id| self.jacket(id));
        // 검색 제외 목록 자리에 걸치는 줄과 곡 줄 재킷
        let exclude_ids: Vec<(usize, Option<u32>)> = if self.sheet == Sheet::Exclude {
            self.exclude_shown().into_iter().map(|i| (i, self.exclude_rows[i].kind.song().map(|s| self.catalog.songs[s].id))).collect()
        } else {
            Vec::new()
        };
        let exclude_shown: Vec<_> = exclude_ids.into_iter().map(|(i, id)| (i, id.and_then(|id| self.jacket(id)))).collect();
        let badges = if listed { self.badge_bitmaps() } else { None };

        let glass = self.glass_mix();
        let g = self.gfx.as_ref().unwrap();
        let f = self.fonts.as_ref().unwrap();
        let fx = self.fx.as_ref().unwrap();
        let s = self.scale;
        let bar = self.bar_rect();
        let blob = self.beads.geometry(g, bar, s)?;
        let sg = self.sheet_geom();
        let (panel, panel_a) = (sg.rect, sg.alpha);
        // 펼쳐지기 시작할 때처럼 1 px도 안 되는 판은 판·그림자·테두리 다 안 그림
        let has_panel = panel_a > 0.0 && panel.bottom - panel.top >= 1.0;
        // 둥근 사각형은 반지름이 높이 절반을 넘으면 모양이 정해지지 않음
        let pr = self.px(lay::PANEL_R).min((panel.bottom - panel.top) / 2.0).min((panel.right - panel.left) / 2.0);
        // 열 땐 따로 페이드 인, 닫을 땐 그 순간의 불투명도에서 흐려짐
        let fade = 1.0 - self.close.value();
        let open_t = Ease::OUT.apply((self.shown_at.elapsed().as_secs_f32() / OPEN_FADE).min(1.0)) * fade;
        // 닫을 땐 전부 한 덩어리로 바 가운데 쪽으로 줄어듦
        let k = 1.0 - (1.0 - CLOSE_SCALE) * (1.0 - fade);
        let (ox, oy) = (self.px(lay::MARGIN + lay::W / 2.0), self.px(lay::MARGIN + lay::BAR_H / 2.0));
        let shrink = windows_numerics::Matrix3x2 { M11: k, M12: 0.0, M21: 0.0, M22: k, M31: ox * (1.0 - k), M32: oy * (1.0 - k) };
        let (mut sheet_drawn, mut list_drawn) = (None, None);

        unsafe {
            let dc = &g.dc;
            let target = dc.GetTarget()?;
            let _home = Retarget(dc, target.clone()); // 마스크와 빛은 다른 데 기록함, 끝나면 창으로 되돌림

            let mut key = vec![bar.left, bar.top, bar.right, bar.bottom, open_t, k, glass];
            key.extend(self.beads.key(s));
            key.extend([panel.left, panel.top, panel.right, panel.bottom, panel_a, pr]);
            let prepare = || -> Result<ID2D1Image> {
                // 모양 마스크: 바 + 버튼들은 액체처럼 늘어나며 떨어지고 (`blob`), 패널은 선명함
                // 누름으로 1배 넘게 부푼 버튼도 같은 경로 안, 녹이지 않아서 이웃 쪽으로 안 당겨짐
                let shape = |bar_ink: &ID2D1Brush, panel_ink: &ID2D1Brush| -> Result<ID2D1Image> {
                    record(dc, || {
                        dc.SetTransform(&shrink);
                        dc.FillGeometry(&blob, bar_ink, None);
                        if has_panel {
                            dc.FillRoundedRectangle(&rounded(panel, pr), panel_ink);
                        }
                        Ok(())
                    })?
                    .cast()
                };
                let full: ID2D1Brush = g.brush(white(1.0))?.into();
                let mask = shape(&full, &g.brush(white(panel_a))?.into())?;
                // 다 보일 때 모양, 가장자리와 테두리는 이걸로 재야 나타나는 동안 불투명도가 두 번 안 곱해짐
                let whole = if has_panel && panel_a < 1.0 { shape(&full, &full)? } else { mask.clone() };
                let tone = shape(&g.plate_ink(false, bar.top, bar.bottom, 1.0, s)?, &g.plate_ink(true, panel.top, panel.bottom, panel_a, s)?)?;
                fx.plate_fx.feed(&mask, &whole, &tone);
                gfx::set_input_image(&fx.erode, 0, &whole);
                gfx::set_input_image(&fx.ring, 0, &whole);

                // 테두리 선의 빛: 바와 패널에 알림과 같은 그라데이션 하나씩 (`Gfx::plate_rim`)
                let light = record(dc, || {
                    dc.SetTransform(&shrink);
                    let (pad, all) = (self.px(4.0), blob.GetBounds(None)?);
                    let split = (bar.bottom + panel.top) / 2.0;
                    dc.FillRectangle(&rect(all.left - pad, all.top - pad, all.right + pad, split), &g.plate_rim(bar.top, bar.bottom, 1.0, s)?);
                    if has_panel {
                        dc.FillRectangle(&rect(panel.left - pad, split, panel.right + pad, panel.bottom + pad), &g.plate_rim(panel.top, panel.bottom, panel_a, s)?);
                    }
                    Ok(())
                })?;
                gfx::set_input_image(&fx.rim_light, 0, &light.cast()?);
                Ok(mask)
            };
            let paint = || -> Result<()> {
                fx.plate_fx.draw(dc, glass)?;
                dc.DrawImage(&fx.rim_light.GetOutput()?, None, None, D2D1_INTERPOLATION_MODE_LINEAR, D2D1_COMPOSITE_MODE_SOURCE_OVER);
                Ok(())
            };
            let (mask_image, background) = g.background(&key, prepare, paint)?;

            let text_b = g.brush(TEXT)?;
            let sub_b = g.brush(SUB)?;
            let icon_box = self.px(lay::ICON);

            // 패널 내용은 다 편 시트 자리 기준
            let ct = self.panel_top();
            let (l0, r0) = (panel.left + self.px(lay::INSET), panel.right - self.px(lay::INSET));
            let l0t = l0 - BEARING; // 글자 x, 잉크가 16 정렬선에 맞음

            // 줄 목록 (결과·히스토리·뽑은 기록): 빈 목록 문구나 선택 강조·줄·아래 칸
            let draw_list = || -> Result<()> {
                let row0 = self.list_top(self.sheet);
                // 필터로 다 걸러진 결과: 문구와 필터 초기화 버튼을 한 덩어리로 120 띠 가운데
                if n_rows == 0 && self.filter_empty_state(self.sheet) {
                    let (text_top, button) = self.filter_empty_layout();
                    let l = g.layout(filter::FILTER_EMPTY_TEXT, &f.item, panel.right - panel.left, self.px(lay::EXCLUDE_EMPTY_H))?;
                    l.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER)?;
                    l.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_NEAR)?;
                    dc.DrawTextLayout(gfx::pt(panel.left, text_top), &l, &sub_b, D2D1_DRAW_TEXT_OPTIONS_NONE);
                    draw_button(g, &f.item, button, filter::FILTER_RESET_LABEL, self.hover == Hit::FilterControl(record_filter::Control::Reset), s)?;
                    return Ok(());
                }
                if n_rows == 0 {
                    if let Some(empty) = self.empty_text() {
                        let l = g.layout_centered(empty, &f.item, panel.right - panel.left, self.px(lay::ROW_H))?;
                        dc.DrawTextLayout(gfx::pt(panel.left, ct + row0), &l, &sub_b, D2D1_DRAW_TEXT_OPTIONS_NONE);
                    }
                    return Ok(());
                }
                if self.sheet == Sheet::History && self.history_tab == HistoryTab::Presets {
                    self.draw_preset_list(panel, &shown)?;
                    return self.scroll_s.draw(g);
                }
                let rows = self.rows_of(self.sheet);
                let floor_b = g.brush(FAINT)?;
                let off_b = g.brush(DISABLED)?;
                let lvl_w = self.px(self.level_w());
                let lvl_r = panel.right - self.px(lay::PAD) - self.px(8.0);
                // 히스토리·뽑은 기록은 그 안에서 찾은 글 기준
                let bpm = match self.sheet {
                    Sheet::History => self.catalog.parse_filter(&self.history_query).is_some_and(|f| f.bpm.is_some()),
                    Sheet::Rolls => self.catalog.parse_filter(&self.searched).is_some_and(|f| f.bpm.is_some()),
                    _ => self.bpm_rows,
                };
                // 줄은 줄 영역 안에서 미끄러짐 (멈추면 딱 보이는 줄만이라 잘림 없음)
                self.draw_rows(panel, pitch * n_page as f32, &shown, |k, y| {
                    let j = shown[k];
                    let row = rows[j];
                    // 제목, 아랫줄과 그 꼬리
                    let (title, sub, tail) = match row {
                        // 즐겨찾기에서 필터에 맞는 곡이 없으면 무작위 줄 자리에 문구와 필터 초기화 버튼
                        Row::Random => {
                            if self.sheet == Sheet::History && self.filter_empty_state(self.sheet) {
                                self.draw_slot_icon(y, Icon::Random)?;
                                let button = self.row_button(y, filter::FILTER_RESET_LABEL);
                                let x = self.jacket_slot(y).rect.right + self.px(lay::JACKET_GAP);
                                let l = g.layout(filter::FILTER_EMPTY_TEXT, &f.item, (button.left - self.px(8.0) - x).max(0.0), pitch)?;
                                l.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
                                dc.DrawTextLayout(gfx::pt(x, y), &l, &sub_b, D2D1_DRAW_TEXT_OPTIONS_NONE);
                                return draw_button(g, &f.item, button, filter::FILTER_RESET_LABEL, self.hover == Hit::FilterControl(record_filter::Control::Reset), s);
                            }
                            // 플레이리스트 문구는 결과 줄 기준이라 히스토리의 무작위 줄엔 안 씀
                            let note = self.playlist_random_note(rows).filter(|_| self.sheet == Sheet::Results);
                            return self.draw_random_row(y, lvl_r - lvl_w, &note.unwrap_or_else(|| self.random_note(self.sheet)));
                        }
                        // 프리셋 탭은 따로 그림 (`draw_preset_list`)
                        Row::PresetSave | Row::Preset(_) | Row::PresetEmpty => return Ok(()),
                        Row::Playlist(_) => {
                            let (title, sub) = self.history_playlist_text(j).unwrap_or_default();
                            (Cow::Owned(title), Cow::Owned(sub), None)
                        }
                        // 조회 토큰을 연결했고 그 패턴 기록이 있으면 꼬리 끝에 레이트 (`record_tail`)
                        Row::Unavailable(e) => {
                            let name = self.playlist_row_name(j).unwrap_or_default();
                            let song = self.unavailable_song(e);
                            (Cow::Owned(name), Cow::Borrowed(song.map_or("", |s| s.composer.as_str())), self.record_tail(row, false))
                        }
                        Row::Song(i) | Row::Chart(i, ..) => {
                            let song = &self.catalog.songs[i];
                            (Cow::Borrowed(song.name.as_str()), Cow::Borrowed(song.composer.as_str()), self.record_tail(row, bpm))
                        }
                    };
                    let slot = self.jacket_slot(y);
                    // 고를 수 없는 줄은 제자리에 흐리게
                    let dim = !row.selectable();
                    match row {
                        // 재킷 자리에 아이콘: 히스토리의 플레이리스트는 목록
                        Row::Playlist(_) => self.draw_slot_icon(y, Icon::Playlist)?,
                        _ => match &jackets[k] {
                            Some(bmp) => draw_jacket(g, bmp, &slot, if dim { DISABLED.a } else { 1.0 })?,
                            // 곡 데이터에 없는 곡은 빈 재킷 자리
                            None if dim && ids[k].is_none() => dc.FillRoundedRectangle(&slot, &g.brush(white(FILL_TRACK))?),
                            None => {}
                        },
                    }
                    if let (Some(badges), Some(badge)) = (&badges, self.row_badge(row)) {
                        draw_row_badge(g, badges, badge, &slot, s, if dim { DISABLED.a } else { 1.0 });
                    }
                    let (title_b, line_b) = if dim { (&off_b, &off_b) } else { (&text_b, &sub_b) };
                    let tail = tail.as_ref().map(|(text, rate_len)| (text.as_str(), *rate_len));
                    let bases = self.draw_row_text(y, lvl_r - lvl_w - self.px(8.0), &title, &sub, tail, (title_b, line_b))?;

                    // 레벨 칸: 레벨 "HD 11"은 곡 이름과, 서열표 "13.4"는 아랫줄과 같은 글자 기준선
                    // 그 모드·난이도 패턴이 없는 곡은 비우고 (플레이리스트·뽑은 기록은 채보만), 서열표가 없는 패턴은 아래만 비움
                    // 고를 수 없는 줄은 서열표도 흐리게
                    let Some((label, floor)) = self.level_text(row) else { return Ok(()) };
                    let fb = if dim { &off_b } else { &floor_b };
                    self.paint().draw_row_end(lvl_r, lvl_w, bases, &label, floor.map(|fl| format!("{fl:.1}")).as_deref(), (title_b, fb))
                })?;

                if let Some(foot) = &foot {
                    let mut y = ct + (row0 + pitch * n_page as f32) + self.px(lay::FOOT_PAD);
                    if let Some(meta) = &foot.meta {
                        self.text_line(meta, &f.sub, y, self.px(16.0), &floor_b, (l0, r0))?;
                        y += self.px(20.0);
                    }
                    if let Some(nl) = self.note_layout(&foot.note, foot.lines) {
                        let nb = if foot.comment { &text_b } else { &sub_b };
                        dc.DrawTextLayout(gfx::pt(l0t, y), &nl, nb, D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT);
                    }
                }
                self.scroll_s.draw(g)
            };

            // 안내 카드: 제목과 설명을 한 덩어리로 가운데, 버튼은 오른쪽 16 정렬선 (없으면 글이 그 선까지)
            let draw_card = || -> Result<()> {
                let Some(card) = self.card_now else { return Ok(()) };
                let (title, sub, button) = self.card_text(card);
                let tw = r0 - l0 - if button.is_some() { self.px(lay::CARD_BTN_W + 12.0) } else { 0.0 };
                let mut live = self.live.borrow_mut();
                let lines = CardLive { lines: &mut live.card, lit: card == Card::Loading, swap: false, frame: self.frame_no };
                self.paint().draw_card_text(l0t, ct, tw, title, sub, lines)?;
                if let Some(button) = button {
                    let lit = self.card_enabled(card).then(|| matches!(self.hover, Hit::CardButton));
                    draw_button_or_off(g, &f.item_bold, self.card_button(), button, lit, s)?;
                }
                Ok(())
            };
            let keyword = self.keyword_song().map(|song| (song, self.keyword_layout()));
            let draw_sheet = |list: Option<&ID2D1Image>| -> Result<()> {
                if self.sheet == Sheet::Settings {
                    self.draw_settings((l0, r0))?;
                } else if self.sheet == Sheet::Filter {
                    self.draw_filter((l0, r0), now)?;
                } else if self.sheet == Sheet::Exclude {
                    self.draw_exclude_head()?;
                } else if let Some((song, kl)) = &keyword {
                    self.draw_keyword_head(song, kw_jacket.as_ref(), kl)?;
                } else if self.sheet == Sheet::Preset {
                    self.draw_preset_sheet((l0, r0))?;
                } else if self.sheet == Sheet::Rolls {
                    let rl = self.roll_layout();
                    // 무작위 줄: 결과의 무작위 줄과 같은 모양 (선택 강조 없음), 레벨 칸 자리에 초기화와 완료
                    self.draw_random_row(ct + self.px(lay::PAD), rl.clear.left, &self.roll_note())?;
                    self.draw_clear_button(&rl)?;
                    draw_button(g, &f.item, rl.done, DONE_LABEL, self.hover == Hit::DoneRolls, s)?;
                    // 곡 수는 라벨 오른쪽 16 정렬선에 한 단계 흐리게
                    self.text_line("이 목록에서 나온 곡", &f.sub, rl.label, self.px(16.0), &sub_b, (l0, r0))?;
                    {
                        let mut live = self.live.borrow_mut();
                        live.rolls.show(&self.roll_count_text(), false, 0, self.frame_no);
                        let pen = Pen { g, font: &f.sub, scale: self.scale, tones: &[FAINT], width: r0 - l0, align: Align::Right };
                        live.rolls.draw(&pen, gfx::pt(l0, rl.label + (self.px(16.0) - live_text::line_height(g, &f.sub)?) / 2.0))?;
                    }
                    draw_list()?;
                } else if self.sheet == Sheet::History {
                    draw_segments(g, f, self.tabs_rect(), &HistoryTab::LABELS, self.seg[SEG_HISTORY].ends(), lay::PANEL_R - lay::PAD, s)?;
                } else if self.sheet == Sheet::Card {
                    draw_card()?;
                } else if listed {
                    draw_list()?;
                }
                if let Some(list) = list {
                    dc.DrawImage(list, None, None, D2D1_INTERPOLATION_MODE_LINEAR, D2D1_COMPOSITE_MODE_SOURCE_OVER);
                }
                Ok(())
            };

            // 1) 패널 내용 기록: 바꾸는 중이면 옛 그림과 섞어서 5)에서 그리고, 다음 프레임에 보기·카드·탭이 바뀌면 이게 옛 그림이 됨 (`Crossfade`)
            // 탭 아래 내용만 겹쳐 바꿀 수 있게 따로 기록
            if has_panel {
                let list = match (self.sheet, &keyword) {
                    (Sheet::History, _) => Some(self.list_swap.compose(g, record(dc, draw_list)?)?),
                    (Sheet::Exclude, _) => Some(self.list_swap.compose(g, record(dc, || self.draw_exclude_list(&exclude_shown))?)?),
                    (Sheet::Keywords, Some((song, kl))) => Some(self.list_swap.compose(g, record(dc, || self.draw_keywords(song, kl, (l0, r0)))?)?),
                    _ => None,
                };
                // 줄인 설정 시트는 보이는 칸만 기록, 더 긴 시트로 바뀌며 판이 커질 때 가려졌던 줄이 드러나지 않게
                let cut = (self.sheet == Sheet::Settings && self.settings_scroll_max() > 0.0).then(|| {
                    let top = self.panel_top();
                    rect(self.px(lay::MARGIN), top, self.px(lay::MARGIN + lay::W), top + self.settings_height())
                });
                let page = |draw: &dyn Fn() -> Result<()>| record(dc, || {
                    if let Some(c) = &cut {
                        dc.PushAxisAlignedClip(c, D2D1_ANTIALIAS_MODE_ALIASED);
                    }
                    let drawn = draw();
                    if cut.is_some() {
                        dc.PopAxisAlignedClip();
                    }
                    drawn
                });
                let mut sheet = page(&|| draw_sheet(list.as_ref().map(|(l, _)| l)))?;
                if self.sheet == Sheet::Settings && self.tips.iter().any(|t| alpha_step(t.value()) > 0.0) {
                    let tipped = self.draw_tips(sheet)?;
                    // 줄어드는 시트에선 안내 판도 같이 잘림
                    sheet = page(&|| {
                        dc.DrawImage(&tipped, None, None, D2D1_INTERPOLATION_MODE_LINEAR, D2D1_COMPOSITE_MODE_SOURCE_OVER);
                        Ok(())
                    })?;
                }
                sheet_drawn = Some(self.sheet_swap.compose(g, sheet)?);
                list_drawn = list;
            }

            // 바 왼쪽 아이콘과 채보 칸이 바뀌는 동안엔 번지게 그릴 그림을 미리 기록, 다 바뀌면 3)에서 바로 그림
            let cy = (bar.top + bar.bottom) / 2.0;
            let lead_x = bar.left + self.px(lay::LEAD_X);
            let lead_drawn = self.lead_swap.record(g, (lead_x, cy), icon_box, SUB, s)?;
            let cond_v = self.cond_shown.value();
            let cond_drawn = if cond_v > 0.0 && self.cond_shown.moving() {
                let cr = self.cond_rect();
                let k = COND_FADE_MIN + (1.0 - COND_FADE_MIN) * cond_v;
                let at = windows_numerics::Matrix3x2 { M11: k, M12: 0.0, M21: 0.0, M22: k, M31: cr.right * (1.0 - k), M32: cy * (1.0 - k) };
                let (a, b) = self.cond_shown.look();
                Some(soften(g, ICON_SWAP_BLUR * s * b, || {
                    dc.SetTransform(&at);
                    self.draw_cond(alpha_step(a), true)
                })?)
            } else {
                None
            };

            // 2) 합성: 모양이 멈추면 그림자와 판, 테두리만 한 장으로 재사용
            dc.SetTarget(&target);
            let d = Drawing::begin(dc, &IDENTITY);
            let background = background.filter(|_| open_t == 1.0);
            g.begin_content(background.as_ref());
            if open_t < 1.0 {
                dc.PushLayer(&gfx::layer(open_t, None), None);
            }
            if background.is_none() {
                paint()?;
            }
            dc.SetTransform(&shrink);
            // 닫을 땐 글과 줄이 판보다 먼저 흐려짐, 뒤의 게임이 또렷이 비치기 전에 사라짐
            if self.closing {
                dc.PushLayer(&gfx::layer(content_alpha(fade), None), None);
            }

            // 3) 검색 바 내용
            // 입력 칸 앞 아이콘 (`lead_icon`)
            if self.lead_swap.moving() {
                lead_drawn.iter().for_each(|img| dc.DrawImage(img, None, None, D2D1_INTERPOLATION_MODE_LINEAR, D2D1_COMPOSITE_MODE_SOURCE_OVER));
            } else {
                g.fill_icon(self.lead_swap.icon(), lead_x, cy, icon_box, &sub_b)?;
            }

            // 곡 이동 때 고를 채보 "4B · HD", 보여주기만 함 (설정은 톱니 버튼이나 Tab으로 엶)
            // 보이는 때와 글은 `shows_cond`·`cond_label`, 나타나고 사라지는 동안엔 1)에서 기록한 그림
            if let Some(img) = &cond_drawn {
                dc.DrawImage(img, None, None, D2D1_INTERPOLATION_MODE_LINEAR, D2D1_COMPOSITE_MODE_SOURCE_OVER);
            } else if cond_v >= 1.0 {
                self.draw_cond(1.0, false)?;
            }

            // 버튼이 다 들어가 멈추면 바를 따라 돌아오던 입력 칸 글은 원래대로
            if self.beads.reveal.iter().all(Spring::settled) {
                self.text_return = None;
            }
            self.text_scroll = self.draw_input(bar, now)?;

            // 4) 필터·히스토리·톱니 버튼, 아이콘은 버튼마다 따로 나타남 (`Beads::shown`)
            // 그 보기가 열려 있거나 (`bead_view`) 호버하면 밝아짐
            let open = self.bead_view();
            let icons = [
                (BEAD_FILTER, Hit::Filter, View::Filter, Icon::Filter),
                (BEAD_HISTORY, Hit::History, View::History, Icon::History),
                (BEAD_GEAR, Hit::Gear, View::Settings, Icon::Settings),
            ];
            for (k, hit, view, icon) in icons {
                self.beads.draw(g, k, icon, self.hover == hit || open == view, s)?;
            }

            // 5) 패널 내용 (움직이는 패널 모양으로 자름, 보기·카드·탭을 바꾸면 겹쳐 바꿈)
            if let Some((drawn, _)) = &sheet_drawn {
                gfx::draw_in_plate(g, drawn, panel, pr, panel_a)?;
            }

            if self.closing {
                dc.PopLayer();
            }
            if open_t < 1.0 {
                dc.PopLayer();
            }
            g.end_content();

            // 6) 유리 효과 마스크: 판과 같은 모양·불투명도, 모양 마스크는 닫을 때 줄어드는 변환까지 들어간 창 좌표
            g.paint_mask(&key, open_t, || {
                dc.DrawImage(&mask_image, None, None, D2D1_INTERPOLATION_MODE_LINEAR, D2D1_COMPOSITE_MODE_SOURCE_OVER);
                Ok(())
            })?;
            d.end()?;
        }
        if let Some(Err(e)) = g.scene().map(|sc| sc.set_glass(glass)) {
            eprintln!("glass: {e:?}");
        }
        if let Some(b) = &self.beams {
            // 목록 인식 카드 (첫 인식·다시 인식), 결과·히스토리에서 선택된 무작위로 고르기 줄 (바뀌면 새 내용과 같이 나타남)
            let content_a = panel_a * alpha_step(self.sheet_swap.shown.value());
            let scan_card = matches!(self.card(), Some(Card::Scan | Card::Stale));
            let lit = self.sheet == Sheet::Card && scan_card;
            let sheet = has_panel.then_some((panel, panel_a));
            let list_top = self.panel_top() + self.list_top(self.sheet);
            let list_bottom = (list_top + pitch * n_page as f32).min(panel.bottom);
            // 즐겨찾기에서 뽑을 곡이 없어 무작위 줄 자리에 필터 초기화가 보이면 빛도 없음
            let random_sheet = matches!(self.sheet, Sheet::Results | Sheet::History) && !self.filter_empty_state(self.sheet);
            let random = (random_sheet && has_panel && listed && self.rows_of(self.sheet).get(self.selected) == Some(&Row::Random))
                .then(|| {
                    let inset = self.px(lay::PAD);
                    let y = self.drawn_top(self.selected);
                    // 히스토리 탭을 바꾸는 동안엔 새 줄 목록과 같이 섞여 나타남
                    let list_a = alpha_step(self.list_swap.shown.value());
                    (rect(panel.left + inset, y, panel.right - inset, y + pitch), content_a * list_a)
                })
                .filter(|(at, _)| at.top >= list_top - 0.5 && at.bottom <= list_bottom + 0.5);
            if let Err(e) = self.place_beams(b, &shrink, bar, open_t, sheet, lit, random) {
                eprintln!("beams: {e:?}");
            }
        }
        self.sheet_swap.last = sheet_drawn.map(|(_, parts)| parts).unwrap_or_default();
        self.list_swap.last = list_drawn.map(|(_, parts)| parts).unwrap_or_default();
        self.sheet_swap.retire();
        self.list_swap.retire();
        let seen = self.schema_card_visible();
        self.rested = !self.moving;
        self.moving = self.in_motion();
        let presented = self.gfx.as_ref().unwrap().present();
        self.presented(seen, presented)
    }

    /// 화면에 내보낸 프레임만 형식 안내 표시로 기록
    fn presented(&mut self, seen: bool, result: Result<()>) -> Result<()> {
        if seen && result.is_ok() {
            self.schema_seen = true;
        }
        result
    }
}

/// 레이아웃 첫 줄의 글자 기준선, 위 끝에서 잰 거리
/// 한 줄짜리 글에만 씀, 줄이 더 있으면 버퍼가 모자라 첫 줄도 안 채워지고 0
pub(crate) fn baseline(l: &IDWriteTextLayout) -> f32 {
    let mut m = [DWRITE_LINE_METRICS::default()];
    let mut n = 0;
    let _ = unsafe { l.GetLineMetrics(Some(&mut m), &mut n) };
    m[0].baseline
}

/// 안내 카드의 제목·설명 글줄과 그리는 법: 제목 빛 띠, 내용이 바뀌면 움직일지 (아니면 바로 바꿈), 프레임 번호
pub(crate) struct CardLive<'a> {
    pub lines: &'a mut [LiveText; 2],
    pub lit: bool,
    pub swap: bool,
    pub frame: u64,
}

/// 줄·카드 그리기 재료, 검색창과 성과 등록 창이 같이 씀
pub(crate) struct Paint<'a> {
    pub g: &'a Gfx,
    pub f: &'a Fonts,
    pub s: f32,
}

impl Paint<'_> {
    pub fn px(&self, v: f32) -> f32 {
        (v * self.s).round()
    }

    /// 키워드 칩, `lit`은 한 번 더 Backspace를 누르면 지울 칩, ×는 호버해도 (`over`) 밝음
    pub fn draw_chips(&self, chips: &[(D2D_RECT_F, D2D_RECT_F)], words: &[String], lit: Option<usize>, over: Option<usize>) -> Result<()> {
        let (g, font) = (self.g, &self.f.item);
        let (text_b, faint_b) = (g.brush(TEXT)?, g.brush(FAINT)?);
        for (i, ((c, b), word)) in chips.iter().zip(words).enumerate() {
            let on = lit == Some(i);
            let x = c.left + self.px(CHIP_PAD);
            unsafe {
                g.dc.FillRoundedRectangle(&rounded(*c, self.px(lay::BUTTON_R)), &g.brush(white(if on { FILL_STRONG } else { FILL_HOVER }))?);
                let l = g.layout(word, font, b.left - self.px(4.0) - x, c.bottom - c.top)?;
                l.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
                g.dc.DrawTextLayout(gfx::pt(x, c.top), &l, &text_b, D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT);
            }
            let ink = if on || over == Some(i) { &text_b } else { &faint_b };
            g.fill_icon(Icon::Remove, (b.left + b.right) / 2.0, (b.top + b.bottom) / 2.0, self.px(lay::CHIP_X), ink)?;
        }
        Ok(())
    }

    /// `font`로 쓴 `text`의 너비, 끝 공백 포함
    pub fn measure(&self, text: &str, font: &IDWriteTextFormat) -> f32 {
        let mut m = DWRITE_TEXT_METRICS::default();
        match self.g.layout(text, font, 4000.0, self.px(lay::BAR_H)) {
            Ok(l) if unsafe { l.GetMetrics(&mut m) }.is_ok() => m.widthIncludingTrailingWhitespace,
            _ => 0.0,
        }
    }

    /// 줄의 아랫줄을 (`x`, `y`)부터 너비 `w`에 그림, 다 들어가면 꼬리까지 한 덩어리로
    /// 넘치면 꼬리는 다 보이게 두고 앞 글만 말줄임한 뒤 그 바로 뒤에 꼬리를 이음
    /// 꼬리 끝 `lit` 바이트 (레이트)는 `lit_b`로 따로 이어 그림, 앞이 공백이라 한 덩어리로 쓴 자리와 같음
    /// 서열표 기준선을 맞추게 맨 앞 레이아웃을 돌려줌
    fn draw_sub(&self, x: f32, y: f32, w: f32, text: &str, tail: Option<(&str, usize)>, (b, lit_b): (&ID2D1Brush, &ID2D1Brush)) -> Result<IDWriteTextLayout> {
        let (g, f) = (self.g, self.f);
        // 그린 레이아웃과 끝 공백까지 넣은 너비
        let draw = |text: &str, x: f32, w: f32, b: &ID2D1Brush| -> Result<(IDWriteTextLayout, f32)> {
            let l = g.layout(text, &f.sub, w.max(0.0), self.px(16.0))?;
            let mut m = DWRITE_TEXT_METRICS::default();
            unsafe {
                g.dc.DrawTextLayout(gfx::pt(x, y), &l, b, D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT);
                l.GetMetrics(&mut m)?;
            }
            Ok((l, m.widthIncludingTrailingWhitespace))
        };
        let Some((tail, lit)) = tail else { return Ok(draw(text, x, w, b)?.0) };
        let (head, rate) = tail.split_at(tail.len() - lit);
        let full = format!("{text}{tail}");
        let (l, used) = if self.measure(&full, &f.sub) <= w {
            draw(&format!("{text}{head}"), x, w, b)?
        } else {
            let (l, tw) = draw(text, x, w - self.measure(tail, &f.sub), b)?;
            let (_, hw) = draw(head, x + tw, w - tw, b)?;
            (l, tw + hw)
        };
        // 남은 폭이 반올림으로 모자라도 레이트는 말줄임 안 함
        if !rate.is_empty() {
            draw(rate, x + used, w, lit_b)?;
        }
        Ok(l)
    }

    /// `top`부터 높이 `h` 가운데에 한 줄, 잉크가 `left`에 맞고 `right`를 넘으면 말줄임
    pub fn text_line(&self, text: &str, font: &IDWriteTextFormat, (top, h): (f32, f32), b: &ID2D1SolidColorBrush, (left, right): (f32, f32)) -> Result<()> {
        let l = self.g.layout(text, font, (right - left).max(0.0), h)?;
        unsafe {
            l.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
            self.g.dc.DrawTextLayout(gfx::pt(left - BEARING, top), &l, b, D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT);
        }
        Ok(())
    }

    pub fn info_rect(&self, title: &str, left: f32, (top, h): (f32, f32)) -> D2D_RECT_F {
        let size = self.px(INFO_ICON);
        let left = left + self.measure(title, &self.f.item_bold).round() + self.px(lay::CHIP_GAP);
        let top = top + ((h - size) / 2.0).round();
        rect(left, top, left + size, top + size)
    }

    pub fn draw_info(&self, r: D2D_RECT_F, lit: bool) -> Result<()> {
        let ink = self.g.brush(if lit { TEXT } else { FAINT })?;
        self.g.fill_icon(Icon::Info, (r.left + r.right) / 2.0, (r.top + r.bottom) / 2.0, r.right - r.left, &ink)
    }

    pub fn draw_tip(&self, tip: &str, icon: D2D_RECT_F, below: bool, shown: f32) -> Result<()> {
        let alpha = alpha_step(shown);
        if alpha == 0.0 {
            return Ok(());
        }
        let r = self.tip_rect(tip, icon, below);
        unsafe {
            self.g.dc.PushLayer(&gfx::layer(alpha, None), None);
            let drawn = self.draw_tip_plate(tip, r);
            self.g.dc.PopLayer();
            drawn
        }
    }

    /// 다 뜬 안내 판, `r`은 `tip_rect`
    fn draw_tip_plate(&self, tip: &str, r: D2D_RECT_F) -> Result<()> {
        self.draw_over(r, lay::BUTTON_R)?;
        self.text_line(tip, &self.f.sub, (r.top, r.bottom - r.top), &self.g.brush(TEXT)?, (r.left + self.px(lay::PAD), r.right))
    }

    fn tip_rect(&self, tip: &str, icon: D2D_RECT_F, below: bool) -> D2D_RECT_F {
        let (pad, h, gap) = (self.px(lay::PAD), self.px(TIP_H), self.px(lay::CHIP_GAP));
        let top = if below { icon.bottom + gap } else { icon.top - gap - h };
        rect(icon.left - pad, top, icon.left + self.measure(tip, &self.f.sub).ceil() + pad, top + h)
    }

    /// 판 위에 뜨는 작은 판, 게임 위 창에서는 같은 유리 판이라 밑의 글을 비워 둬야 함 (`draw_tips`)
    pub fn draw_over(&self, r: D2D_RECT_F, radius: f32) -> Result<()> {
        let (g, dc) = (self.g, &self.g.dc);
        unsafe {
            let shape: ID2D1Geometry = g.factory.CreateRoundedRectangleGeometry(&rounded(r, self.px(radius)))?.cast()?;
            if g.overlay {
                dc.FillGeometry(&shape, &g.plate_ink(false, r.top, r.bottom, 1.0, self.s)?, None);
                gfx::draw_line(g, &shape, &g.plate_rim(r.top, r.bottom, 1.0, self.s)?);
                return Ok(());
            }
            dc.FillGeometry(&shape, &g.brush(TINT)?, None);
            dc.FillGeometry(&shape, &g.brush(white(FILL_OVER))?, None);
            gfx::draw_rim(g, &shape, (r.top, r.bottom))
        }
    }

    /// 줄 강조 왼쪽이 `left`, 위쪽이 `y`인 줄의 제목과 아랫줄, 재킷 자리 오른쪽 10부터 `right`까지 (넘치면 말줄임)
    /// 꼬리 끝 몇 바이트 (레이트)는 제목 색 (`draw_sub`), 제목은 `indent`만큼 들여 씀
    /// 오른쪽 칸이 맞추게 제목·아랫줄의 글자 기준선 y를 돌려줌
    #[allow(clippy::too_many_arguments)]
    pub fn draw_row_text(&self, left: f32, y: f32, right: f32, (title, indent): (&str, f32), sub: &str, tail: Option<(&str, usize)>, (title_b, sub_b): (&ID2D1Brush, &ID2D1Brush)) -> Result<(f32, f32)> {
        let x = jacket_slot(self.s, left, y).rect.right + self.px(lay::JACKET_GAP);
        let (title_y, sub_y) = (y + self.px(lay::TITLE_Y), y + self.px(lay::SUB_Y));
        let tl = self.g.layout(title, &self.f.title, right - x - indent, self.px(19.0))?;
        unsafe { self.g.dc.DrawTextLayout(gfx::pt(x + indent, title_y), &tl, title_b, D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT) };
        let sl = self.draw_sub(x, sub_y, right - x, sub, tail, (sub_b, title_b))?;
        Ok((title_y + baseline(&tl), sub_y + baseline(&sl)))
    }

    /// 줄 오른쪽 칸 (`right`에서 왼쪽으로 폭 `w`): 위 글은 제목과, 아래 글은 아랫줄과 같은 글자 기준선 (`bases`)
    pub fn draw_row_end(&self, right: f32, w: f32, bases: (f32, f32), top: &str, bottom: Option<&str>, (top_b, bottom_b): (&ID2D1Brush, &ID2D1Brush)) -> Result<()> {
        let (g, x) = (self.g, right - w);
        unsafe {
            let tl = g.layout(top, &self.f.item_bold, w, self.px(20.0))?;
            tl.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_TRAILING)?;
            g.dc.DrawTextLayout(gfx::pt(x, bases.0 - baseline(&tl)), &tl, top_b, D2D1_DRAW_TEXT_OPTIONS_NONE);
            if let Some(bottom) = bottom {
                let bl = g.layout(bottom, &self.f.sub, w, self.px(16.0))?;
                bl.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_TRAILING)?;
                g.dc.DrawTextLayout(gfx::pt(x, bases.1 - baseline(&bl)), &bl, bottom_b, D2D1_DRAW_TEXT_OPTIONS_NONE);
            }
        }
        Ok(())
    }

    /// 고치는 중인 숫자 칸 글: 가운데 맞춘 글과 선택 띠, `caret`이면 선택이 없을 때 캐럿
    pub fn draw_field(&self, r: D2D_RECT_F, edit: &Editor, caret: bool) -> Result<()> {
        let g = self.g;
        let dc = &g.dc;
        let (h, cy) = (r.bottom - r.top, (r.top + r.bottom) / 2.0);
        unsafe {
            let text = edit.text();
            let l = g.layout(text, &self.f.item, self.px(200.0), h)?;
            l.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
            let mut m = DWRITE_TEXT_METRICS::default();
            l.GetMetrics(&mut m)?;
            let ox = (r.left + r.right) / 2.0 - m.widthIncludingTrailingWhitespace / 2.0;
            if let Some((a, b)) = edit.selection() {
                let (x0, x1) = (ox + text_x(&l, text, a), ox + text_x(&l, text, b));
                dc.FillRoundedRectangle(&rrect(x0, cy - self.px(9.0), x1, cy + self.px(9.0), self.px(3.0)), &g.brush(white(FILL_STRONG))?);
            }
            dc.DrawTextLayout(gfx::pt(ox, r.top), &l, &g.brush(TEXT)?, D2D1_DRAW_TEXT_OPTIONS_NONE);
            if caret && edit.selection().is_none() {
                let x = ox + text_x(&l, text, edit.caret()) + self.px(1.0);
                let ch = self.px(15.0);
                let top = (cy - ch / 2.0).round();
                dc.FillRectangle(&rect(x, top, x + self.s.round().max(1.0), top + ch), &g.brush(CARET)?);
            }
        }
        Ok(())
    }

    /// 바 입력 칸: 비었으면 안내 글, 아니면 입력한 글과 선택, 조합 중인 글자는 밑줄을 긋고 그 뒤에 캐럿, `caret`이면 캐럿이 보이는 차례
    /// 글 자리는 `x`부터 폭 `w`, 글은 가로로 자르지 않고 칸 밖을 잘라 그림
    /// `fit`이 (캐럿 x, 글 끝 x, 보이는 폭)으로 글을 가로로 민 거리를 정함, 그 거리를 돌려줌
    pub fn draw_input(&self, bar: D2D_RECT_F, (tx, w): (f32, f32), hint: &str, (edit, preedit): (&Editor, &str), caret: bool, fit: impl FnOnce(f32, f32, f32) -> f32) -> Result<f32> {
        let (g, f) = (self.g, self.f);
        let dc = &g.dc;
        let bar_h = bar.bottom - bar.top;
        let cy = (bar.top + bar.bottom) / 2.0;
        unsafe {
            // 선택과 캐럿 높이는 글자 크기를 따라감
            let half = |v: f32| (v * f.input.GetFontSize() / 18.0).round();
            // 게임 위 창만 커서가 길고 빛이 번짐, 안내 글은 그만큼 더 띄움
            let (caret_h, hint_x) = if g.overlay { (half(12.0), 6.0) } else { (half(10.0), 2.0) };
            let tw = w.max(10.0);
            let q = with_preedit(edit, preedit);
            if q.is_empty() {
                let l = g.layout(hint, &f.placeholder, tw, bar_h)?;
                l.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
                // 커서가 첫 글자를 파고들지 않게 살짝 오른쪽에
                dc.DrawTextLayout(gfx::pt(tx + self.px(hint_x), bar.top), &l, &g.brush(FAINT)?, D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT);
            }
            let l = g.layout_fresh(&q, &f.input, 100_000.0, bar_h)?;
            l.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
            let c = edit.caret();
            if !preedit.is_empty() {
                let range = DWRITE_TEXT_RANGE { startPosition: s_to_u16(&q[..c]) as u32, length: s_to_u16(preedit) as u32 };
                l.SetUnderline(true, range)?;
            }
            // 캐럿 (조합 중이면 조합 글자 뒤)이 입력 칸 안에 오게 가로로 밈
            let caret_x = text_x(&l, &q, c + preedit.len());
            let end = text_x(&l, &q, q.len());
            let text_scroll = fit(caret_x, end, tw - self.px(3.0));
            let ox = tx - text_scroll;
            let selection = edit.selection().filter(|_| preedit.is_empty());
            let line = (caret && selection.is_none()).then(|| {
                let x = ox + caret_x + self.px(1.0);
                // 둥근 끝은 픽셀에 안 맞으면 흐려 보임
                let (x, w) = if g.overlay { (x.round(), (1.7 * self.s).round().max(1.0)) } else { (x, (1.5 * self.s).round()) };
                rect(x, cy - caret_h, x + w, cy + caret_h)
            });
            if let Some(r) = line.filter(|_| g.overlay) {
                g.draw_caret_glow((r.left + r.right) / 2.0, cy, caret_h * 2.0)?;
            }
            let field = rect(tx - self.px(2.0), bar.top, tx + tw, bar.bottom);
            dc.PushAxisAlignedClip(&field, D2D1_ANTIALIAS_MODE_ALIASED);
            // 글이 가려진 쪽 가장자리는 잘린 끝 대신 흐리게, 캐럿은 빼고
            let (fl, fr) = edge_fades((field.left, field.right), (ox, ox + end), (ox + text_x(&l, &q, c), ox + caret_x), self.px(lay::TEXT_FADE));
            // 있으면 레이어를 넣은 것, PopLayer까지 쥐고 있어야 함
            let edge_brush = if fl > 0.0 || fr > 0.0 {
                let w = field.right - field.left;
                let edge = |f: f32| if f > 0.0 { 0.0 } else { 1.0 };
                let stops = [(0.0, edge(fl)), (fl / w, 1.0), (1.0 - fr / w, 1.0), (1.0, edge(fr))]
                    .map(|(position, a)| D2D1_GRADIENT_STOP { position, color: white(a) });
                let edge: ID2D1Brush = g.dc.gradient(&stops, gfx::pt(field.left, 0.0), gfx::pt(field.right, 0.0))?.into();
                dc.PushLayer(&gfx::fade_layer(field, &edge), None);
                Some(edge)
            } else {
                None
            };
            if let Some((a, b)) = selection {
                let (x0, x1) = (ox + text_x(&l, &q, a), ox + text_x(&l, &q, b));
                dc.FillRoundedRectangle(&rrect(x0, cy - half(11.0), x1, cy + half(11.0), self.px(3.0)), &g.brush(white(FILL_STRONG))?);
            }
            dc.DrawTextLayout(gfx::pt(ox, bar.top), &l, &g.brush(TEXT)?, D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT);
            if edge_brush.is_some() {
                dc.PopLayer();
            }
            match line {
                Some(r) if g.overlay => dc.FillRoundedRectangle(&rounded(r, (r.right - r.left) / 2.0), &g.brush(CARET)?),
                Some(r) => dc.FillRectangle(&r, &g.brush(CARET)?),
                None => (),
            }
            dc.PopAxisAlignedClip();
            Ok(text_scroll)
        }
    }

    /// 입력 글 `q`의 바이트 위치 `at` 자리 x (첫 글자 왼쪽이 0), IME 후보 창 자리를 잡을 때 씀
    pub fn input_x(&self, q: &str, at: usize) -> f32 {
        self.g.layout(q, &self.f.input, 100_000.0, self.px(lay::BAR_H)).map_or(0.0, |l| text_x(&l, q, at))
    }

    /// 입력 글 `q`에서 x (첫 글자 왼쪽이 0)에 가장 가까운 글자 경계, 누른 자리에 캐럿을 놓을 때 씀
    pub fn input_index(&self, q: &str, x: f32) -> usize {
        self.g.layout(q, &self.f.input, 100_000.0, self.px(lay::BAR_H)).map_or(0, |l| hit_index(&l, q, x))
    }

    /// 안내 카드 글: 제목과 설명을 한 덩어리로 카드 높이 가운데, 글자 x가 `x`, 폭 `w`
    /// 숫자가 구르고 제목에 빛 띠가 지나갈 수 있음
    pub fn draw_card_text(&self, x: f32, top: f32, w: f32, title: &str, sub: &str, live: CardLive) -> Result<()> {
        let (g, f) = (self.g, self.f);
        unsafe {
            let tl = g.layout(title, &f.title, w, self.px(40.0))?;
            let sl = g.layout(sub, &f.sub, w, self.px(40.0))?;
            let (mut tm, mut sm) = (DWRITE_TEXT_METRICS::default(), DWRITE_TEXT_METRICS::default());
            tl.GetMetrics(&mut tm)?;
            sl.GetMetrics(&mut sm)?;
            let gap = self.px(4.0);
            let y0 = top + ((self.px(lay::CARD_H) - (tm.height + gap + sm.height)) / 2.0).round();
            let CardLive { lines, lit, swap, frame } = live;
            let [head, note] = lines;
            for (line, text, lit) in [(head, title, lit), (note, sub, false)] {
                if swap {
                    line.show(text, lit, 0, frame);
                } else {
                    line.put(text, lit, 0, frame);
                }
            }
            let pen = |font, tones| Pen { g, font, scale: self.s, tones, width: w, align: Align::Left };
            lines[0].draw(&pen(&f.title, &[TEXT]), gfx::pt(x, y0))?;
            lines[1].draw(&pen(&f.sub, &[SUB]), gfx::pt(x, y0 + tm.height + gap))?;
        }
        Ok(())
    }
}

/// 줄 강조 왼쪽이 `left`, 위쪽이 `y`인 줄의 재킷 자리: 줄 강조 안쪽 8에 32 x 32로 세로 가운데
/// 모서리는 6 고정, 줄 강조와 동심인 4는 강조·바보다 훨씬 각져 보이고 8은 작은 앱 아이콘처럼 보임
pub(crate) fn jacket_slot(s: f32, left: f32, y: f32) -> D2D1_ROUNDED_RECT {
    let px = |v: f32| (v * s).round();
    let size = px(32.0);
    // 반 px에 놓이면 재킷의 1 px 선이 위아래만 두 줄로 흐려짐
    let (x, top) = (left + px(8.0), y + ((px(lay::ROW_H) - size) / 2.0).floor());
    rrect(x, top, x + size, top + size, px(6.0))
}

/// 기록 배지 [MAX COMBO, PERFECT]와 둘레 여백 (px)
pub(crate) type Badges = ([ID2D1Bitmap1; 2], f32);

/// 한 변 `size` DIP 기록 배지, 그릴 때 줄이면 160 px 원본이 18 DIP로 9분의 1이 돼서 미리 이 배율 크기로 줄여 1:1로 그림
pub(crate) fn badge_bitmaps(g: &Gfx, size: f32, scale: f32) -> Option<Badges> {
    let sources = badge_sources().as_ref()?;
    let size = (size * scale).round() as u32;
    let mut pad = 0;
    let mut make = |src: &image::RgbaImage| {
        let (side, p, bgra) = badge_pixels(src, size, scale);
        pad = p;
        g.bitmap_from_bgra(side, side, &bgra).ok()
    };
    Some(([make(&sources[0])?, make(&sources[1])?], pad as f32))
}

/// 배지 오른쪽 아래 끝이 (`right`, `bottom`), 그림자까지 미리 그린 비트맵을 1:1로
pub(crate) fn draw_badge_at(g: &Gfx, (bitmaps, pad): &Badges, badge: varchive::Badge, right: f32, bottom: f32, alpha: f32) {
    let bmp = &bitmaps[(badge == varchive::Badge::Perfect) as usize];
    let side = unsafe { bmp.GetPixelSize() }.width as f32;
    let at = rect(right - side + pad, bottom - side + pad, right + pad, bottom + pad);
    unsafe { g.dc.DrawBitmap(bmp, Some(&at), alpha, D2D1_INTERPOLATION_MODE_LINEAR, None, None) };
}

/// 레이트에 붙는 배지와 글자 사이, 배지 그림 왼쪽이 조금 비어서 눈에는 더 벌어져 보임
const RATE_GAP: f32 = 2.0;
/// 배지는 오른쪽 위 끝만 뾰족하게 나와 있어서, 끝에 맞추면 화살표 앞이 뒤보다 벌어져 보임
/// 숫자 높이에서 잰 평균 틈이 화살표 앞뒤로 같아지는 값, 3은 뾰족한 끝이 화살표에 붙어 보임
const ARROW_PULL: f32 = 2.0;

/// `이전 → 새` 레이트 한 줄, `marks`는 레이트마다 바로 뒤에 붙는 배지
/// 배지가 끼어도 화살표 앞뒤가 같은 간격으로 보임, 배지 그림을 못 만들었으면 글만
/// 줄 끝 x와 글자 기준선 y를 돌려줌
pub(crate) fn draw_rates(g: &Gfx, font: &IDWriteTextFormat, (text, marks): (&str, [Option<varchive::Badge>; 2]), badges: Option<&Badges>, (x, top): (f32, f32), s: f32, (old_b, new_b, alpha): (&ID2D1Brush, &ID2D1Brush, f32)) -> Result<(f32, f32)> {
    let (old, new) = text.rsplit_once(RATE_ARROW).unwrap_or(("", text));
    let arrow = if old.is_empty() { "" } else { RATE_ARROW };
    let (mut x, mut base) = (x, top);
    for (part, brush, mark) in [(old, old_b, marks[0]), (arrow, old_b, None), (new, new_b, marks[1])] {
        let l = g.layout(part, font, 4000.0, 4000.0)?;
        let mut m = DWRITE_TEXT_METRICS::default();
        if part == RATE_ARROW && marks[0].is_some() && badges.is_some() {
            x -= (ARROW_PULL * s).round();
        }
        unsafe {
            g.dc.DrawTextLayout(gfx::pt(x, top), &l, brush, D2D1_DRAW_TEXT_OPTIONS_NONE);
            l.GetMetrics(&mut m)?;
            base = top + baseline(&l);
            x += m.widthIncludingTrailingWhitespace;
            if let (Some(mark), Some(badges)) = (mark, badges) {
                let size = badges.0[0].GetPixelSize().width as f32 - badges.1 * 2.0;
                x = (x + RATE_GAP * s).round() + size;
                // 숫자 높이의 가운데
                let middle = base - font.GetFontSize() * CAP_H / 2.0;
                draw_badge_at(g, badges, mark, x, (middle + size / 2.0).round(), alpha);
            }
        }
    }
    Ok((x, base))
}

/// 결과 줄 배지: 재킷 오른쪽 아래에 걸쳐 18 (오른쪽은 재킷 + 6, 아래는 재킷 + 4)
pub(crate) fn draw_row_badge(g: &Gfx, badges: &Badges, badge: varchive::Badge, slot: &D2D1_ROUNDED_RECT, s: f32, alpha: f32) {
    draw_badge_at(g, badges, badge, slot.rect.right + (6.0 * s).round(), slot.rect.bottom + (4.0 * s).round(), alpha);
}

/// 재킷 파일을 읽어 비트맵으로, 없거나 못 읽으면 None
pub(crate) fn load_jacket(g: &Gfx, dir: &std::path::Path, id: u32) -> Option<ID2D1Bitmap1> {
    let path = dir.join(format!("{id}.webp"));
    let bytes = dmpicker_update::store::read_limited(&path, dmpicker_update::MAX_JACKET_BYTES).ok()?;
    dmpicker_update::archive::validate_webp(&bytes).ok()?;
    let im = image::load_from_memory_with_format(&bytes, image::ImageFormat::WebP).ok()?.to_rgba8();
    g.bitmap_from_rgba(im.width(), im.height(), im.as_raw()).ok()
}

pub(crate) fn unknown_song(id: u32) -> String {
    format!("알 수 없는 곡 ({id})")
}

/// 휠 값을 모아 칸 수로, 정밀 휠과 터치패드는 한 칸이 될 때까지 모음
pub(crate) fn wheel_steps(acc: &mut i32, delta: i32) -> i32 {
    if delta.signum() != acc.signum() {
        *acc = 0;
    }
    *acc += delta;
    let steps = *acc / WHEEL_DELTA as i32;
    *acc %= WHEEL_DELTA as i32;
    steps
}

/// 재킷 안쪽 1 px 흰 선의 진하기, 검은 재킷이 판에 묻히지 않게 모든 재킷에 똑같이 둠
/// 재킷에서 뽑은 색으로 그으면 뽑을 색이 없는 재킷이 있고, 묻히는 재킷에선 흰 선보다 안 보임
const JACKET_LINE: f32 = 0.20;

/// 재킷을 둥근 자리 `slot`에 줄여 채움, 불투명도 `alpha`
pub(crate) fn draw_jacket(g: &Gfx, bmp: &ID2D1Bitmap1, slot: &D2D1_ROUNDED_RECT, alpha: f32) -> Result<()> {
    unsafe {
        let r = slot.rect;
        let bb = g.dc.CreateBitmapBrush(bmp, None, None)?;
        let sz = bmp.GetPixelSize();
        let sc = (r.right - r.left) / sz.width as f32;
        bb.SetTransform(&windows_numerics::Matrix3x2 { M11: sc, M12: 0.0, M21: 0.0, M22: sc, M31: r.left, M32: r.top });
        bb.SetInterpolationMode1(D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC);
        bb.SetOpacity(alpha);
        g.dc.FillRoundedRectangle(slot, &bb);
        let line = rrect(r.left + 0.5, r.top + 0.5, r.right - 0.5, r.bottom - 0.5, slot.radiusX - 0.5);
        g.dc.DrawRoundedRectangle(&line, &g.brush(white(alpha_step(JACKET_LINE * alpha)))?, 1.0, None);
    }
    Ok(())
}

/// 재킷, 못 읽었으면 그 자리에 옅은 채움
pub(crate) fn draw_cover(g: &Gfx, jacket: Option<&ID2D1Bitmap1>, slot: &D2D1_ROUNDED_RECT, alpha: f32) -> Result<()> {
    match jacket {
        Some(bmp) => draw_jacket(g, bmp, slot, alpha),
        None => {
            unsafe { g.dc.FillRoundedRectangle(slot, &g.brush(white(alpha_step(FILL_TRACK * alpha)))?) };
            Ok(())
        }
    }
}

/// 기록 배지 원본 [MAX COMBO, PERFECT], 처음 부를 때 한 번만 풂
fn badge_sources() -> &'static Option<[image::RgbaImage; 2]> {
    static SOURCES: std::sync::OnceLock<Option<[image::RgbaImage; 2]>> = std::sync::OnceLock::new();
    SOURCES.get_or_init(|| {
        let read = |bytes: &[u8]| image::load_from_memory_with_format(bytes, image::ImageFormat::WebP).ok().map(|im| im.to_rgba8());
        Some([read(include_bytes!("../assets/badges/max_combo.webp"))?, read(include_bytes!("../assets/badges/perfect.webp"))?])
    })
}

/// 배지를 한 변 `size` px로 줄이고 아래로 1 DIP 비킨 그림자 (검정 60 %, 흐림 표준편차 0.75 DIP)를 깐 그림
/// (한 변, 둘레 여백, premultiplied BGRA), 둘레는 그림자가 번지는 만큼
/// 그릴 때마다 그림자 효과를 거는 대신 처음 한 번만 그려 둠
fn badge_pixels(src: &image::RgbaImage, size: u32, scale: f32) -> (u32, u32, Vec<u8>) {
    // 투명한 가장자리의 색이 섞여 테두리가 어두워지지 않게 미리 곱한 채로 줄임
    let mut pre = image::Rgba32FImage::new(src.width(), src.height());
    for (d, p) in pre.pixels_mut().zip(src.pixels()) {
        let a = p[3] as f32 / 255.0;
        *d = image::Rgba([p[0] as f32 / 255.0 * a, p[1] as f32 / 255.0 * a, p[2] as f32 / 255.0 * a, a]);
    }
    let small = image::imageops::resize(&pre, size, size, image::imageops::FilterType::Lanczos3);
    let sigma = 0.75 * scale;
    let drop = scale;
    let pad = (3.0 * sigma).ceil() as u32 + drop.ceil() as u32;
    let n = (size + pad * 2) as usize;
    // 그림자 자리: 배지 알파를 아래로 `drop`만큼, 소수 자리는 두 줄에 나눠 넣음
    let (rows, frac) = (drop.floor() as usize, drop.fract());
    let mut shade = vec![0.0f32; n * n];
    for (x, y, p) in small.enumerate_pixels() {
        let (x, y) = (x as usize + pad as usize, y as usize + pad as usize + rows);
        let a = p[3].clamp(0.0, 1.0);
        shade[y * n + x] += a * (1.0 - frac);
        if y + 1 < n {
            shade[(y + 1) * n + x] += a * frac;
        }
    }
    let shade = gaussian_blur(&shade, n, sigma);
    let mut out = vec![0u8; n * n * 4];
    for (i, px) in out.chunks_exact_mut(4).enumerate() {
        let (x, y) = (i % n, i / n);
        let inner = (x >= pad as usize && y >= pad as usize && x < (pad + size) as usize && y < (pad + size) as usize)
            .then(|| small.get_pixel((x - pad as usize) as u32, (y - pad as usize) as u32));
        let [r, g, b, a] = inner.map_or([0.0; 4], |p| {
            let a = p[3].clamp(0.0, 1.0);
            [p[0].clamp(0.0, a), p[1].clamp(0.0, a), p[2].clamp(0.0, a), a]
        });
        // 검정 그림자 위에 배지를 겹침, 미리 곱한 색이라 그림자는 알파만 더함
        let alpha = a + 0.6 * shade[i] * (1.0 - a);
        let byte = |v: f32| (v * 255.0).round().clamp(0.0, 255.0) as u8;
        px.copy_from_slice(&[byte(b), byte(g), byte(r), byte(alpha)]);
    }
    (n as u32, pad, out)
}

/// 한 변 `n`인 정사각형 값에 가우스 흐림, 가로·세로로 한 번씩
fn gaussian_blur(v: &[f32], n: usize, sigma: f32) -> Vec<f32> {
    let reach = (3.0 * sigma).ceil() as isize;
    let kernel: Vec<f32> = (-reach..=reach).map(|i| (-((i * i) as f32) / (2.0 * sigma * sigma)).exp()).collect();
    let sum: f32 = kernel.iter().sum();
    let pass = |src: &[f32], across: bool| {
        let mut dst = vec![0.0f32; n * n];
        for y in 0..n {
            for x in 0..n {
                let mut acc = 0.0;
                for (k, w) in kernel.iter().enumerate() {
                    let o = k as isize - reach;
                    let (sx, sy) = if across { (x as isize + o, y as isize) } else { (x as isize, y as isize + o) };
                    if (0..n as isize).contains(&sx) && (0..n as isize).contains(&sy) {
                        acc += w * src[sy as usize * n + sx as usize];
                    }
                }
                dst[y * n + x] = acc / sum;
            }
        }
        dst
    };
    pass(&pass(v, true), false)
}

/// 버튼에 닿은 마우스, 누르는 동안을 따로 보여 주는 건 클라이언트 창뿐이고 나머지는 호버까지만
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Touch {
    Off,
    Over,
    Down,
}

impl From<bool> for Touch {
    fn from(lit: bool) -> Self {
        if lit { Self::Over } else { Self::Off }
    }
}

impl Touch {
    pub(crate) fn fill(self) -> f32 {
        match self {
            Self::Off => FILL_SELECTED,
            Self::Over => FILL_STRONG,
            Self::Down => FILL_PRESSED,
        }
    }
}

/// 패널 버튼: 둥근 채움 (`draw_button_fill`)과 가운데 글
pub(crate) fn draw_button(g: &Gfx, font: &IDWriteTextFormat, r: D2D_RECT_F, label: &str, lit: impl Into<Touch>, s: f32) -> Result<()> {
    draw_button_fill(g, r, lit, s)?;
    draw_centered(g, font, r, label, TEXT)
}

/// 바 안 글 버튼, 반지름이 높이 절반이라 바 모서리 23에서 안쪽 여백 8을 뺀 15와 같아 바 곡선과 나란함
pub(crate) fn draw_pill_button(g: &Gfx, font: &IDWriteTextFormat, r: D2D_RECT_F, label: &str, lit: bool) -> Result<()> {
    fill_button(g, &rounded(r, (r.bottom - r.top) / 2.0), lit.into())?;
    draw_centered(g, font, r, label, TEXT)
}

/// 판이 `fade`만큼 보일 때 그 안 내용의 불투명도
pub(crate) fn content_alpha(fade: f32) -> f32 {
    ((fade - CLOSE_TEXT_GONE) / (1.0 - CLOSE_TEXT_GONE)).clamp(0.0, 1.0)
}

pub(crate) fn draw_centered(g: &Gfx, font: &IDWriteTextFormat, r: D2D_RECT_F, label: &str, ink: D2D1_COLOR_F) -> Result<()> {
    unsafe {
        let l = g.layout_centered(label, font, r.right - r.left, r.bottom - r.top)?;
        g.dc.DrawTextLayout(gfx::pt(r.left, r.top), &l, &g.brush(ink)?, D2D1_DRAW_TEXT_OPTIONS_NONE);
    }
    Ok(())
}

/// 글자 크기에 견준 대문자와 숫자의 키
pub(crate) const CAP_H: f32 = 0.727;

/// 칩 왼쪽 끝에서 글까지
const CHIP_PAD: f32 = 10.0;

/// 누른 사이 다른 창에서 먼저 지웠으면 없는 칩일 수 있음
pub(crate) fn remove_word(words: &mut Vec<String>, i: usize) {
    if i < words.len() {
        words.remove(i);
    }
}

/// 칩 자리: `l`과 `r` 사이를 흐르며 줄바꿈, 칩마다 (왼쪽, 너비, 줄)
fn chip_flow<'a>(words: impl Iterator<Item = &'a str> + 'a, measure: impl Fn(&str) -> f32 + 'a, (l, r): (f32, f32), s: f32) -> impl Iterator<Item = (f32, f32, usize)> + 'a {
    let px = move |v: f32| (v * s).round();
    let (mut x, mut line) = (l, 0);
    words.map(move |w| {
        // 글 뒤 4 띄우고 20 x 20 × 버튼, 오른쪽 4, 한 줄보다 긴 글은 말줄임
        let cw = (px(CHIP_PAD) + measure(w).ceil() + px(28.0)).min(r - l);
        if x > l && x + cw > r {
            line += 1;
            x = l;
        }
        let at = (x, cw, line);
        x += cw + px(lay::CHIP_GAP);
        at
    })
}

/// 키워드마다 칩과 그 안의 × 버튼, 첫 줄 위쪽이 `top`
/// 줄 한도를 넘는 칩은 뺌, 추가할 땐 막으니 파일을 직접 고친 경우뿐
pub(crate) fn lay_chips(words: &[String], measure: impl Fn(&str) -> f32, span: (f32, f32), top: f32, s: f32) -> Vec<(D2D_RECT_F, D2D_RECT_F)> {
    let px = |v: f32| (v * s).round();
    let (h, side) = (px(lay::CHIP_H), px(20.0));
    chip_flow(words.iter().map(String::as_str), measure, span, s)
        .take_while(|&(.., line)| line < lay::CHIP_LINES)
        .map(|(x, w, line)| {
            let t = top + (h + px(lay::CHIP_GAP)) * line as f32;
            let (bx, by) = (x + w - px(24.0), t + ((h - side) / 2.0).round());
            (rect(x, t, x + w, t + h), rect(bx, by, bx + side, by + side))
        })
        .collect()
}

/// 메모에 쓴 글자 수와 한도
pub(crate) fn memo_count(text: &str) -> String {
    format!("{}/{MEMO_LIMIT}", text.graphemes(true).count().min(MEMO_LIMIT))
}

pub(crate) fn draw_right(g: &Gfx, font: &IDWriteTextFormat, (top, h): (f32, f32), right: f32, text: &str, ink: D2D1_COLOR_F) -> Result<()> {
    let l = g.layout(text, font, right, h)?;
    unsafe {
        l.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
        l.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_TRAILING)?;
        g.dc.DrawTextLayout(gfx::pt(0.0, top), &l, &g.brush(ink)?, D2D1_DRAW_TEXT_OPTIONS_NONE);
    }
    Ok(())
}

/// 유리 효과 전환의 지금 값, 끝나면 목표 값 그대로 (곡선 끝값은 1에 아주 조금 못 미침), 유리를 못 쓰면 0
pub(crate) fn glass_level(gfx: Option<&Gfx>, fade: &Tween) -> f32 {
    match gfx {
        Some(g) if g.has_glass() => if fade.done() { fade.target() } else { fade.value() },
        _ => 0.0,
    }
}

/// 안내 아이콘이 작아서 둘레까지 침
pub(crate) fn info_zone(r: D2D_RECT_F, s: f32) -> D2D_RECT_F {
    let around = (5.0 * s).round();
    rect(r.left - around, r.top - around, r.right + around, r.bottom + around)
}

/// 토글을 누르는 범위, 작아서 둘레를 조금 더, 위아래는 버튼 줄만큼
pub(crate) fn toggle_zone(r: D2D_RECT_F, s: f32) -> D2D_RECT_F {
    let (side, end) = ((6.0 * s).round(), (3.0 * s).round());
    rect(r.left - side, r.top - end, r.right, r.bottom + end)
}

/// 위쪽이 `top`인 안내 카드의 버튼 자리, 오른쪽 끝이 `right`
/// 가운데와 절반 높이를 따로 반올림함, 통째로 하면 홀수일 때 위아래 변이 반 픽셀에 걸려 흐림
pub(crate) fn card_button(right: f32, top: f32, s: f32) -> D2D_RECT_F {
    let (cy, half) = (top + (lay::CARD_H / 2.0 * s).round(), (lay::BUTTON_H / 2.0 * s).round());
    rect(right - (lay::CARD_BTN_W * s).round(), cy - half, right, cy + half)
}

/// 패널 버튼, `lit`이 None이면 누를 수 없는 모양: 세그먼트 트랙만큼 옅은 채움에 고를 수 없는 줄 글자색
pub(crate) fn draw_button_or_off(g: &Gfx, font: &IDWriteTextFormat, r: D2D_RECT_F, label: &str, lit: Option<impl Into<Touch>>, s: f32) -> Result<()> {
    if let Some(lit) = lit {
        return draw_button(g, font, r, label, lit, s);
    }
    draw_button_off_fill(g, r, s)?;
    draw_centered(g, font, r, label, DISABLED)
}

pub(crate) fn draw_button_off_fill(g: &Gfx, r: D2D_RECT_F, s: f32) -> Result<()> {
    unsafe { g.dc.FillRoundedRectangle(&rounded(r, (lay::BUTTON_R * s).round()), &g.brush(white(FILL_TRACK))?) };
    Ok(())
}

/// 정사각형 새로고침 버튼, `lit`이 None이면 누를 수 없는 모양
pub(crate) fn draw_refresh_button(g: &Gfx, r: D2D_RECT_F, lit: Option<bool>, s: f32) -> Result<()> {
    let ink = match lit {
        Some(lit) => {
            draw_button_fill(g, r, lit, s)?;
            TEXT
        }
        None => {
            draw_button_off_fill(g, r, s)?;
            DISABLED
        }
    };
    g.fill_icon(Icon::Rescan, (r.left + r.right) / 2.0, (r.top + r.bottom) / 2.0, (lay::ICON * s).round(), &g.brush(ink)?)
}

/// 입력이 멈춘 뒤에 찾게 기다림을 처음부터 다시 셈 (`TIMER_SEARCH`), 찾아 둔 글과 같아지면 기다리지 않음
/// 검색어가 비어도 기다림, 조합 중 Enter·Esc로 확정하면 IME가 글자를 뺐다가 다시 넘겨줘서
pub(crate) fn queue_search(hwnd: HWND, changed: bool) {
    unsafe {
        if changed {
            SetTimer(Some(hwnd), TIMER_SEARCH, SEARCH_DELAY_MS, None);
        } else {
            let _ = KillTimer(Some(hwnd), TIMER_SEARCH);
        }
    }
}

/// 캐럿 깜빡임에서 `since`부터 `now`까지 지났을 때 보이는 차례인지
pub(crate) fn caret_on(since: Instant, now: Instant) -> bool {
    ((now - since).as_millis() / CARET_BLINK_MS as u128).is_multiple_of(2)
}

/// 패널 버튼 바탕: 둥근 채움, 호버·포커스·눌림이면 진하게 (글 버튼과 키워드 시트의 별 버튼)
pub(crate) fn draw_button_fill(g: &Gfx, r: D2D_RECT_F, lit: impl Into<Touch>, s: f32) -> Result<()> {
    fill_button(g, &rounded(r, (lay::BUTTON_R * s).round()), lit.into())
}

fn fill_button(g: &Gfx, shape: &D2D1_ROUNDED_RECT, touch: Touch) -> Result<()> {
    unsafe { g.dc.FillRoundedRectangle(shape, &g.brush(white(touch.fill()))?) };
    Ok(())
}

/// 토글: 꺼지면 옅은 트랙에 흐린 노브, 켜지면 밝은 트랙에 짙은 노브 (호버·포커스면 꺼진 트랙만 조금 밝게)
/// `(at, tint, press)`는 (자리 0 끔 .. 1 켬, 넘칠 수 있음, 켬 색 비율, 노브 세로 배율)
/// 눌린 노브는 높이 절반을 반지름으로 둬서 타원이 아니라 캡슐
pub(crate) fn draw_toggle(g: &Gfx, r: D2D_RECT_F, (at, tint, press): (f32, f32, f32), lit: bool, s: f32) -> Result<()> {
    unsafe {
        let h = r.bottom - r.top;
        let d = (lay::KNOB * s).round();
        let pad = (h - d) / 2.0;
        let travel = r.right - r.left - d - pad * 2.0;
        let mix = |a: f32, b: f32| a + (b - a) * tint;
        let off = if lit { FILL_STRONG } else { FILL_SELECTED };
        g.dc.FillRoundedRectangle(&rounded(r, h / 2.0), &g.brush(white(mix(off, TEXT.a)))?);
        let knob = color(mix(1.0, TINT.r), mix(1.0, TINT.g), mix(1.0, TINT.b), mix(SUB.a, 1.0));
        let (cx, cy) = (r.left + pad + d / 2.0 + travel * at, (r.top + r.bottom) / 2.0);
        let (rx, ry) = (d / 2.0, d / 2.0 * press);
        g.dc.FillRoundedRectangle(&rrect(cx - rx, cy - ry, cx + rx, cy + ry, ry), &g.brush(knob)?);
    }
    Ok(())
}

/// 쓸 수 없는 토글: 누를 수 없는 버튼과 같은 색, 노브는 꺼진 자리
pub(crate) fn draw_toggle_off(g: &Gfx, r: D2D_RECT_F, s: f32) -> Result<()> {
    unsafe {
        let h = r.bottom - r.top;
        let d = (lay::KNOB * s).round();
        let pad = (h - d) / 2.0;
        g.dc.FillRoundedRectangle(&rounded(r, h / 2.0), &g.brush(white(FILL_TRACK))?);
        g.dc.FillEllipse(&circle(r.left + pad + d / 2.0, (r.top + r.bottom) / 2.0, d / 2.0), &g.brush(DISABLED)?);
    }
    Ok(())
}

/// 세그먼트 컨트롤: 트랙 + 손잡이 (호버 덧칠 없음), 손잡이는 둘레 3 안쪽이라 모서리도 3 작음
pub(crate) fn draw_segments(
    g: &Gfx,
    f: &Fonts,
    r: D2D_RECT_F,
    labels: &[&str],
    thumb: (f32, f32), // 움직이는 손잡이 양 끝, 칸 단위
    rad: f32,          // 트랙 모서리 (DIP)
    s: f32,
) -> Result<()> {
    draw_segments_beside(g, f, r, labels, thumb, rad, s, &[])
}

/// 칸 글 뒤에 `tails` px씩 비워 둔 `draw_segments`, 거기 따로 그릴 것까지 한 덩어리로 칸 가운데에 옴
#[allow(clippy::too_many_arguments)]
pub(crate) fn draw_segments_beside(g: &Gfx, f: &Fonts, r: D2D_RECT_F, labels: &[&str], thumb: (f32, f32), rad: f32, s: f32, tails: &[f32]) -> Result<()> {
    draw_segment_set(g, f, r, &Segments::plain(labels, thumb, tails), rad, s)
}

/// 트랙 대신 이미 그린 판 위에 놓는 `draw_segments`
pub(crate) fn draw_segments_on_plate(g: &Gfx, f: &Fonts, r: D2D_RECT_F, labels: &[&str], thumb: (f32, f32), rad: f32, s: f32) -> Result<()> {
    draw_segment_cells(g, f, r, &Segments::plain(labels, thumb, &[]), rad, s)
}

/// 세그먼트 컨트롤 재료: 칸마다 (글, 쓸 수 있는 정도 0 흐림 .. 1), 움직이는 손잡이 양 끝 (칸 단위)과 불투명도
/// `arrows`가 있으면 칸 글 오른쪽에 정렬 방향 화살표, `tails`는 칸 글 뒤에 비워 둘 폭 (px)이고 없으면 0
struct Segments<'a> {
    cells: Vec<(&'a str, f32)>,
    thumb: (f32, f32),
    thumb_a: f32,
    arrows: Option<&'a SortArrows>,
    tails: &'a [f32],
}

impl<'a> Segments<'a> {
    fn plain(labels: &[&'a str], thumb: (f32, f32), tails: &'a [f32]) -> Self {
        Self { cells: labels.iter().map(|&l| (l, 1.0)).collect(), thumb, thumb_a: 1.0, arrows: None, tails }
    }
}

/// 손잡이 양 끝 (칸 단위)이 칸 `i`를 덮는 정도 0 .. 1
fn seg_cover((left, right): (f32, f32), i: usize) -> f32 {
    (right.min(i as f32 + 1.0) - left.max(i as f32)).clamp(0.0, 1.0)
}

/// `draw_segments`에 흐린 칸·손잡이 불투명도·정렬 방향 화살표를 더한 것 (필터 시트)
fn draw_segment_set(g: &Gfx, f: &Fonts, r: D2D_RECT_F, seg: &Segments, rad: f32, s: f32) -> Result<()> {
    unsafe { g.dc.FillRoundedRectangle(&rounded(r, rad * s), &g.brush(white(FILL_TRACK))?) };
    draw_segment_cells(g, f, r, seg, rad, s)
}

fn draw_segment_cells(g: &Gfx, f: &Fonts, r: D2D_RECT_F, seg: &Segments, rad: f32, s: f32) -> Result<()> {
    unsafe {
        let dc = &g.dc;
        let rad = rad * s;
        let n = seg.cells.len();
        let w = (r.right - r.left) / n as f32;
        let inset = (3.0 * s).round();
        let (tl, tr) = (seg.thumb.0.clamp(-0.2, n as f32 + 0.2), seg.thumb.1.clamp(-0.2, n as f32 + 0.2));
        // 두 끝 스프링이 엇갈려도 0.5칸보다 좁아지지 않게 가운데 기준으로 넓힘
        let (dl, dr) = if tr - tl < 0.5 { ((tl + tr) / 2.0 - 0.25, (tl + tr) / 2.0 + 0.25) } else { (tl, tr) };
        let (x0, x1) = ((r.left + w * dl + inset).max(r.left + inset), (r.left + w * dr - inset).min(r.right - inset));
        let (top, bottom) = (r.top + inset, r.bottom - inset);
        if x1 > x0 && seg.thumb_a > 0.0 {
            let rr = (rad - inset).min((bottom - top) / 2.0).min((x1 - x0) / 2.0);
            dc.FillRoundedRectangle(&rrect(x0, top, x1, bottom, rr), &g.brush(white(FILL_STRONG * seg.thumb_a))?);
        }
        let cy = (r.top + r.bottom) / 2.0;
        let (aw, gap) = ((11.0 * s).round(), (3.0 * s).round());
        for (i, &(label, on)) in seg.cells.iter().enumerate() {
            // 라벨 색은 손잡이를 따라감, 지금 손잡이가 이 칸을 얼마나 덮는지로 정함
            let cover = seg_cover((tl, tr), i) * seg.thumb_a;
            let lit = SUB.a + (TEXT.a - SUB.a) * cover;
            let col = white(DISABLED.a + (lit - DISABLED.a) * on);
            let l = g.layout_centered(label, &f.item_bold, w, r.bottom - r.top)?;
            let mut x = r.left + w * i as f32 - seg.tails.get(i).map_or(0.0, |tail| tail / 2.0);
            // 화살표 11과 사이 3을 글과 한 덩어리로 칸 가운데에, 화살표가 나타나는 만큼 글이 비켜남
            if let Some(arrows) = seg.arrows.filter(|a| a.shown[i].value() > 0.0) {
                let mut m = DWRITE_TEXT_METRICS::default();
                l.GetMetrics(&mut m)?;
                let shift = (aw + gap) / 2.0 * arrows.shown[i].look().0;
                x -= shift;
                let ax = r.left + w * (i as f32 + 0.5) + m.width / 2.0 - shift + gap + aw / 2.0;
                // 시트 기록 안이라 흐림은 못 써서 바 아이콘 바꾸기에서 번짐만 뺌
                for (icon, k, a) in arrows.parts(i) {
                    g.fill_icon(icon, ax, cy, aw * k, &g.brush(white(alpha_step(col.a * a)))?)?;
                }
            }
            dc.DrawTextLayout(gfx::pt(x, r.top), &l, &g.brush(col)?, D2D1_DRAW_TEXT_OPTIONS_NONE);
        }
    }
    Ok(())
}

/// 검색어: 입력한 글의 캐럿 자리에 조합 중인 글자를 끼움
pub(crate) fn with_preedit(edit: &Editor, preedit: &str) -> String {
    let (t, c) = (edit.text(), edit.caret());
    format!("{}{preedit}{}", &t[..c], &t[c..])
}

/// 캐럿이 보이는 폭 `room` 안에 오게 지난번 민 거리 `scroll`을 고침, 글 끝 `end` 뒤로는 안 밈
pub(crate) fn fit_scroll(mut scroll: f32, caret: f32, end: f32, room: f32) -> f32 {
    if caret - scroll > room {
        scroll = caret - room;
    } else if caret < scroll {
        scroll = caret;
    }
    scroll.clamp(0.0, (end - room).max(0.0))
}

/// WM_CHAR 글자, BMP 밖 글자 (이모지)는 UTF-16 두 조각으로 와서 앞 조각을 `high`에 들고 있다가 합침 (짝이 안 맞으면 버림)
pub(crate) fn typed_char(high: &mut Option<u16>, code: u32) -> Option<char> {
    match code {
        0xD800..=0xDBFF => {
            *high = Some(code as u16);
            None
        }
        0xDC00..=0xDFFF => high.take().and_then(|h| char::decode_utf16([h, code as u16]).next()?.ok()),
        _ => {
            *high = None;
            char::from_u32(code).filter(|_| code >= 0x20 && code != 0x7F)
        }
    }
}

/// WM_IME_COMPOSITION: 완성된 글자는 캐럿 자리에 넣고 조합 중인 글자는 `preedit`에, 완성된 글자가 있었으면 참
pub(crate) fn take_composition(hwnd: HWND, flags: u32, edit: &mut Editor, preedit: &mut String) -> bool {
    let result = flags & GCS_RESULTSTR.0 != 0;
    unsafe {
        let himc = ImmGetContext(hwnd);
        if result {
            edit.insert(&ime_string(himc, GCS_RESULTSTR));
            preedit.clear();
        }
        if flags & GCS_COMPSTR.0 != 0 {
            *preedit = ime_string(himc, GCS_COMPSTR);
        } else if !result {
            preedit.clear();
        }
        let _ = ImmReleaseContext(hwnd, himc);
    }
    // 조합하는 동안 보이던 글자가 확정할 때 한도에 걸려 사라지지 않게 처음부터 안 받음
    if !preedit.is_empty() && edit.full() {
        preedit.clear();
        edit.over = true;
        notify_composition(hwnd, CPS_CANCEL);
    }
    result
}

/// 조합 중인 글자를 캐럿 자리에 확정, 넣었으면 참
/// IME가 이 처리 중에 보내는 결과 메시지는 버려짐 (`reentered`)
pub(crate) fn finish_composition(hwnd: HWND, edit: &mut Editor, preedit: &mut String) -> bool {
    if preedit.is_empty() {
        return false;
    }
    notify_composition(hwnd, CPS_COMPLETE);
    edit.insert(&std::mem::take(preedit));
    true
}

/// Ctrl+`letter` 편집 단축키 (A 전체 선택, C 복사, X 잘라내기, V 붙여넣기)
/// 글이 바뀌면 Some(참), 선택만 바뀌면 Some(거짓), 바뀐 게 없으면 None
/// 잘라내기는 클립보드에 넣었을 때만 지우고, 붙여넣는 글은 한 줄로 정리함
pub(crate) fn clipboard_key(hwnd: HWND, edit: &mut Editor, letter: u8) -> Option<bool> {
    // 선택이 없거나 다른 프로그램이 클립보드를 잡고 있으면 못 넣음
    let copy = |edit: &Editor| !edit.selected().is_empty() && sys::set_clipboard_text(hwnd, edit.selected());
    match letter {
        b'A' => {
            edit.select_all();
            Some(false)
        }
        b'C' => {
            copy(edit);
            None
        }
        b'X' => (copy(edit) && edit.delete_selection()).then_some(true),
        _ => {
            let t = clean_paste(&sys::clipboard_text(hwnd)?);
            // 조회 토큰은 어느 입력 칸에도 글자로 안 보이게, 다른 글과 같이 복사했어도
            if t.contains(link::TOKEN_HEAD) {
                return None;
            }
            if t.is_empty() && edit.selection().is_none() {
                return None;
            }
            edit.insert(&t);
            Some(true)
        }
    }
}

/// ←·→·Home·End로 캐럿을 옮김 (Ctrl은 단어 단위, Shift는 선택), 이 키들이면 참
pub(crate) fn move_caret(edit: &mut Editor, vk: VIRTUAL_KEY, ctrl: bool, shift: bool) -> bool {
    match vk {
        VK_LEFT => edit.left(ctrl, shift),
        VK_RIGHT => edit.right(ctrl, shift),
        VK_HOME => edit.home(shift),
        VK_END => edit.end(shift),
        _ => return false,
    }
    true
}

/// Backspace·Delete (Ctrl은 단어 단위), 지운 게 있으면 참
pub(crate) fn erase(edit: &mut Editor, vk: VIRTUAL_KEY, ctrl: bool) -> bool {
    if vk == VK_BACK { edit.backspace(ctrl) } else { edit.delete(ctrl) }
}

/// 바 입력 칸의 IME 창 자리: 조합 창은 캐럿 `x`, 바 위쪽 `top`에서 바 높이 `bar_h`의 4분의 1 아래
/// 후보 창 (한자)은 그보다 바 높이의 0.35 아래
pub(crate) fn place_ime(hwnd: HWND, x: f32, top: f32, bar_h: f32) {
    let y = top + bar_h * 0.25;
    unsafe {
        let himc = ImmGetContext(hwnd);
        if himc.is_invalid() {
            return;
        }
        let cf = CANDIDATEFORM { dwIndex: 0, dwStyle: CFS_CANDIDATEPOS, ptCurrentPos: POINT { x: x as i32, y: (y + bar_h * 0.35) as i32 }, rcArea: RECT::default() };
        let _ = ImmSetCandidateWindow(himc, &cf);
        let comp = COMPOSITIONFORM { dwStyle: CFS_POINT, ptCurrentPos: POINT { x: x as i32, y: y as i32 }, rcArea: RECT::default() };
        let _ = ImmSetCompositionWindow(himc, &comp);
        let _ = ImmReleaseContext(hwnd, himc);
    }
}

pub(crate) fn notify_composition(hwnd: HWND, how: NOTIFY_IME_INDEX) {
    unsafe {
        let himc = ImmGetContext(hwnd);
        if !himc.is_invalid() {
            let _ = ImmNotifyIME(himc, NI_COMPOSITIONSTR, how, 0);
            let _ = ImmReleaseContext(hwnd, himc);
        }
    }
}

// 조합 메시지만 삼키면 숫자 칸을 떠난 뒤 다른 입력 칸에 조합이 붙음
pub(crate) fn cancel_rate_ime(hwnd: HWND, msg: u32, lp: LPARAM) -> bool {
    if msg == WM_IME_STARTCOMPOSITION || (msg == WM_IME_COMPOSITION && lp.0 as u32 & GCS_COMPSTR.0 != 0) {
        notify_composition(hwnd, CPS_CANCEL);
    }
    matches!(msg, WM_IME_STARTCOMPOSITION | WM_IME_COMPOSITION | WM_IME_ENDCOMPOSITION)
}

// 한글 조합 중에도 Enter·화살표는 창에서 처리하고 자모와 Backspace는 입력기에 맡김
pub(crate) fn ime_key(hwnd: HWND, space: bool) -> Option<VIRTUAL_KEY> {
    let key = VIRTUAL_KEY(unsafe { ImmGetVirtualKey(hwnd) } as u16);
    ime_command(key, space).then_some(key)
}

fn ime_command(key: VIRTUAL_KEY, space: bool) -> bool {
    matches!(key, VK_RETURN | VK_UP | VK_DOWN | VK_LEFT | VK_RIGHT | VK_HOME | VK_END | VK_DELETE | VK_ESCAPE | VK_PRIOR | VK_NEXT | VK_TAB)
        || (key == VK_SPACE && space)
}

unsafe fn ime_string(himc: HIMC, kind: IME_COMPOSITION_STRING) -> String {
    let bytes = ImmGetCompositionStringW(himc, kind, None, 0);
    if bytes <= 0 {
        return String::new();
    }
    let mut buf = vec![0u16; (bytes as usize) / 2];
    ImmGetCompositionStringW(himc, kind, Some(buf.as_mut_ptr() as _), bytes as u32);
    String::from_utf16_lossy(&buf)
}
