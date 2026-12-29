//! 성과 등록 카드와 읽기 목록, 확인 창

use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use dmpicker_engine::music_data::{Cell, Table};
use dmpicker_engine::SongId;
use dmpicker_search::{Diff, Mode, Song};
use windows::core::{w, Interface, Result as WinResult};
use windows::Win32::Foundation::{HWND, LPARAM, RECT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::UI::Input::Ime::CPS_CANCEL;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, ReleaseCapture, SetCapture, SetFocus, VIRTUAL_KEY, VK_BACK, VK_CONTROL, VK_DELETE,
    VK_END, VK_ESCAPE, VK_HOME, VK_LEFT, VK_MENU, VK_RETURN, VK_RIGHT, VK_SHIFT, VK_TAB,
};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows_numerics::Matrix3x2;

use crate::anim::{open_scale, Ease, Spring, Tween, OPEN, OPEN_FADE, OPEN_KICK};
use crate::beam::{self, Beam, Glow};
use crate::edit::Editor;
use crate::gfx::{
    FILL_HOVER,
    self, alpha_step, rect, rounded, white, Gfx, Plate, BEARING, DISABLED, FAINT, FILL_SELECTED, FILL_STRONG, FILL_TRACK, MARGIN, SUB,
    TEXT,
};
use crate::icons::Icon;
use crate::link;
use crate::live_text::{self, Align, LiveText, Pen, Shine, SWAP, SWAP_LIT};
use crate::music_data::{CellInk, Position, Scan, RESOLUTION_NOTE};
use crate::popup::{self, lay, Badges, CardLive, Fonts, Found, Paint, Popup, RowFold, NO_MATCH};
use crate::record_filter;
use crate::scroll::{Scroll, Span};
use crate::swipe::Swipe;
use crate::sys;
use crate::tier;
use crate::toast::{self, BadgeMotion};
use crate::upload::{self, Chart, Entry, Plan, Problem, Progress};
use crate::varchive::feat::Feats;
use crate::varchive::{self, Badge, Cache, Record};

pub const TITLE: &str = "성과 등록";

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum Card {
    Account,
    Loading,
    Resolution,
    Start,
    Resume,
}

#[derive(Debug, PartialEq, Eq, Default)]
pub enum Phase {
    #[default]
    Hidden,
    Card(Card),
    Reading,
    Confirm,
    Uploading {
        done: usize,
        total: usize,
    },
    Done {
        uploaded: usize,
        skipped: usize,
    },
}

#[derive(Debug, PartialEq, Eq, Default)]
pub enum Records {
    #[default]
    Waiting,
    Ready,
    Failed,
    /// 연결을 고쳐야 하는 까닭
    Link(&'static str),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Command {
    Start,
    Resume,
    Rescan,
    Tab(usize),
    /// 보이는 줄 전체 선택 (참) 또는 해제, 누를 때 버튼에 보이던 쪽
    ToggleAll(bool),
    Edit(Chart),
    ToggleMax(Chart),
    SaveEdit,
    CancelEdit,
    Upload,
    Refresh,
    Close,
    Hover(Option<usize>),
    /// 줄을 오른쪽 버튼으로 누름, 뗄 때까지 지나간 줄도 같은 쪽으로 (`Reach`)
    Toggle(usize),
    Reach(usize),
    /// 바 오른쪽 보기 전환, 누를 때마다 다음 보기 (`VIEWS`)
    View,
    /// V-Archive 연결 시트 열기·닫기 (톱니)
    Settings,
    /// 조회 토큰으로 견주지 못할 때 보기 전환 자리에서 연결 시트를 엶
    Connect,
    Link(link::Button),
}

impl Command {
    pub fn label(self) -> &'static str {
        match self {
            Self::Start => "읽기 시작",
            Self::Resume => "이어 읽기",
            Self::Rescan => "다시 읽기",
            Self::Upload => "등록",
            Self::Refresh => "다시 받기",
            _ => "",
        }
    }
}

pub struct Header {
    pub title: String,
    pub note: String,
    pub primary: Option<Command>,
}

pub(crate) fn read_title(count: usize) -> String {
    format!("{count}곡 읽기 완료")
}

impl Header {
    pub(crate) fn notice(&self) -> String {
        format!("{}\n{}", self.title, self.note)
    }

    fn new(title: impl Into<String>, note: impl Into<String>, primary: Option<Command>) -> Self {
        Self { title: title.into(), note: note.into(), primary }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RowState {
    Pending,
    Excluded,
    Registered,
    Failed(String),
}

impl RowState {
    /// 등록할 줄, 까닭이 `cut`이면 보내다 끊긴 줄이라 이어서 보냄
    /// 서버가 거절한 줄은 다시 보내도 같아서 직접 고를 때만
    fn picked(&self, cut: Option<&String>) -> bool {
        match self {
            Self::Pending => true,
            Self::Failed(why) => cut == Some(why),
            Self::Excluded | Self::Registered => false,
        }
    }

    fn pick(&mut self, on: bool, cut: Option<&String>) {
        if *self != Self::Registered && self.picked(cut) != on {
            *self = if on { Self::Pending } else { Self::Excluded };
        }
    }
}

#[derive(Clone, PartialEq)]
pub enum Row {
    Review(Chart),
    Score { entry: Entry, state: RowState },
}

impl Row {
    pub fn chart(&self) -> Chart {
        match self {
            Self::Review(chart) => *chart,
            Self::Score { entry, .. } => entry.chart,
        }
    }

    pub fn selected(&self) -> bool {
        matches!(self, Self::Score { state: RowState::Pending, .. })
    }

    fn marks(&self) -> [Option<Badge>; 2] {
        match self {
            Self::Score { entry, .. } => entry.marks(),
            Self::Review(_) => [None; 2],
        }
    }

    pub fn rate_text(&self) -> String {
        let Self::Score { entry, .. } = self else {
            return "숫자를 확실히 읽지 못해 제외".into();
        };
        entry.change_text()
    }

    pub fn gain(&self) -> String {
        let Self::Score { entry, state } = self else { return String::new() };
        match state {
            RowState::Registered => return "등록 완료".into(),
            RowState::Failed(reason) => return reason.clone(),
            _ => {}
        }
        match &entry.previous {
            Some(old) if old.rate() < entry.rate => format!("+{:.2}", (entry.rate - old.rate()) as f64 / 100.0),
            _ => entry.news().into(),
        }
    }
}

pub struct CellEdit {
    pub chart: Chart,
    pub editor: Editor,
    pub max_combo: bool,
}

impl CellEdit {
    pub fn insert(&mut self, text: &str) {
        record_filter::insert_rate(&mut self.editor, text);
    }

    /// 지운 칸은 Empty, 소수점만 남은 입력은 아직 저장할 수 없음
    pub fn value(&self) -> Option<Cell> {
        let text = self.editor.text();
        if text.is_empty() {
            return Some(Cell::Empty);
        }
        if !record_filter::rate_draft(text) {
            return None;
        }
        let record = crate::varchive::Record { score: text.parse().ok()?, max_combo: self.max_combo };
        Some(Cell::Verified { score: u32::from(record.rate()) * 100, max_combo: self.max_combo })
    }
}

/// 가운데 창 바의 곡 찾기: 친 글과 조합 중인 글자, 목록에 건 글과 찾은 곡
#[derive(Default)]
pub struct Search {
    pub edit: Editor,
    pub preedit: String,
    /// WM_CHAR로 먼저 온 UTF-16 앞 조각
    high: Option<u16>,
    searched: String,
    found: Option<Found>,
}

impl Search {
    /// 친 글, 조합 중인 글자는 캐럿 자리에
    pub fn text(&self) -> String {
        popup::with_preedit(&self.edit, &self.preedit)
    }

    pub fn keeps(&self, chart: Chart) -> bool {
        self.found.as_ref().is_none_or(|f| f.chart(chart.song, chart.mode, chart.diff))
    }

    /// 목록에 걸어 둔 글이 있음
    pub fn found(&self) -> bool {
        self.found.is_some()
    }

    /// 친 글이 목록에 건 글과 다름
    pub fn changed(&self) -> bool {
        self.text() != self.searched
    }

    /// 목록에 걸 글을 지금 친 글로 정함, 달라졌으면 참
    pub fn commit(&mut self) -> bool {
        let text = self.text();
        let old = std::mem::replace(&mut self.searched, text);
        old != self.searched
    }

    /// 정해 둔 글로 `songs` 안에서 찾음, 빈 글이면 거르지 않아서 None, `mode`는 조건에 버튼을 안 적었을 때
    pub fn run(&mut self, popup: &Popup, mode: Mode, songs: impl Iterator<Item = SongId>) {
        self.found = (!self.searched.trim().is_empty()).then(|| popup.find_ids(&self.searched, &songs.collect(), mode));
    }

    /// 편집 키 (검색창 입력 칸과 같은 규칙), 처리했으면 글이 바뀌었는지와 이 키로 지우거나 붙여넣었는지
    // 조합 중인 글자까지 편집 범위에 들어가도록 먼저 확정
    pub fn key(&mut self, hwnd: HWND, key: VIRTUAL_KEY) -> Option<(bool, bool)> {
        let down = |k: VIRTUAL_KEY| unsafe { GetKeyState(k.0 as i32) } < 0;
        let (ctrl, shift) = (down(VK_CONTROL), down(VK_SHIFT));
        let letter = Some(key.0 as u8).filter(|c| ctrl && !shift && !down(VK_MENU) && b"ACXV".contains(c));
        // 조합 중 Backspace는 IME가 자모를 지움
        let erasing = key == VK_DELETE || key == VK_BACK && self.preedit.is_empty();
        if letter.is_none() && !erasing && !matches!(key, VK_LEFT | VK_RIGHT | VK_HOME | VK_END) {
            return None;
        }
        let typed = self.finish(hwnd);
        let edited = match letter {
            Some(c) => popup::clipboard_key(hwnd, &mut self.edit, c) == Some(true),
            None if erasing => popup::erase(&mut self.edit, key, ctrl),
            None => {
                popup::move_caret(&mut self.edit, key, ctrl, shift);
                false
            }
        };
        Some((typed || edited, edited))
    }

    /// WM_CHAR, 글자가 들어갔으면 참
    pub fn char(&mut self, code: u32) -> bool {
        let Some(ch) = popup::typed_char(&mut self.high, code) else { return false };
        self.edit.insert(ch.encode_utf8(&mut [0; 4]));
        true
    }

    /// 한글 조합 메시지, 글이 바뀌었는지, 할 일이 없으면 None
    pub fn ime(&mut self, hwnd: HWND, msg: u32, lp: LPARAM) -> Option<bool> {
        match msg {
            // 선택이 있으면 먼저 지우고 그 자리에서 조합, 찾기는 이어 오는 조합 메시지가 함
            WM_IME_STARTCOMPOSITION => {
                self.edit.delete_selection();
                Some(false)
            }
            WM_IME_COMPOSITION => {
                popup::take_composition(hwnd, lp.0 as u32, &mut self.edit, &mut self.preedit);
                Some(true)
            }
            WM_IME_ENDCOMPOSITION if !self.preedit.is_empty() => {
                self.preedit.clear();
                Some(true)
            }
            _ => None,
        }
    }

    /// 조합 중인 글자를 확정, 넣었으면 참
    pub fn finish(&mut self, hwnd: HWND) -> bool {
        popup::finish_composition(hwnd, &mut self.edit, &mut self.preedit)
    }
}

// 표와 순서는 확정 즉시 보관하고 화면에는 곡마다 첫 줄의 위치만 대기시킴
#[derive(Default)]
struct Feed {
    starts: VecDeque<usize>,
    next: Option<Instant>,
    interval: Duration,
    finishing: bool,
}

impl Feed {
    fn push(&mut self, first: usize) {
        self.starts.push_back(first);
        // 30곡에 약 1.05초, 앞 구간이 남았으면 새 구간과 함께 그 안에 소화
        self.interval = Duration::from_millis(35).min(Duration::from_millis(1050) / self.starts.len() as u32);
    }

    fn advance(&mut self, now: Instant) -> bool {
        let due = self.next.unwrap_or(now);
        if self.starts.is_empty() || now < due {
            return false;
        }
        self.starts.pop_front();
        // 프레임마다 남은 시간을 버리지 않되 한참 쉬었을 때 밀린 곡을 한꺼번에 붙이지 않음
        let next = due + self.interval;
        self.next = Some(if next <= now { now + self.interval } else { next });
        true
    }

    fn finish(&mut self) {
        self.finishing = true;
        if !self.starts.is_empty() {
            self.interval = self.interval.min(Duration::from_millis(950) / self.starts.len() as u32);
        }
    }

    fn ready(&self) -> bool {
        self.finishing && self.starts.is_empty()
    }
}

#[derive(Default)]
pub struct Model {
    pub phase: Phase,
    pub records: Records,
    pub rows: Vec<Row>,
    pub scan: Scan,
    tab: usize,
    /// 바에서 찾는 곡, 탭과 같이 걸림
    pub search: Search,
    /// 바 오른쪽 보기 (`VIEWS` 차례), 탭·찾는 곡과 같이 걸림
    view: usize,
    position: Option<Position>,
    // 스크롤하는 동안에도 상세 판의 곡이 바뀌지 않게 칸으로 기억
    pub hover: Option<Chart>,
    pub editing: Option<CellEdit>,
    /// 오른쪽 버튼으로 쓸고 있음
    swipe: Option<Swipe<Chart, Row>>,
    pub sending: Option<Chart>,
    resume_confirm: bool,
    stopped: Option<String>,
    /// 방금 끝난 등록에서 올린 수와 건너뛴 수, 올리지 않은 줄이 남아 확인 상태로 돌아왔을 때만
    outcome: Option<(usize, usize)>,
    /// 이번 등록에서 올린 수, 끊겼다 이어서 보내면 앞서 올린 것까지
    uploaded: usize,
    order: Vec<SongId>,
    /// 대조에서 빠진 줄이 돌아와도 직접 뺐거나 서버가 거절한 기록은 다시 고르기 전까지 안 보냄
    left_out: BTreeMap<Chart, Row>,
    feed: Feed,
    /// 조회 토큰이 바뀌어도 읽은 목록은 계정 파일의 회원에게 남음
    owner: Option<u64>,
}

impl Model {
    pub fn visible(&self) -> bool {
        self.phase != Phase::Hidden
    }

    pub fn busy(&self) -> bool {
        matches!(self.phase, Phase::Reading | Phase::Uploading { .. })
    }

    pub fn can_rescan(&self) -> bool {
        self.phase == Phase::Confirm
    }

    fn can_select(&self) -> bool {
        self.phase == Phase::Confirm && matches!(self.records, Records::Ready | Records::Link(_))
    }

    pub fn can_edit(&self) -> bool {
        self.phase == Phase::Confirm && self.records == Records::Ready
    }

    pub fn can_edit_chart(&self, chart: Chart) -> bool {
        self.can_edit() && !self.rows.iter().any(|r| r.chart() == chart && matches!(r, Row::Score { state: RowState::Registered, .. }))
    }

    fn candidate(&self, row: &Row) -> bool {
        let cut = self.stopped.as_ref().filter(|_| self.phase == Phase::Confirm);
        matches!(row, Row::Score { state, .. } if state.picked(cut))
    }

    /// 지금 보이는 줄: 고른 탭, 바에서 찾은 곡, 보기에 다 맞는 줄
    /// 신규는 V-Archive에 기록이 없던 칸, 갱신은 있던 기록을 넘은 칸, 확인할 칸은 전체에서만
    fn in_tab(&self, row: &Row) -> bool {
        let view = match row {
            _ if self.view == 0 => true,
            Row::Review(_) => false,
            Row::Score { entry, .. } => (self.view == 1) == entry.previous.is_none(),
        };
        view && (self.tab == 0 || self.tab == row.chart().mode.index() + 1) && self.search.keeps(row.chart())
    }

    /// 탭과 바로 줄을 골라 볼 수 있음, 등록 중엔 목록이 보내는 줄을 따라가서 안 됨
    pub fn browsing(&self) -> bool {
        matches!(self.phase, Phase::Confirm | Phase::Done { .. })
    }

    /// 받는 중엔 응답이 오는 대로 읽기가 시작돼서 연결을 바꿀 수 없음
    pub fn can_open_settings(&self) -> bool {
        match self.phase {
            Phase::Card(Card::Loading) => self.records == Records::Failed,
            Phase::Card(_) => true,
            _ => self.browsing(),
        }
    }

    pub(crate) fn select_tab(&mut self, tab: usize) {
        if self.browsing() && self.tab != tab {
            self.tab = tab;
            self.hover = None;
        }
    }

    /// 다음 보기, 마지막 다음은 전체
    pub(crate) fn cycle_view(&mut self) {
        if self.browsing() {
            self.view = (self.view + 1) % VIEWS.len();
            self.hover = None;
        }
    }

    /// 고치는 칸을 읽은 게임 화면의 글자, 내용 없는 조각만 있으면 None
    fn ink(&self, chart: Chart) -> Option<CellInk> {
        let (m, d) = (chart.mode.index(), chart.diff.index());
        let ink = self.scan.ink(chart.song, m, d);
        ink.filter(|ink| [&ink.score, &ink.rate, &ink.combo].iter().any(|part| part.w > 0))
    }

    fn bulk_select(&self) -> Option<bool> {
        let mut excluded = false;
        for row in self.rows.iter().filter(|r| self.in_tab(r)) {
            if self.candidate(row) {
                return Some(false);
            }
            excluded |= matches!(row, Row::Score { state: RowState::Excluded, .. });
        }
        excluded.then_some(true)
    }

    /// 값을 고치던 중에 누르면 저장으로 줄이 바뀐 뒤라도 버튼에 보이던 쪽으로만
    pub(crate) fn toggle_all(&mut self, select: bool) {
        if !self.can_select() {
            return;
        }
        for i in 0..self.rows.len() {
            let row = &self.rows[i];
            let turn = if select { matches!(row, Row::Score { state: RowState::Excluded, .. }) } else { self.candidate(row) };
            if turn && self.in_tab(row) {
                if let Row::Score { state, .. } = &mut self.rows[i] {
                    *state = if select { RowState::Pending } else { RowState::Excluded };
                }
            }
        }
    }

    pub fn selected_count(&self) -> usize {
        self.rows.iter().filter(|r| self.candidate(r)).count()
    }

    /// 고치던 값을 저장하고 등록해도 되는지, 저장으로 올릴 줄이나 값이 바뀌었으면 바뀐 목록부터 보여 주고 다시 누르게 함
    pub(crate) fn save_for_upload(&mut self, cache: &Cache) -> bool {
        if self.editing.is_none() {
            return true;
        }
        let before: Vec<Row> = self.rows.iter().filter(|r| self.candidate(r)).cloned().collect();
        self.save_edit(cache) && self.rows.iter().filter(|r| self.candidate(r)).eq(before.iter())
    }

    pub fn detail(&self) -> Option<(Chart, &Table)> {
        let chart = self.editing.as_ref().map(|e| e.chart).or(self.hover)?;
        Some((chart, self.scan.songs.get(&chart.song)?))
    }

    pub(crate) fn read_count(&self) -> usize {
        if self.position.is_some() { 0 } else { self.order.len() }
    }

    /// 비교할 기록을 받는 중이라 아직 못 올림
    fn awaiting(&self) -> bool {
        self.phase == Phase::Confirm && self.records == Records::Waiting && self.outcome.is_none()
    }

    pub fn header(&self, hotkey: &str) -> Header {
        use Command::*;
        let n = self.order.len();
        let upload_title = |uploaded: usize| if uploaded == 0 { "등록된 기록 없음".into() } else { format!("기록 {uploaded}개 등록 완료") };
        let total = if self.phase == Phase::Confirm { self.selected_count() } else { 0 };
        // 등록 뒤 새로 받는 동안에도 목록은 보이지만 다 받아야 올릴 수 있음
        let register = (total > 0 && self.records == Records::Ready).then_some(Upload);
        match &self.phase {
            Phase::Card(card) => match card {
                // 카드 대신 연결 시트가 보임
                Card::Account => Header::new("", "", None),
                Card::Loading if self.records == Records::Failed => {
                    Header::new(varchive::LOAD_FAILED, "다시 받은 뒤 읽기를 시작할 수 있어요", Some(Refresh))
                }
                Card::Loading => Header::new(varchive::LOADING, "다 받으면 읽기를 시작해요", None),
                Card::Resolution => Header::new("높은 해상도 필요", RESOLUTION_NOTE, None),
                Card::Start => Header::new("기록 읽기", crate::driver::READ_NOTE, Some(Start)),
                Card::Resume => Header::new(format!("{n}곡에서 읽기 중단"), "이어서 읽을 수 있어요", Some(Resume)),
            },
            Phase::Reading => {
                let title = match self.position {
                    Some(Position::Resume) => "이어 읽을 곡 찾는 중".into(),
                    Some(Position::Burst) => "ALL 찾는 중".into(),
                    Some(Position::All(n)) if n > 0 => format!("ALL 찾는 중 {n}회"),
                    // 곡 수는 언제든 달라져서 전체 수를 붙이지 않음
                    _ => format!("기록 읽는 중 {}곡", self.read_count()),
                };
                Header::new(title, crate::driver::READING_NOTE, None)
            }
            // 등록 뒤의 새로고침은 결과를 덮지 않음
            Phase::Confirm if self.awaiting() => Header::new(varchive::LOADING, "", None),
            Phase::Confirm if self.records == Records::Failed => {
                Header::new(varchive::LOAD_FAILED, "", Some(Refresh))
            }
            Phase::Confirm => {
                let link = if let Records::Link(note) = self.records { Some(note) } else { None };
                if let Some(reason) = &self.stopped {
                    return Header::new("등록 중단", link.unwrap_or(reason), register);
                }
                // 못 알아본 곡이 있으면 쓰는 법 안내 대신 그 사실을 알림, 곡 데이터를 받은 뒤 다시 읽으면 들어옴
                let unknown = self.scan.unknown_count();
                let note = if let Some(note) = link {
                    note.to_owned()
                } else if self.tab == 0 && self.search.found.is_none() && self.view == 0 {
                    if let Some((_, skipped)) = self.outcome {
                        self.outcome_note(skipped)
                    } else if unknown > 0 {
                        format!("{unknown}곡은 곡 데이터가 없어 뺐어요")
                    } else {
                        "우클릭한 기록은 올리지 않아요".to_owned()
                    }
                } else {
                    let count = self.rows.iter().filter(|r| self.in_tab(r) && self.candidate(r)).count();
                    format!("{count}개, 올릴 기록 {total}개")
                };
                let title = self.outcome.map_or_else(|| read_title(n), |(uploaded, _)| upload_title(uploaded));
                Header::new(title, note, register)
            }
            Phase::Uploading { done, total } => Header::new(format!("기록 등록 중 {done} / {total}"), format!("멈추려면 {hotkey}"), None),
            Phase::Done { uploaded, skipped } => Header::new(upload_title(*uploaded), self.outcome_note(*skipped), None),
            Phase::Hidden => Header::new("", "", None),
        }
    }

    /// 등록에서 뺐던 줄 수
    fn left(&self) -> usize {
        self.rows.iter().filter(|r| matches!(r, Row::Score { state: RowState::Excluded | RowState::Pending, .. })).count()
    }

    fn outcome_note(&self, skipped: usize) -> String {
        match (skipped, self.left()) {
            (0, 0) => "V-Archive 성과표에 반영됐어요".into(),
            (0, left) => format!("남은 {left}개는 골라서 더 올릴 수 있어요"),
            _ => format!("{skipped}개는 등록하지 못했어요"),
        }
    }

    /// 끝난 등록의 올린 수와 건너뛴 수
    pub(crate) fn outcome(&self) -> Option<(usize, usize)> {
        if let Phase::Done { uploaded, skipped } = self.phase { Some((uploaded, skipped)) } else { self.outcome }
    }

    pub(crate) fn card(&mut self, account: Option<u64>, enough: bool, cache: &Cache) {
        self.owner = account;
        self.phase = if !self.resume_confirm && !cache.matches_account(account) {
            Phase::Card(Card::Account)
        } else if !enough {
            Phase::Card(Card::Resolution)
        } else if self.resume_confirm {
            Phase::Confirm
        } else if self.scan.songs.is_empty() {
            Phase::Card(Card::Start)
        } else {
            Phase::Card(Card::Resume)
        };
        // 닫아 둔 사이에 새로고침이 시작되거나 끝났을 수 있음
        self.records_arrived(cache);
    }

    pub(crate) fn close(&mut self) {
        if matches!(self.phase, Phase::Done { .. }) {
            *self = Self::default();
            return;
        }
        // 안내 카드를 거쳐도 확인하던 목록은 그대로 남김, 탭·찾던 글·보기는 처음으로
        self.resume_confirm |= self.phase == Phase::Confirm;
        // 다시 열면 남은 줄만, 새로 받기에 실패하면 다시 대조하지 않아서 여기서 뺌
        if self.outcome.take().is_some() {
            self.rows.retain(|r| !matches!(r, Row::Score { state: RowState::Registered, .. }));
        }
        self.feed = Feed::default();
        self.phase = Phase::Hidden;
        self.editing = None;
        self.show_all();
    }

    /// 탭·보기·찾던 글을 처음으로, 모든 줄이 보임
    fn show_all(&mut self) {
        (self.tab, self.view, self.search, self.hover) = (0, 0, Search::default(), None);
    }

    pub(crate) fn start(&mut self) {
        if self.can_rescan() {
            *self = Self { owner: self.owner, ..Self::default() };
        }
        self.phase = Phase::Card(Card::Loading);
        self.records = Records::Waiting;
        self.position = self.scan.last.map(|_| Position::Resume);
        self.feed = Feed::default();
        self.rows.clear();
        // 읽는 동안엔 전체 보기, 작은 판은 올릴 줄이 있으면 열려서 보기로 거르면 빈 판이 됨
        self.show_all();
    }

    pub(crate) fn positioned(&mut self, position: Position, cache: &Cache) {
        if position == Position::Resume {
            // 실제로 이어 읽을 때만 앞서 읽은 줄을 되살림
            self.position = None;
            self.recompare(cache);
        } else {
            // 모르는 곡만 있으면 곡별 진행 메시지는 한 번도 오지 않음
            if position == Position::First {
                self.scan.start_pass();
                self.order.clear();
                self.position = None;
            } else {
                self.position = Some(position);
            }
            self.feed = Feed::default();
            self.rows.clear();
            self.hover = None;
        }
    }

    pub(crate) fn queue_read(&mut self, song: SongId, table: Table, cache: &Cache) {
        let first = self.rows.len();
        if self.read(song, table, cache) {
            self.feed.push(first);
        }
    }

    fn shown_rows(&self) -> &[Row] {
        &self.rows[..self.feed.starts.front().copied().unwrap_or(self.rows.len())]
    }

    pub(crate) fn read(&mut self, song: SongId, table: Table, cache: &Cache) -> bool {
        self.scan.last = Some(song);
        let old = self.scan.songs.insert(song, table);
        if old.is_some() {
            if old != Some(table) {
                self.recompare(cache);
            }
            return false;
        }
        self.order.push(song);
        if !cache.matches_account(self.owner) {
            return true;
        }
        if let Ok(plan) = upload::compare_tables([(&song, &table)], cache) {
            let from = self.rows.len();
            self.append(plan);
            self.rows[from..].sort_by_key(Row::chart);
        }
        true
    }

    fn append(&mut self, plan: Plan) {
        self.rows.extend(plan.entries.into_iter().map(|entry| Row::Score { entry, state: RowState::Pending }));
        self.rows.extend(plan.review.into_iter().map(Row::Review));
    }

    /// 옛 사본이 완전하면 읽기와 조회를 같이 시작하고 등록은 조회가 끝난 뒤에만 허용
    pub(crate) fn records_arrived(&mut self, cache: &Cache) -> bool {
        let waiting = self.phase == Phase::Card(Card::Loading);
        if !waiting && !matches!(self.phase, Phase::Reading | Phase::Confirm) {
            return false;
        }
        if !cache.matches_account(self.owner) {
            if waiting {
                self.phase = Phase::Card(Card::Account);
            }
            // 보기 버튼이 연결 버튼으로 바뀌어도 나머지 줄을 볼 수 있게
            self.view = 0;
            self.hover = None;
            self.records = Records::Link(cache.link_problem(self.owner).filter(|_| cache.connected()).unwrap_or("조회 토큰 연결 후 등록 가능"));
            return false;
        }
        self.records = if cache.loading {
            Records::Waiting
        } else if cache.refreshed() {
            Records::Ready
        } else {
            Records::Failed
        };
        if waiting && (self.records == Records::Ready || cache.loading && cache.complete()) {
            self.phase = Phase::Reading;
            return true;
        }
        if self.records == Records::Ready && (self.phase == Phase::Confirm || self.position.is_none()) {
            if self.phase == Phase::Confirm {
                self.hover = None;
            }
            self.recompare(cache);
        }
        false
    }

    fn compare(&self, cache: &Cache) -> Result<Plan, Problem> {
        if !cache.matches_account(self.owner) {
            return Err(Problem::AccountMismatch);
        }
        // 등록도 처음 읽은 곡부터 목록 순서대로
        upload::compare_tables(self.order.iter().filter_map(|id| self.scan.songs.get_key_value(id)), cache)
    }

    fn recompare(&mut self, cache: &Cache) {
        let Ok(plan) = self.compare(cache) else { return };
        let mut old = std::mem::take(&mut self.left_out);
        old.extend(self.rows.drain(..).map(|row| (row.chart(), row)));
        self.append(plan);
        for row in &mut self.rows {
            let Some(prev) = old.remove(&row.chart()) else { continue };
            if matches!(prev, Row::Score { state: RowState::Registered, .. }) {
                *row = prev;
            } else if let (Row::Score { entry, state }, Row::Score { entry: new, state: next }) = (prev, row) {
                if state == RowState::Excluded || (entry.rate, entry.max_combo) == (new.rate, new.max_combo) {
                    *next = state;
                }
            }
        }
        for (chart, row) in old {
            match &row {
                // 이미 올린 칸은 사본에 들어가 대조에서 빠져도 원래 줄을 남김
                Row::Score { state: RowState::Registered, .. } if self.stopped.is_some() || self.outcome.is_some() => self.rows.push(row),
                Row::Score { state: RowState::Excluded | RowState::Failed(_), .. } if !self.candidate(&row) => {
                    self.left_out.insert(chart, row);
                }
                _ => {}
            }
        }
        // 확인할 칸과 남긴 등록 줄은 끝에 따로 붙어서 읽은 곡 차례로 다시 세움, 안 그러면 보이던 줄이 바뀜
        let rank: HashMap<_, _> = self.order.iter().enumerate().map(|(i, &id)| (id, i)).collect();
        self.rows.sort_by_key(|r| (rank[&r.chart().song], r.chart()));
        if self.phase == Phase::Reading {
            // 대기 중인 곡 수는 그대로 두고, 새 사본에서 달라진 줄 번호만 다시 찾음
            let start = self.order.len() - self.feed.starts.len();
            for (i, first) in self.feed.starts.iter_mut().enumerate() {
                *first = self.rows.partition_point(|row| rank[&row.chart().song] < start + i);
            }
        }
        // 값을 고쳐 줄이 빠지면 강조는 따라 사라지는데 상세 판만 남음
        if self.hover.is_some_and(|chart| !self.shown_rows().iter().any(|r| r.chart() == chart && self.in_tab(r))) {
            self.hover = None;
        }
    }

    /// 줄을 뒤집고 이어서 지나가는 줄도 같은 쪽으로 맞추기 시작 (`reach`), 고를 수 없는 줄에선 안 함
    fn begin_swipe(&mut self, index: usize) {
        let Some(row) = self.rows.get(index).filter(|_| self.can_select()) else { return };
        if matches!(row, Row::Score { state, .. } if *state != RowState::Registered) {
            self.swipe = Some(Swipe::new(row.chart(), !self.candidate(row)));
            self.reach(index);
        }
    }

    /// 누른 줄부터 `index`까지 보이는 줄만 맞춤
    pub(crate) fn reach(&mut self, index: usize) -> bool {
        let Some(to) = self.rows.get(index).map(Row::chart) else { return false };
        let Some(mut swipe) = self.swipe.take() else { return false };
        // 마우스가 움직일 때마다 와서, 닿은 줄이 그대로면 `Swipe`가 줄을 하나도 안 꺼냄
        let mut rows = std::mem::take(&mut self.rows);
        // 확인할 칸도 끝이 될 수 있어서 같이 넘기고 값만 안 바꿈
        let shown = rows.iter_mut().filter(|r| self.in_tab(r)).map(|row| (row.chart(), row));
        let moved = swipe.reach(to, shown, |row, on| {
            if let Row::Score { state, .. } = row {
                state.pick(on, self.stopped.as_ref());
            }
        });
        (self.rows, self.swipe) = (rows, Some(swipe));
        moved
    }

    pub fn begin_edit(&mut self, chart: Chart, cache: &Cache) {
        if !self.can_edit_chart(chart) || self.editing.as_ref().is_some_and(|e| e.chart == chart) || !self.save_edit(cache) {
            return;
        }
        let Some(table) = self.scan.songs.get(&chart.song) else { return };
        let mut editor = Editor::default();
        let mut max = false;
        // 검산이 안 된 숫자를 그대로 확정하지 않게 빈 칸으로 시작
        if let Cell::Verified { score, max_combo } = table[chart.mode.index()][chart.diff.index()] {
            editor.insert(&cell_rate_text(score));
            editor.select_all();
            max = max_combo;
        }
        self.editing = Some(CellEdit { chart, editor, max_combo: max });
    }

    pub fn toggle_max(&mut self, chart: Chart, cache: &Cache) {
        let active = self.editing.as_ref().is_some_and(|e| e.chart == chart);
        self.begin_edit(chart, cache);
        if let Some(edit) = self.editing.as_mut().filter(|e| e.chart == chart) {
            edit.max_combo = !edit.max_combo;
            if !active && !edit.editor.text().is_empty() {
                self.save_edit(cache);
            }
        }
    }

    pub fn cancel_edit(&mut self) {
        self.editing = None;
    }

    pub fn save_edit(&mut self, cache: &Cache) -> bool {
        let Some(edit) = &self.editing else { return true };
        if !self.can_edit() {
            return false;
        }
        let Some(mut value) = edit.value() else { return false };
        let chart = edit.chart;
        let table = self.scan.songs.get_mut(&chart.song).unwrap();
        let cell = &mut table[chart.mode.index()][chart.diff.index()];
        // 배지만 고쳤을 때는 읽어 둔 원점수의 끝 두 자리도 보존
        if let (Cell::Verified { score: old, .. }, Cell::Verified { score, .. }) = (*cell, &mut value) {
            if old / 100 == *score / 100 {
                *score = old;
            }
        }
        // 확인이 필요한 칸은 처음부터 빈 입력이라 열었다 닫은 것만으로 빠지면 안 됨
        if *cell == value || matches!((*cell, value), (Cell::Review { .. }, Cell::Empty)) {
            self.editing = None;
            return true;
        }
        *cell = value;
        self.editing = None;
        self.recompare(cache);
        true
    }

    pub(crate) fn begin_upload(&mut self, cache: &Cache) -> Result<Plan, Problem> {
        if !self.can_edit() || !cache.refreshed() {
            return Err(Problem::Refresh);
        }
        let selected: BTreeSet<_> = self.rows.iter().filter(|r| self.candidate(r)).map(Row::chart).collect();
        let mut plan = self.compare(cache)?;
        plan.retain(|chart| selected.contains(&chart));
        for row in &mut self.rows {
            let picked = selected.contains(&row.chart());
            if let Row::Score { state: state @ RowState::Failed(_), .. } = row {
                if picked {
                    *state = RowState::Pending;
                }
            }
        }
        // 목록이 보내는 줄을 따라 내려가서 다 보이게 탭·찾던 글·보기를 풂
        self.show_all();
        if self.stopped.take().is_none() {
            self.uploaded = 0;
        }
        self.outcome = None;
        self.sending = plan.entries().first().map(|entry| entry.chart);
        self.phase = Phase::Uploading { done: 0, total: plan.entries().len() };
        Ok(plan)
    }

    fn set_result(&mut self, chart: Chart, result: RowState) {
        if let Some(Row::Score { state, .. }) = self.rows.iter_mut().find(|r| r.chart() == chart) {
            *state = result;
        }
    }

    pub(crate) fn sent(&mut self, done: usize, total: usize, progress: Progress) {
        self.phase = Phase::Uploading { done, total };
        self.sending = progress.next;
        self.uploaded += usize::from(progress.skipped.is_none());
        let result = match progress.skipped {
            None => RowState::Registered,
            Some(code) => RowState::Failed(refusal(code).into()),
        };
        self.set_result(progress.chart, result);
    }

    pub(crate) fn stop_upload(&mut self, reason: String) {
        self.sending = None;
        self.stopped = Some(reason);
        self.phase = Phase::Confirm;
    }

    pub(crate) fn finish_upload(&mut self, report: &upload::Report) {
        let current = self.sending.take();
        if let Some(problem) = &report.stopped {
            let message = reason(problem);
            if let Some(chart) = current.filter(|_| *problem != Problem::Cancelled) {
                self.set_result(chart, RowState::Failed(message.clone()));
            }
            self.stop_upload(message);
        } else {
            // 멈췄다 이어 올렸으면 앞서 거절된 줄도 남아 있음
            let skipped = self.rows.iter().filter(|r| matches!(r, Row::Score { state: RowState::Failed(_), .. })).count();
            let uploaded = self.uploaded;
            // 뺐던 줄이 남았으면 다시 읽지 않고 이어서 고를 수 있게 목록을 열어 둠
            if self.left() > 0 {
                self.outcome = Some((uploaded, skipped));
                self.phase = Phase::Confirm;
            } else {
                self.phase = Phase::Done { uploaded, skipped };
            }
        }
    }
}

/// 서버가 안 받은 이유, 다시 보내도 같은 답이 옴
pub(crate) fn refusal(code: u16) -> &'static str {
    match code {
        201 => "V-Archive에 아직 없는 곡",
        202 => "같은 제목의 곡 구분 불가",
        211 => "없는 패턴",
        _ => "등록 실패",
    }
}

pub(crate) fn reason(problem: &Problem) -> String {
    match problem {
        Problem::AccountMismatch => "연결한 계정과 기록의 회원번호가 달라요".into(),
        Problem::Account(why) => (*why).into(),
        Problem::MissingMode(_) | Problem::Refresh => "기록을 불러오지 못했어요".into(),
        Problem::MissingSong(_) => "곡 목록에서 곡을 찾지 못했어요".into(),
        Problem::Cancelled => "남은 기록은 다시 올릴 수 있어요".into(),
        Problem::Response(status) => format!("서버 응답을 확인해 주세요 ({status})"),
        Problem::Network(_) => crate::http::CHECK_INTERNET.into(),
    }
}

// ---------------------------------------------------------------- 그리기

/// 움직임 값, 기조를 바꿀 땐 여기만 고침
mod motion {
    use crate::anim::{Ease, Spring};
    use crate::popup::{QUICK_SECS, SEL_SPRING};

    /// 읽기와 등록 중 목표가 계속 멀어져도 되튀지 않게 임계 감쇠
    pub const SCROLL: (f32, f32) = (121.0, 22.0);
    /// 새 줄·상세 판·머리 줄 버튼·게임 글자 줄이 또렷해지는 시간과 곡선
    pub const FADE_IN: (f32, Ease) = (QUICK_SECS, Ease::OUT);
    /// 강조 칸과 상세 판이 다른 줄로 옮겨 감
    pub const FOLLOW: Spring = SEL_SPRING;
    /// 상세 판이 나타날 때 시작 배율, 목록과 닿는 쪽이 제자리인 채로 커짐
    pub const DETAIL_FROM: f32 = 0.94;
    /// 사라질 땐 이 시간에 이 배율로 줄며 흐려짐
    pub const DETAIL_OUT: (f32, f32) = (0.12, 0.99);
    /// 등록 빛 마지막 바퀴는 이 위상부터 끝까지 옅어짐
    pub const SWEEP_FADE: f32 = 0.7;
}

const PREVIEW_ROWS: usize = 3;
/// 가운데 창이 기록하는 판 차례: 바, 줄 목록 판, 상세 판
const DETAIL_PLATE: usize = 2;
/// 세 줄 판은 지나간 줄이 있으면 맨 윗줄이 절반쯤 흐려져 줄이 흘러가는 창처럼 보임
const PREVIEW_FADE: f32 = 28.0;
const CONFIRM_ROWS: usize = 7;
const TABS: [&str; 5] = ["전체", "4B", "5B", "6B", "8B"];
/// 바 오른쪽 보기 전환: 전체, 신규 기록만, 오른 기록만
const VIEWS: [&str; 3] = ["전체", "신규", "갱신"];
pub(crate) const SELECT_ALL: &str = "전체 선택";
pub(crate) const EXCLUDE_ALL: &str = "전체 해제";
/// 상세 판 표: 라벨 열 32에 칸 96 x 4, 칸 높이·모서리·사이는 키워드 칩과 같음
const LABEL_W: f32 = 32.0;
const CELL_W: f32 = 96.0;
/// 표는 첫 줄 띠 아래 8부터, 머리 행 16과 칸 사이 8
const GRID_TOP: f32 = lay::PAD * 2.0 + lay::ROW_H;
const HEAD_ROW_H: f32 = 16.0;
const HEAD_GAP: f32 = 8.0;
/// 칸 안 배지, 칸 오른쪽·위·아래 6
const CELL_BADGE: f32 = 16.0;
const DETAIL_W: f32 = lay::INSET * 2.0 + LABEL_W + (CELL_W + lay::CHIP_GAP) * 4.0;
const DETAIL_H: f32 = GRID_TOP + HEAD_ROW_H + HEAD_GAP + lay::CHIP_H * 4.0 + lay::CHIP_GAP * 3.0 + lay::INSET;
/// 값을 고치는 동안 표 아래에 한 줄 더 붙는 게임 글자 줄, 표의 다섯째 줄 자리
const INK_ROW: usize = 4;
const EMPTY_TEXT: &str = "아직 기록 없음";
/// 보기마다 줄이 없을 때 목록 자리 문구
const VIEW_EMPTY: [&str; 3] = [EMPTY_TEXT, "신규 기록 없음", "오른 기록 없음"];
/// 등록 중 검색바·탭·버튼을 묶음째 흐리는 값, 안내 글이 고를 수 없는 글자만큼은 보임 (0.55 x 0.6 = 0.33)
const UPLOADING_A: f32 = 0.6;
pub(crate) const SEARCH_HINT: &str = "곡 제목으로 찾기";
/// 보기 전환 자리의 연결 버튼, 토큰이 없을 때와 있어도 못 쓸 때, 두 글의 폭이 같음
const CONNECT: [&str; 2] = ["토큰 연결", "연결 확인"];
const CONNECT_W: f32 = 72.0;

/// 줄과 상세 판에 쓸 곡 정보, 곡 데이터에 있는 만큼
#[derive(Clone, Default)]
struct SongInfo {
    title: String,
    composer: String,
    levels: [[Option<u8>; 4]; 4],
    floors: [[Option<f32>; 4]; 4],
}

type Names = HashMap<SongId, SongInfo>;

/// 곡 줄 밑에 이룬 것 한 줄, 아랫줄 다음 줄처럼 이어짐
const FEAT_H: f32 = 20.0;

/// 줄 높이가 `row_h`일 때 이룬 것 한 줄, 정수 px이 아니면 그 아래 줄들의 재킷이 반 px에 걸침
fn feat_h(row_h: f32) -> f32 {
    (FEAT_H * row_h / lay::ROW_H).round()
}

/// 줄 하나에 그릴 것, 모델에서 빠진 줄도 접히는 동안 마지막 모습 그대로
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct RowLook {
    pub song: SongId,
    /// 곡 화면을 열 채보, 곡 데이터에 없는 곡도 목록에는 남음
    pub open: Option<Chart>,
    title: String,
    pub sub: String,
    /// `sub` 끝에서 제목 색으로 그릴 바이트, 새 레이트
    lit: usize,
    /// 제목 앞에 작게 쓸 버튼 모드
    mode: Mode,
    /// 레이트 뒤에 이름을 쓰고 빛 띠가 지나가는 하드·맥스 기록
    pub judge: Option<Glow>,
    /// 난이도 앞에 작게 쓸 서열표 층수, 없는 채보는 빈 글
    floor: String,
    chart: String,
    gain: String,
    /// 이전 레이트와 새 레이트에 붙는 배지
    marks: [Option<Badge>; 2],
    dim: bool,
    /// 등록으로 이룬 것, 곡 밑에 한 줄씩이고 승급은 위에 한 줄
    pub feats: Feats,
}

impl RowLook {
    /// 승급한 티어의 그림
    pub fn art(&self) -> Option<usize> {
        tier::art(&self.feats.promotion.as_ref()?[1].name)
    }

    /// 승급 줄 높이 (줄 높이가 1)
    fn above(&self) -> f32 {
        self.feats.promotion.is_some() as u8 as f32
    }

    /// 이룬 것까지 다 편 높이 (`row_h`가 1)
    fn height(&self, row_h: f32) -> f32 {
        1.0 + self.above() + self.feats.lines.len() as f32 * feat_h(row_h) / row_h
    }

    fn new(row: &Row, names: &Names) -> Self {
        let Chart { song, mode, diff } = row.chart();
        let (title, level, floor) = names.get(&song).map_or_else(Default::default, |s| {
            let (m, d) = (mode.index(), diff.index());
            (s.title.clone(), s.levels[m][d], s.floors[m][d])
        });
        Self::of(row, title, level, floor)
    }

    pub fn of(row: &Row, title: String, level: Option<u8>, floor: Option<f32>) -> Self {
        let sub = row.rate_text();
        let lit = match row {
            Row::Score { .. } => sub.rsplit(upload::RATE_ARROW).next().map_or(0, str::len),
            Row::Review(_) => 0,
        };
        Self {
            lit,
            marks: row.marks(),
            dim: matches!(row, Row::Review(_) | Row::Score { state: RowState::Excluded, .. }),
            ..Self::plain(row.chart(), (title, sub), level, floor, row.gain())
        }
    }

    /// 하루 동안 `before`에서 `after`가 된 채보, 레이트가 안 올랐거나 전 기록을 모르면 새 레이트만
    pub fn rise(chart: Chart, title: String, level: Option<u8>, floor: Option<f32>, before: Option<&Record>, after: &Record) -> Self {
        let (new, before) = (after.rate_text(), before.filter(|old| old.rate() < after.rate()));
        let lit = new.len();
        let sub = before.map_or(new.clone(), |old| format!("{}{}{new}", old.rate_text(), upload::RATE_ARROW));
        let mut look = Self::plain(chart, (title, sub), level, floor.filter(|_| before.is_none()), String::new());
        if let Some(old) = before {
            let gain = format!("+{:.2}%", f32::from(after.rate() - old.rate()) / 100.0);
            look.gain = std::mem::replace(&mut look.chart, gain);
        }
        Self { lit, marks: [before.and_then(Record::badge), after.badge()], ..look }
    }

    /// 배지와 이룬 것이 없는 줄, `sub`는 제목 아래, `floor`는 난이도 앞, `end`는 난이도 아래
    pub fn plain(chart: Chart, (title, sub): (String, String), level: Option<u8>, floor: Option<f32>, end: String) -> Self {
        Self {
            song: chart.song,
            open: None,
            title,
            sub,
            lit: 0,
            mode: chart.mode,
            judge: None,
            floor: floor.map_or_else(String::new, |f| format!("{f:.1}층 · ")),
            chart: crate::catalog::chart_text(None, chart.diff, level),
            gain: end,
            marks: [None; 2],
            dim: false,
            feats: Feats::default(),
        }
    }
}

pub(crate) struct Item {
    /// 최근 등록의 줄 번호나 플레이 시각, 성과 등록 창은 채보로 가려서 안 씀
    pub id: usize,
    /// 최근 등록에서 고름
    pub picked: bool,
    row: Row,
    pub look: RowLook,
    /// 가운데 끼는 줄만 틈을 벌림
    grow: Spring,
    /// 등록하고 조금 뒤에 온 이룬 것을 편 정도
    open: Spring,
    fade: Tween,
    /// 0 올림 .. 1 뺌
    dim: Tween,
    /// 목록에서 빠지는 중
    fold: Option<RowFold>,
    /// 서버 결과는 왔지만 빛이 아직 안 지나가 예전 모습으로 그리는 줄의 새 모습
    next: Option<RowLook>,
}

impl Item {
    fn new(row: &Row, names: &Names, enter: bool) -> Self {
        Self::of(0, row.clone(), RowLook::new(row, names), enter)
    }

    fn of(id: usize, row: Row, look: RowLook, enter: bool) -> Self {
        let open = Spring::new(1.0, popup::PANEL_SPRING.0, popup::PANEL_SPRING.1);
        let mut grow = open;
        let mut fade = Tween::new(1.0);
        if enter {
            grow.snap(0.0);
            grow.target = 1.0;
            fade.snap(0.0);
            fade.go(1.0, motion::FADE_IN.0, motion::FADE_IN.1);
        }
        let dim = Tween::new(look.dim as u8 as f32);
        Self { id, picked: false, row, look, grow, open, fade, dim, fold: None, next: None }
    }

    fn reveal(&mut self) {
        if let Some(look) = self.next.take() {
            self.look = look;
        }
    }

    /// `enter`면 새로 생긴 이룬 것을 펴며 보임
    fn relook(&mut self, look: RowLook, enter: bool) {
        if enter && self.look.feats.is_empty() && !look.feats.is_empty() {
            self.open.value = 0.0;
        }
        self.look = look;
    }

    pub fn chart(&self) -> Chart {
        self.row.chart()
    }

    /// 접히며 빠지는 줄이 아님
    pub fn live(&self) -> bool {
        self.fold.is_none()
    }

    fn moving(&self) -> bool {
        !self.grow.settled_to(1e-3) || !self.open.settled_to(1e-3) || !self.fade.done() || !self.dim.done() || self.fold.is_some()
    }

    /// 이룬 것을 편 만큼까지
    fn opened(&self, row_h: f32) -> f32 {
        1.0 + (self.look.height(row_h) - 1.0) * self.open.value.max(0.0)
    }

    fn unfolded(&self, row_h: f32) -> f32 {
        self.grow.value.max(0.0) * self.opened(row_h)
    }

    fn height(&self, row_h: f32) -> f32 {
        self.unfolded(row_h) * self.fold.map_or(1.0, RowFold::height)
    }

    /// 들어오며 또렷해지고 빠지며 흐려짐, 뺀 줄은 고를 수 없는 줄 글자만큼
    pub fn alpha(&self) -> f32 {
        let dim = 1.0 - (1.0 - DISABLED.a) * self.dim.value();
        self.fade.value() * self.fold.map_or(1.0, |f| f.alpha) * dim
    }

    pub fn feats_alpha(&self) -> f32 {
        self.alpha() * self.open.value.clamp(0.0, 1.0)
    }
}

pub(crate) struct Band {
    pub index: usize,
    /// 곡 줄 위쪽
    pub y: f32,
    pub top: f32,
    pub bottom: f32,
    /// 아직 덜 폄
    cut: bool,
}

impl Band {
    /// 접히거나 벌어지는 중이 아님
    pub fn whole(&self) -> bool {
        !self.cut
    }

    /// 들어오고 빠지는 줄은 벌어진 틈까지만 보이게 잘라서 그림, `span`은 자를 가로 범위
    pub fn clipped(&self, dc: &ID2D1DeviceContext, span: (f32, f32), draw: impl FnOnce() -> WinResult<()>) -> WinResult<()> {
        if self.cut {
            unsafe { dc.PushAxisAlignedClip(&rect(span.0, self.top, span.1, self.bottom), D2D1_ANTIALIAS_MODE_ALIASED) };
        }
        let drawn = draw();
        if self.cut {
            unsafe { dc.PopAxisAlignedClip() };
        }
        drawn
    }
}

pub(crate) struct List {
    pub items: Vec<Item>,
    /// 줄이 모두 제 높이에 멈추면 스크롤 중에도 지나간 줄을 매 프레임 훑지 않음
    moving_rows: bool,
    /// 이룬 것이 붙어 높이가 다른 줄이 있음
    uneven: bool,
    reading: bool,
    /// 실제 줄에서 강조까지의 거리, 스크롤이 밀어낸 거리는 빼고 따라감
    hl: Option<Spring>,
    /// 마우스가 올라간 줄은 스크롤 중에도 같은 칸을 따라감
    hovered: Option<Chart>,
    /// 목표만 줄 위쪽 (`stops`), 막대를 끄는 동안엔 목표도 줄 중간
    pub scroll: Scroll,
}

impl List {
    pub fn new() -> Self {
        Self {
            items: Vec::new(),
            moving_rows: false,
            uneven: false,
            reading: false,
            hl: None,
            hovered: None,
            scroll: Scroll::new(),
        }
    }

    /// 목록을 통째로 바꿈, 막대를 잡고 있었으면 놓을 때까지 손에 남음
    pub fn renew(&mut self) {
        self.scroll = std::mem::replace(self, Self::new()).scroll;
        self.scroll.reset();
    }

    /// 읽을 때는 제 높이로 붙이고 확인 중에만 가운데 틈을 벌림
    /// 빠지는 줄은 옛 자리에 두고 남은 줄은 모델 차례대로, `hold`면 등록 결과는 빛이 지나갈 때까지 예전 모습
    fn sync(&mut self, model: &Model, names: &Names, enter: bool, row_h: f32, page: usize, hold: bool) {
        let reading = model.phase == Phase::Reading;
        if reading && model.position.is_some() {
            // 처음부터 다시 훑을 때 지난 목록을 거꾸로 스크롤하지 않음
            if !self.items.is_empty() {
                self.renew();
            }
            return;
        }
        // 읽는 동안 보이던 줄이 그대로면 새로 붙은 줄만 더함, 곡마다 목록 전체를 다시 짝지으면 줄이 늘수록 느려짐
        // 기록을 다시 받아 앞줄이 달라졌으면 아래에서 보던 곡 자리를 찾아 맞춤
        let shown = model.shown_rows();
        if reading && self.reading && enter
            && self.items.len() <= shown.len() && self.items.iter().zip(shown).all(|(it, row)| it.row == *row)
        {
            self.items.extend(shown[self.items.len()..].iter().map(|row| Item::new(row, names, false)));
            self.follow_reading(row_h, page, false);
            return;
        }
        let mut snap_end = !enter || !self.reading;
        self.reading = reading;
        let prev_hl = self.hl_top(row_h);
        let first = (self.scroll.target / row_h).round() as usize;
        let anchor = if first > 0 && model.phase == Phase::Confirm && model.sending.is_none() {
            self.items.iter().filter(|it| it.fold.is_none()).nth(first).map(|it| it.row.chart())
        } else {
            None
        };
        let rows: Vec<_> = shown.iter().filter(|r| model.in_tab(r)).collect();
        let present: BTreeSet<Chart> = rows.iter().map(|r| r.chart()).collect();
        // 새 사본에서 화면 위쪽 줄이 빠지거나 생겨도 보이던 첫 곡의 자리는 유지
        if reading && !self.items.is_empty() {
            let top = self.scroll.value / row_h;
            let mut visible = self.items.iter().enumerate().take(top.ceil() as usize + page).skip(top as usize);
            if let Some((i, it)) = visible.find(|(_, it)| present.contains(&it.row.chart())) {
                if rows.get(i).map(|r| r.chart()) != Some(it.row.chart()) {
                    let new = rows.iter().position(|r| r.chart() == it.row.chart()).unwrap();
                    self.scroll.value = (self.scroll.value + (new as f32 - i as f32) * row_h).max(0.0);
                }
            } else {
                snap_end = true;
            }
        }
        for it in &mut self.items {
            if !hold {
                it.reveal();
            }
            if it.fold.is_none() && !present.contains(&it.row.chart()) {
                it.fold = Some(RowFold::new());
            }
        }
        if !enter || reading {
            self.items.retain(|it| it.fold.is_none());
        }
        let mut old: Vec<Option<Item>> = std::mem::take(&mut self.items).into_iter().map(Some).collect();
        let live: BTreeMap<Chart, usize> =
            old.iter().enumerate().filter_map(|(i, it)| it.as_ref().filter(|it| it.fold.is_none()).map(|it| (it.row.chart(), i))).collect();
        let mut i = 0;
        for &row in &rows {
            let kept = live.get(&row.chart()).and_then(|&k| {
                while i < k {
                    if old[i].as_ref().is_some_and(|it| it.fold.is_some()) {
                        self.items.extend(old[i].take());
                    }
                    i += 1;
                }
                old[k].take()
            });
            self.items.push(match kept {
                Some(it) if it.row == *row => it,
                Some(mut it) => {
                    let look = RowLook::new(row, names);
                    if it.look.dim != look.dim {
                        it.dim.go(look.dim as u8 as f32, popup::QUICK_SECS, popup::QUICK_EASE);
                    }
                    let result = matches!(row, Row::Score { state: RowState::Registered | RowState::Failed(_), .. });
                    if hold && result {
                        it.next = Some(look);
                    } else {
                        it.look = look;
                        it.next = None;
                    }
                    it.row = row.clone();
                    it
                }
                None => Item::new(row, names, enter && !reading),
            });
        }
        self.items.extend(old.into_iter().flatten().filter(|it| it.fold.is_some()));
        self.moving_rows = self.items.iter().any(Item::moving);

        if self.hovered != model.hover {
            self.hovered = model.hover;
            self.hl = self.hover_top(row_h).map(|y| {
                let mut s = self.hl.unwrap_or(motion::FOLLOW);
                s.value = prev_hl.map_or(0.0, |old| old - y);
                s
            });
        }

        if model.busy() {
            self.scroll.wheel = 0;
        }
        if reading {
            self.follow_reading(row_h, page, snap_end);
            return;
        }
        let end = self.scroll_max(row_h, page);
        if let Some(chart) = model.sending {
            if let Some(i) = model.rows.iter().position(|row| row.chart() == chart) {
                // 보내는 줄 밑에 세 줄을 남김
                let target = i.saturating_sub(page.saturating_sub(4)) as f32 * row_h;
                self.scroll.tune(motion::SCROLL);
                self.scroll.target = target.min(end);
            }
        } else if let Some(i) = anchor.and_then(|c| rows.iter().position(|r| r.chart() == c)) {
            // 보이는 자리 위에서 열린 틈만큼 같은 스프링으로 밀어 줌
            if i != first {
                self.scroll.tune(popup::PANEL_SPRING);
                self.scroll.target = i as f32 * row_h;
            }
        }
        self.fit(end);
    }

    /// 줄이 빠져 끝이 당겨지면 접히는 줄과 같은 빠르기로 올라감, 다르면 그 아래 줄이 밀렸다가 돌아옴
    pub fn fit(&mut self, end: f32) {
        if self.scroll.target > end {
            self.scroll.tune(popup::PANEL_SPRING);
            self.scroll.target = end;
        }
    }

    /// 최근 것이 맨 위에 붙고 남는 줄끼리는 차례가 안 바뀌는 목록 (최근 등록)
    /// `enter`면 위에 붙는 줄은 읽을 때처럼 목록을 밀며 들어오고, 끼거나 빠지는 줄은 확인할 때처럼 움직임
    pub fn merge(&mut self, rows: Vec<(usize, Row, RowLook)>, enter: bool, row_h: f32) {
        let old = std::mem::take(&mut self.items);
        let mut rows = rows.into_iter();
        let fresh = rows.as_slice().iter().take_while(|(id, ..)| old.iter().all(|it| it.id != *id)).count();
        // 막대를 잡고 있으면 자리를 막대가 정해서 못 밀고 틈을 벌림
        let held = self.scroll.held();
        let pushed = rows.as_slice()[..fresh].iter().map(|(.., look)| look.height(row_h)).sum::<f32>() * row_h;
        self.items.extend(rows.by_ref().take(fresh).map(|(id, row, look)| Item::of(id, row, look, enter && held)));
        // 내려 둔 자리 위에서 끼고 빠진 만큼 같은 스프링으로 밀어 줘서 보던 줄이 그대로 있음
        let (top, mut bottom) = (self.scroll.target, 0.0);
        for mut it in old {
            let at = rows.as_slice().iter().position(|(id, ..)| it.fold.is_none() && *id == it.id);
            let (start, h) = (bottom, it.look.height(row_h) * row_h);
            if it.fold.is_none() {
                bottom += h;
            }
            let over = bottom <= top + 0.5;
            let Some(at) = at else {
                // 반쯤 올라간 줄은 올라간 만큼만, 남는 줄이 그 자리로 옴
                if it.fold.is_none() {
                    self.scroll.target -= (top - start).clamp(0.0, h);
                }
                it.fold = it.fold.or(enter.then(RowFold::new));
                self.items.extend(it.fold.is_some().then_some(it));
                continue;
            };
            for (id, row, look) in rows.by_ref().take(at) {
                if top > 0.0 && start <= top + 0.5 {
                    self.scroll.target += look.height(row_h) * row_h;
                }
                self.items.push(Item::of(id, row, look, enter));
            }
            if let Some((_, _, look)) = rows.next() {
                if over {
                    self.scroll.target += look.height(row_h) * row_h - h;
                }
                it.relook(look, enter);
            }
            self.items.push(it);
        }
        self.items.extend(rows.map(|(id, row, look)| Item::of(id, row, look, enter)));
        if held {
            self.scroll.target = top;
        }
        // 자리가 그대로면 굴리던 느낌도 그대로 둠
        if self.scroll.target != top {
            self.scroll.tune(popup::PANEL_SPRING);
        }
        let pushed = if held { 0.0 } else { pushed };
        if top > 0.0 {
            self.scroll.value += pushed;
            self.scroll.target += pushed;
        } else if enter && pushed > 0.0 {
            self.tune_push();
            self.scroll.value += pushed;
        }
        self.scroll.target = self.scroll.target.round();
        self.uneven = self.items.iter().any(|it| it.look.height(row_h) > 1.0);
        self.moving_rows = self.items.iter().any(Item::moving);
    }

    /// 끝에 줄이 붙어 목록이 밀리기 직전에 부름, 앞 줄이 멎었으면 휠처럼, 계속 밀리면 등록처럼 따라감
    /// 다시 보낸 줄이 위로 옮겨 가면 접히는 줄과 같은 빠르기라야 그 아래 줄이 가만히 있음
    fn tune_push(&mut self) {
        let spring = if self.items.iter().any(|it| !it.live()) {
            popup::PANEL_SPRING
        } else if self.scroll.settled() {
            popup::SCROLL_SPRING
        } else {
            motion::SCROLL
        };
        self.scroll.tune(spring);
    }

    fn follow_reading(&mut self, row_h: f32, page: usize, snap_end: bool) {
        // 읽는 중에는 접히는 줄이 없어서 전체 줄 수가 곧 높이
        let end = self.items.len().saturating_sub(page) as f32 * row_h;
        if self.scroll.target != end {
            self.tune_push();
        }
        if snap_end {
            // 이어 읽기나 새 사본에서 보이던 줄이 하나도 안 남으면 앞줄을 훑지 않음
            self.scroll.snap(end);
        } else {
            self.scroll.target = end;
        }
    }

    fn step_rows(&mut self, dt: f32) {
        for it in &mut self.items {
            for part in [&mut it.grow, &mut it.open] {
                if !part.settled_to(1e-3) {
                    part.step(dt);
                    if part.settled_to(1e-3) {
                        part.snap(1.0);
                    }
                }
            }
            if let Some(fold) = &mut it.fold {
                fold.step(dt);
            }
        }
        self.items.retain(|it| !it.fold.is_some_and(RowFold::done));
        self.moving_rows = self.items.iter().any(Item::moving);
    }

    pub fn step(&mut self, dt: f32) {
        if self.moving_rows {
            self.step_rows(dt);
        }
        if let Some(hl) = &mut self.hl {
            hl.run(dt);
        }
        self.scroll.step(dt);
    }

    pub fn moving(&self) -> bool {
        self.moving_rows || self.hl.is_some_and(|s| !s.settled()) || self.scroll.moving()
    }

    /// 남는 줄 수
    pub fn rows(&self) -> usize {
        if self.moving_rows { self.items.iter().filter(|it| it.fold.is_none()).count() } else { self.items.len() }
    }

    /// 그리는 자리와 가려지지 않은 범위, 마우스 판정도 같은 띠를 씀
    fn bands(&self, top: f32, row_h: f32) -> impl Iterator<Item = Band> + '_ {
        self.bands_from(top, row_h, 0)
    }

    /// 높이가 다 같으면 `first`째 줄로 바로 건너뜀, 접히거나 늘어나거나 높은 줄이 있으면 처음부터 더함
    fn bands_from(&self, top: f32, row_h: f32, first: usize) -> impl Iterator<Item = Band> + '_ {
        let skip = if self.moving_rows || self.uneven { 0 } else { first };
        let mut y = top + skip as f32 * row_h;
        // 같이 접히는 줄들의 접힌 정도와 남은 높이
        let mut block: Option<(f32, f32)> = None;
        self.items.iter().enumerate().skip(skip).map(move |(index, it)| {
            let mut h = row_h * it.unfolded(row_h);
            let fold = it.fold.map(RowFold::height);
            if block.map(|(f, _)| f) != fold {
                block = fold.map(|f| (f, f * row_h * self.folding(index, f, row_h)));
            }
            if let Some((_, left)) = &mut block {
                h = h.min(*left);
                *left -= h;
            }
            let above = it.look.above() * it.open.value.max(0.0);
            let line = y + ((it.grow.value - 1.0) * it.opened(row_h) + above) * row_h;
            let band = Band { index, y: line, top: y, bottom: y + h, cut: h < it.look.height(row_h) * row_h - 0.01 };
            y += h;
            band
        })
    }

    /// 같이 지운 이웃 줄은 한 덩어리로 아래쪽부터 접음, 줄마다 접으면 줄 수만큼 글자가 눌려 겹쳐 보임
    /// `index`부터 `fold`만큼 접힌 줄들의 접기 전 높이
    fn folding(&self, index: usize, fold: f32, row_h: f32) -> f32 {
        self.items[index..].iter().take_while(|it| it.fold.is_some_and(|f| f.height() == fold)).map(|it| it.unfolded(row_h)).sum()
    }

    /// 그릴 줄: `area` (위, 아래) 안에 조금이라도 보이는 줄, `top`은 맨 위로 올렸을 때 첫 줄 자리
    /// 글이 정수 픽셀에 붙어서, 줄째 맞춰야 재킷과 강조가 글과 따로 안 떨림
    pub fn shown(&self, top: f32, row_h: f32, area: (f32, f32)) -> impl Iterator<Item = Band> + '_ {
        let scroll = self.scroll.value;
        self.bands_from(top - scroll, row_h, (scroll / row_h) as usize)
            .take_while(move |b| b.top < area.1)
            .filter(move |b| b.bottom > b.top && b.bottom > area.0)
            .map(|b| Band { y: b.y.round(), top: b.top.round(), bottom: b.bottom.round(), ..b })
    }

    /// 첫 줄이 `top`에 있을 때 `y`에 있는 줄, 접히는 줄은 빼고
    pub fn at(&self, top: f32, row_h: f32, y: f32) -> Option<usize> {
        self.bands(top, row_h).find(|b| self.items[b.index].live() && y >= b.top && y < b.bottom).map(|b| b.index)
    }

    /// 접히고 벌어지던 줄까지 다 멈췄을 때 `y`에 오는 줄, 목록 밖이면 끝 줄
    pub fn nearest(&self, top: f32, row_h: f32, y: f32) -> Option<usize> {
        let mut live = (0..self.items.len()).filter(|&i| self.items[i].live());
        let mut bottom = top;
        live.clone().find(|&i| {
            bottom += self.items[i].look.height(row_h) * row_h;
            y < bottom
        }).or_else(|| live.next_back())
    }

    /// 휠이 멈추는 자리: 남는 줄마다 위쪽, 승급 줄이 붙었으면 그 밑 곡 줄에서도
    fn stops(&self, row_h: f32) -> impl DoubleEndedIterator<Item = f32> + '_ {
        let mut y = 0.0;
        let tops: Vec<_> = self.items.iter().filter(|it| it.live()).flat_map(|it| {
            let (top, above) = (y, it.look.above() * row_h);
            y += it.look.height(row_h) * row_h;
            [Some(top), (above > 0.0).then_some(top + above)]
        }).flatten().collect();
        tops.into_iter()
    }

    /// 줄 높이가 `was`에서 `now`로 바뀌어도 서 있던 줄 그대로
    /// 이룬 것 한 줄이 반올림돼서 비율로만 옮기면 1 px쯤 어긋남
    /// `page`는 한 번에 보이는 줄 수, 맨 아래는 줄 중간일 수 있어 따로 봄
    pub fn rescale(&mut self, was: f32, now: f32, page: usize) {
        let at = self.scroll.target;
        let stop = self.stops(was).position(|s| (s - at).abs() < 0.5).and_then(|i| self.stops(now).nth(i));
        let end = self.scroll_max(now, page);
        let bottom = at > 0.0 && at >= self.scroll_max(was, page) - 0.5;
        self.scroll.snap(if bottom { end } else { stop.unwrap_or(at / was * now).round().min(end) });
    }

    /// `from`에서 `steps`칸 굴린 자리 (위가 음수), 맨 아래는 칸 중간일 수 있어 반 줄이 안 되는 칸은 건너뜀
    fn turned(&self, from: f32, steps: i32, row_h: f32) -> f32 {
        let half = row_h / 2.0;
        (0..steps.abs()).fold(from, |at, _| {
            if steps < 0 { self.stops(row_h).rfind(|&s| s <= at - half).unwrap_or(0.0) } else { self.stops(row_h).find(|&s| s >= at + half).unwrap_or(f32::MAX) }
        })
    }

    /// 잡은 막대를 놓으면 가까운 줄까지
    pub fn release(&mut self, row_h: f32) -> bool {
        let at = self.scroll.value;
        // 딱 가운데면 내려간 쪽
        let near = self.stops(row_h).rev().min_by(|a, b| (a - at).abs().total_cmp(&(b - at).abs()));
        self.scroll.release_to(near.unwrap_or(0.0), self.settled(row_h))
    }

    fn hover_top(&self, row_h: f32) -> Option<f32> {
        let chart = self.hovered?;
        self.bands(0.0, row_h).find_map(|b| {
            let it = &self.items[b.index];
            (it.row.chart() == chart && it.fold.is_none()).then_some(b.y)
        })
    }

    fn hl_top(&self, row_h: f32) -> Option<f32> {
        Some(self.hover_top(row_h)? + self.hl?.value)
    }

    fn wheel(&mut self, model: &Model, delta: i32, row_h: f32, page: usize) -> bool {
        !model.busy() && self.wheel_by(delta, row_h, self.scroll_max(row_h, page))
    }

    /// 막대 자리 `y`를 누름, 막대를 잡았으면 참이고 빈 곳이면 한 화면 넘김
    pub fn press(&mut self, y: f32, row_h: f32, page: usize) -> bool {
        let pages = self.scroll.press(y);
        let (at, view) = (self.scroll.target, page as f32 * row_h + 0.5);
        let to = match pages {
            0 => Some(at),
            -1 => self.stops(row_h).find(|&s| s >= at - view),
            _ => self.stops(row_h).rfind(|&s| s <= at + view),
        };
        self.scroll.go(to.unwrap_or(at), self.scroll_max(row_h, page));
        pages == 0
    }

    /// 휠 한 칸에 한 줄, 정밀 휠은 모아서, `end`까지, 목록이 움직이면 참
    pub fn wheel_by(&mut self, delta: i32, row_h: f32, end: f32) -> bool {
        let (steps, was) = (self.scroll.steps(delta), self.scroll.target);
        self.scroll.go(self.turned(was, steps, row_h), end);
        self.scroll.target != was
    }

    /// 구르던 목록을 `y`에 보이는 줄에서 세움, 굴러가 버리면 조금만 끌어도 옆줄까지 골라짐
    pub fn stop(&mut self, (top, y): (f32, f32), row_h: f32, end: f32) {
        if self.scroll.settled() && !self.moving_rows {
            return;
        }
        let Some(i) = self.at(top - self.scroll.value, row_h, y) else { return };
        let above: f32 = self.items[..i].iter().filter(|it| it.live()).map(|it| it.look.height(row_h) * row_h).sum();
        // 그 줄이 `y`에 걸치는 가장 덜 올린 자리와 가장 많이 올린 자리
        let first = above - (y - top);
        let last = first + self.items[i].look.height(row_h) * row_h;
        // 승급 줄이 붙은 기록은 설 자리가 둘이라 가까운 쪽
        let far = |s: f32| (s - self.scroll.value).abs();
        let stop = self.stops(row_h).filter(|&s| s >= first && s < last).min_by(|a, b| far(*a).total_cmp(&far(*b)));
        // 남은 빠르기로 누른 줄이 지나갔다 돌아옴
        self.scroll.velocity = 0.0;
        self.scroll.go(stop.unwrap_or_else(|| self.scroll.value.clamp(first, last - 1.0)), end);
    }

    /// 한 번에 `page`줄이 보일 때 가장 많이 올린 자리
    pub fn scroll_max(&self, row_h: f32, page: usize) -> f32 {
        (self.full(row_h) - page as f32 * row_h).max(0.0).round()
    }

    /// 다 멈췄을 때 전체 높이
    fn settled(&self, row_h: f32) -> f32 {
        self.items.iter().filter(|it| it.live()).map(|it| it.look.height(row_h)).sum::<f32>() * row_h
    }

    /// 막대를 잡고 있으면 자리가 높이를 바로 따라가서, 벌어지고 접히는 대로 셈
    pub fn full(&self, row_h: f32) -> f32 {
        if self.scroll.held() { self.items.iter().map(|it| it.height(row_h)).sum::<f32>() * row_h } else { self.settled(row_h) }
    }
}

/// 상세 판: 마우스가 올라간 줄의 곡 표, 사라지는 동안엔 마지막 곡 그대로
/// 값을 고치는 동안 그 칸의 게임 글자가 있으면 표 아래에 한 줄이 붙고 판이 그만큼 늘어남
struct Detail {
    /// 칸, 표, 제목, 작곡가
    shown: Option<(Chart, Table, String, String)>,
    drawn_song: Option<SongId>,
    alpha: Tween,
    scale: Tween,
    /// 판 위쪽 (창 px), 강조 칸이 없어진 뒤엔 마지막 자리
    top: f32,
    /// 판 높이 (창 px)
    h: Spring,
    /// 게임 글자 (가져온 차례, 그림), 줄이 접히는 동안엔 마지막 그림 그대로
    ink: Option<(u32, CellInk)>,
    /// 게임 글자를 가져온 고치는 칸, 칸이 바뀔 때만 다시 풂
    ink_for: Option<Chart>,
    ink_alpha: Tween,
}

impl Detail {
    fn new(s: f32) -> Self {
        Self {
            shown: None,
            drawn_song: None,
            alpha: Tween::new(0.0),
            scale: Tween::new(motion::DETAIL_FROM),
            top: 0.0,
            h: Spring::new(detail_h(s, false), popup::PANEL_SPRING.0, popup::PANEL_SPRING.1),
            ink: None,
            ink_for: None,
            ink_alpha: Tween::new(0.0),
        }
    }

    fn sync(&mut self, model: &Model, names: &Names, s: f32) {
        match model.detail() {
            Some((chart, table)) => {
                if self.alpha.target() < 1.0 {
                    if self.alpha.value() <= 0.0 {
                        self.scale.snap(motion::DETAIL_FROM);
                    }
                    let (secs, ease) = motion::FADE_IN;
                    self.alpha.go(1.0, secs, ease);
                    self.scale.go(1.0, secs, ease);
                }
                let SongInfo { title, composer, .. } = names.get(&chart.song).cloned().unwrap_or_default();
                self.shown = Some((chart, *table, title, composer));
            }
            None if self.alpha.target() > 0.0 => {
                let (secs, to) = motion::DETAIL_OUT;
                self.alpha.go(0.0, secs, Ease::OUT);
                self.scale.go(to, secs, Ease::OUT);
            }
            None => {}
        }
        let editing = model.editing.as_ref().map(|e| e.chart);
        if editing != self.ink_for {
            self.ink_for = editing;
            let ink = editing.and_then(|chart| model.ink(chart));
            let (secs, ease) = motion::FADE_IN;
            self.ink_alpha.go(ink.is_some() as u8 as f32, secs, ease);
            self.h.target = detail_h(s, ink.is_some());
            // 다른 칸으로 옮겨도 줄이 있으면 그림만 바로 바뀜
            if let Some(ink) = ink {
                let next = self.ink.as_ref().map_or(0, |(n, _)| n + 1);
                self.ink = Some((next, ink));
            }
        }
    }

    fn plate(&self, r: D2D_RECT_F, radius: f32) -> Plate {
        let (k, cy) = (self.scale.value(), (r.top + r.bottom) / 2.0);
        let xf = Matrix3x2 { M11: k, M12: 0.0, M21: 0.0, M22: k, M31: r.left * (1.0 - k), M32: cy * (1.0 - k) };
        Plate { rect: r, radius, xf, alpha: self.alpha.value(), sheet: true }
    }

    fn cell_at(&self, plate: &Plate, s: f32, at: (f32, f32), editing: Option<Chart>, badges: bool) -> Option<Command> {
        let (shown, table, ..) = self.shown.as_ref()?;
        // 다음 프레임을 기다리는 사이에 다른 곡으로 호버가 옮겨 갔을 수 있음
        if self.drawn_song != Some(shown.song) {
            return None;
        }
        // 다음 프레임까지 배율이 달라져도 마지막으로 그린 판 기준
        let xf = plate.xf;
        let at = ((at.0 - xf.M31) / xf.M11, (at.1 - xf.M32) / xf.M22);
        let spot = (s * CELL_BADGE).round() + (s * (lay::CHIP_H - CELL_BADGE) / 2.0).round();
        for mode in Mode::ALL {
            for diff in Diff::ALL {
                let c = cell_rect(plate.rect, s, mode.index(), diff.index());
                if inside(&c, at) {
                    let chart = Chart { song: shown.song, mode, diff };
                    let max = cell_badge(table[mode.index()][diff.index()]) == Some(Badge::MaxCombo);
                    let toggle = badges && (max || editing == Some(chart)) && at.0 >= c.right - spot;
                    return Some(if toggle { Command::ToggleMax(chart) } else { Command::Edit(chart) });
                }
            }
        }
        None
    }

    fn moving(&self) -> bool {
        !self.alpha.done() || !self.scale.done() || !self.ink_alpha.done() || !self.h.settled_to(popup::PANEL_REST)
    }
}

/// 상세 판 높이, 게임 글자 줄이 있으면 표 다섯째 줄 자리만큼 더
fn detail_h(s: f32, ink: bool) -> f32 {
    (DETAIL_H * s).round() + if ink { ink_row(s) } else { 0.0 }
}

/// 게임 글자 줄 하나 (칸 높이와 칸 사이), 가운데 창은 아래에 이만큼 더 잡아 둠
fn ink_row(s: f32) -> f32 {
    let px = |v: f32| (v * s).round();
    px(lay::CHIP_H) + px(lay::CHIP_GAP)
}

/// 다시 읽기·전체 해제·등록 버튼은 함께 나타나고, 등록 개수가 바뀌면 등록 버튼 폭만 따라감
struct HeadButton {
    cmd: Option<Command>,
    label: String,
    w: Spring,
    bulk_w: f32,
    /// 전체 선택 (참)·해제 버튼, 할 게 없으면 None
    bulk: Option<bool>,
    /// 전체 선택·해제와 등록 버튼, 누를 수 있으면 1
    on: [Tween; 2],
    alpha: Tween,
}

impl HeadButton {
    fn new() -> Self {
        Self { cmd: None, bulk: None, bulk_w: 0.0, label: String::new(), w: Spring::new(0.0, popup::PANEL_SPRING.0, popup::PANEL_SPRING.1), on: [Tween::new(1.0), Tween::new(1.0)], alpha: Tween::new(0.0) }
    }

    fn sync(&mut self, model: &Model, header: &Header, snap: bool, measure: impl Fn(&str) -> f32) {
        let visible = model.can_rescan();
        if visible {
            self.bulk = model.bulk_select();
            if self.bulk_w == 0.0 {
                self.bulk_w = measure(SELECT_ALL).max(measure(EXCLUDE_ALL));
            }
            self.cmd = header.primary;
            self.label = match self.cmd {
                Some(Command::Refresh) => Command::Refresh.label().to_owned(),
                _ => format!("{}개 등록", model.selected_count()),
            };
            let w = measure(&self.label);
            if snap || self.alpha.target() == 0.0 && self.alpha.value() <= 0.0 {
                self.w.snap(w);
            }
            self.w.target = w;
        }
        let target = if visible { 1.0 } else if matches!(model.phase, Phase::Uploading { .. }) { UPLOADING_A } else { 0.0 };
        if visible {
            // 등록이 끝나 묶음이 밝아지는 동안엔 꺼지는 버튼도 같이 이어 감, 바로 끄면 한순간 더 어두워졌다 밝아짐
            let fading = !snap && self.alpha.value() > 0.0 && (self.alpha.target() != target || !self.alpha.done());
            let usable = [self.bulk.is_some() && model.can_select(), self.cmd.is_some()];
            for (on, usable) in self.on.iter_mut().zip(usable) {
                if fading {
                    on.go(usable as u8 as f32, motion::FADE_IN.0, motion::FADE_IN.1);
                } else {
                    on.snap(usable as u8 as f32);
                }
            }
        }
        if snap {
            self.alpha.snap(target);
        } else {
            self.alpha.go(target, motion::FADE_IN.0, motion::FADE_IN.1);
        }
    }

    fn step(&mut self, dt: f32) {
        self.w.run(dt);
    }

    fn moving(&self) -> bool {
        !self.alpha.done() || !self.w.settled() || self.on.iter().any(|t| !t.done())
    }
}

/// 그래픽 장치에 딸린 것, 장치를 잃거나 배율이 바뀌면 다 버리고 새로 만듦
struct Res {
    gfx: Gfx,
    fonts: Fonts,
    plate_fx: gfx::PlateFx,
    row_badges: Option<Badges>,
    cell_badges: Option<Badges>,
    jackets: HashMap<SongId, Option<ID2D1Bitmap1>>,
    /// 보이는 줄만, 등록 결과가 드러나거나 곡이 바뀌면 새로 그림
    rows: BTreeMap<usize, (RowLook, ID2D1Bitmap1)>,
    /// 등록 빛과 만든 판 크기 (px), 처음 켤 때 만들고 판 크기가 바뀌면 새로
    sweep: Option<(Beam, (f32, f32))>,
    card_beams: Option<popup::BarBeams>,
    /// 등록 중인 머리 줄 제목을 지나가는 빛 띠, 못 만들면 앱이 그림
    shine: Option<Shine>,
    /// 상세 판 게임 글자 그림 (가져온 차례, 점수·레이트·콤보), 내용 없는 조각은 None
    ink: Option<(u32, [Option<ID2D1Bitmap1>; 3])>,
    size: (i32, i32),
    scale: f32,
}

impl Res {
    fn new(hwnd: HWND, size: (i32, i32), scale: f32) -> WinResult<Self> {
        let fps = gfx::TOAST_MAX_FPS;
        // 빛 띠를 비출 제목은 가운데 창에만 있지만 창 종류가 바뀌어도 이어 쓰려고 늘 둠 (`Res::resize`)
        let height = ((MARGIN + lay::BAR_H + lay::GAP + lay::EXCLUDE_TOP) * scale).ceil() as u32;
        let gfx = Gfx::new(hwnd, size.0 as u32, size.1 as u32, fps, Some((height, sys::glass_supported())))?;
        let shine = gfx.scene().and_then(|sc| {
            let width = ((lay::W + 2.0 * MARGIN) * scale).ceil();
            Shine::new(sc, (width, height as f32)).inspect_err(|e| eprintln!("side shine: {e:?}")).ok()
        });
        let fonts = Fonts::new(&gfx, scale)?;
        let plate_fx = gfx::PlateFx::new(&gfx, scale)?;
        let row_badges = popup::badge_bitmaps(&gfx, lay::RATE_BADGE, scale);
        let cell_badges = popup::badge_bitmaps(&gfx, CELL_BADGE, scale);
        // 30 ms쯤 걸려서 가운데 창이 뜰 때 만들면 끊김, 창을 처음 준비할 때 같이 만듦
        let card_beams = gfx.scene().and_then(|sc| popup::BarBeams::new(sc, scale).inspect_err(|e| eprintln!("beams: {e:?}")).ok());
        Ok(Self { gfx, fonts, plate_fx, row_badges, cell_badges, jackets: HashMap::new(), rows: BTreeMap::new(), sweep: None, card_beams, shine, ink: None, size, scale })
    }

    /// 카드·작은 판·가운데 창 사이를 넘어갈 때, 새로 만들면 80 ms쯤 멈춰서 사라지던 알림까지 끊겨 보임
    fn resize(&mut self, size: (i32, i32)) -> WinResult<()> {
        self.gfx.resize(size.0 as u32, size.1 as u32)?;
        self.size = size;
        // 줄 폭이 창 종류마다 다름
        self.rows.clear();
        Ok(())
    }

    fn paint(&self) -> Paint<'_> {
        Paint { g: &self.gfx, f: &self.fonts, s: self.scale }
    }

    fn jacket(&self, song: SongId) -> Option<&ID2D1Bitmap1> {
        self.jackets.get(&song).and_then(Option::as_ref)
    }

    fn pictures(&self, look: &RowLook) -> Pictures<'_> {
        (self.jacket(look.song), self.row_badges.as_ref())
    }
}

/// 그릴 글, 모델이 바뀔 때 맞춰 둠 (움직이는 프레임은 모델 없이 그림)
#[derive(Default)]
struct Texts {
    title: String,
    note: String,
    /// 고리가 다 차면 바꿀 제목과 안내, 먼저 바꾸면 덜 찬 고리 옆에 완료라고 뜸
    late: Option<(String, String)>,
    nickname: String,
    link: link::Look,
    /// 카드 버튼
    button: Option<Command>,
    /// 보이는 줄이 없을 때 목록 자리 문구
    empty: &'static str,
}

/// 등록 빛 한 차례: 켠 때, 지난 프레임의 바퀴 수 (소수), 다 보여서 옅어지며 끝낼 바퀴
struct Sweep {
    at: Instant,
    seen: f32,
    last: Option<f32>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Kind {
    /// 검색창 자리의 바와 시작 카드
    Card,
    Preview,
    /// 검색창 자리의 곡 찾기 바와 그 아래 확인 판, 판 오른쪽에 상세 판
    Panel,
}

pub(crate) struct Window {
    pub hwnd: HWND,
    pub model: Model,
    pub enough: bool,
    res: Option<Res>,
    scale: f32,
    size: (i32, i32),
    kind: Kind,
    page: usize,
    /// 창이 보임, 나가는 중에도 참
    shown: bool,
    closing: bool,
    /// 등록 중에 다른 프로그램으로 가서 숨어 있음
    pub away: bool,
    /// 지금 카드에 가장자리 빛을 켬, 닫히는 동안에도 마지막 값 그대로
    card_lit: bool,
    open: Spring,
    opened_at: Instant,
    close: Tween,
    /// 바 아래 판 (작은 판이면 판 하나) 높이 px, 줄 수를 따라 늘고 줆
    card_h: Spring,
    /// 알림이 아래쪽에 떠서 읽는 중인 줄은 그 위에 붙음
    low: bool,
    /// 바 아래 판이 보이는 정도, 검색창 시트처럼 창과 같이 한 번에 뜨며 나타남
    card_shown: Tween,
    list: List,
    tabs: popup::SegThumb,
    contents: popup::Crossfade,
    detail: Detail,
    head: BadgeMotion,
    tab_alpha: Tween,
    button: HeadButton,
    texts: Texts,
    /// 머리 줄과 안내 카드의 제목·설명, 숫자는 굴리고 글은 바꾸고 읽거나 받는 동안 제목에 빛 띠
    head_live: std::cell::RefCell<[LiveText; 3]>,
    card_live: std::cell::RefCell<[LiveText; 2]>,
    /// 연결 시트의 설명
    link_live: std::cell::RefCell<[LiveText; 2]>,
    /// 그린 프레임 번호, 글줄이 바로 앞 프레임에도 보였는지 앎 (`LiveText::show`)
    frame_no: u64,
    /// 열 때 만듦, 창이 떠 있는 동안엔 곡 목록 교체를 미룸
    names: Names,
    jacket_dir: PathBuf,
    glass: bool,
    /// 마우스가 올라간 버튼
    lit: Option<Command>,
    mouse: Option<(f32, f32)>,
    tracking: bool,
    /// 모델과 상관없이 다시 그릴 것 (버튼 호버, 휠)
    dirty: bool,
    moving: bool,
    last: Instant,
    /// 마지막으로 그린 판과 내용, 나가는 동안 그대로 씀
    drawn: Vec<(Plate, ID2D1Image)>,
    sweep: Option<Sweep>,
    /// 고치는 칸과 캐럿 깜빡임을 다시 시작한 때
    editing: Option<Chart>,
    caret_t0: Instant,
    /// 바 입력 칸에 글을 칠 수 있었음, 못 쓰게 되는 순간 조합 중이던 글자를 버림
    typing: bool,
    /// 바 입력 칸 글을 가로로 민 거리, 그릴 때 정함
    text_scroll: std::cell::Cell<f32>,
    /// 목록을 만든 검색어, 바뀌면 목록을 새로 만듦
    searched: String,
    /// 가운데 창 머리 줄에 마지막으로 보인 배지, 다시 열 때 이미 본 결과면 움직임 없이
    head_seen: toast::Badge,
    /// 작은 판 아래 흐림이 들어오는 줄을 따라 넓어진 정도 0 .. 1
    entering: Spring,
    /// 목록을 만든 보기, 바뀌면 목록을 새로 만듦
    viewed: usize,
    /// 바 오른쪽 톱니 버튼, 누를 때의 보기는 설정이 열림
    beads: popup::Beads<1, bool>,
    /// 커서가 버튼을 드러내는 영역에 있음
    in_zone: bool,
    /// 바 입력 칸을 누른 채 끄는 중 (선택)
    dragging: bool,
    /// 판에 V-Archive 연결 시트가 열림, 계정 파일이 없으면 늘 열려 있음
    settings: bool,
    /// 목록과 설정 시트를 겹쳐 바꿈
    sheet_swap: popup::Crossfade,
    /// 합성기가 비추는 제목은 시트 그림에 없어서 설정이 열리고 닫힐 때 따로 섞음
    title_alpha: Tween,
    link_focus: Option<link::Button>,
}

impl Window {
    pub fn new(wndproc: WNDPROC) -> WinResult<Self> {
        let style = WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOREDIRECTIONBITMAP;
        let hwnd = sys::create_popup(w!("DmPickerMusic"), CS_DBLCLKS, TITLE, style, wndproc)?;
        Ok(Self::from_handle(hwnd))
    }

    fn from_handle(hwnd: HWND) -> Self {
        Self {
            hwnd,
            model: Model::default(),
            enough: false,
            res: None,
            scale: 1.0,
            size: (0, 0),
            kind: Kind::Card,
            page: 1,
            shown: false,
            closing: false,
            away: false,
            card_lit: false,
            open: Spring::new(0.0, OPEN.0, OPEN.1),
            opened_at: Instant::now(),
            close: Tween::new(0.0),
            card_h: Spring::new(0.0, popup::PANEL_SPRING.0, popup::PANEL_SPRING.1),
            low: false,
            card_shown: Tween::new(0.0),
            list: List::new(),
            tabs: popup::SegThumb::new(),
            contents: popup::Crossfade::new(),
            detail: Detail::new(1.0),
            head: BadgeMotion::new(),
            tab_alpha: Tween::new(1.0),
            button: HeadButton::new(),
            texts: Texts::default(),
            head_live: std::cell::RefCell::new([LiveText::new(SWAP_LIT), LiveText::new(SWAP_LIT), LiveText::new(SWAP)]),
            card_live: std::cell::RefCell::new([LiveText::new(SWAP), LiveText::new(SWAP)]),
            link_live: std::cell::RefCell::new([LiveText::new(SWAP), LiveText::new(SWAP)]),
            frame_no: 0,
            names: Names::new(),
            jacket_dir: PathBuf::new(),
            glass: false,
            lit: None,
            mouse: None,
            tracking: false,
            dirty: false,
            moving: false,
            last: Instant::now(),
            drawn: Vec::new(),
            sweep: None,
            editing: None,
            caret_t0: Instant::now(),
            typing: false,
            text_scroll: std::cell::Cell::new(0.0),
            searched: String::new(),
            head_seen: toast::Badge::None,
            entering: Spring::new(0.0, popup::SCROLL_SPRING.0, popup::SCROLL_SPRING.1),
            viewed: 0,
            beads: popup::Beads::new(),
            in_zone: false,
            dragging: false,
            settings: false,
            sheet_swap: popup::Crossfade::new(),
            title_alpha: Tween::new(1.0),
            link_focus: None,
        }
    }

    pub fn card(&mut self, popup: &Popup) {
        self.reset_card(popup);
        self.show(popup);
    }

    fn reset_card(&mut self, popup: &Popup) {
        self.model.card(popup.account_no, self.enough, &popup.records);
    }

    pub(crate) fn account_changed(&mut self, popup: &Popup) {
        self.account_chosen(popup, self.model.phase == Phase::Card(Card::Account));
    }

    /// 첫 화면에서 연결이 끝나면 읽기 카드로, 톱니로 연 시트는 그대로
    pub(crate) fn account_chosen(&mut self, popup: &Popup, first: bool) {
        if self.model.browsing() {
            self.model.records_arrived(&popup.records);
        } else {
            self.reset_card(popup);
        }
        if first && self.settings && self.model.phase != Phase::Card(Card::Account) {
            self.toggle_settings(popup);
        }
        // 조회 응답으로 다른 창의 포커스를 가져오면 안 됨
        self.render(popup);
    }

    pub fn show(&mut self, popup: &Popup) {
        let opening = !self.shown;
        self.render(popup);
        if self.model.phase == Phase::Reading {
            return;
        }
        if self.res.is_none() {
            // 안 보이는 창이 포커스와 Enter를 가져가지 않게, 읽은 결과는 남아서 다시 열면 됨
            // 등록은 뒤에서 이어지고 있어서 모델까지 닫으면 끝나기 전에 다른 등록이 시작될 수 있음
            if matches!(self.model.phase, Phase::Uploading { .. }) {
                self.away = true;
            } else {
                self.model.close();
            }
            self.hide();
            return;
        }
        unsafe {
            if opening {
                let _ = ShowWindow(self.hwnd, SW_SHOW);
            }
            let _ = SetForegroundWindow(self.hwnd);
            let _ = SetFocus(Some(self.hwnd));
        }
    }

    /// 다 사라진 카드 빛의 움직임을 멈춤 (주기 타이머에서 부름)
    pub fn settle(&self) {
        if let Some(b) = self.res.as_ref().and_then(|r| r.card_beams.as_ref()) {
            b.settle();
        }
    }

    fn hide(&mut self) {
        self.shown = false;
        self.closing = false;
        self.drawn.clear();
        self.tracking = false;
        self.lit = None;
        self.mouse = None;
        self.stop_sweep();
        if let Some(b) = self.res.as_ref().and_then(|r| r.card_beams.as_ref()) {
            b.stop();
        }
        if let Some(shine) = self.res.as_ref().and_then(|r| r.shine.as_ref()) {
            let _ = shine.stop();
        }
        self.editing = None;
        self.typing = false;
        unsafe {
            let _ = KillTimer(Some(self.hwnd), popup::TIMER_CARET);
            let _ = KillTimer(Some(self.hwnd), popup::TIMER_SEARCH);
            let _ = ShowWindow(self.hwnd, SW_HIDE);
        }
    }

    pub fn leave(&mut self) {
        if !self.shown || self.closing {
            return;
        }
        self.closing = true;
        self.beads.release();
        self.end_drag();
        // 조합 중이던 글자는 숨겨질 때까지 그려 둔 그대로
        if self.typing {
            popup::notify_composition(self.hwnd, CPS_CANCEL);
        }
        if self.kind == Kind::Preview {
            self.open.tune(toast::CLOSE);
            self.open.target = 0.0;
        } else {
            self.close.go(1.0, popup::CLOSE_SECS, Ease::DECEL);
        }
    }

    /// 닫히는 중이면 바로 숨김, 그사이 다시 단축키로 화면을 읽을 때 섞이지 않게 (검색창 `hide_now`와 같음)
    pub fn hide_now(&mut self) -> bool {
        if !self.shown {
            return false;
        }
        self.hide();
        true
    }

    /// 곡 데이터를 바꿀 때, 같은 곡의 재킷이 달라졌을 수 있음
    pub fn forget_jackets(&mut self) {
        if let Some(res) = &mut self.res {
            res.jackets.clear();
            res.rows.clear();
        }
    }

    /// 등록 중에 게임이 키를 받으면 곡을 시작할 수 있고, 그러면 플레이 위에 창이 남음
    /// 그래서 게임이 앞이면 창이 앞을 되찾고 다른 프로그램이 앞이면 숨음 (주기 타이머에서 부름)
    pub fn hold_front(&mut self, popup: &Popup) {
        if !matches!(self.model.phase, Phase::Uploading { .. }) || self.focused() {
            return;
        }
        let front = unsafe { GetForegroundWindow() };
        if game_front() {
            self.away = false;
            sys::allow_front();
            self.show(popup);
        } else if !self.away && !front.0.is_null() && !sys::is_capture_tool(front) {
            self.away = true;
            self.leave();
        }
    }

    /// 창이 포커스를 가짐, 등록 중 다른 프로그램에 가 있을 수 있어서 끝난 뒤 이걸로 정함
    pub fn focused(&self) -> bool {
        unsafe { GetForegroundWindow() == self.hwnd }
    }

    /// 모델은 바로 닫고 창은 마지막 그림 그대로 나감
    pub fn close(&mut self) {
        self.away = false;
        self.model.close();
        self.leave();
    }

    pub fn header(&self, popup: &Popup) -> Header {
        self.model.header(&popup.hotkey.label())
    }

    pub fn render(&mut self, popup: &Popup) {
        let header = self.header(popup);
        self.draw(popup, &header);
    }

    /// 모델이 닫혔으면 나가는 움직임만 이어서 그림 (`frame`)
    fn draw(&mut self, popup: &Popup, header: &Header) {
        if !self.model.visible() || self.away {
            return;
        }
        let kind = match self.model.phase {
            Phase::Card(_) => Kind::Card,
            Phase::Reading => {
                if self.closing {
                    return;
                }
                if self.model.position.is_some() || !self.model.shown_rows().iter().any(Row::selected) {
                    self.leave();
                    return;
                }
                Kind::Preview
            }
            _ => Kind::Panel,
        };
        // 연결 시트에서 계정을 바꿔 읽은 목록이 없어져도 시트는 그대로 떠 있음
        // 창을 새로 열면 여는 움직임이 다시 돌고, 보이는 창은 크기만 바꿔도 버퍼가 비어서 한 번 깜빡임
        let linking = self.settings && self.shown && !self.closing;
        if self.shown && !self.closing && self.kind == Kind::Panel && kind == Kind::Card {
            self.kind = kind;
            self.reset_contents(0.0);
        }
        let opening = !self.shown || self.closing || self.kind != kind;
        if opening {
            self.open_look(kind, popup);
            self.settings = linking;
            self.title_alpha.snap(!linking as u8 as f32);
        }
        if self.model.phase == Phase::Card(Card::Account) && !self.settings {
            self.toggle_settings(popup);
        }
        self.sync(popup, header, opening);
        if !opening {
            return self.repaint();
        }
        self.paint();
        if kind == Kind::Preview {
            unsafe { let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE); }
        }
    }

    /// 움직이는 중이면 다음 프레임에 같이 그림, 바로 그리면 한 화면 사이에 두 번 내보내 한 프레임을 더 기다림
    fn repaint(&mut self) {
        if self.moving {
            self.dirty = true;
        } else {
            self.paint();
        }
    }

    pub(crate) fn finish_read(&mut self) {
        self.model.feed.finish();
    }

    /// 다 읽고 남은 줄을 보이는 중에 단축키, 닫기로 받아 결과만 남김
    pub(crate) fn finish_pending(&mut self) {
        if self.model.feed.finishing {
            self.keep_results();
        }
    }

    /// 다 읽은 결과는 남기고 창 없이 닫음, 다음에 열면 확인 창
    fn keep_results(&mut self) {
        self.model.phase = Phase::Confirm;
        self.close();
    }

    fn confirm(&mut self, popup: &Popup, cache: &Cache) {
        self.model.feed = Feed::default();
        self.model.phase = Phase::Confirm;
        self.model.records_arrived(cache);
        self.show(popup);
    }

    /// 움직이는 동안 메시지 루프가 프레임마다 부름, 빛만 도는 동안엔 줄 모습이 바뀔 때만 그림
    /// `notice`는 알림이 자동으로 숨는 시간을 재는 기준 (`Toast::since`), 다 읽은 알림과 같이 나감
    pub fn frame(&mut self, popup: &Popup, cache: &Cache, notice: Option<Instant>) {
        let feed = &mut self.model.feed;
        // 첫 읽기는 고리가 덜 찬 채 끝나서 다 찬 뒤 체크로 바뀌기 시작한 때부터 잼
        let shown = notice.is_some_and(|at| at.elapsed().as_secs_f32() * 1000.0 >= toast::MORPH_MS);
        if feed.ready() && shown {
            // 완료 알림 사이에 다른 앱으로 갔으면 창을 띄워 포커스를 뺏지 않음
            if !self.shown && game_front() {
                self.confirm(popup, cache);
                return;
            }
            if !self.shown {
                self.keep_results();
                return;
            }
            self.leave();
        } else if !self.closing && feed.advance(Instant::now()) {
            self.render(popup);
            if !self.dirty {
                return;
            }
        }
        let paint = self.shown && (self.sweep_step() || self.dirty || self.motion_left() || self.unsettled());
        if paint {
            self.paint();
            // 시작 카드가 닫히는 동안 이어 읽을 줄이 먼저 도착할 수 있음
            if !self.shown && self.model.phase == Phase::Reading && !self.model.feed.ready() {
                self.render(popup);
            }
        }
    }

    pub fn animating(&self) -> bool {
        self.shown && (self.dirty || self.sweep.is_some() || self.motion_left() || self.unsettled())
            || !self.model.feed.starts.is_empty() || self.model.feed.finishing
    }

    /// 움직임이 프레임 사이에 끝남, 멈춘 모습을 한 장 더 그려야 함
    fn unsettled(&self) -> bool {
        self.moving && self.res.is_some()
    }

    /// 캐럿 깜빡임 타이머
    pub fn blink(&mut self) {
        self.dirty = true;
        self.paint();
    }

    fn px(&self, v: f32) -> f32 {
        (v * self.scale).round()
    }

    /// 목록과 상세 판을 처음 모습으로, `first`는 맨 위에 보일 줄
    fn reset_contents(&mut self, first: f32) {
        // 같은 창에서 계정만 바꿔도 이전 목록의 등록 빛은 남기지 않음
        self.stop_sweep();
        self.list.renew();
        self.list.scroll.snap(first.round() * self.px(lay::ROW_H));
        self.tabs.snap(self.model.tab as f32);
        self.contents.reset();
        self.detail = Detail::new(self.scale);
        self.head = BadgeMotion::new();
        // 등록 중엔 글과 폭을 새로 못 받음, 다른 창에 갔다 오면 하던 것 그대로 씀
        if !matches!(self.model.phase, Phase::Uploading { .. }) {
            self.button = HeadButton::new();
        }
        self.searched.clone_from(&self.model.search.searched);
        self.viewed = self.model.view;
        self.text_scroll.set(0.0);
        self.entering.snap(0.0);
    }

    fn open_look(&mut self, kind: Kind, popup: &Popup) {
        let (anchor, scale) = toast::anchor();
        // 확인 창은 상세 판 오른쪽 칸까지 고칠 수 있게 작업 영역에 맞춰 줄임, 검색창 배율 규칙은 그대로
        let area = sys::monitor_work_area(sys::monitor_for_rect(&anchor));
        let scale = if kind == Kind::Panel { panel_scale(scale, area) } else { scale };
        let info = |s: &Song| SongInfo { title: s.name.clone(), composer: s.composer.clone(), levels: s.levels, floors: s.floors };
        self.names = popup.songs().iter().map(|s| (s.id, info(s))).collect();
        // 다시 열면 보던 자리 그대로, 탭·찾던 글·보기가 처음으로 돌아가서 걸러 보던 목록이었으면 자리가 안 맞음
        let same = self.searched.is_empty() && self.tabs.target() == self.model.tab as f32 && self.viewed == self.model.view;
        let kept = kind == Kind::Panel && self.kind == kind && same;
        let first = if kept { self.list.scroll.target / self.px(lay::ROW_H) } else { 0.0 };
        self.scale = scale;
        self.kind = kind;
        self.page = if kind == Kind::Preview { PREVIEW_ROWS } else { CONFIRM_ROWS };
        let center = (anchor.left + anchor.right) / 2;
        let top = popup::window_top(&anchor, scale);
        let margin = self.px(MARGIN);
        let (x, y, w, h) = match kind {
            // 설정 시트도 카드 자리에서 열려서 둘 중 높은 쪽
            Kind::Card => {
                let w = self.px(lay::W + MARGIN * 2.0) as i32;
                (center - w / 2, top, w, self.px(2.0 * MARGIN + lay::BAR_H + lay::GAP + lay::CARD_H.max(link::HEIGHT)) as i32)
            }
            Kind::Preview => {
                let w = ((toast::W + 2.0 * MARGIN) * scale) as i32;
                let h = (margin * 2.0 + self.panel_height(self.page)) as i32;
                self.low = popup.low_toast;
                let notice = toast::window_top(&anchor, scale, self.low);
                // 판이 알림 캡슐에서 `GAP`만큼 떨어짐
                let y = if self.low {
                    notice - self.px(lay::GAP) as i32 + (margin * 2.0) as i32 - h
                } else {
                    notice + self.px(toast::H + lay::GAP) as i32
                };
                (center - w / 2, y, w, h)
            }
            Kind::Panel => {
                // 상세 판이 작업 영역 밖으로 나갈 때만 작업 영역 안에 들 만큼 왼쪽으로 당김
                // 아래는 게임 글자 줄 하나를 더 잡아 둠, 맨 아래 줄을 고칠 때도 늘어나는 줄이 아래로 붙음 (`detail_top`)
                let main = (self.px(lay::W) + margin * 2.0) as i32;
                let w = main + (self.px(lay::GAP) + self.px(DETAIL_W)) as i32;
                let h = (self.px(MARGIN + lay::BAR_H + lay::GAP) + self.panel_height(self.page) + ink_row(scale) + margin) as i32;
                let x = (center - main / 2).min(area.right - w + margin as i32).max(area.left - margin as i32);
                let y = top.min(area.bottom - h + margin as i32).max(area.top - margin as i32);
                (x, y, w, h)
            }
        };
        self.size = (w, h);
        unsafe {
            let _ = SetWindowPos(self.hwnd, Some(HWND_TOPMOST), x, y, w, h, SWP_NOACTIVATE);
        }
        if self.res.as_mut().is_some_and(|r| {
            r.scale != scale || r.gfx.lost() || r.size != self.size && r.resize(self.size).inspect_err(|e| eprintln!("side resize: {e:?}")).is_err()
        }) {
            self.res = None;
        }
        self.ensure_res();
        if let Some(r) = &self.res {
            r.gfx.retune(self.hwnd);
        }
        self.glass = popup.glass && sys::glass_supported() && sys::glass_paused().is_none();
        self.open = Spring::new(0.0, OPEN.0, OPEN.1);
        self.open.target = 1.0;
        self.open.velocity = OPEN_KICK;
        self.close.snap(0.0);
        if let Some(res) = self.res.as_mut() {
            // 새 상세 판은 게임 글자 차례를 0부터 다시 셈
            res.ink = None;
            if let Some(b) = &res.card_beams {
                // 작은 판은 다른 자리에 떠서 바에 남은 빛이 따라갈 판이 없음
                if kind == Kind::Preview { b.stop() } else { b.play() }
            }
        }
        if kind != Kind::Preview {
            // 검색창의 안내 카드·시트처럼 바 아래 판은 창과 같이 한 번에 뜸
            self.card_shown.snap(0.0);
            self.card_shown.go(1.0, popup::SHEET_IN_SECS, Ease::DECEL);
        }
        self.opened_at = Instant::now();
        self.reset_contents(first);
        self.beads.reset();
        self.in_zone = false;
        self.dragging = false;
        self.settings = false;
        self.sheet_swap.reset();
        self.link_focus = None;
        self.lit = None;
        self.closing = false;
        self.shown = true;
        self.drawn.clear();
        self.last = Instant::now();
    }

    fn ensure_res(&mut self) {
        if self.res.is_none() && self.size.0 > 0 {
            // 버튼 경로와 번지던 글은 그 장치에서 만든 것만 씀
            self.beads.drop_path();
            let live = self.head_live.get_mut().iter_mut().chain(self.card_live.get_mut()).chain(self.link_live.get_mut());
            live.for_each(LiveText::unbind);
            self.res = Res::new(self.hwnd, self.size, self.scale).inspect_err(|e| eprintln!("side gfx: {e:?}")).ok();
        }
    }

    /// 읽기 미리보기에는 머리글과 설정이 없어 계정 파일도 확인할 필요가 없음
    fn sync_texts(&mut self, popup: &Popup, header: &Header) {
        // 기록을 다 받았을 때는 버튼이 바로 켜져서 글도 바로 바꿈
        let held = self.head.filling() || self.texts.late.is_some() && !self.title_alpha.done();
        let wait = self.kind == Kind::Panel && self.model.outcome().is_some() && held;
        let t = &mut self.texts;
        if wait && t.title != header.title {
            t.late = Some((header.title.clone(), header.note.clone()));
        } else {
            t.late = None;
            t.title.clone_from(&header.title);
            t.note.clone_from(&header.note);
        }
        popup.member_label().clone_into(&mut t.nickname);
        let link = link::Look::new(popup);
        if self.settings && t.link.linked != link.linked {
            // 연결 뒤에는 같은 자리의 버튼이 달라짐
            self.link_focus = None;
            if matches!(self.lit, Some(Command::Link(_))) {
                self.lit = None;
            }
            if self.shown && self.card_shown.value() >= 0.5 {
                self.sheet_swap.swap();
            }
        }
        t.link = link;
        t.button = header.primary;
    }

    /// 모델과 검색창 설정에서 그릴 것을 맞춤, `opening`이면 움직임 없이 그 자리에
    fn sync(&mut self, popup: &Popup, header: &Header, opening: bool) {
        self.jacket_dir = popup.jacket_dir().to_path_buf();
        if self.kind == Kind::Panel {
            let badge = head_badge(&self.model);
            // 다시 열 때만 바뀌는 움직임 없이 끝 모습, 체크는 다 읽은 알림이 이미 보여 줘서 처음에도
            let rest = opening && (badge != toast::Badge::Failed || self.head_seen == badge);
            sync_head(&mut self.head, badge, opening, rest);
            self.head_seen = badge;
        }
        if self.kind != Kind::Preview {
            self.sync_texts(popup, header);
        }
        self.sync_caret();
        if self.kind == Kind::Card {
            self.card_h.target = self.px(if self.settings { link::HEIGHT } else { lay::CARD_H });
            if opening {
                self.card_h.snap(self.card_h.target);
            }
            return;
        }
        let row_h = self.px(lay::ROW_H);
        let switching = self.tabs.target() != self.model.tab as f32;
        // 찾는 글이나 보기가 바뀌면 검색창 결과처럼 줄은 바로 바뀌고 판 높이만 따라감
        let refind = self.searched != self.model.search.searched || self.viewed != self.model.view;
        self.searched.clone_from(&self.model.search.searched);
        self.viewed = self.model.view;
        if switching {
            self.tabs.go(self.model.tab as f32);
            self.contents.swap();
        }
        if switching || refind {
            self.end_swipe();
            self.list.renew();
        }
        // 등록이 끝난 뒤 탭을 바꿔도 빛은 마지막 바퀴를 마저 돌고 옅어짐
        if self.model.phase == Phase::Confirm && self.model.outcome().is_none() {
            self.stop_sweep();
        }
        self.list.sync(&self.model, &self.names, !opening && !switching && !refind, row_h, self.page, self.sweep.is_some());
        let rows = self.list.rows().clamp(1, self.page);
        self.card_h.target = if self.settings { self.px(link::HEIGHT) } else { self.panel_height(rows) };
        if opening {
            self.card_h.snap(self.card_h.target);
            self.list.scroll.snap(self.list.scroll.target);
        }
        if self.kind == Kind::Preview {
            return;
        }
        self.texts.empty = if self.model.search.found.is_some() { NO_MATCH } else { VIEW_EMPTY[self.model.view] };
        if matches!(self.model.phase, Phase::Uploading { done, .. } if done == 0 || opening) && self.sweep.is_none() {
            self.start_sweep();
        }
        let tabs = if matches!(self.model.phase, Phase::Uploading { .. }) { UPLOADING_A } else { 1.0 };
        if opening {
            self.tab_alpha.snap(tabs);
        } else {
            self.tab_alpha.go(tabs, motion::FADE_IN.0, motion::FADE_IN.1);
        }
        // 상세 판이 다 사라지기 전에 다른 줄로 돌아오면 마지막 중심에서 이어감
        if self.detail.alpha.target() == 0.0 && self.detail.alpha.value() > 0.0 {
            if let Some(y) = self.list.hover_top(row_h) {
                let from = self.detail.top - self.detail_offset();
                if let Some(s) = &mut self.list.hl {
                    s.value = from - y;
                }
            }
        }
        self.detail.sync(&self.model, &self.names, self.scale);
        self.button.sync(&self.model, header, opening, |label| {
            self.res.as_ref().map_or(0.0, |r| {
                let p = r.paint();
                popup::head_button_width(p.measure(label, &p.f.item_bold), p.s)
            })
        });
    }

    /// 지난번 맞춘 때 바 입력 칸에 칠 수 있었음
    pub fn typing(&self) -> bool {
        self.typing
    }

    /// 바 입력 칸에 칠 수 있음, 등록 중이거나 닫히는 중이면 탭처럼 못 씀
    fn typeable(&self) -> bool {
        self.kind == Kind::Panel && self.model.browsing() && self.shown && !self.closing
    }

    /// 고치는 칸이나 바 입력 칸이 있으면 캐럿을 깜빡임, 바를 못 쓰게 되면 조합 중이던 글자를 버림
    fn sync_caret(&mut self) {
        let (editing, typing) = (self.model.editing.as_ref().map(|e| e.chart), self.typeable());
        let blinked = self.editing.is_some() || self.typing;
        if editing != self.editing {
            self.caret_t0 = Instant::now();
        }
        if self.typing && !typing {
            self.end_drag();
            popup::notify_composition(self.hwnd, CPS_CANCEL);
        }
        (self.editing, self.typing) = (editing, typing);
        let blink = editing.is_some() || typing;
        if blink != blinked {
            unsafe {
                if blink {
                    self.caret_t0 = Instant::now();
                    SetTimer(Some(self.hwnd), popup::TIMER_CARET, popup::CARET_BLINK_MS, None);
                } else {
                    let _ = KillTimer(Some(self.hwnd), popup::TIMER_CARET);
                }
            }
        }
    }

    // ------------------------------------------------ 등록 빛

    /// 빛을 처음부터 켬, 합성기가 없으면 안 켜고 결과를 바로 보임
    fn start_sweep(&mut self) {
        let mut side = self.side_rect();
        side.bottom = side.top + self.card_h.target;
        let (radius, s) = (self.px(lay::PANEL_R), self.scale);
        let Some(res) = self.res.as_mut() else { return };
        // 등록을 멈췄다가 줄 수가 바뀐 뒤 다시 올리면 판 크기가 달라서 빛 그림과 도는 거리도 새로
        let size = (side.right - side.left, side.bottom - side.top);
        if res.sweep.as_ref().is_some_and(|(_, made)| *made != size) {
            res.sweep = None;
        }
        if res.sweep.is_none() {
            res.sweep = res.gfx.scene().and_then(|sc| {
                Beam::new(sc, beam::Kind::Sweep, size.0, size.1, radius, s).inspect_err(|e| eprintln!("sweep: {e:?}")).ok().map(|b| (b, size))
            });
        }
        if let Some((b, _)) = &res.sweep {
            b.stop();
            if b.show().is_ok() {
                self.sweep = Some(Sweep { at: Instant::now(), seen: 0.0, last: None });
            }
        }
    }

    fn stop_sweep(&mut self) {
        if self.sweep.take().is_none() {
            return;
        }
        if let Some((b, _)) = self.res.as_ref().and_then(|r| r.sweep.as_ref()) {
            b.stop();
        }
        for it in &mut self.list.items {
            it.reveal();
        }
        // 장치를 잃은 프레임이 마지막이면 다시 그릴 기회가 없음
        self.dirty = true;
    }

    /// 빛 위상을 따라 줄 결과를 보이고 판을 따라 놓음, 다 보인 뒤 바퀴 끝 30 %에서 옅어지며 끝냄
    /// 줄 모습이 바뀌어 다시 그려야 하면 참
    fn sweep_step(&mut self) -> bool {
        let Some(sw) = &self.sweep else { return false };
        let t = sw.at.elapsed().as_secs_f32() / beam::SWEEP_SECS;
        let seen = sw.seen;
        let side = self.side_rect();
        let (w, h) = (side.right - side.left, side.bottom - side.top);
        let shown = self.reveal(beam::sweep_gap(t * beam::SWEEP_SECS, w, h));
        let uploading = matches!(self.model.phase, Phase::Uploading { .. });
        let done = !uploading && self.list.items.iter().all(|it| it.next.is_none());
        let Some(sw) = &mut self.sweep else { return shown };
        sw.seen = t;
        // 옅어지기 시작하는 순간에 다 보였어야 그 바퀴가 마지막, 옅어지는 중에 멈추면 밝기가 튐
        let fade_turn = (t - motion::SWEEP_FADE).floor();
        if sw.last.is_none() && done && fade_turn > (seen - motion::SWEEP_FADE).floor() {
            sw.last = Some(fade_turn);
        }
        let turn = t.floor();
        let alpha = match sw.last {
            Some(last) if turn > last => None,
            Some(last) if turn == last => Some(((1.0 - t.fract()) / (1.0 - motion::SWEEP_FADE)).clamp(0.0, 1.0)),
            _ => Some(1.0),
        };
        let beam = self.res.as_ref().and_then(|r| r.sweep.as_ref()).map(|(b, _)| b);
        if let (Some(a), Some(b)) = (alpha, beam) {
            let (xf, opacity, _) = self.window_motion();
            if let Err(e) = b.place(moved(&xf, side), a * opacity) {
                eprintln!("sweep: {e:?}");
                self.stop_sweep();
            }
        } else {
            // 옅어지는 사이에 새 등록이 시작됐으면 (벌써 끝났어도) 그 바퀴를 마친 뒤 새로 돎, 도중에 다시 켜면 밝기가 튐
            // 멈췄다 켜면 빛을 기다리던 새 결과가 한꺼번에 보여서 이어서 켬
            if !done && alpha.is_none() {
                self.start_sweep();
            }
            // 새로 못 켰으면 끝난 빛이 그대로 남아 있음
            if self.sweep.as_ref().is_some_and(|sw| sw.last.is_some()) || alpha.is_some() {
                self.stop_sweep();
            }
        }
        shown
    }

    /// 빛 틈 (판 기준 x + y가 `gap`) 안에 든 줄의 등록 결과를 보임
    /// 목록 위로 밀려 나간 줄은 빛을 못 받으니 바로, 등록이 끝난 뒤엔 아래에 숨은 줄도 바로
    fn reveal(&mut self, gap: f32) -> bool {
        if self.list.items.iter().all(|it| it.next.is_none()) {
            return false;
        }
        let side = self.side_rect();
        let (w, h, row_h) = (side.right - side.left, side.bottom - side.top, self.px(lay::ROW_H));
        let reach = beam::SWEEP_REACH * (w + h);
        let area = self.list_rect();
        let (above, below) = (area.top - side.top - row_h / 2.0, area.bottom - side.top + row_h / 2.0);
        let settled = !matches!(self.model.phase, Phase::Uploading { .. });
        let lit: Vec<usize> = self
            .list
            .bands(self.rows_top() - self.list.scroll.value, row_h)
            .filter(|b| self.list.items[b.index].next.is_some())
            .filter(|b| {
                let y = b.y + row_h / 2.0 - side.top;
                y < above || settled && y > below || (gap - reach..=gap).contains(&(w / 2.0 + y))
            })
            .map(|b| b.index)
            .collect();
        for &i in &lit {
            self.list.items[i].reveal();
        }
        !lit.is_empty()
    }

    // ------------------------------------------------ 배치 (창 px, 그리기와 마우스 판정이 같이 씀)

    fn panel_height(&self, rows: usize) -> f32 {
        let top = if self.kind == Kind::Panel { self.px(lay::EXCLUDE_TOP) } else { 0.0 };
        top + self.px(lay::PAD) * 2.0 + self.px(lay::ROW_H) * rows as f32
    }

    /// 줄 목록 판, 가운데 창은 바 아래
    /// 읽는 중엔 알림에 붙은 쪽 끝이 제자리라 알림이 아래에 있으면 위로 커짐
    fn side_rect(&self) -> D2D_RECT_F {
        let m = self.px(MARGIN);
        let (w, top) = match self.kind {
            Kind::Preview if self.low => (toast::W, self.size.1 as f32 - m - self.card_h.value),
            Kind::Preview => (toast::W, m),
            _ => (lay::W, self.card_rest().top),
        };
        rect(m, top, m + self.px(w), top + self.card_h.value)
    }

    fn list_rect(&self) -> D2D_RECT_F {
        let mut r = self.side_rect();
        if self.kind == Kind::Panel {
            r.top = popup::sheet_tabs_rect(r, self.scale).bottom;
        }
        r
    }

    /// 첫 줄 위쪽 (스크롤 전)
    fn rows_top(&self) -> f32 {
        self.list_rect().top + self.px(lay::PAD)
    }

    /// 읽거나 올리는 중엔 목록이 스스로 움직여서 막대도 없음
    fn span(&self) -> Option<Span> {
        if self.kind != Kind::Panel || self.settings || self.model.busy() {
            return None;
        }
        let (side, top, row_h) = (self.side_rect(), self.rows_top(), self.px(lay::ROW_H));
        let area = rect(side.left, top, side.right, top + row_h * self.page as f32);
        Some(Span::new(area, row_h * self.list.rows() as f32, self.scale).in_plate(side.top, side.bottom))
    }

    fn detail_rect(&self, top: f32) -> D2D_RECT_F {
        let x = self.side_rect().right + self.px(lay::GAP);
        rect(x, top, x + self.px(DETAIL_W), top + self.detail.h.value)
    }

    /// 강조 줄 가운데에 맞춘 상세 판 위쪽, 게임 글자 줄은 아래로 붙어서 표 높이로만 맞춤
    fn detail_offset(&self) -> f32 {
        self.rows_top() - self.list.scroll.value + (self.px(lay::ROW_H) / 2.0).floor() - (self.px(DETAIL_H) / 2.0).floor()
    }

    /// 창 밖으로 안 나가게, 표가 아래 끝에 닿으면 그만큼 위로 올라감
    /// 창 아래에 잡아 둔 게임 글자 줄 자리는 빼고 맞춰서 고치는 동안 붙는 줄은 늘 제자리에서 아래로 늘어남
    fn detail_top(&self, hl: f32) -> f32 {
        let e = self.px(MARGIN);
        (self.detail_offset() + hl).min(self.size.1 as f32 - e - ink_row(self.scale) - self.px(DETAIL_H)).max(e)
    }

    /// 첫 줄 띠를 그리는 자리의 판 위쪽, 판이 위로 커지는 동안 (`low`) 아이콘이 글과 따로 안 떨리게 맞춤
    fn head_top(&self) -> f32 {
        self.side_rect().top.round()
    }

    fn head_button_rect(&self) -> D2D_RECT_F {
        popup::head_button_rect(self.head_top(), self.side_rect().right - self.px(lay::PAD) * 2.0, self.button.w.value, self.scale)
    }

    fn bulk_rect(&self) -> D2D_RECT_F {
        popup::head_button_rect(self.head_top(), self.head_button_rect().left - self.px(lay::GAP), self.button.bulk_w, self.scale)
    }

    fn rescan_rect(&self) -> D2D_RECT_F {
        let b = self.bulk_rect();
        let right = b.left - self.px(lay::GAP);
        rect(right - (b.bottom - b.top), b.top, right, b.bottom)
    }

    fn bar_rest(&self) -> D2D_RECT_F {
        let m = self.px(MARGIN);
        rect(m, m, m + self.px(lay::W), m + self.px(lay::BAR_H))
    }

    /// 지금 바: 검색창처럼 톱니 버튼에 내준 만큼 줄고, 열리는 동안 가운데 기준으로 커짐
    fn bar_now(&self) -> D2D_RECT_F {
        let r = self.bar_rest();
        let w = r.right - r.left - self.beads.bar_cut(self.scale);
        let (sx, sy) = open_scale(self.open.value);
        let (cx, cy, h) = (r.left + w / 2.0, (r.top + r.bottom) / 2.0, r.bottom - r.top);
        rect(cx - w * sx / 2.0, cy - h * sy / 2.0, cx + w * sx / 2.0, cy + h * sy / 2.0)
    }

    /// 회원 확인이 필요하면 보기 전환 자리에서 바로 연결
    fn pill(&self) -> (Command, &'static str, D2D_RECT_F) {
        let slot = |w| view_slot(self.bar_now(), w, self.scale);
        if matches!(self.model.records, Records::Link(_)) {
            (Command::Connect, CONNECT[self.texts.link.linked[0] as usize], slot(CONNECT_W))
        } else {
            (Command::View, VIEWS[self.model.view], slot(lay::COND_W))
        }
    }

    fn on_pill(&self, at: (f32, f32)) -> bool {
        self.kind == Kind::Panel && inside(&self.pill().2, at)
    }

    /// 바 입력 칸을 누르는 자리: 바 안 보기 전환 왼쪽 8까지 (검색창 입력 칸과 같음)
    fn on_text(&self, at: (f32, f32)) -> bool {
        self.typing && inside(&self.bar_now(), at) && at.0 < self.pill().2.left - self.px(8.0)
    }

    /// 다 편 연결 시트 자리
    fn link_rect(&self) -> D2D_RECT_F {
        let (top, side) = (self.card_rest().top, self.side_rect());
        rect(side.left, top, side.right, top + self.px(link::HEIGHT))
    }

    fn card_rest(&self) -> D2D_RECT_F {
        let (m, top) = (self.px(MARGIN), self.px(MARGIN + lay::BAR_H + lay::GAP));
        rect(m, top, m + self.px(lay::W), top + self.px(lay::CARD_H))
    }

    /// 카드 버튼 (명령, 자리), 오른쪽 16 정렬선에 112
    fn card_button(&self) -> Option<(Command, D2D_RECT_F)> {
        let card = self.card_rest();
        self.texts.button.map(|cmd| (cmd, popup::card_button(card.right - self.px(lay::INSET), card.top, self.scale)))
    }

    // ------------------------------------------------ 그리기

    fn paint(&mut self) {
        let r = self.paint_frame();
        if let Err(e) = r {
            eprintln!("side render: {e:?}");
            if gfx::device_lost(&e) {
                self.res = None;
                self.drawn.clear();
                self.contents.reset();
                self.sheet_swap.reset();
                self.title_alpha.snap(!self.settings as u8 as f32);
                self.stop_sweep();
                self.dirty = true;
            }
        }
    }

    fn paint_frame(&mut self) -> WinResult<()> {
        let now = Instant::now();
        let dt = if self.moving { (now - self.last).as_secs_f32() } else { 1.0 / gfx::TOAST_MAX_FPS as f32 };
        self.last = now;
        self.step(dt);
        self.frame_no += 1;
        // 닫는 동안엔 마지막으로 기록한 그림을 다시 써서 글줄도 그 모습에 멈춤
        for t in self.head_live.get_mut().iter_mut().chain(self.card_live.get_mut()).chain(self.link_live.get_mut()).filter(|_| !self.closing) {
            t.step(dt);
        }
        if self.closing && self.closed() {
            self.hide();
            return Ok(());
        }
        if !self.shown {
            return Ok(());
        }
        self.ensure_res();
        let moving = self.motion_left();
        let Some(mut res) = self.res.take() else {
            // 장치를 못 만드는 동안 프레임마다 다시 만들지 않음
            self.dirty = false;
            return Ok(());
        };
        self.head_live.get_mut()[0].set_shone(res.shine.is_some());
        let r = unsafe { self.paint_with(&mut res, now) };
        self.res = Some(res);
        self.dirty = false;
        // 그리는 사이에 끝난 움직임도 한 장 더 그림
        self.moving = moving || self.motion_left();
        r
    }

    fn step(&mut self, dt: f32) {
        self.open.run(dt);
        if self.closing {
            return;
        }
        self.card_h.step(dt);
        if self.card_h.settled_to(popup::PANEL_REST) {
            self.card_h.snap(self.card_h.target);
        }
        // 톱니 버튼은 설정이 열려 있으면 늘 나오고 목록을 고를 수 없으면 들어감, 아니면 머무름을 따라감
        let force = if self.settings {
            Some(true)
        } else {
            (!self.model.can_open_settings()).then_some(false)
        };
        self.beads.update(Instant::now(), force, false);
        self.beads.step_reveal(dt);
        self.beads.step(dt, self.settings, self.scale);
        self.beads.fill([self.settings]);
        self.beads.rest();
        self.sheet_swap.retire();
        self.tabs.step(dt);
        self.contents.retire();
        self.list.scroll.lay(self.span(), self.mouse.is_some_and(|m| self.list.scroll.over(self.panel_point(m))));
        self.list.step(dt);
        self.head.step(dt, true);
        // 제목이 시트와 섞이는 중에 바꾸면 옛 제목이 툭 사라짐
        if !self.head.filling() && self.title_alpha.done() {
            self.say_late();
        }
        self.button.step(dt);
        self.detail.h.step(dt);
        if self.detail.h.settled_to(popup::PANEL_REST) {
            self.detail.h.snap(self.detail.h.target);
        }
        if let Some(hl) = self.list.hl_top(self.px(lay::ROW_H)) {
            self.detail.top = self.detail_top(hl);
        }
        if self.kind == Kind::Preview {
            // 새 줄이 오면 목표만 한 줄 밀려서 남은 거리로 바로 넓히면 한 프레임에 튐, 스크롤과 같은 스프링으로 따라감
            let s = &self.list.scroll;
            self.entering.tune((s.stiffness, s.damping));
            self.entering.target = ((s.target - s.value) / self.px(lay::ROW_H)).clamp(0.0, 1.0);
            self.entering.run(dt);
        }
    }

    /// 단축키로 끝 글을 바로 보여 줌, 이미 보였거나 설정이 열려 있으면 false
    pub(crate) fn skip_wait(&mut self) -> bool {
        !self.settings && self.say_late()
    }

    /// 고리를 기다리던 글로 바꿈, 기다리던 글이 있었는지 돌려줌
    fn say_late(&mut self) -> bool {
        let Some((title, note)) = self.texts.late.take() else { return false };
        (self.texts.title, self.texts.note) = (title, note);
        self.dirty = true;
        true
    }

    fn closed(&self) -> bool {
        if self.kind == Kind::Preview { self.open.value < toast::CLOSED } else { self.close.done() }
    }

    fn motion_left(&self) -> bool {
        self.closing
            || !self.open.settled()
            || self.opened_at.elapsed().as_secs_f32() < OPEN_FADE
            || !self.card_h.settled_to(popup::PANEL_REST)
            || !self.card_shown.done()
            || !self.tabs.settled() || !self.tab_alpha.done() || self.contents.animating()
            || self.beads.moving() || self.sheet_swap.animating() || !self.title_alpha.done()
            || self.list.moving()
            || !self.entering.settled()
            || self.detail.moving()
            || self.button.moving()
            || self.head.needs_draw(false)
            || (!self.settings && self.res.is_some() && self.head.waiting())
            || self.head_live.borrow().iter().chain(self.card_live.borrow().iter()).chain(self.link_live.borrow().iter()).any(|t| t.moving(self.frame_no))
    }

    unsafe fn paint_with(&mut self, res: &mut Res, now: Instant) -> WinResult<()> {
        // 번지며 바뀌는 글은 기록을 시작하기 전에 미리 그려 둠
        for t in self.head_live.borrow().iter().chain(self.card_live.borrow().iter()).chain(self.link_live.borrow().iter()) {
            t.prepare(&res.gfx)?;
        }
        let drawn = if self.closing && !self.drawn.is_empty() {
            self.drawn.clone()
        } else {
            let visible: Vec<_> = if self.kind == Kind::Card || self.settings { Vec::new() } else { self.visible_rows().collect() };
            let songs = visible.iter().map(|b| self.list.items[b.index].look.song).chain(self.detail.shown.as_ref().map(|d| d.0.song));
            // 읽는 동안 지나간 재킷은 다시 안 씀, 확인 창은 많이 쌓였을 때만 보이는 곡만 남김
            if self.kind == Kind::Preview || res.jackets.len() > CONFIRM_ROWS * 8 {
                res.jackets.retain(|id, _| songs.clone().any(|song| song == *id));
            }
            for song in songs {
                res.jackets.entry(song).or_insert_with(|| popup::load_jacket(&res.gfx, &self.jacket_dir, song));
            }
            if let Some((n, ink)) = &self.detail.ink {
                if res.ink.as_ref().is_none_or(|(made, _)| made != n) {
                    let make = |part: &crate::music_data::Ink| (part.w > 0).then(|| res.gfx.bitmap_from_bgra(part.w, part.h, &part.bgra).ok()).flatten();
                    res.ink = Some((*n, [make(&ink.score), make(&ink.rate), make(&ink.combo)]));
                }
            }
            self.cache_rows(res, &visible)?;
            self.record(res, now, &visible)?
        };
        // 가운데 창 바는 검색창처럼 톱니 버튼과 녹여 붙인 모양
        let blob = if self.kind != Kind::Preview {
            let bar = self.bar_now();
            Some(self.beads.geometry(&res.gfx, bar, self.scale)?.cast()?)
        } else {
            None
        };
        let r = self.compose(res, &drawn, blob.as_ref());
        self.drawn = drawn;
        self.detail.drawn_song = self.detail.shown.as_ref().map(|(chart, ..)| chart.song);
        r.and_then(|()| res.gfx.present())
    }

    /// 판마다 쉬는 자리 기준으로 내용을 기록, 판을 움직이는 변환은 합칠 때 씀
    unsafe fn record(&mut self, res: &Res, now: Instant, visible: &[Band]) -> WinResult<Vec<(Plate, ID2D1Image)>> {
        let p = res.paint();
        let dc = &res.gfx.dc;
        let _home = gfx::Retarget(dc, dc.GetTarget()?);
        let identity = Matrix3x2::identity();
        let radius = self.px(lay::PANEL_R);
        let mut out = Vec::new();
        if self.kind != Kind::Preview {
            let bar = self.bar_now();
            let img = gfx::record(dc, || if self.kind == Kind::Card { self.draw_bar(&p, bar) } else { self.draw_search(&p, bar, now) })?.cast()?;
            out.push((Plate { rect: bar, radius: (bar.bottom - bar.top) / 2.0, xf: identity, alpha: 1.0, sheet: false }, img));
        }
        // 읽기를 시작하는 카드에만, 안내만 하는 카드와 설정 시트에는 없음 (꺼질 땐 옅어짐)
        self.card_lit = !self.settings && matches!(self.model.phase, Phase::Card(Card::Start | Card::Resume));
        let img = if self.settings {
            gfx::record(dc, || self.draw_link(&p))?
        } else if self.kind == Kind::Card {
            gfx::record(dc, || self.draw_card(&p))?
        } else {
            let rows = gfx::record(dc, || self.draw_rows(&p, res, visible))?;
            let (rows, parts) = self.contents.compose(&res.gfx, rows)?;
            self.contents.last = parts;
            gfx::record(dc, || {
                if self.kind == Kind::Panel {
                    self.draw_head(&p)?;
                }
                self.draw_list(&p, &rows)
            })?
        };
        let (img, parts) = self.sheet_swap.compose(&res.gfx, img)?;
        self.sheet_swap.last = parts;
        let alpha = if self.kind == Kind::Preview { 1.0 } else { self.card_shown.value() };
        out.push((Plate { rect: self.side_rect(), radius, xf: identity, alpha, sheet: true }, img));
        if self.detail.alpha.value() > 0.0 && self.detail.shown.is_some() {
            // 줄을 따라 움직여도 재킷과 표가 글과 따로 안 떨리게 맞춤
            let r = self.detail_rect(self.detail.top.round());
            let img = gfx::record(dc, || self.draw_detail(&p, res, r, now))?.cast()?;
            out.push((self.detail.plate(r, radius), img));
        }
        Ok(out)
    }

    /// 창 전체를 움직이는 변환, 불투명도, 판 안 내용 불투명도
    fn window_motion(&self) -> (Matrix3x2, f32, f32) {
        let fade = 1.0 - self.close.value();
        let mut alpha = Ease::OUT.apply((self.opened_at.elapsed().as_secs_f32() / OPEN_FADE).min(1.0)) * fade;
        if self.kind == Kind::Preview && self.closing {
            alpha = alpha.min(self.open.value.clamp(0.0, 1.0));
        }
        // 바가 있는 창은 바만 열기 배율로 커지고 (`bar_now`) 아래 판은 제자리에서 나타남, 닫을 땐 바 가운데 쪽으로 줆
        let bar = self.kind != Kind::Preview;
        let r = if bar { self.bar_rest() } else { self.side_rect() };
        let (cx, cy) = ((r.left + r.right) / 2.0, (r.top + r.bottom) / 2.0);
        let (sx, sy) = if bar { (1.0, 1.0) } else { open_scale(self.open.value) };
        let k = 1.0 - (1.0 - popup::CLOSE_SCALE) * (1.0 - fade);
        let (sx, sy) = (sx * k, sy * k);
        let win = Matrix3x2 { M11: sx, M12: 0.0, M21: 0.0, M22: sy, M31: cx * (1.0 - sx), M32: cy * (1.0 - sy) };
        (win, alpha, popup::content_alpha(fade))
    }

    /// 그림자, 판, 판 모양으로 자른 내용, 유리 효과 마스크 (내보내기는 부른 쪽)
    /// `blob`이 있으면 첫 판 (바)은 그 모양 (`Beads::geometry`)
    unsafe fn compose(&self, res: &Res, drawn: &[(Plate, ID2D1Image)], blob: Option<&ID2D1Geometry>) -> WinResult<()> {
        let (win, alpha, content_a) = self.window_motion();
        if let (true, Some(b), Some((bar, _))) = (self.kind != Kind::Preview, &res.card_beams, drawn.first()) {
            // 닫히는 동안에는 마지막 그림만 다시 합치므로 빛도 여기서 판을 따라 줄고 흐려짐
            let button = popup::card_button(self.card_rest().right - self.px(lay::INSET), self.card_rest().top, self.scale);
            let panel = drawn.get(1).map(|(p, _)| (moved(&win, p.rect), moved(&win, button), alpha * p.alpha));
            if let Err(e) = b.place((moved(&win, bar.rect), alpha), panel, self.card_lit) {
                eprintln!("beams: {e:?}");
            }
        }
        let g = &res.gfx;
        let dc = &g.dc;
        let glass = if self.glass && g.has_glass() { 1.0 } else { 0.0 };
        let plates: Vec<Plate> = drawn.iter().map(|(p, _)| *p).collect();
        let mut key = vec![glass, alpha, win.M11, win.M22, win.M31, win.M32];
        if blob.is_some() {
            key.extend(self.beads.key(self.scale));
        }
        for p in &plates {
            key.extend([p.rect.left, p.rect.top, p.rect.right, p.rect.bottom, p.radius, alpha_step(p.alpha),
                p.xf.M11, p.xf.M12, p.xf.M21, p.xf.M22, p.xf.M31, p.xf.M32]);
        }
        let prepare = || res.plate_fx.cast(g, &plates, blob, &win);
        let paint = || gfx::draw_plates(g, &res.plate_fx, &plates, blob, &win, glass);
        let (mask, background) = g.background(&key, prepare, paint)?;
        let identity = Matrix3x2::identity();
        let d = gfx::Drawing::begin(dc, &identity);
        let background = background.filter(|_| alpha == 1.0);
        g.begin_content(background.as_ref());
        if alpha < 1.0 {
            dc.PushLayer(&gfx::layer(alpha, None), None);
        }
        if background.is_none() {
            paint()?;
        }
        for (i, (plate, img)) in drawn.iter().enumerate() {
            let a = alpha_step(plate.alpha * content_a);
            if a <= 0.0 {
                continue;
            }
            dc.SetTransform(&(plate.xf * win));
            // 녹여 붙인 바는 톱니 버튼이 바 자리 밖이라 그 모양으로 자름, 글이 끝까지 안 가서 테두리 선을 안 덮음
            if let Some(blob) = blob.filter(|_| i == 0) {
                dc.PushLayer(&D2D1_LAYER_PARAMETERS1 { contentBounds: blob.GetBounds(None)?, ..gfx::layer(a, Some(blob)) }, None);
                dc.DrawImage(img, None, None, D2D1_INTERPOLATION_MODE_LINEAR, D2D1_COMPOSITE_MODE_SOURCE_OVER);
                dc.PopLayer();
            } else {
                gfx::draw_in_plate(g, img, plate.rect, plate.radius, a)?;
            }
        }
        dc.SetTransform(&identity);
        if alpha < 1.0 {
            dc.PopLayer();
        }
        g.end_content();
        // 빛 띠를 비출 제목, 판과 같은 변환과 페이드
        let panel = plates.get(1).filter(|_| self.kind == Kind::Panel && self.title_alpha.value() > 0.0);
        let xf = panel.map_or(identity, |p| p.xf * win);
        let lit = if let Some(panel) = panel {
            let (pen, at) = self.head_pen(&res.paint(), 0);
            self.head_live.borrow()[0].paint_shine(&pen, at, &xf, alpha * alpha_step(panel.alpha * content_a * self.title_alpha.value()))?
        } else {
            None
        };
        if let Some(Err(e)) = res.shine.as_ref().map(|s| s.follow(lit, &xf, None)) {
            eprintln!("side shine: {e:?}");
        }
        g.paint_mask(&key, alpha, || {
            dc.DrawImage(&mask, None, None, D2D1_INTERPOLATION_MODE_LINEAR, D2D1_COMPOSITE_MODE_SOURCE_OVER);
            Ok(())
        })?;
        d.end()?;
        if let Some(Err(e)) = g.scene().map(|sc| sc.set_glass(glass)) {
            eprintln!("side glass: {e:?}");
        }
        Ok(())
    }

    /// 바: 검색창 바와 같은 판에 입력 칸 대신 이름표, 오른쪽 채보 자리에 연결한 닉네임, 녹아 붙은 톱니 버튼
    /// 닉네임은 바 오른쪽 끝에 붙어서 톱니가 나오는 만큼 바와 같이 비켜남
    fn draw_bar(&self, p: &Paint, bar: D2D_RECT_F) -> WinResult<()> {
        let (g, f) = (p.g, p.f);
        let (h, cy) = (bar.bottom - bar.top, (bar.top + bar.bottom) / 2.0);
        g.fill_icon(Icon::Upload, bar.left + p.px(lay::LEAD_X), cy, p.px(lay::ICON), &g.brush(SUB)?)?;
        self.beads.draw(g, 0, Icon::Settings, self.lit == Some(Command::Settings) || self.settings, p.s)?;
        let right = bar.right - p.px(lay::INSET);
        let nick_w = p.measure(&self.texts.nickname, &f.small).ceil().min(p.px(200.0));
        let x = bar.left + p.px(lay::TEXT_X);
        unsafe {
            let tl = g.layout(TITLE, &f.input, (right - nick_w - p.px(8.0) - x).max(0.0), h)?;
            tl.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
            g.dc.DrawTextLayout(gfx::pt(x, bar.top), &tl, &g.brush(TEXT)?, D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT);
            if nick_w > 0.0 {
                let nl = g.layout(&self.texts.nickname, &f.small, nick_w, h)?;
                nl.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
                g.dc.DrawTextLayout(gfx::pt(right - nick_w, bar.top), &nl, &g.brush(SUB)?, D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT);
            }
        }
        Ok(())
    }

    /// 가운데 창 바: 검색창 바처럼 돋보기와 입력 칸, 채보 칸 자리에 글 버튼 (`pill`), 녹아 붙은 톱니 버튼
    /// 등록 중엔 탭처럼 흐림
    fn draw_search(&self, p: &Paint, bar: D2D_RECT_F, now: Instant) -> WinResult<()> {
        let g = p.g;
        // 톱니가 벗어나는 자리까지 바의 높이만큼만 레이어를 잡음
        let bounds = rect(0.0, 0.0, g.size.0, bar.bottom + p.px(MARGIN));
        unsafe { g.dc.PushLayer(&D2D1_LAYER_PARAMETERS1 { contentBounds: bounds, ..gfx::layer(self.tab_alpha.value(), None) }, None) };
        let drawn = (|| {
            g.fill_icon(Icon::Search, bar.left + p.px(lay::LEAD_X), (bar.top + bar.bottom) / 2.0, p.px(lay::ICON), &g.brush(SUB)?)?;
            let (cmd, label, pill) = self.pill();
            popup::draw_pill_button(g, &p.f.small, pill, label, self.lit == Some(cmd) || cmd == Command::Connect && self.settings)?;
            self.beads.draw(g, 0, Icon::Settings, self.lit == Some(Command::Settings) || self.settings, p.s)?;
            let x = bar.left + p.px(lay::TEXT_X);
            let s = &self.model.search;
            let caret = self.typing && self.editing.is_none() && popup::caret_on(self.caret_t0, now);
            let fit = |caret_x, end, room| popup::fit_scroll(self.text_scroll.get(), caret_x, end, room);
            p.draw_input(bar, (x, pill.left - p.px(8.0) - x), SEARCH_HINT, (&s.edit, &s.preedit), caret, fit)
        })();
        unsafe { g.dc.PopLayer() };
        self.text_scroll.set(drawn?);
        Ok(())
    }

    fn draw_link(&self, p: &Paint) -> WinResult<()> {
        self.texts.link.draw(p, (&self.link_rect(), lay::LINE_H), (&mut self.link_live.borrow_mut(), self.frame_no), |b| (self.lit == Some(Command::Link(b)) || self.link_focus == Some(b)).into())
    }

    /// 안내 카드: 검색창 안내 카드와 같은 글 배치와 버튼
    fn draw_card(&self, p: &Paint) -> WinResult<()> {
        let card = self.card_rest();
        let button = self.card_button();
        let used = button.map_or(0.0, |(_, r)| card.right - p.px(lay::INSET) - r.left + p.px(12.0));
        let tw = card.right - card.left - p.px(lay::INSET) * 2.0 - used;
        let mut live = self.card_live.borrow_mut();
        let loading = self.model.phase == Phase::Card(Card::Loading) && self.model.records != Records::Failed;
        let lines = CardLive { lines: &mut live, lit: loading, swap: true, frame: self.frame_no };
        p.draw_card_text(card.left + p.px(lay::INSET) - BEARING, card.top, tw, &self.texts.title, &self.texts.note, lines)?;
        match button {
            Some((cmd, r)) => popup::draw_button(p.g, &p.f.item_bold, r, cmd.label(), self.lit == Some(cmd), p.s),
            None => Ok(()),
        }
    }

    /// 머리 줄 제목 (0)과 아랫줄 (1)의 붓과 자리, 곡 줄 글 자리와 같고 버튼이 있으면 그 앞까지
    fn head_pen<'a>(&self, p: &Paint<'a>, i: usize) -> (Pen<'a>, windows_numerics::Vector2) {
        let (left, y) = (self.side_rect().left + p.px(lay::PAD), self.head_top() + p.px(lay::PAD));
        let x = popup::jacket_slot(p.s, left, y).rect.right + p.px(lay::JACKET_GAP);
        let buttons = alpha_step(self.button.alpha.value()) > 0.0;
        let right = if buttons { self.rescan_rect().left - p.px(lay::GAP) } else { self.head_button_rect().right };
        let (font, tones, dy): (_, &[_], _) = if i == 0 { (&p.f.title, &[TEXT], lay::TITLE_Y) } else { (&p.f.sub, &[SUB], lay::SUB_Y) };
        (Pen { g: p.g, font, scale: p.s, tones, width: right - x, align: Align::Left }, gfx::pt(x, y + p.px(dy)))
    }

    fn draw_head(&self, p: &Paint) -> WinResult<()> {
        let g = p.g;
        let (left, y) = (self.side_rect().left + p.px(lay::PAD), self.head_top() + p.px(lay::PAD));
        let slot = popup::jacket_slot(p.s, left, y).rect;
        self.head.draw(g, ((slot.left + slot.right) / 2.0, (slot.top + slot.bottom) / 2.0), p.s, &Matrix3x2::identity(), false)?;
        let (button, rescan) = (self.head_button_rect(), self.rescan_rect());
        let alpha = alpha_step(self.button.alpha.value());
        // 읽거나 올리거나 기록을 받는 동안 제목에 빛 띠
        {
            let lit = matches!(self.model.phase, Phase::Reading | Phase::Uploading { .. }) || self.model.awaiting() || self.texts.late.is_some();
            let mut live = self.head_live.borrow_mut();
            let [title, note, _] = &mut *live;
            title.show(&self.texts.title, lit, 0, self.frame_no);
            note.show(&self.texts.note, false, 0, self.frame_no);
            for (i, line) in [title, note].into_iter().enumerate() {
                let (pen, at) = self.head_pen(p, i);
                unsafe { line.draw(&pen, at)? };
            }
        }
        if alpha > 0.0 {
            unsafe { g.dc.PushLayer(&gfx::layer(alpha, None), None) };
            let lit = self.lit.filter(|_| self.model.can_rescan());
            let drawn = popup::draw_refresh_button(g, rescan, Some(lit == Some(Command::Rescan)), p.s).and_then(|()| {
                let bulk = self.bulk_rect();
                let label = if self.button.bulk == Some(true) { SELECT_ALL } else { EXCLUDE_ALL };
                // 버튼 채움을 그리고 글자색을 돌려줌
                let fill = |r: D2D_RECT_F, on: &Tween, lit: bool| -> WinResult<_> {
                    let on = alpha_step(on.value());
                    let a = FILL_TRACK + (if lit { FILL_STRONG } else { FILL_SELECTED } - FILL_TRACK) * on;
                    unsafe { g.dc.FillRoundedRectangle(&rounded(r, (lay::BUTTON_R * p.s).round()), &g.brush(white(a))?) };
                    Ok(white(DISABLED.a + (TEXT.a - DISABLED.a) * on))
                };
                let [bulk_on, cmd_on] = &self.button.on;
                let ink = fill(bulk, bulk_on, matches!(lit, Some(Command::ToggleAll(_))))?;
                popup::draw_centered(g, &p.f.item_bold, bulk, label, ink)?;
                // 글이 서서히 바뀌면 옛 글이 보이는 사이에 눌러 등록이 시작될 수 있어서 바로 바꿈
                if self.button.cmd == Some(Command::Refresh) {
                    return popup::draw_button(g, &p.f.item_bold, button, &self.button.label, lit == Some(Command::Refresh), p.s);
                }
                let ink = fill(button, cmd_on, lit.is_some() && lit == self.button.cmd)?;
                // 색 번호까지 바꾸면 0개와 1개 사이에서 숫자가 안 구르고 글 전체가 사라졌다 나타남
                let line = &mut self.head_live.borrow_mut()[2];
                line.show(&self.button.label, false, 0, self.frame_no);
                let pen = Pen { g, font: &p.f.item_bold, scale: p.s, tones: &[ink], width: button.right - button.left, align: Align::Center };
                unsafe {
                    let top = (button.top + button.bottom - live_text::line_height(g, pen.font)?) / 2.0;
                    line.draw(&pen, gfx::pt(button.left, top))
                }
            });
            unsafe { g.dc.PopLayer() };
            drawn?;
        }
        let tabs_rect = popup::sheet_tabs_rect(self.side_rect(), p.s);
        unsafe { g.dc.PushLayer(&D2D1_LAYER_PARAMETERS1 { contentBounds: tabs_rect, ..gfx::layer(self.tab_alpha.value(), None) }, None) };
        let tabs = popup::draw_segments(g, p.f, tabs_rect, &TABS, self.tabs.ends(), lay::PANEL_R - lay::PAD, p.s);
        unsafe { g.dc.PopLayer() };
        tabs
    }

    /// 탭을 바꿔 판이 줄어드는 동안 옛 목록도 지금 판의 가장자리에서 흐려짐
    fn draw_list(&self, p: &Paint, rows: &ID2D1Image) -> WinResult<()> {
        // 첫 줄이 한 줄 높이만큼 올라가는 동안 흐림이 같이 넓어져서 갑자기 생기지 않음
        // 아래는 줄이 들어오는 동안만 넓어지고 멈추면 새 줄이 또렷함
        let (passed, entering) = match self.kind {
            Kind::Preview => ((self.list.scroll.value / p.px(lay::ROW_H)).clamp(0.0, 1.0), self.entering.value.clamp(0.0, 1.0)),
            _ => (0.0, 0.0),
        };
        let (gap, wide) = (p.px(lay::PAD), p.px(PREVIEW_FADE) - p.px(lay::PAD));
        unsafe { popup::draw_scrolled(&p.g.dc, rows, self.list_rect(), (gap + wide * passed, gap + wide * entering)) }
    }

    fn visible_rows(&self) -> impl Iterator<Item = Band> + '_ {
        let (area, pad) = (self.list_rect(), self.px(lay::PAD));
        self.list.shown(self.rows_top(), self.px(lay::ROW_H), (area.top + pad, area.bottom - pad))
    }

    /// 스크롤할 때 같은 글을 프레임마다 그리지 않게 보이는 줄만 구워 둠
    /// 줄 크기를 정하는 배율이 바뀌면 `Res`째 새로 만들어져서 크기는 안 견줌
    fn cache_rows(&self, res: &mut Res, visible: &[Band]) -> WinResult<()> {
        if visible.is_empty() {
            res.rows.clear();
            return Ok(());
        }
        let panel = self.side_rect();
        let width = panel.right - panel.left - 2.0 * self.px(lay::PAD);
        let height = self.px(lay::ROW_H);
        res.rows.retain(|&i, (look, _)| visible.iter().any(|b| b.index == i) && *look == self.list.items[i].look);
        for b in visible {
            let it = &self.list.items[b.index];
            if res.rows.contains_key(&b.index) || it.look.dim || it.fold.is_some() {
                continue;
            }
            let p = res.paint();
            let Some(bmp) = res.gfx.cache_bitmap((width, height), || {
                draw_row(&p, res.pictures(&it.look), 0.0, 0.0, width - p.px(8.0), &it.look, 1.0)
            })? else { break };
            res.rows.insert(b.index, (it.look.clone(), bmp));
        }
        Ok(())
    }

    fn draw_rows(&self, p: &Paint, res: &Res, visible: &[Band]) -> WinResult<()> {
        let g = p.g;
        let dc = &g.dc;
        let side = self.side_rect();
        let row_h = p.px(lay::ROW_H);
        let top = self.rows_top() - self.list.scroll.value;
        let area = self.list_rect();
        if self.kind == Kind::Panel && self.list.items.is_empty() {
            popup::draw_centered(g, &p.f.item, area, self.texts.empty, SUB)?;
        }
        let (left, right) = (side.left + p.px(lay::PAD), side.right - p.px(lay::PAD));
        let band_r = p.px(lay::PANEL_R - lay::PAD);
        if let (Some(row), Some(hl)) = (self.list.hover_top(row_h), self.list.hl) {
            // 줄에 붙은 뒤에는 그 줄을 그린 자리 (`List::shown`)와 같음
            let y = (top + row).round() + hl.value;
            unsafe { dc.FillRoundedRectangle(&gfx::rrect(left, y, right, y + row_h, band_r), &g.brush(white(FILL_SELECTED))?) };
        }
        for b in visible {
            let it = &self.list.items[b.index];
            let y = b.y;
            // 스크롤이 멎으면 바로 앞뒤 줄의 재킷과 배지도 여백에 남지 않게 함
            let edge = (b.bottom - self.rows_top()).min(area.bottom - p.px(lay::PAD) - b.top);
            let a = alpha_step(it.alpha() * (edge / p.px(lay::PAD)).clamp(0.0, 1.0));
            if a <= 0.0 {
                continue;
            }
            // 들어오며 흐려지는 줄은 각 글·배지의 원래 불투명도 계산을 유지
            b.clipped(dc, (side.left, side.right), || if let Some((_, bmp)) = res.rows.get(&b.index).filter(|_| a == 1.0) {
                unsafe { dc.DrawBitmap(bmp, Some(&rect(left, y, right, y + row_h)), 1.0, D2D1_INTERPOLATION_MODE_LINEAR, None, None) };
                Ok(())
            } else {
                draw_row(p, res.pictures(&it.look), left, y, right - p.px(8.0), &it.look, a)
            })?;
        }
        self.list.scroll.draw(g)
    }

    /// 상세 판: 결과 줄과 같은 첫 줄 띠에 재킷·제목·작곡가, 그 아래 4 x 4 칸 상자 표
    /// 고치는 칸은 입력 칸 (진한 채움, 캐럿, MAX COMBO 배지는 꺼지면 흐리게), 그 아래 게임 글자 줄
    fn draw_detail(&self, p: &Paint, res: &Res, r: D2D_RECT_F, now: Instant) -> WinResult<()> {
        let Some((chart, table, title, composer)) = &self.detail.shown else { return Ok(()) };
        let (g, f, s) = (p.g, p.f, p.s);
        let (left, y) = (r.left + p.px(lay::PAD), r.top + p.px(lay::PAD));
        if let Some(bmp) = res.jacket(chart.song) {
            popup::draw_jacket(g, bmp, &popup::jacket_slot(s, left, y), 1.0)?;
        }
        let (text_b, sub_b) = (g.brush(TEXT)?, g.brush(SUB)?);
        p.draw_row_text(left, y, r.right - p.px(lay::INSET), (title, 0.0), composer, None, (&text_b, &sub_b))?;
        unsafe {
            let (x, top) = (r.left + p.px(lay::INSET), r.top + p.px(GRID_TOP));
            p.text_line("모드", &f.sub, (top, p.px(HEAD_ROW_H)), &sub_b, (x, x + p.px(LABEL_W)))?;
            for mode in Mode::ALL {
                let c = cell_rect(r, s, mode.index(), 0);
                popup::draw_centered(g, &f.sub, rect(c.left, top, c.right, top + p.px(HEAD_ROW_H)), mode.label(), SUB)?;
            }
            let inset = p.px((lay::CHIP_H - CELL_BADGE) / 2.0);
            let editing = self.model.editing.as_ref().filter(|e| e.chart.song == chart.song);
            for diff in Diff::ALL {
                let row = cell_rect(r, s, 0, diff.index());
                p.text_line(diff.label(), &f.sub, (row.top, row.bottom - row.top), &sub_b, (x, x + p.px(LABEL_W)))?;
                for mode in Mode::ALL {
                    let c = cell_rect(r, s, mode.index(), diff.index());
                    if let Some(edit) = editing.filter(|e| e.chart.mode == mode && e.chart.diff == diff) {
                        g.dc.FillRoundedRectangle(&rounded(c, p.px(lay::BUTTON_R)), &g.brush(white(FILL_STRONG))?);
                        p.draw_field(c, &edit.editor, popup::caret_on(self.caret_t0, now))?;
                        if let Some(b) = &res.cell_badges {
                            let a = if edit.max_combo { 1.0 } else { DISABLED.a };
                            popup::draw_badge_at(g, b, Badge::MaxCombo, c.right - inset, c.bottom - inset, a);
                        }
                        continue;
                    }
                    let at = Chart { mode, diff, ..*chart };
                    let lit = matches!(self.lit, Some(Command::Edit(c) | Command::ToggleMax(c)) if c == at && self.model.can_edit_chart(c));
                    let fill = if lit { FILL_STRONG } else if at == *chart { FILL_SELECTED } else { FILL_TRACK };
                    g.dc.FillRoundedRectangle(&rounded(c, p.px(lay::BUTTON_R)), &g.brush(white(fill))?);
                    let cell = table[mode.index()][diff.index()];
                    let (text, ink) = match cell {
                        Cell::Verified { score, .. } => (cell_rate_text(score), TEXT),
                        _ => ("–".to_owned(), DISABLED),
                    };
                    popup::draw_centered(g, &f.item, c, &text, ink)?;
                    if let (Some(b), Some(badge)) = (&res.cell_badges, cell_badge(cell)) {
                        popup::draw_badge_at(g, b, badge, c.right - inset, c.bottom - inset, 1.0);
                    }
                }
            }
        }
        let a = alpha_step(self.detail.ink_alpha.value());
        match &res.ink {
            Some((_, parts)) if a > 0.0 => self.draw_ink(p, r, parts, a),
            _ => Ok(()),
        }
    }

    /// 게임 글자 줄: 라벨 열에 "게임", 네 칸을 합친 자리에 칸 바탕과 같은 채움
    /// 그 안에 점수·레이트·콤보 그림을 왼쪽부터 차례로, 왼쪽은 칸 안 배지와 같은 6
    /// 그림에 게임 칸의 위아래 여백이 들어 있어서 위아래 3씩 뺀 높이로 줄이면 게임 숫자가 표 글자와 같은 크기
    /// 그림 사이는 바와 판 사이와 같은 8, 다 안 들어가면 같이 더 줄임
    fn draw_ink(&self, p: &Paint, r: D2D_RECT_F, parts: &[Option<ID2D1Bitmap1>; 3], a: f32) -> WinResult<()> {
        let g = p.g;
        let (first, last) = (cell_rect(r, p.s, 0, INK_ROW), cell_rect(r, p.s, Mode::ALL.len() - 1, INK_ROW));
        let row = rect(first.left, first.top, last.right, last.bottom);
        let (pad, gap) = (p.px((lay::CHIP_H - CELL_BADGE) / 2.0), p.px(lay::GAP));
        let h = row.bottom - row.top - p.px(3.0) * 2.0;
        unsafe {
            let x = r.left + p.px(lay::INSET);
            p.text_line("게임", &p.f.sub, (row.top, row.bottom - row.top), &g.brush(white(alpha_step(SUB.a * a)))?, (x, x + p.px(LABEL_W)))?;
            g.dc.FillRoundedRectangle(&rounded(row, p.px(lay::BUTTON_R)), &g.brush(white(FILL_TRACK * a))?);
            let sizes: Vec<(&ID2D1Bitmap1, f32)> = parts.iter().flatten().map(|b| {
                let px = b.GetPixelSize();
                (b, px.width as f32 * h / px.height as f32)
            }).collect();
            let room = row.right - row.left - pad * 2.0 - gap * (sizes.len().max(1) - 1) as f32;
            let k = (room / sizes.iter().map(|(_, w)| w).sum::<f32>()).min(1.0);
            let (mut x, cy) = (row.left + pad, (row.top + row.bottom) / 2.0);
            for (b, w) in sizes {
                let (w, bh) = ((w * k).round(), (h * k).round());
                let top = (cy - bh / 2.0).round();
                g.dc.DrawBitmap(b, Some(&rect(x, top, x + w, top + bh)), a, D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC, None, None);
                x += w + gap;
            }
        }
        Ok(())
    }

    // ------------------------------------------------ 마우스

    pub fn pointer(&mut self, msg: u32, wp: WPARAM, lp: LPARAM) -> Option<Command> {
        self.pointer_at(msg, wp, sys::mouse_at(lp))
    }

    /// 창 px `point`에 온 마우스 메시지
    fn pointer_at(&mut self, msg: u32, wp: WPARAM, point: (f32, f32)) -> Option<Command> {
        // 다른 데로 캡처를 뺏기면 끌던 선택은 거기서 멈추고 누른 버튼은 안 바꾸고 놓음
        if msg == WM_CAPTURECHANGED {
            self.dragging = false;
            self.model.swipe = None;
            self.beads.lost_capture();
            self.dirty |= self.list.release(self.px(lay::ROW_H));
            return None;
        }
        if !self.shown || self.closing || self.kind == Kind::Preview {
            return None;
        }
        let at = self.panel_point(point);
        match msg {
            WM_MOUSEMOVE => {
                if !self.tracking {
                    sys::track_leave(self.hwnd);
                    self.tracking = true;
                }
                self.mouse = Some(point);
                if self.dragging {
                    self.place_caret(at, true);
                    return None;
                }
                if self.list.scroll.drag(at.1) {
                    self.dirty = true;
                    return None;
                }
                let slop = self.px(popup::DRAG_START);
                if let Some(swipe) = &mut self.model.swipe {
                    return if swipe.moved(at.1, slop) { self.reach_at(at) } else { None };
                }
                self.beads.drag(at, self.scale);
                self.set_lit(self.button_at(at).or_else(|| self.cell_at(at)));
                // 판 위에 있으면 버튼 영역 밖이어도 그대로, 검색창과 같음
                // 보기 전환은 숨은 톱니 자리와 겹쳐서 그 위에선 안 나옴, 나오면 누르려던 글 버튼이 비켜남
                // 카드의 닉네임은 누르는 글이 아니라 그 위에서도 나옴
                let zone = self.beads.zone(self.bar_now(), at, self.scale) && !self.on_pill(at);
                let on_plate = inside(&self.bar_rest(), at) || inside(&self.side_rect(), at) || self.on_detail(at);
                self.in_zone = self.model.can_open_settings() && zone;
                self.beads.track(self.in_zone, on_plate);
                let on_bar = self.list.scroll.over(at);
                self.dirty |= self.list.scroll.enter(on_bar);
                // 막대 자리는 상세 판으로 건너가는 길이라 강조를 그대로 둠
                self.hover_at(at, self.list.scroll.value).filter(|_| !on_bar)
            }
            popup::WM_MOUSELEAVE => {
                self.tracking = false;
                self.mouse = None;
                self.dirty |= self.list.scroll.enter(false);
                self.set_lit(None);
                self.in_zone = false;
                self.beads.left();
                (self.kind == Kind::Panel && self.model.editing.is_none()).then_some(Command::Hover(None))
            }
            WM_LBUTTONDOWN | WM_LBUTTONDBLCLK | WM_LBUTTONUP if self.model.swipe.is_some() => None,
            // 휠처럼 고치던 칸은 그대로 둠
            WM_LBUTTONDOWN | WM_LBUTTONDBLCLK if self.sheet_swap.fresh() && self.list.scroll.over(at) => {
                let row_h = self.px(lay::ROW_H);
                if self.list.press(at.1, row_h, self.page) {
                    unsafe { SetCapture(self.hwnd) };
                }
                self.dirty = true;
                // 상세 판이 목록 밖으로 나간 줄에 매달려 있지 않게
                Some(Command::Hover(None))
            }
            WM_LBUTTONDOWN | WM_LBUTTONDBLCLK => {
                if let Some(cmd) = self.button_at(at) {
                    // 연결하면 붙여넣기 자리에 연결 해제가 와서 두 번 누르면 바로 풀림
                    // 고치던 값이 있으면 첫 번째로 저장만 하고 바뀐 목록을 보여 주는데 두 번째가 그대로 등록해 버림
                    if msg == WM_LBUTTONDBLCLK && matches!(cmd, Command::Link(_) | Command::Upload) {
                        return None;
                    }
                    if matches!(cmd, Command::Link(_)) {
                        self.link_focus = None;
                    }
                    // 보기는 누를 때 바로 바뀌고 버튼은 뗄 때까지 부푼 채, 바뀔 보기를 기억해야 바로 안 놓임
                    if cmd == Command::Settings {
                        // 첫 화면에선 뒤에 보여 줄 카드가 없어서 톱니가 눌린 채로 남음
                        let stays = self.model.phase == Phase::Card(Card::Account);
                        self.beads.press(0, at, stays || !self.settings, self.hwnd);
                    }
                    if cmd == Command::Rescan && matches!(self.model.records, Records::Link(_)) {
                        return Some(Command::Connect);
                    }
                    return Some(cmd);
                }
                if let Some(cmd) = self.cell_at(at) {
                    return Some(cmd);
                }
                match self.kind {
                    Kind::Preview => None,
                    // 검색창처럼 판 밖을 누르면 닫힘
                    Kind::Card => (!inside(&self.bar_rest(), at) && !inside(&self.side_rect(), at)).then_some(Command::Close),
                    // 창은 상세 판 자리와 그 아래 게임 글자 줄 자리까지 잡고 있어서 빈 곳을 눌러도 게임으로 안 넘어감
                    // 바·판 밖이면 검색창처럼 닫음, 고치던 값은 게임 창을 누를 때처럼 저장해 본 뒤 닫음
                    Kind::Panel if !inside(&self.bar_rest(), at) && !inside(&self.side_rect(), at) && !self.on_detail(at) => Some(Command::Close),
                    // 고치는 중에 판 안에서 칸 밖을 누르면 저장
                    Kind::Panel if self.model.editing.is_some() => Some(Command::SaveEdit),
                    Kind::Panel if self.on_text(at) => {
                        self.start_drag(at);
                        None
                    }
                    Kind::Panel => None,
                }
            }
            WM_LBUTTONUP => {
                self.end_drag();
                self.beads.release();
                None
            }
            // 누르는 순간 바뀌어야 이어서 쓸 수 있음, 탭이나 시트를 바꾸는 동안 옛 목록이 더 진하면 안 받음
            WM_RBUTTONDOWN | WM_RBUTTONDBLCLK if self.dragging || self.list.scroll.held() || self.beads.down.is_some() => None,
            WM_RBUTTONDOWN | WM_RBUTTONDBLCLK if self.kind == Kind::Panel && !self.settings && self.sheet_swap.fresh() && self.contents.fresh() => {
                self.mouse = Some(point);
                self.row_at(at, self.list.scroll.value).map(Command::Toggle)
            }
            WM_RBUTTONUP if self.model.swipe.is_some() => {
                self.end_swipe();
                // 목록 밖에서 떼면 끝 줄 강조와 상세 판이 다음에 움직일 때까지 남음
                self.hover_at(at, self.list.scroll.target)
            }
            WM_MOUSEWHEEL if self.kind == Kind::Panel && !self.settings => {
                let row_h = self.px(lay::ROW_H);
                if !self.list.wheel(&self.model, ((wp.0 >> 16) as i16) as i32, row_h, self.page) {
                    return None;
                }
                self.dirty = true;
                // 멈췄을 때 커서 아래 오는 줄
                let at = self.panel_point(self.mouse?);
                if self.model.swipe.is_some() { self.reach_at(at) } else { self.hover_at(at, self.list.scroll.target) }
            }
            _ => None,
        }
    }

    /// 상세 판 위, 판 옆 틈부터 판 오른쪽 끝까지
    fn on_detail(&self, at: (f32, f32)) -> bool {
        let (side, detail) = (self.side_rect(), self.detail_rect(self.detail.top));
        self.detail.alpha.target() > 0.0 && at.0 >= side.right && at.0 < detail.right && at.1 >= detail.top && at.1 < detail.bottom
    }

    /// 입력 칸을 누름: 조합 중인 글자는 확정하고 Shift를 누른 채면 선택을 넓힘, 떼기 전까지 끌면 선택
    fn start_drag(&mut self, at: (f32, f32)) {
        if self.model.search.finish(self.hwnd) {
            self.queue_search();
        }
        let shift = unsafe { GetKeyState(VK_SHIFT.0 as i32) } < 0;
        self.place_caret(at, shift);
        self.dragging = true;
        unsafe {
            SetCapture(self.hwnd);
        }
    }

    fn end_drag(&mut self) {
        if std::mem::take(&mut self.dragging) {
            unsafe {
                let _ = ReleaseCapture();
            }
        }
        self.release_scroll();
        self.end_swipe();
    }

    /// 누른 줄을 뒤집고 뗄 때까지 지나가는 줄도 맞춤
    pub(crate) fn begin_swipe(&mut self, index: usize) {
        self.model.begin_swipe(index);
        let Some(y) = self.mouse.map(|at| self.panel_point(at).1) else { return };
        if let Some(swipe) = &mut self.model.swipe {
            swipe.down = Some(y);
            unsafe { SetCapture(self.hwnd) };
            let row_h = self.px(lay::ROW_H);
            self.list.stop((self.rows_top(), y), row_h, self.list.scroll_max(row_h, self.page));
        }
    }

    fn end_swipe(&mut self) {
        if self.model.swipe.take().is_some() {
            unsafe {
                let _ = ReleaseCapture();
            }
        }
    }

    fn release_scroll(&mut self) {
        if self.list.release(self.px(lay::ROW_H)) {
            self.dirty = true;
            unsafe {
                let _ = ReleaseCapture();
            }
        }
    }

    /// 누른 자리에 가장 가까운 글자 경계로 캐럿을 옮김, `extend`면 선택을 넓힘
    fn place_caret(&mut self, at: (f32, f32), extend: bool) {
        let x = at.0 - self.bar_now().left - self.px(lay::TEXT_X) + self.text_scroll.get();
        let Some(res) = &self.res else { return };
        let i = res.paint().input_index(&self.model.search.text(), x);
        self.model.search.edit.move_to(i, extend);
        self.caret_t0 = Instant::now();
        self.dirty = true;
    }

    /// 입력 칸 커서 모양 (I 빔): 끄는 중이거나 바 입력 칸 위, 고칠 수 있는 상세 판 칸 위
    pub fn wants_ibeam(&self) -> bool {
        let cell = |at| matches!(self.cell_at(at), Some(Command::Edit(c)) if self.model.can_edit_chart(c));
        let on = |at| self.on_text(at) || cell(at);
        self.shown && !self.closing && (self.dragging || self.mouse.is_some_and(|m| on(self.panel_point(m))))
    }

    /// 설정 시트를 열고 닫음, 반 넘게 보이던 판은 겹쳐 바꾸고 높이는 판 스프링으로 따라감 (`sync`)
    /// 열 수 없는 동안엔 안 열림 (`Model::can_open_settings`), 키로 닫았는데 커서가 버튼 영역 밖이면 떠날 때처럼 버튼이 들어감
    pub(crate) fn toggle_settings(&mut self, popup: &Popup) {
        if !self.settings && !self.model.can_open_settings() {
            return;
        }
        if self.model.phase == Phase::Card(Card::Loading) {
            // 시트를 보는 동안 늦게 온 기록으로 읽기가 시작되지 않게 시작 카드로 돌림
            self.reset_card(popup);
        }
        self.settings = !self.settings;
        self.link_focus = None;
        let title = !self.settings as u8 as f32;
        if self.card_shown.value() >= 0.5 {
            self.sheet_swap.swap();
            self.title_alpha.go(title, popup::SWAP_SECS, Ease::DECEL);
        } else {
            self.sheet_swap.reset();
            self.title_alpha.snap(title);
        }
        if !self.settings && !self.in_zone {
            self.beads.left();
        }
    }

    fn panel_point(&self, (x, y): (f32, f32)) -> (f32, f32) {
        let (xf, _, _) = self.window_motion();
        ((x - xf.M31) / xf.M11, (y - xf.M32) / xf.M22)
    }

    fn set_lit(&mut self, lit: Option<Command>) {
        if self.lit != lit {
            self.lit = lit;
            self.dirty = true;
        }
    }

    /// 누를 수 있는 버튼
    fn button_at(&self, at: (f32, f32)) -> Option<Command> {
        if self.kind == Kind::Preview || self.model.busy() {
            return None;
        }
        if self.beads.hit(at, self.scale).is_some() {
            return Some(Command::Settings);
        }
        if self.on_pill(at) {
            return Some(self.pill().0);
        }
        // 목록·카드와 설정 시트를 바꾸는 동안엔 반 넘게 보이기 전까지 시트 안 컨트롤을 못 누름
        if !self.sheet_swap.fresh() {
            return None;
        }
        if self.settings {
            return self.texts.link.hit((&self.link_rect(), lay::LINE_H), self.scale, at).map(Command::Link);
        }
        if self.kind == Kind::Card {
            return self.card_button().filter(|(_, r)| inside(r, at)).map(|(cmd, _)| cmd);
        }
        let tabs = popup::sheet_tabs_rect(self.side_rect(), self.scale);
        if inside(&tabs, at) {
            return Some(Command::Tab(popup::segment_at(&tabs, at.0, TABS.len())));
        }
        if !self.model.can_rescan() {
            return None;
        }
        if inside(&self.head_button_rect(), at) {
            return self.button.cmd;
        }
        if inside(&self.bulk_rect(), at) && self.model.can_select() {
            return self.button.bulk.map(Command::ToggleAll);
        }
        inside(&self.rescan_rect(), at).then_some(Command::Rescan)
    }

    fn cell_at(&self, at: (f32, f32)) -> Option<Command> {
        if self.kind != Kind::Panel || !self.model.can_edit() || self.detail.alpha.target() <= 0.0 {
            return None;
        }
        let (plate, _) = self.drawn.get(DETAIL_PLATE)?;
        let badges = self.res.as_ref()?.cell_badges.is_some();
        self.detail.cell_at(plate, self.scale, at, self.editing, badges)
    }

    /// 상세 판으로 건너가거나 칸을 고치는 동안은 휠을 굴려도 강조 유지
    fn hover_at(&self, at: (f32, f32), scroll: f32) -> Option<Command> {
        if self.kind != Kind::Panel || self.model.editing.is_some() || self.settings || !self.sheet_swap.fresh() || self.on_detail(at) {
            return None;
        }
        // 등록 중엔 목록이 보내는 줄을 따라 움직여서 멈춘 마우스 밑으로 줄이 계속 지나감
        if self.model.busy() {
            return None;
        }
        Some(Command::Hover(self.row_at(at, scroll)))
    }

    /// 목록이 `scroll`만큼 올라갔을 때 (`x`, `y`)의 모델 줄, 빠지는 줄은 빼고
    fn row_at(&self, (x, y): (f32, f32), scroll: f32) -> Option<usize> {
        let (side, area) = (self.side_rect(), self.list_rect());
        if x < side.left || x >= side.right || y < self.rows_top() || y >= area.bottom - self.px(lay::PAD) || self.list.scroll.over((x, y)) {
            return None;
        }
        self.model_row(self.list.at(self.rows_top() - scroll, self.px(lay::ROW_H), y)?)
    }

    /// 쓸다가 닿은 줄, 목록 밖이면 보이는 끝 줄이고 굴리는 중이면 멈췄을 때 커서 아래 오는 줄
    fn reach_at(&self, (_, y): (f32, f32)) -> Option<Command> {
        let (top, bottom) = (self.rows_top(), self.list_rect().bottom - self.px(lay::PAD));
        let item = self.list.nearest(top - self.list.scroll.target, self.px(lay::ROW_H), y.clamp(top, bottom - 1.0))?;
        self.model_row(item).map(Command::Reach)
    }

    fn model_row(&self, item: usize) -> Option<usize> {
        let chart = self.list.items[item].row.chart();
        self.model.rows.iter().position(|r| r.chart() == chart)
    }

    /// `repeat`은 누르고 있어 되풀이된 키, 칸을 고치거나 바에 칠 때만 받음
    pub fn key(&mut self, popup: &Popup, key: VIRTUAL_KEY, repeat: bool) -> Option<Command> {
        // 잡은 채로 탭이나 시트가 바뀌면 목록이 줄 중간에 서고, 쓸던 줄은 안 보이는 목록에 남음
        self.release_scroll();
        self.end_swipe();
        if let Some(edit) = &mut self.model.editing {
            let down = |k: VIRTUAL_KEY| unsafe { GetKeyState(k.0 as i32) } < 0;
            match key {
                VK_RETURN => return (!repeat).then_some(Command::SaveEdit),
                VK_ESCAPE => return (!repeat).then_some(Command::CancelEdit),
                _ if record_filter::rate_key(&mut edit.editor, self.hwnd, key, down(VK_CONTROL), down(VK_SHIFT)) => {
                    self.caret_t0 = Instant::now();
                    self.render(popup);
                }
                _ => {}
            }
            return None;
        }
        // 설정은 검색창처럼 Tab으로 열고 닫음, 누르고 있어 되풀이된 키는 버림
        if key == VK_TAB && (self.settings || self.model.can_open_settings()) {
            return (!repeat).then_some(Command::Settings);
        }
        if self.settings {
            let ctrl = unsafe { GetKeyState(VK_CONTROL.0 as i32) } < 0;
            // 시트가 쓰지 않는 키는 바에 넘김, 시트에서 쳐도 바로 검색할 수 있음
            if let Some(button) = self.texts.link.key(&mut self.link_focus, key, (ctrl, repeat)) {
                self.dirty = true;
                return button.map(Command::Link);
            }
            // 첫 화면은 돌아갈 카드가 없어서 Esc로 창을 닫음
            if key == VK_ESCAPE && self.model.phase != Phase::Card(Card::Account) {
                return (!repeat).then_some(Command::Settings);
            }
        }
        if self.typing {
            if !self.settings && matches!(key, VK_LEFT | VK_RIGHT) && self.model.search.text().is_empty() {
                // 바가 비었으면 탭을 넘김, 검색창 히스토리 탭처럼 끝에서 멈춤
                let tab = if key == VK_RIGHT { (self.model.tab + 1).min(TABS.len() - 1) } else { self.model.tab.saturating_sub(1) };
                return Some(Command::Tab(tab));
            }
            if self.edit_key(popup, key) {
                return None;
            }
        }
        match key {
            _ if repeat => None,
            VK_ESCAPE if !self.model.busy() => Some(Command::Close),
            VK_RETURN => self.header(popup).primary,
            _ => None,
        }
    }

    /// 바 입력 칸 편집 키, 처리했으면 참
    fn edit_key(&mut self, popup: &Popup, key: VIRTUAL_KEY) -> bool {
        let Some((typed, edited)) = self.model.search.key(self.hwnd, key) else { return false };
        if typed {
            self.requery(popup);
        } else {
            self.caret_t0 = Instant::now();
            self.repaint();
        }
        // 키로 다 지웠으면 기다리지 않고 바로 다 보임
        if edited && self.model.search.text().is_empty() {
            self.search_now(popup);
        }
        true
    }

    /// 고치는 칸이나 바 입력 칸에 글자를 넣음, 그 칸이 받았으면 참
    pub fn char(&mut self, popup: &Popup, code: u32) -> bool {
        if let Some(edit) = &mut self.model.editing {
            if let Some(ch) = char::from_u32(code).filter(|c| !c.is_control()) {
                edit.insert(ch.encode_utf8(&mut [0; 4]));
                self.caret_t0 = Instant::now();
                self.render(popup);
            }
            return true;
        }
        if !self.typing {
            return false;
        }
        // 연결 시트의 Space는 포커스한 버튼을 누르는 키, 붙여넣기 키는 글자가 안 생김
        if self.settings && code == 0x20 {
            return true;
        }
        if self.model.search.char(code) {
            self.requery(popup);
        }
        true
    }

    /// 바 입력 칸의 한글 조합, 바에 칠 수 있을 때만 부름
    pub fn ime(&mut self, popup: &Popup, msg: u32, lp: LPARAM) {
        match self.model.search.ime(self.hwnd, msg, lp) {
            Some(true) => self.requery(popup),
            Some(false) => self.caret_t0 = Instant::now(),
            None => return,
        }
        if let Some(res) = &self.res {
            let (bar, s) = (self.bar_rest(), &self.model.search);
            let x = bar.left + self.px(lay::TEXT_X) - self.text_scroll.get() + res.paint().input_x(&s.text(), s.edit.caret());
            popup::place_ime(self.hwnd, x, bar.top, self.px(lay::BAR_H));
        }
    }

    /// 조합 중인 글자를 확정, Enter·Esc처럼 조합을 끝내는 키가 왔을 때
    pub fn complete_composition(&mut self, popup: &Popup) {
        if self.typing && self.model.search.finish(self.hwnd) {
            self.requery(popup);
        }
    }

    /// 친 글이 바뀜: 글은 바로 보이고 목록은 검색창처럼 입력이 멈춘 뒤에 바뀜 (`queue_search`)
    /// 설정에서 치면 검색창 설정처럼 바로 찾고 그 글로 목록으로 돌아감
    fn requery(&mut self, popup: &Popup) {
        self.queue_search();
        if self.settings {
            self.search_now(popup);
            if !self.model.search.searched.is_empty() {
                self.toggle_settings(popup);
                return self.render(popup);
            }
        }
        // 목록은 찾을 때 맞춰서 여기선 친 글만 다시 그림
        self.repaint();
    }

    fn queue_search(&mut self) {
        self.caret_t0 = Instant::now();
        popup::queue_search(self.hwnd, self.model.search.changed());
    }

    /// 목록을 친 글에 맞춤, 입력이 멈출 때 (`TIMER_SEARCH`)
    pub fn search_now(&mut self, popup: &Popup) {
        unsafe {
            let _ = KillTimer(Some(self.hwnd), popup::TIMER_SEARCH);
        }
        if !self.model.browsing() || !self.model.search.commit() {
            return;
        }
        // 읽은 곡 안에서만, 고친 값으로 줄이 새로 생겨도 그 곡이면 걸림
        self.model.search.run(popup, popup.mode_choice, self.model.scan.songs.keys().copied());
        self.model.hover = None;
        self.render(popup);
    }
}

/// 게임이 앞에 있음, 다 읽은 뒤 확인 창을 띄워도 되는지
fn game_front() -> bool {
    crate::game_front()
}

/// 가운데 창 배율, 바·판·상세 판과 아래에 잡아 둔 게임 글자 줄이 작업 영역 `area`에 다 들어가는 데까지만
/// 창 여백 (그림자 자리)은 작업 영역 밖으로 나가도 됨
fn panel_scale(scale: f32, area: RECT) -> f32 {
    let w = lay::W + lay::GAP + DETAIL_W;
    let h = lay::BAR_H + lay::GAP + lay::EXCLUDE_TOP + lay::PAD * 2.0 + lay::ROW_H * CONFIRM_ROWS as f32 + lay::CHIP_H + lay::CHIP_GAP;
    scale.min((area.right - area.left) as f32 / w).min((area.bottom - area.top) as f32 / h)
}

/// 바 오른쪽 폭 `w`인 글 버튼 자리, 보기 전환은 검색창 채보 칸과 같은 폭
/// 위·아래·오른쪽을 바에서 같은 8만큼 들여 잡음
/// 가운데 기준으로 잡으면 높이가 홀수인 바(1.5배)에서 위·아래만 반 픽셀 어긋나 가장자리가 번짐
fn view_slot(bar: D2D_RECT_F, w: f32, s: f32) -> D2D_RECT_F {
    let px = |v: f32| (v * s).round();
    D2D_RECT_F { left: bar.right - px(8.0) - px(w), top: bar.top + px(8.0), right: bar.right - px(8.0), bottom: bar.bottom - px(8.0) }
}

pub(crate) fn inside(r: &D2D_RECT_F, (x, y): (f32, f32)) -> bool {
    x >= r.left && x < r.right && y >= r.top && y < r.bottom
}

/// 판 자리 `r`을 창 변환 `win`으로 옮긴 자리, 합성기 빛을 판에 맞출 때 씀
fn moved(win: &Matrix3x2, r: D2D_RECT_F) -> D2D_RECT_F {
    rect(r.left * win.M11 + win.M31, r.top * win.M22 + win.M32, r.right * win.M11 + win.M31, r.bottom * win.M22 + win.M32)
}

/// 창 머리와 등록이 끝난 알림의 배지
pub(crate) fn head_badge(model: &Model) -> toast::Badge {
    match &model.phase {
        Phase::Uploading { done, total } => toast::Badge::progress(*done, *total),
        Phase::Confirm if model.awaiting() => toast::Badge::Progress(0.0),
        Phase::Confirm if model.records == Records::Failed || model.stopped.is_some() => toast::Badge::Failed,
        _ if model.outcome().is_some_and(|(_, skipped)| skipped > 0) => toast::Badge::Warning,
        _ => toast::Badge::Done,
    }
}

/// 연달아 들어오는 진행률은 목표만 갱신함
/// `rest`면 이미 본 결과라 바뀌는 움직임 없이 끝 모습
fn sync_head(head: &mut BadgeMotion, badge: toast::Badge, opening: bool, rest: bool) {
    let snap = opening || !matches!(head.badge, toast::Badge::Progress(_));
    if !opening && (head.end_at.is_some() || head.filling() && matches!(badge, toast::Badge::Progress(_))) && head.badge != badge {
        head.swap();
    }
    head.set(badge, snap);
    if rest {
        head.rest();
    }
}

fn cell_rate_text(score: u32) -> String {
    let rate = score / 100;
    format!("{}.{:02}", rate / 100, rate % 100)
}

fn cell_badge(cell: Cell) -> Option<Badge> {
    match cell {
        Cell::Verified { score, max_combo } => varchive::Record::from_rate((score / 100) as u16, max_combo).badge(),
        _ => None,
    }
}

/// 상세 판의 그리기와 클릭 판정에 같은 칸 간격을 씀
fn cell_rect(r: D2D_RECT_F, s: f32, mode: usize, diff: usize) -> D2D_RECT_F {
    let px = |v: f32| (v * s).round();
    let x = r.left + px(lay::INSET + LABEL_W + lay::CHIP_GAP) + (px(CELL_W) + px(lay::CHIP_GAP)) * mode as f32;
    let y = r.top + px(GRID_TOP + HEAD_ROW_H + HEAD_GAP) + (px(lay::CHIP_H) + px(lay::CHIP_GAP)) * diff as f32;
    rect(x, y, x + px(CELL_W), y + px(lay::CHIP_H))
}

/// 줄에 쓸 재킷과 레이트에 붙는 배지
pub(crate) type Pictures<'a> = (Option<&'a ID2D1Bitmap1>, Option<&'a Badges>);

/// 줄 하나: 재킷, 모드·제목과 이전·새 레이트, 오른쪽 칸에 층수·난이도와 오른 만큼
/// `left`는 줄 강조 왼쪽, `right`는 오른쪽 칸 오른쪽 끝, `a`는 불투명도
pub(crate) fn draw_row(p: &Paint, pictures: Pictures, left: f32, y: f32, right: f32, look: &RowLook, a: f32) -> WinResult<()> {
    draw_row_live(p, pictures, (left, y, right), look, a, false).map(|_| ())
}

/// 줄과 따로 움직이는 글의 자리
#[derive(Clone, Copy)]
pub(crate) struct Loose {
    /// 판정 이름의 왼쪽
    pub name: f32,
    /// 오른쪽 아래 글의 칸 너비
    pub gain: f32,
    /// 두 글의 기준선
    pub base: f32,
}

/// `draw_row`와 같고 따로 움직이는 글은 자리만 돌려줌: 판정 이름 (`draw_judge`), `rolls`면 오른쪽 아래 글도 (`draw_gain`)
pub(crate) fn draw_row_live(p: &Paint, (jacket, badges): Pictures, (left, y, right): (f32, f32, f32), look: &RowLook, a: f32, rolls: bool) -> WinResult<Loose> {
    let g = p.g;
    let slot = popup::jacket_slot(p.s, left, y);
    popup::draw_cover(g, jacket, &slot, a)?;
    let ink = |c: D2D1_COLOR_F| g.brush(white(alpha_step(c.a * a)));
    let (text_b, sub_b, faint_b) = (ink(TEXT)?, ink(SUB)?, ink(FAINT)?);
    let (floor_w, chart_w) = (p.measure(&look.floor, &p.f.small), p.measure(&look.chart, &p.f.item_bold));
    // 층수나 못 올린 이유가 오른쪽 칸보다 길면 그만큼 글 자리를 줄임
    let end_w = p.px(lay::PLAYLIST_LEVEL_W).max((floor_w + chart_w).max(p.measure(&look.gain, &p.f.sub)).ceil());
    let text_r = right - end_w - p.px(8.0);
    let marked = look.marks != [None; 2];
    let (sub, tail) = if marked {
        ("", None)
    } else if look.lit > 0 { ("", Some((look.sub.as_str(), look.lit))) } else { (look.sub.as_str(), None) };
    let gain = Some(look.gain.as_str()).filter(|g| !g.is_empty());
    let mode = look.mode.label();
    let (x, gap) = (slot.rect.right + p.px(lay::JACKET_GAP), p.px(lay::CHIP_GAP));
    let mut bases = p.draw_row_text(left, y, text_r, (&look.title, p.measure(mode, &p.f.small) + gap), sub, tail, (&text_b, &sub_b))?;
    let mut end = x + p.measure(&look.sub, &p.f.sub);
    if marked {
        (end, bases.1) = popup::draw_rates(g, &p.f.sub, (&look.sub, look.marks), badges, (x, y + p.px(lay::SUB_Y)), p.s, (&sub_b, &text_b, a))?;
    }
    draw_mark(p, mode, x, (bases.0, &p.f.title), &sub_b)?;
    // 난이도는 기준선이 정수 픽셀에 붙음, 붙은 자리에서 빼야 반올림이 겹쳐 1픽셀 내려앉지 않음
    draw_mark(p, &look.floor, right - chart_w - floor_w, (bases.0.round(), &p.f.item_bold), &faint_b)?;
    p.draw_row_end(right, end_w, bases, &look.chart, gain.filter(|_| !rolls), (&text_b, &faint_b))?;
    Ok(Loose { name: end + gap, gain: end_w, base: bases.1 })
}

/// `right`에 붙는 오른쪽 아래 글, 숫자가 바뀔 때 구름 (프레임 번호와 같이)
pub(crate) fn draw_gain(p: &Paint, (live, frame): (&mut LiveText, u64), look: &RowLook, right: f32, at: Loose, a: f32) -> WinResult<()> {
    live.show(&look.gain, false, 0, frame);
    let pen = Pen { g: p.g, font: &p.f.sub, scale: p.s, tones: &[white(alpha_step(FAINT.a * a))], width: at.gain, align: Align::Right };
    unsafe { live.draw(&pen, gfx::pt(right - at.gain, live_text::top_of(p.g, &p.f.sub, at.base)?)) }
}

/// 레이트 뒤의 판정 이름, `band`는 지나가는 빛 띠 자리
pub(crate) fn draw_judge(p: &Paint, judge: Glow, (x, base): (f32, f32), a: f32, band: f32) -> WinResult<()> {
    let name = judge.judge_tag();
    let lit = live_text::band_brush(p.g, (x, p.measure(name, &p.f.small)), judge.judge_text(), band)?;
    unsafe { lit.SetOpacity(a) };
    draw_mark(p, name, x, (base, &p.f.sub), &lit)
}

/// 모드와 층수와 판정, 옆의 큰 글 `beside`와 대문자 가운데 높이가 같음
fn draw_mark(p: &Paint, text: &str, x: f32, (base, beside): (f32, &IDWriteTextFormat), b: &ID2D1Brush) -> WinResult<()> {
    let l = p.g.layout(text, &p.f.small, p.px(lay::W), p.px(16.0))?;
    unsafe {
        let up = (beside.GetFontSize() - p.f.small.GetFontSize()) * popup::CAP_H / 2.0;
        p.g.dc.DrawTextLayout(gfx::pt(x, base - up - popup::baseline(&l)), &l, b, D2D1_DRAW_TEXT_OPTIONS_NONE);
    }
    Ok(())
}

/// 위쪽이 `y`인 곡 줄 위에 붙는 승급 줄의 티어 그림 자리
pub(crate) fn emblem_at(p: &Paint, left: f32, y: f32) -> (f32, f32) {
    let (r, size) = (popup::jacket_slot(p.s, left, y - p.px(lay::ROW_H)).rect, p.px(tier::SIZE));
    ((r.left + r.right - size) / 2.0, (r.top + r.bottom - size) / 2.0)
}

/// 위쪽이 `y`인 곡 줄에 붙는 줄들: 위에 승급, 아래에 이룬 것
/// 도는 티어 그림이 있으면 (`emblem`) 그 자리 (`emblem_at`)를 비워 둠
pub(crate) fn draw_feats(p: &Paint, emblem: bool, left: f32, y: f32, right: f32, look: &RowLook, a: f32) -> WinResult<()> {
    let g = p.g;
    let ink = |c: D2D1_COLOR_F| g.brush(white(alpha_step(c.a * a)));
    let (text_b, sub_b, faint_b) = (ink(TEXT)?, ink(SUB)?, ink(FAINT)?);
    let slot = popup::jacket_slot(p.s, left, y - p.px(lay::ROW_H));
    let x = slot.rect.right + p.px(lay::JACKET_GAP);
    if let Some([from, to]) = &look.feats.promotion {
        if !emblem {
            unsafe { g.dc.FillRoundedRectangle(&slot, &g.brush(white(alpha_step(FILL_HOVER * a)))?) };
            popup::draw_centered(g, &p.f.sub, slot.rect, "–", white(alpha_step(SUB.a * a)))?;
        }
        let y = y - p.px(lay::ROW_H);
        let (mode, points) = (look.mode.label(), to.points_text());
        let (title, sub) = (format!("{} → {}", from.name, to.name), format!("티어 점수 {} → {points}", from.points_text()));
        let indent = p.measure(mode, &p.f.small) + p.px(lay::CHIP_GAP);
        let bases = p.draw_row_text(left, y, right, (&title, indent), "", Some((&sub, points.len())), (&text_b, &sub_b))?;
        draw_mark(p, mode, x, (bases.0, &p.f.title), &sub_b)?;
    }
    let mut top = y + p.px(lay::SUB_Y);
    for feat in &look.feats.lines {
        top += feat_h(p.px(lay::ROW_H));
        let branch = "ㄴ ";
        let line = |text: &str, x: f32, b: &ID2D1Brush| -> WinResult<()> {
            let l = g.layout(text, &p.f.sub, (right - x).max(0.0), p.px(16.0))?;
            unsafe { g.dc.DrawTextLayout(gfx::pt(x, top), &l, b, D2D1_DRAW_TEXT_OPTIONS_NONE) };
            Ok(())
        };
        line(branch, x, &faint_b)?;
        line(&feat.text(look.mode), x + p.measure(branch, &p.f.sub), &sub_b)?;
    }
    Ok(())
}
