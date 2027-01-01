//! DM PICKER: DJMAX RESPECT V 곡 검색기

// 릴리스 빌드는 콘솔 창 없이 실행
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod account_file;
mod anim;
mod auto_record;
mod ban_pick;
mod beam;
mod blob;
mod board;
mod board_filter;
mod catalog;
mod client;
mod count_tabs;
mod day;
mod driver;
use driver::music_data;
mod edit;
mod fail_log;
mod gfx;
mod hands;
mod history;
mod hotkey;
mod http;
mod icons;
mod keywords;
mod kind_menu;
mod link;
mod live_text;
mod menu;
mod mirror;
mod music;
mod pace;
mod pick_bar;
mod played;
mod playlist;
mod popup;
mod presets;
mod recent_filter;
mod record_filter;
mod replace;
mod rise;
mod scene;
mod scores;
mod scroll;
mod shots;
mod side;
mod song_notes;
mod song_page;
mod stats;
mod swipe;
mod sys;
mod tier;
mod toast;
mod traits;
mod tray;
mod update;
mod varchive;
use varchive::upload;

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use dmpicker_engine::{capture, input, ScreenKind};
use windows::core::{w, Result, HSTRING};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::Com::{CoInitializeEx, COINIT_APARTMENTTHREADED};
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::Input::Ime::ISC_SHOWUICOMPOSITIONWINDOW;
use windows::Win32::UI::Input::KeyboardAndMouse::{RegisterHotKey, UnregisterHotKey, HOT_KEY_MODIFIERS, MOD_NOREPEAT, VIRTUAL_KEY};
use windows::Win32::UI::WindowsAndMessaging::*;

use hotkey::Hotkey;
use popup::{Action, Popup};
use toast::{Badge, Toast};

/// 사용자에게 보이는 이름: 창 제목, 오류 창, 트레이 툴팁, 시작 시 실행 값 이름
const APP_NAME: &str = "DM PICKER";
const HOTKEY_ID: i32 = 1;
const TIMER_FOREGROUND: usize = 1; // 검색창 창의 타이머, popup.rs의 TIMER_CARET (2)·TIMER_FOCUS (3)·TIMER_SEARCH (4)도 같은 창
const WM_APP_STATUS: u32 = WM_APP + 1;
/// 단축키 뒤 화면 확인이 끝남 (`request_open`)
const WM_APP_OPEN: u32 = WM_APP + 2;
/// 빌린 채로 받은 검색창 비활성, 기본 처리는 이미 했고 앱 처리만 뒤로 미룸
const WM_APP_INACTIVE: u32 = WM_APP + 4;
const WM_APP_CLIENT_ACTIVE: u32 = WM_APP + 8;

/// 작업 스레드가 올리고 UI 스레드가 알림에 띄우는 상태 문구
struct Status {
    text: String,
    badge: Badge,
    secs: Option<f32>,
}

struct App {
    popup: Popup,
    side: side::Window,
    music: music::Jobs,
    auto: auto_record::Jobs,
    ban_pick: ban_pick::Window,
    played: played::Played,
    client: client::Window,
    menu: menu::Window,
    choosing_file: bool,
    toast: Toast,
    tray: tray::Tray,
    hotkey_on: bool,
    refs: Option<Arc<dmpicker_engine::RefSet>>,
    titles: Arc<HashMap<u32, String>>,
    store: PathBuf,
    status: Arc<Mutex<VecDeque<Status>>>,
    job: Option<(Arc<AtomicBool>, std::thread::JoinHandle<()>)>, // 실행 중인 작업과 취소 플래그
    retired_jobs: Vec<std::thread::JoinHandle<()>>,
    initial_refs: Option<std::thread::JoinHandle<update::Startup>>,
    updates: update::Updater,
    replace: Option<replace::Job>,
    /// 곡 이동 중 화면이 저장된 목록과 달랐음
    /// 새 목록이 저장되거나 다음 이동이 도착할 때까지 검색창에서 다시 인식을 권함
    stale: Arc<AtomicBool>,
    /// 단축키를 눌러 검색창을 열지 화면을 확인하는 중, 그동안 누른 단축키는 무시함
    peeking: bool,
    peeked: Arc<Mutex<Peeked>>,
    /// 지금 검색창을 연 선곡 화면, 첫 데이터를 넣을 때 고를 수 있는 곡을 다시 계산
    open_kind: Option<ScreenKind>,
    playlists: playlist::Loader,
    records: varchive::Loader,
    /// 못 읽은 설정 파일을 기본값으로 덮어쓰면 프리셋·검색 제외 목록을 잃어서 이번 실행 동안 저장 안 함
    settings_unreadable: bool,
    /// 레이트 휠 한 칸마다 저장을 시도해서 막았다는 알림은 한 번만
    settings_noted: bool,
}

/// 고를 곡 목록은 선곡 화면에서만 필요함
type Peeked = Option<(driver::Peek, Option<HashSet<u32>>)>;

thread_local! {
    // 종료 때 앱을 해제하지 않도록 누출한 참조만 보관
    static APP: Cell<Option<&'static RefCell<App>>> = const { Cell::new(None) };
    static POPUP: Cell<HWND> = const { Cell::new(HWND(std::ptr::null_mut())) };
    static SIDE: Cell<HWND> = const { Cell::new(HWND(std::ptr::null_mut())) };
    static CLIENT: Cell<HWND> = const { Cell::new(HWND(std::ptr::null_mut())) };
}

/// 아직 초기화 전이거나 이미 빌린 상태면 건너뜀
fn with_app<R>(f: impl FnOnce(&mut App) -> R) -> Option<R> {
    let cell = APP.with(Cell::get)?;
    let mut guard = cell.try_borrow_mut().ok()?;
    Some(f(&mut guard))
}

fn frame_wait(quick: bool, spent: std::time::Duration) -> std::time::Duration {
    let fps = if quick { gfx::MAX_FPS } else { gfx::TOAST_MAX_FPS };
    let interval = std::time::Duration::from_nanos(1_000_000_000u64.div_ceil(fps as u64));
    let left = interval.saturating_sub(spent);
    // 주사율 그대로 그릴 땐 1ms 미만을 더 기다리면 화면 맞춤을 놓칠 수 있음
    if quick && left < std::time::Duration::from_millis(1) { std::time::Duration::ZERO } else { left }
}

fn store_dir() -> PathBuf {
    std::env::var("APPDATA").map(PathBuf::from).unwrap_or_else(|_| PathBuf::from(".")).join("DmPicker")
}

fn data_dir() -> std::io::Result<PathBuf> {
    let exe = std::env::current_exe()?;
    Ok(exe.parent().ok_or_else(|| std::io::Error::other("missing executable directory"))?.join("data"))
}

/// 게임이 앞에 있음
fn game_front() -> bool {
    capture::find_game_window().is_some_and(input::is_foreground)
}

fn sync_hotkey(a: &mut App) {
    // 등록 창이 숨은 동안 다른 프로그램에서 같은 단축키를 눌러도 등록이 취소되지 않게
    let busy = !a.side.away && a.job.as_ref().is_some_and(|(_, h)| !h.is_finished());
    let want = a.popup.visible || game_front() || busy || unsafe { GetForegroundWindow() } == a.side.hwnd;
    if want && !a.hotkey_on {
        a.hotkey_on = register_hotkey(a.popup.hwnd, a.popup.hotkey);
    } else if !want && a.hotkey_on {
        unsafe {
            let _ = UnregisterHotKey(Some(a.popup.hwnd), HOTKEY_ID);
        }
        a.hotkey_on = false;
    }
}

/// 단축키를 검색창 창에 등록, 다른 프로그램이 쓰고 있으면 false
fn register_hotkey(hwnd: HWND, hk: Hotkey) -> bool {
    unsafe { RegisterHotKey(Some(hwnd), HOTKEY_ID, HOT_KEY_MODIFIERS(hk.mods.0 | MOD_NOREPEAT.0), hk.vk.0 as u32) }.is_ok()
}

/// 검색창에서 받은 단축키로 바꿈, 다른 프로그램이 쓰고 있으면 지금 단축키를 되돌리고 false
fn change_hotkey(a: &mut App, hk: Hotkey) -> bool {
    let hwnd = a.popup.hwnd;
    if a.hotkey_on {
        unsafe {
            let _ = UnregisterHotKey(Some(hwnd), HOTKEY_ID);
        }
    }
    if register_hotkey(hwnd, hk) {
        a.hotkey_on = true;
        return true;
    }
    a.hotkey_on = a.hotkey_on && register_hotkey(hwnd, a.popup.hotkey);
    false
}

/// 트레이 메뉴: 단축키를 기본값으로 되돌려 저장, 기본값도 다른 프로그램이 쓰고 있으면 알리고 그대로 둠
fn reset_hotkey(a: &mut App) {
    let hk = Hotkey::DEFAULT;
    if change_hotkey(a, hk) {
        a.popup.hotkey = hk;
        if save_settings(a) {
            a.toast.show(&format!("단축키를 {}로 복원", hk.label()), Badge::None, Some(2.0));
        }
    } else {
        a.toast.show(&format!("다른 프로그램이 {} 사용 중", hk.label()), Badge::None, Some(3.0));
    }
}

/// 아무 스레드에서나 상태 문구를 올림, 100 % 바로 뒤에 완료가 와도 100 %를 빠뜨리지 않게 차례로 쌓아 둠
fn post_status(slot: &Arc<Mutex<VecDeque<Status>>>, hwnd: isize, text: impl Into<String>, badge: Badge, secs: Option<f32>) {
    let text = text.into();
    println!("STATUS {text}");
    slot.lock().unwrap().push_back(Status { text, badge, secs });
    sys::notify(hwnd, WM_APP_STATUS);
}

/// 선곡 목록이나 성과 화면에서만 열어 플레이 중에 포커스를 뺏지 않음
/// 화면 확인과 고를 곡 읽기는 작업 스레드에서, 끝나면 `WM_APP_OPEN`
/// 목록이 안 보이면 아무것도 안 함
fn request_open(a: &mut App) {
    if a.peeking {
        return;
    }
    // 닫히는 중인 검색창·성과 창이 화면 캡처에 섞이지 않게 바로 숨기고 포커스를 게임에 돌려줌
    let popup = a.popup.visible;
    if popup {
        a.popup.hide_now();
        a.updates.closed();
    }
    if a.side.hide_now() || popup {
        // 숨긴 창이 다시 합성된 화면에서 빠질 때까지
        unsafe {
            let _ = windows::Win32::Graphics::Dwm::DwmFlush();
        }
        if let Some(game) = capture::find_game_window() {
            input::request_foreground(game);
        }
    }
    a.peeking = true;
    let (slot, hwnd) = (a.peeked.clone(), a.popup.hwnd.0 as isize);
    let (store, titles) = (a.store.clone(), a.titles.clone());
    std::thread::spawn(move || {
        let _done = Done(hwnd);
        let t0 = std::time::Instant::now();
        let kind = driver::peek();
        eprintln!("peek: {kind:?} ({} ms)", t0.elapsed().as_millis());
        *slot.lock().unwrap() = kind.map(|screen| {
            let owned = match &screen {
                driver::Peek::List(k) => driver::searchable(&store, *k, &titles),
                driver::Peek::Music { .. } | driver::Peek::Guest => None,
            };
            (screen, owned)
        });
    });
}

/// drop될 때 검색창 창에 `WM_APP_OPEN`을 보냄, 확인 스레드가 도중에 끝나도 `peeking`이 풀리게
struct Done(isize);

impl Drop for Done {
    fn drop(&mut self) {
        sys::notify(self.0, WM_APP_OPEN);
    }
}

/// 새 취소 플래그로 `f`를 작업 스레드에서 실행 (돌던 작업은 취소)
fn spawn_job(a: &mut App, f: impl FnOnce(&AtomicBool, &dyn Fn(&str, Badge, Option<f32>)) + Send + 'static) {
    if let Some((c, handle)) = a.job.take() {
        c.store(true, Ordering::Relaxed);
        a.retired_jobs.push(handle);
    }
    let cancel = Arc::new(AtomicBool::new(false));
    let flag = cancel.clone();
    let slot = a.status.clone();
    let hwnd = a.popup.hwnd.0 as isize;
    let handle = std::thread::spawn(move || {
        eprintln!("job: thread started");
        let say = |t: &str, b: Badge, s: Option<f32>| post_status(&slot, hwnd, t, b, s);
        f(&cancel, &say);
    });
    a.job = Some((flag, handle));
}

fn settings_path() -> PathBuf {
    store_dir().join("settings.json")
}

/// 없는 파일은 처음 켠 것, 못 읽은 파일은 false (덮어쓰면 프리셋·검색 제외 목록을 잃음)
fn load_settings(p: &mut Popup, path: &std::path::Path) -> bool {
    let raw = match std::fs::read(path) {
        Ok(raw) => raw,
        Err(e) => return e.kind() == std::io::ErrorKind::NotFound,
    };
    let Some(v) = serde_json::from_slice::<serde_json::Value>(&raw).ok().filter(serde_json::Value::is_object) else { return false };
    apply_settings(p, &v);
    true
}

/// 설정 파일 내용을 검색창에 넣음, 없거나 못 읽는 값은 그대로 (1.0.0 파일엔 keep_query·show_dlc가 없음)
/// 필터·프리셋·조회 토큰은 없거나 못 읽으면 기본값
fn apply_settings(p: &mut Popup, v: &serde_json::Value) {
    p.auto_record = v["auto_record"].as_bool().unwrap_or(false);
    p.auto_member = v["auto_member"].as_u64();
    p.auto_kinds = auto_record::Kind::ALL.map(|kind| v["auto_kinds"][kind.key()].as_bool().unwrap_or(true));
    // 값이 없는 옛 파일은 버서스 설정을 따름
    p.auto_hard_max = v["auto_hard_max"].as_bool().unwrap_or(p.auto_kinds[auto_record::Kind::Versus as usize]);
    p.record_filter = record_filter::Options::from_json(&v["filter"]);
    p.load_presets(&v["presets"]);
    p.records.set_token(v["varchive_token"].as_str().unwrap_or_default());
    p.account_path = v["account_path"].as_str().filter(|s| !s.is_empty()).map(PathBuf::from);
    p.music_count = v["music_count"].as_u64().unwrap_or_default() as usize;
    p.music_uploaded_at = v["music_uploaded_at"].as_u64().unwrap_or_default();
    p.music_tabs = v["music_tabs"].as_u64().unwrap_or_default() as usize;
    if let Some(m) = v["mode"].as_str().and_then(dmpicker_search::Mode::from_label) {
        p.mode_choice = m;
    }
    if let Some(d) = v["diff"].as_str().and_then(dmpicker_search::Diff::from_label) {
        p.diff_choice = d;
    }
    if let Some(k) = v["hotkey"].as_str().and_then(Hotkey::parse) {
        p.hotkey = k;
    }
    p.keep_query = v["keep_query"].as_bool().unwrap_or(p.keep_query);
    p.show_dlc = v["show_dlc"].as_bool().unwrap_or(p.show_dlc);
    p.glass = v["glass"].as_bool().unwrap_or(p.glass);
    p.menu_folded = v["menu_folded"].as_bool().unwrap_or(false);
    p.broadcast = v["broadcast"].as_bool().unwrap_or(false);
    p.animate = v["animate"].as_bool().unwrap_or(true);
    p.random_toast = v["random_toast"].as_bool().unwrap_or(true);
    p.low_toast = v["low_toast"].as_bool().unwrap_or(false);
    p.close_to_tray = v["close_to_tray"].as_bool().unwrap_or(true);
    p.screenshots = v["screenshots"].as_bool().unwrap_or(false);
    p.hide_names = v["hide_names"].as_bool().unwrap_or(false);
    p.hidden_names = ["hide_mine", "hide_others"].map(|key| v[key].as_bool().unwrap_or(true));
    p.ban_pick = v["ban_pick"].as_bool().unwrap_or(false);
    p.played = v["played"].as_bool().unwrap_or(false);
    if let Some(codes) = v["hidden_dlc"].as_array() {
        p.set_hidden_dlc(codes.iter().filter_map(|code| code.as_str().map(str::to_owned)).collect());
    }
    if let Some(ids) = v["hidden_songs"].as_array() {
        p.set_hidden_songs(ids.iter().filter_map(|id| id.as_u64().and_then(|id| u32::try_from(id).ok())).collect());
    }
}

fn settings_json(p: &Popup) -> serde_json::Value {
    let auto_kinds: serde_json::Map<_, _> = auto_record::Kind::ALL.iter().map(|&kind| (kind.key().into(), p.auto_kinds[kind as usize].into())).collect();
    let mut hidden_dlc: Vec<_> = p.hidden_dlc().iter().collect();
    hidden_dlc.sort();
    let mut hidden_songs: Vec<_> = p.hidden_songs().iter().collect();
    hidden_songs.sort();
    serde_json::json!({ "mode": p.mode_choice.label(), "diff": p.diff_choice.label(), "hotkey": p.hotkey.label(), "keep_query": p.keep_query, "show_dlc": p.show_dlc, "glass": p.glass, "hidden_dlc": hidden_dlc, "hidden_songs": hidden_songs, "varchive_token": p.records.token,
        "auto_record": p.auto_record, "auto_member": p.auto_member, "auto_kinds": auto_kinds, "auto_hard_max": p.auto_hard_max, "screenshots": p.screenshots, "hide_names": p.hide_names, "hide_mine": p.hidden_names[0], "hide_others": p.hidden_names[1], "ban_pick": p.ban_pick, "played": p.played, "account_path": p.account_path, "music_count": p.music_count, "music_uploaded_at": p.music_uploaded_at, "music_tabs": p.music_tabs, "menu_folded": p.menu_folded, "broadcast": p.broadcast, "animate": p.animate, "random_toast": p.random_toast, "low_toast": p.low_toast, "close_to_tray": p.close_to_tray, "filter": p.record_filter.json(), "presets": p.presets_json() })
}

/// 게임만 앞에 있을 때는 늦게 온 답을 저장한 것이라, 곡을 치는 중에 뜰 수 있음
fn save_failed(a: &mut App, note: &str) {
    if !game_front() || a.popup.visible || a.side.model.visible() {
        a.toast.show(note, Badge::None, Some(3.0));
    }
}

/// 저장하지 못하면 알림 (다시 켜면 예전 값으로 돌아감)
fn save_settings(a: &mut App) -> bool {
    a.popup.take_filter_changed();
    if a.settings_unreadable {
        if !std::mem::replace(&mut a.settings_noted, true) {
            a.toast.show("설정 저장 실패\n설정 파일을 읽지 못했어요", Badge::None, Some(3.0));
        }
        return false;
    }
    let ok = sys::save_file(&settings_path(), settings_json(&a.popup).to_string().as_bytes()).is_ok();
    if !ok {
        save_failed(a, "설정 저장 실패");
    }
    ok
}

fn nav_mode(m: dmpicker_search::Mode) -> dmpicker_nav::ButtonMode {
    match m {
        dmpicker_search::Mode::B4 => dmpicker_nav::ButtonMode::B4,
        dmpicker_search::Mode::B5 => dmpicker_nav::ButtonMode::B5,
        dmpicker_search::Mode::B6 => dmpicker_nav::ButtonMode::B6,
        dmpicker_search::Mode::B8 => dmpicker_nav::ButtonMode::B8,
    }
}

/// 검색창이 앞에 있을 때만 포커스를 게임에 돌려줄 수 있음
fn return_to_game(a: &mut App) {
    a.popup.hide();
    a.updates.closed();
    if let Some(game) = capture::find_game_window() {
        input::request_foreground(game);
    }
}

/// 작업에 필요한 걸 돌려주고, 재킷 참조를 불러오는 중이면 알린 뒤 None
fn hand_over(a: &mut App) -> Option<driver::Ctx> {
    return_to_game(a);
    let Some(refs) = a.refs.clone() else {
        a.toast.show("준비 중\n잠시 뒤 다시 시도해 주세요", Badge::None, Some(2.0));
        return None;
    };
    Some(driver::Ctx { refs, jackets: a.popup.jacket_dir().to_path_buf(), store: a.store.clone(), titles: a.titles.clone(), hotkey: a.popup.hotkey })
}

/// `playlist_id`는 플레이리스트 결과에서 골랐을 때 그 플레이리스트
fn on_pick(a: &mut App, id: u32, chart: Option<(dmpicker_search::Mode, dmpicker_search::Diff)>, playlist_id: Option<String>, random: bool) {
    let name = a.titles.get(&id).cloned().unwrap_or_default();
    // 레벨 검색·플레이리스트에서 고른 패턴이면 그 채보, 아니면 설정대로 (설정은 안 바꿈)
    let (m, d) = chart.unwrap_or((a.popup.mode_choice, a.popup.diff_choice));
    let (mode, diff) = (nav_mode(m), d.index());
    println!("PICK {id} {name} ({} {})", m.label(), d.label());
    // 검색창이 아는 인식 곡 수로 거르지 않음, 작업이 저장된 목록을 읽음 (짐작은 낡았을 수 있음)
    let Some(ctx) = hand_over(a) else { return };
    if random {
        a.toast.show_random(&a.popup, id, &name);
    }
    // 이동을 시작한 곡만 히스토리에 남김, 플레이리스트에서 골랐으면 그 플레이리스트 줄로
    let entry = match playlist_id {
        Some(list) => playlist::Recent::Playlist { id: list, last: playlist::Pattern { title: id, mode: m, diff: d } },
        None => playlist::Recent::Song(id),
    };
    a.popup.remember_pick(entry);
    let (stale, hk) = (a.stale.clone(), a.popup.hotkey.label());
    spawn_job(a, move |cancel, say| match driver::run_pick(&ctx, id, mode, diff, cancel) {
        driver::JobResult::Arrived { presses, ms, diff_note } => {
            stale.store(false, Ordering::Relaxed);
            println!("ARRIVED {name} ({presses} keys, {ms} ms)");
            if let Some(n) = diff_note {
                say(&n, Badge::None, Some(3.0));
            }
        }
        driver::JobResult::NotFound => say(&format!("내 목록에서 찾지 못한 곡\n{name}, 다시 인식해 보세요"), Badge::None, Some(3.0)),
        driver::JobResult::NeedScan => say(&format!("{}\n{hk} → {}", popup::SCAN_REQUIRED, popup::START_SCAN), Badge::None, Some(3.0)),
        driver::JobResult::ListMismatch => {
            stale.store(true, Ordering::Relaxed);
            say(&format!("{}\n계정이나 DLC가 바뀌었다면 {hk} → {}", popup::LIST_MISMATCH, popup::RESCAN), Badge::None, Some(5.0))
        }
        // 이동을 시작한 곡은 히스토리에 이미 있음
        driver::JobResult::Touched(why) => say(&format!("{}\n히스토리에서 다시 고를 수 있어요", driver::stopped_line(why)), Badge::None, Some(3.0)),
        driver::JobResult::Cancelled => say("이동 취소", Badge::None, Some(2.0)),
        driver::JobResult::Scanned { .. } => {}
        driver::JobResult::Failed(e) => say(&format!("이동 실패\n{e}"), Badge::None, Some(5.0)),
    });
}

/// 단계별 인식 알림 문구
fn scan_status(s: driver::ScanStage) -> String {
    let head = match s {
        driver::ScanStage::Sorting => "곡 제목순 정렬 확인 중".to_string(),
        // 내림, 끝을 찾기 전엔 100 %가 안 나오게
        driver::ScanStage::Reading(_) => format!("곡 목록 인식 중 {}%", (s.fill() * 100.0) as u32),
        driver::ScanStage::FindingEnd => "목록 끝 확인 중".to_string(),
        driver::ScanStage::Rechecking(done, of) => format!("다시 확인 중 {done}/{of}"),
        driver::ScanStage::Checking(done, of, _) => format!("새 곡 자리 확인 중 {done}/{of}"),
    };
    format!("{head}\n{}", driver::READING_NOTE)
}

fn on_scan(a: &mut App) {
    let Some(ctx) = hand_over(a) else { return };
    let stale = a.stale.clone();
    a.toast.show(&scan_status(driver::ScanStage::Reading(0.0)), Badge::Progress(0.0), None);
    spawn_job(a, move |cancel, say| {
        // 화면과 안 맞던 목록은 자리 몇 군데만 봐선 못 고침
        let whole = stale.load(Ordering::Relaxed);
        let r = driver::run_scan(&ctx, whole, cancel, |s| say(&scan_status(s), Badge::Progress(s.fill()), None));
        match r {
            driver::JobResult::Scanned { entries, unknown, secs, added } => {
                stale.store(false, Ordering::Relaxed);
                let extra = if unknown > 0 { format!(" (확인 못 한 곡 {unknown}곡)") } else { String::new() };
                let found = match added {
                    Some(n) => format!("새 곡 {n}곡"),
                    None => format!("총 {entries}곡"),
                };
                say(&format!("인식 완료\n{found}, {secs:.0}초 걸렸어요{extra}"), Badge::Done, Some(3.0));
            }
            driver::JobResult::Touched(why) => say(&format!("인식 중단\n{why}"), Badge::Failed, Some(4.0)),
            driver::JobResult::Cancelled => say("인식 취소\n저장된 목록은 그대로예요", Badge::Failed, Some(3.0)),
            driver::JobResult::Failed(e) => say(&format!("인식 실패\n{e}"), Badge::Failed, Some(5.0)),
            _ => {}
        }
    });
}

/// 검색창이 돌려준 동작 처리, 그 뒤 검색창을 다시 그림
/// 브라우저 열기는 빌림 밖에서 하게 돌려줌
#[must_use]
fn on_action(a: &mut App, act: Action) -> Option<After> {
    let mut after = None;
    match act {
        Action::Pick(id, chart, random) => on_pick(a, id, chart, None, random),
        Action::PlaylistPick(id, pattern, random) => on_pick(a, pattern.title, Some((pattern.mode, pattern.diff)), Some(id), random),
        Action::Scan => on_scan(a),
        Action::Retry => retry_data(a),
        Action::Update => after = replace::start(a, true),
        Action::Hide => a.popup.hide(),
        Action::RefreshRecords => {
            request_records(a);
            let _ = a.popup.render();
        }
        Action::Link(button) => {
            after = press_link(a, button, a.side.hwnd);
            let _ = a.popup.render();
        }
        Action::Choice => {
            settings_chosen(a);
            let _ = a.popup.render();
        }
        Action::Hotkey(hk) => {
            let ok = change_hotkey(a, hk);
            a.popup.hotkey_result(hk, ok);
            if ok {
                save_settings(a);
            }
            let _ = a.popup.render();
        }
        Action::None => {
            if a.popup.visible {
                if let Err(e) = a.popup.render() {
                    eprintln!("render error: {e:?}");
                }
            }
        }
    }
    if !a.popup.is_open() { a.updates.closed(); }
    request_playlist(a);
    after
}

fn save_records(a: &mut App) {
    if let Err(note) = a.popup.records.save(&a.store.join(varchive::CACHE_FILE)) {
        save_failed(a, note);
    }
}

fn request_records(a: &mut App) {
    a.records.request(&mut a.popup.records, a.popup.hwnd);
}

/// 검색창이 플레이리스트 주소를 검색했으면 작업 스레드로 받아 오기 시작
/// 검색이 일어날 수 있는 곳 (동작 처리, 검색창 열기) 뒤마다 부름
fn request_playlist(a: &mut App) {
    if let Some(id) = a.popup.take_playlist_request() {
        a.playlists.request(id, a.popup.hwnd);
    }
}

fn jobs_busy(a: &App) -> bool {
    // 화면 확인 스레드가 도는 동안은 늘 `peeking`이라 스레드는 따로 안 봄
    a.peeking
        || a.job.as_ref().is_some_and(|(_, h)| !h.is_finished())
        || a.retired_jobs.iter().any(|h| !h.is_finished())
        || a.initial_refs.is_some()
}

fn reap_jobs(a: &mut App) {
    a.job.take_if(|(_, h)| h.is_finished());
    a.retired_jobs.retain(|h| !h.is_finished());
    if let Some(Ok(startup)) = a.initial_refs.take_if(|h| h.is_finished()).map(|h| h.join()) {
        if let Some(refs) = a.updates.initial_loaded(startup) {
            a.refs = Some(refs);
            auto_record::sync(a);
        }
    }
}

/// 지금 교체하면 Some(열린 검색창에 바로 넣음)
/// 받아 둔 데이터가 없던 첫 받기는 열린 검색창에도 바로 넣음, 그 밖엔 검색창이 닫힌 뒤 교체
fn apply_mode(had_data: bool, visible: bool, open: bool, busy: bool) -> Option<bool> {
    let fill = !had_data && open;
    (!busy && (!visible || fill)).then_some(fill)
}

/// 지금 바꿔도 되면 받아 둔 새 곡 데이터로 교체
fn apply_ready(a: &mut App) {
    let had_data = a.updates.active.has_data();
    let busy = jobs_busy(a);
    let Some(fill) = apply_mode(had_data, a.popup.visible || a.side.model.visible(), a.popup.is_open(), busy) else { return; };
    let Some(ready) = a.updates.take_ready() else { return; };
    let update::Ready { catalog, active, refs, titles, summary } = ready;
    let fill_with = if fill {
        Some(catalog)
    } else if let Err(catalog) = a.popup.replace_catalog(catalog) {
        a.updates.keep_ready(update::Ready { catalog: *catalog, active, refs, titles, summary });
        return;
    } else {
        None
    };
    a.side.forget_jackets();
    a.refs = active.has_data().then_some(refs);
    a.titles = titles;
    if !had_data && active.has_data() {
        driver::ensure_both(&a.store, &|id| a.titles.get(&id).cloned().unwrap_or_default());
    }
    if let Some(catalog) = fill_with {
        let owned = refill_owned(&a.store, a.open_kind, &a.titles);
        a.popup.fill_catalog(catalog, owned);
    }
    a.updates.applied(active, &summary);
    auto_record::sync(a);
    // 치던 검색어가 플레이리스트 주소면 새 목록으로 다시 받음
    if fill {
        request_playlist(a);
    }
}

/// 열린 검색창에 첫 데이터를 넣을 때 고를 수 있는 곡
/// 열 때는 제목이 없어 모르는 칸에 있을 수 있는 곡이 빠졌음, 새 제목과 이번 열기의 화면으로 다시 계산
fn refill_owned(store: &std::path::Path, kind: Option<ScreenKind>, titles: &HashMap<u32, String>) -> Option<HashSet<u32>> {
    kind.and_then(|k| driver::searchable(store, k, titles))
}

fn update_tick(a: &mut App) {
    reap_jobs(a);
    // 닫히는 애니메이션 중에도 검색창에서 시작한 받기는 멈춤
    if !a.popup.is_open() { a.updates.closed(); }
    a.updates.poll();
    apply_ready(a);
    start_update(a);
    replace::tick(a);
    sync_notices(a);
}

/// 형식 안내는 실제로 그린 뒤에만 기록
fn sync_notices(a: &mut App) {
    if a.popup.take_schema_seen() {
        a.updates.schema_notice_shown();
    }
    let version = a.updates.exe_notice.as_ref().map(|n| (n.text.clone(), n.schema.is_some()));
    let install = a.updates.install_state(auto_record::blocks_update(a));
    if a.popup.set_updates(a.updates.data_notice, version, a.updates.status_line(), install) && a.popup.visible {
        if let Err(e) = a.popup.render() {
            eprintln!("render error: {e:?}");
        }
    }
}

/// 곡 데이터 안내의 다시 시도
fn retry_data(a: &mut App) {
    let busy = jobs_busy(a);
    let refs = a.refs.clone();
    a.updates.retry(busy, refs);
    sync_notices(a);
}

/// 앱 시작의 첫 확인과 앱 창에서 누른 확인
fn start_update(a: &mut App) {
    let busy = jobs_busy(a);
    let refs = a.refs.clone();
    a.updates.started(busy, refs);
}

fn update_activated(a: &mut App) {
    let busy = jobs_busy(a);
    a.updates.activated(busy, a.refs.clone());
}

fn update_opened(a: &mut App) {
    if !a.popup.is_open() { return; }
    reap_jobs(a);
    a.updates.poll();
    start_update(a);
    // 지난 열기에 보인 형식 안내를 먼저 기록해야 이번 안내에서 빠짐
    if a.popup.take_schema_seen() {
        a.updates.schema_notice_shown();
    }
    let busy = jobs_busy(a);
    let refs = a.refs.clone();
    a.updates.opened(busy, refs);
    sync_notices(a);
}

fn show_update_notice(a: &mut App) {
    if !a.popup.is_open() || jobs_busy(a)
        || a.status.lock().map_or(true, |slot| !slot.is_empty()) { return; }
    if let Some(text) = a.updates.notice(a.popup.has_recognition()) {
        a.toast.show(&text, Badge::None, Some(4.0));
        a.updates.notice_shown();
    }
}

fn stop_updates(a: &mut App) {
    if let Some(handle) = a.initial_refs.take() { let _ = handle.join(); }
    a.updates.stop();
}

/// 데이터 작업은 끝날 때까지 기다림, 인식·이동은 누르던 키를 떼게 최대 1초만 기다림
fn stop_all(a: &mut App) {
    if let Some(job) = a.replace.take() { job.stop(); }
    a.popup.save_memo();
    a.client.rest_memo();
    a.client.save_memo(&mut a.popup);
    a.popup.library_mut().retry_memos();
    a.auto = auto_record::Jobs::default();
    if let Some((cancel, _)) = &a.job { cancel.store(true, Ordering::Relaxed); }
    stop_updates(a);
    if let Some((_, handle)) = a.job.take() {
        let t0 = std::time::Instant::now();
        while !handle.is_finished() && t0.elapsed() < std::time::Duration::from_secs(1) {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }
}

/// 트레이 메뉴 종료, 트레이에 안 남기는 창 닫기, Windows 종료·로그오프: 돌던 작업을 취소하고 아이콘을 지운 뒤 메시지 루프를 끝냄
fn quit(a: &mut App) {
    stop_all(a);
    a.tray.remove();
    unsafe { PostQuitMessage(0) };
}

/// 검색창 설정 시트에 있는 토글을 다른 곳에서 누름 (트레이 메뉴와 클라이언트 창)
pub(crate) fn flip(a: &mut App, toggle: popup::Toggle) {
    a.popup.set_toggle(toggle, !a.popup.toggle_value(toggle));
    settings_chosen(a);
}

/// 버서스와 래더 자리에는 노말 판정, 그 다음에는 하드와 맥스 판정
pub(crate) fn flip_kind(a: &mut App, i: usize) {
    let value = a.popup.auto_kinds.get_mut(i).unwrap_or(&mut a.popup.auto_hard_max);
    *value = !*value;
    settings_chosen(a);
}

/// 토글이나 고르는 값이 바뀜, 바로 적용하고 저장
fn settings_chosen(a: &mut App) {
    auto_record::settings_changed(a);
    a.toast.follow(&a.popup);
    save_settings(a);
}

/// V-Archive 연결 버튼, 어느 창에서 눌러도 같음, 누른 창은 부른 쪽이 다시 그림
/// `owner`는 파일 고르는 창을 띄울 창
pub(crate) fn press_link(a: &mut App, button: link::Button, owner: HWND) -> Option<After> {
    // 읽거나 등록하는 중에 계정이 바뀌면 남은 기록이 누구 것인지 어긋남
    if a.side.model.busy() || a.choosing_file {
        return None;
    }
    a.popup.link_rejected = None;
    match button {
        link::Button::Paste => match sys::clipboard_text(a.popup.hwnd).as_deref().and_then(link::token) {
            Some(token) => set_token(a, token),
            None => a.popup.link_rejected = Some((button, std::time::Instant::now())),
        },
        link::Button::DropToken => set_token(a, ""),
        link::Button::DropFile => set_account(a, None),
        link::Button::File => {
            // 고르는 동안 창이 포커스를 잃어도 안 닫힘
            a.choosing_file = true;
            return Some(After::Account(owner));
        }
    }
    None
}

/// 같은 토큰이면 다시 받기만 함
fn set_token(a: &mut App, token: &str) {
    if a.popup.records.token != token {
        a.popup.set_token(token);
        auto_record::sync(a);
        save_settings(a);
        save_records(a);
    }
    request_records(a);
}

fn set_account(a: &mut App, path: Option<PathBuf>) {
    set_account_path(&mut a.popup, &mut a.side.model, path);
    auto_record::sync(a);
    save_settings(a);
}

/// 창을 열거나 작업을 시작하기 전에 같은 경로의 파일도 다시 확인
fn recheck_account(a: &mut App) -> bool {
    a.popup.link_rejected = None;
    let path = a.popup.account_path.clone();
    let changed = set_account_path(&mut a.popup, &mut a.side.model, path);
    auto_record::sync(a);
    if changed {
        save_settings(a);
    }
    changed
}

/// 계정이 바뀌었으면 참
fn set_account_path(popup: &mut Popup, model: &mut side::Model, path: Option<PathBuf>) -> bool {
    // 전에 누구 것이었는지 모르면 다른 파일은 다른 계정으로 침
    let moved = popup.account_path != path && popup.account_no.is_none();
    popup.account_path = path;
    // 같은 자리 파일도 다른 회원 것으로 바뀌었으면 읽은 목록을 넘기지 않음, 같은 회원이면 자리가 달라도 그대로
    let changed = music::read_member(popup) || moved;
    if changed {
        *model = side::Model::default();
        popup.music_uploaded_at = 0;
        // 계정마다 가진 곡이 달라서 진행 고리를 앞 계정 곡 수로 어림하면 안 맞음
        popup.music_count = 0;
    }
    changed
}

fn account_chosen(a: &mut App, path: Option<PathBuf>) {
    a.choosing_file = false;
    // 클라이언트 창에서 고르는 사이 성과 등록 창에서 읽거나 등록하기 시작함
    if a.side.model.busy() {
        return;
    }
    // 계정이 바뀌면 모델이 비워져서 미리 봄
    let shown = a.side.model.visible();
    let first = a.side.model.phase == side::Phase::Card(side::Card::Account);
    if let Some(path) = path {
        // 다른 파일을 골랐으면 쓰던 연결을 그대로 둠
        if upload::read_account(&path).is_ok() {
            set_account(a, Some(path));
        } else {
            a.popup.link_rejected = Some((link::Button::File, std::time::Instant::now()));
        }
    }
    // 클라이언트 창에서 골랐으면 닫혀 있는 성과 등록 창을 열지 않음
    if shown {
        a.side.account_chosen(&a.popup, first);
    }
    client::sync(a);
}

/// 모달 대화상자에서도 창 메시지가 들어와 앱 빌림을 먼저 놓아야 함
enum After {
    Account(HWND),
    Open(String),
}

extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if msg == WM_IME_SETCONTEXT && (hwnd == POPUP.with(Cell::get) || hwnd == SIDE.with(Cell::get) || hwnd == CLIENT.with(Cell::get)) {
        // 조합 중인 글자는 직접 그림, 후보 창 (한자)은 남겨 둠
        let lp = LPARAM(lp.0 & !(ISC_SHOWUICOMPOSITIONWINDOW as isize));
        return unsafe { DefWindowProcW(hwnd, msg, wp, lp) };
    }
    if msg == WM_NCCALCSIZE && wp.0 != 0 && hwnd == CLIENT.with(Cell::get) {
        // 윈도우가 그리는 제목 줄과 테두리를 없앰, 앱이 창을 띄우는 도중에도 와서 앱 상태 없이 답함
        return LRESULT(0);
    }
    if msg == WM_GETICON && wp.0 == ICON_BIG as usize && lp.0 > 0 && hwnd == CLIENT.with(Cell::get) {
        // 작업 표시줄이 그릴 배율을 적어 물어봄, 이것도 창을 띄우는 도중에 옴
        if let Some(icon) = client::bar_icon(lp.0) {
            return LRESULT(icon.0 as isize);
        }
    }
    if hwnd == CLIENT.with(Cell::get) && client::holds_frame(msg, wp) {
        return unsafe { DefWindowProcW(hwnd, msg, WPARAM(1), lp) };
    }
    if msg == WM_DESTROY {
        unsafe { PostQuitMessage(0) };
        return LRESULT(0);
    }
    if msg == WM_WINDOWPOSCHANGED {
        mirror::follow(hwnd);
    }
    // 트레이에서 창을 열 때는 앱을 빌린 채로 WM_ACTIVATE가 와서 확인만 다음 차례로 미룸
    if msg == WM_ACTIVATE && (wp.0 & 0xFFFF) as u32 != WA_INACTIVE && hwnd == CLIENT.with(Cell::get) {
        sys::notify(hwnd.0 as isize, WM_APP_CLIENT_ACTIVE);
    }
    let Some(cell) = APP.with(Cell::get) else { return unsafe { DefWindowProcW(hwnd, msg, wp, lp) } };
    let Ok(mut guard) = cell.try_borrow_mut() else { return reentered(hwnd, msg, wp, lp) };
    let (ret, after) = on_message(&mut guard, hwnd, msg, wp, lp);
    if guard.popup.has_filter_changes() {
        save_settings(&mut guard);
    }
    drop(guard);
    match after {
        Some(After::Account(owner)) => {
            let path = account_file::choose(owner);
            with_app(|a| account_chosen(a, path));
        }
        Some(After::Open(url)) => {
            if let Err(e) = update::open_url(&url) {
                eprintln!("release page: {e}");
            }
        }
        None => {}
    }
    ret.unwrap_or_else(|| unsafe { DefWindowProcW(hwnd, msg, wp, lp) })
}

/// 앱 상태를 빌린 채 부른 Win32 호출 안에서 다시 들어온 메시지, 앱 상태 없이 정해 둔 대로만 처리
fn reentered(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        // 조합 결과는 부른 쪽이 넣음, 기본 처리로 넘기면 WM_CHAR로 또 들어옴
        // 타이머는 다음 차례에 다시 옴
        WM_IME_STARTCOMPOSITION | WM_IME_COMPOSITION | WM_IME_ENDCOMPOSITION | WM_TIMER => LRESULT(0),
        WM_ACTIVATE if hwnd == POPUP.with(Cell::get) && (wp.0 & 0xFFFF) as u32 == WA_INACTIVE => {
            unsafe {
                let _ = PostMessageW(Some(hwnd), WM_APP_INACTIVE, WPARAM(0), LPARAM(0));
                DefWindowProcW(hwnd, msg, wp, lp)
            }
        }
        // 버리면 안 되는 메시지, 빌림이 풀린 뒤 다시 받음 (WM_APP_OPEN을 잃으면 peeking이 안 풀림)
        // WM_CLOSE를 기본 처리로 넘기면 창이 없어지면서 앱이 꺼짐
        msg if matches!(msg, WM_CLOSE | WM_HOTKEY | WM_ENDSESSION | WM_APP..=0xBFFF) || msg == tray::taskbar_created() => {
            unsafe { let _ = PostMessageW(Some(hwnd), msg, wp, lp); }
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
}

fn on_message(a: &mut App, hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> (Option<LRESULT>, Option<After>) {
    if msg == auto_record::READY {
        auto_record::receive(a);
        return (Some(LRESULT(0)), None);
    }
    if msg == ban_pick::READY {
        a.ban_pick.receive(a.popup.songs(), a.popup.library(), |lineup, at, last| a.played.lineup(lineup, at, last));
        return (Some(LRESULT(0)), None);
    }
    if msg == WM_TIMER && hwnd == a.ban_pick.hwnd {
        a.ban_pick.follow();
        return (Some(LRESULT(0)), None);
    }
    if msg == music::READY {
        music::receive(a);
        return (Some(LRESULT(0)), None);
    }
    // 파일을 고르는 중에도 메뉴는 다른 창을 누르면 닫힘
    if hwnd == a.menu.hwnd && msg != WM_ENDSESSION {
        return menu::message(a, msg, wp, lp);
    }
    if a.choosing_file && matches!(msg, WM_HOTKEY | WM_ACTIVATE | WM_APP_INACTIVE) {
        return (Some(LRESULT(0)), None);
    }
    if hwnd == a.side.hwnd && msg != WM_ENDSESSION {
        return music::message(a, msg, wp, lp);
    }
    if hwnd == a.client.hwnd && msg != WM_ENDSESSION {
        if msg == WM_APP_CLIENT_ACTIVE {
            update_activated(a);
            return (Some(LRESULT(0)), None);
        }
        return client::message(a, msg, wp, lp);
    }
    if hwnd == a.tray.hwnd {
        if let Some(click) = a.tray.clicked(msg, wp, lp) {
            match click {
                tray::Click::Menu(x, y) => menu::open(a, x, y),
                tray::Click::Open => client::open(a),
            }
            return (Some(LRESULT(0)), None);
        }
    }
    if msg == WM_SETCURSOR && hwnd == a.popup.hwnd && (lp.0 & 0xFFFF) as u32 == HTCLIENT && a.popup.wants_ibeam() {
        unsafe {
            SetCursor(LoadCursorW(None, IDC_IBEAM).ok());
        }
        return (Some(LRESULT(1)), None);
    }
    if msg == WM_HOTKEY && wp.0 as i32 == HOTKEY_ID {
        if a.popup.is_open() && a.popup.waiting_hotkey() {
            // 새 단축키를 기다리는 중 지금 단축키를 누름: 검색창이 받은 조합으로 침
            let (mods, vk) = (HOT_KEY_MODIFIERS((lp.0 & 0xFFFF) as u32), VIRTUAL_KEY((lp.0 >> 16) as u16));
            let act = a.popup.take_hotkey(mods, vk);
            let after = on_action(a, act);
            return (Some(LRESULT(0)), after);
        }
        if let Some((c, _)) = a.job.as_ref().filter(|(_, h)| !h.is_finished()) {
            c.store(true, Ordering::Relaxed); // 단축키는 돌고 있는 작업을 취소함
            println!("CANCEL");
            return (Some(LRESULT(0)), None);
        }
        if a.side.model.visible() {
            if a.side.model.busy() {
                a.side.finish_pending();
            } else if !a.side.skip_wait() {
                music::close(a);
            }
        } else if a.popup.is_open() {
            a.popup.hide();
            a.updates.closed();
        } else {
            request_open(a);
            request_playlist(a);
        }
        return (Some(LRESULT(0)), None);
    }
    if msg == WM_TIMER && wp.0 == TIMER_FOREGROUND {
        a.side.hold_front(&a.popup);
        sync_hotkey(a);
        a.popup.settle();
        a.toast.settle();
        a.side.settle();
        mirror::settle();
        a.toast.tick();
        auto_record::receive(a);
        auto_record::receive_seen(a);
        // 마지막으로 도착한 기록까지 확인한 뒤 재시작 여부를 정함
        update_tick(a);
        menu::refresh(a);
        ban_pick::sync(a);
        let expired = a.popup.expire_rejected(std::time::Instant::now());
        client::sync(a);
        if expired {
            if a.side.model.visible() {
                a.side.render(&a.popup);
            } else if a.popup.visible {
                let _ = a.popup.render();
            }
        }
        return (Some(LRESULT(0)), None);
    }
    if msg == WM_APP_INACTIVE {
        if hwnd == a.popup.hwnd && a.popup.is_open() {
            if let Some((_, act)) = a.popup.handle(WM_ACTIVATE, WPARAM(WA_INACTIVE as usize), LPARAM(0)) {
                let after = on_action(a, act);
                return (Some(LRESULT(0)), after);
            }
        }
        return (Some(LRESULT(0)), None);
    }
    if msg == WM_APP_OPEN {
        a.peeking = false;
        let found = a.peeked.lock().unwrap().take();
        // 확인하는 동안 다른 창으로 넘어갔으면 (Alt+Tab, 트레이 메뉴) 버림
        if let (Some((screen, owned)), true) = (found, game_front()) {
            let kind = match screen {
                driver::Peek::Music { enough } => {
                    a.open_kind = None;
                    a.side.enough = enough;
                    recheck_account(a);
                    if a.popup.records.needs_member() {
                        request_records(a);
                    }
                    a.side.card(&a.popup);
                    return (Some(LRESULT(0)), None);
                }
                driver::Peek::Guest => {
                    // 방장이 곡을 시작하면 로딩 안에 사라지게 짧게
                    a.toast.show(driver::NOT_HOST, Badge::None, Some(2.0));
                    return (Some(LRESULT(0)), None);
                }
                driver::Peek::List(kind) => kind,
            };
            a.open_kind = Some(kind);
            a.popup.show(owned, a.stale.load(Ordering::Relaxed));
            // Windows가 포커스를 안 주면 바로 숨김, 보이는데 글자는 게임으로 가는 일이 없게
            if unsafe { GetForegroundWindow() } != a.popup.hwnd {
                eprintln!("open: no focus, hidden");
                a.popup.hide_now();
            }
            update_opened(a);
            show_update_notice(a);
        }
        request_playlist(a);
        return (Some(LRESULT(0)), None);
    }
    if msg == varchive::READY {
        while let Some(reply) = a.records.take() {
            if a.popup.records_reply(reply) {
                auto_record::sync(a);
                a.auto.settle(&a.popup.records);
                save_records(a);
                music::records_arrived(a);
            }
        }
        client::sync(a);
        // 성과 화면에서 받는 동안엔 검색창이 숨어 있음, 그리면 멈춘 빛 효과가 다시 돎
        if a.popup.visible {
            let _ = a.popup.render();
        }
        return (Some(LRESULT(0)), None);
    }
    if msg == playlist::READY {
        while let Some(reply) = a.playlists.take() {
            a.popup.playlist_reply(reply);
        }
        let after = on_action(a, Action::None);
        return (Some(LRESULT(0)), after);
    }
    if msg == WM_APP_STATUS {
        let waiting = std::mem::take(&mut *a.status.lock().unwrap());
        for st in waiting {
            a.toast.show(&st.text, st.badge, st.secs);
        }
        return (Some(LRESULT(0)), None);
    }
    if msg == WM_ENDSESSION && wp.0 != 0 {
        quit(a);
        return (Some(LRESULT(0)), None);
    }
    if hwnd == a.popup.hwnd && a.popup.is_open() {
        if let Some((ret, act)) = a.popup.handle(msg, wp, lp) {
            let after = on_action(a, act);
            return (Some(LRESULT(ret)), after);
        }
    }
    (None, None)
}

fn main() -> Result<()> {
    capture::init_dpi_awareness();
    let args: Vec<String> = std::env::args().collect();
    let show = !args.iter().any(|a| a == tray::QUIET);
    let mode = args.get(1).map(String::as_str);
    if mode == Some("--apply") {
        replace::apply(&args, !show);
        return Ok(());
    }
    let updated = args.get(2).filter(|_| mode == Some("--updated"));
    let restored = mode == Some("--restored");
    if updated.is_none() && replace::busy() { return Ok(()); }

    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
        // 다른 호출이 끼면 값이 지워져서 만든 직후에 읽음
        let exists = || windows::Win32::Foundation::GetLastError() == windows::Win32::Foundation::ERROR_ALREADY_EXISTS;
        let mutex = CreateMutexW(None, true, w!("Local\\DmPicker"));
        // 관리자 권한으로 켠 앱이 쥐고 있으면 액세스 거부로 실패함
        let running = mutex.is_err() || exists();
        if running {
            eprintln!("DmPicker is already running");
            if show && !tray::show_running() {
                // 쥐고 있으면 안내를 띄워 둔 채 옛 앱을 끄고 다시 켜도 막힘
                let _ = mutex.map(|m| windows::Win32::Foundation::CloseHandle(m));
                let text = w!("이전 버전이 켜져 있어요\n종료한 뒤 다시 실행해 주세요");
                MessageBoxW(None, text, &HSTRING::from(APP_NAME), MB_OK | MB_ICONINFORMATION);
            }
            return Ok(());
        }

        let dir = match data_dir() {
            Ok(dir) => dir,
            Err(error) => {
                eprintln!("executable directory: {error}");
                MessageBoxW(None, w!("실행 파일 위치를 읽지 못했어요"), &HSTRING::from(APP_NAME), MB_OK | MB_ICONERROR);
                return Ok(());
            }
        };
        // 그래픽 드라이버를 읽는 동안 아이콘을 올리면 둘이 같은 윈도우 폴더 함수에서 서로를 기다려 100번에 한 번쯤 멈춤
        let tray = tray::Tray::new(Some(wndproc))?;
        gfx::prepare_graphics();
        let mut startup = update::preview(&store_dir(), &dir);
        startup.catalog.load_keywords(store_dir().join("keywords.json"));
        println!("catalog: {} songs", startup.catalog.songs.len());

        let ex = WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOREDIRECTIONBITMAP;
        // 두 번째 누름을 따로 받아야 줄을 두 번 눌러도 바뀐 목록의 줄을 안 고름
        let hwnd = sys::create_popup(w!("DmPickerPopup"), CS_DBLCLKS, APP_NAME, ex, Some(wndproc))?;
        POPUP.with(|c| c.set(hwnd));
        let toast = Toast::new(Some(wndproc))?;

        let titles = startup.catalog.titles();
        // 한쪽 모드에서 인식한 목록을 다른 모드에도 씀
        if startup.active.has_data() {
            driver::ensure_both(&store_dir(), &|id| titles.get(&id).cloned().unwrap_or_default());
        }
        let refs = startup.refs.clone();
        let initial_refs = startup.active.has_data().then(|| update::start_initial(store_dir(), dir));
        let mut updates = update::Updater::new(store_dir(), &startup, updated.is_none() && !restored);
        if restored { updates.install = update::Install::Page; }
        let app: &'static RefCell<App> = Box::leak(Box::new(RefCell::new(App {
            popup: Popup::new(hwnd, startup.catalog),
            side: {
                let side = side::Window::new(Some(wndproc))?;
                SIDE.with(|c| c.set(side.hwnd));
                side
            },
            music: music::Jobs::default(),
            auto: auto_record::Jobs::default(),
            ban_pick: ban_pick::Window::new(Some(wndproc))?,
            played: played::Played::default(),
            client: {
                let client = client::Window::new(Some(wndproc))?;
                CLIENT.with(|c| c.set(client.hwnd));
                client
            },
            menu: menu::Window::new(Some(wndproc))?,
            choosing_file: false,
            toast,
            tray,
            hotkey_on: false,
            refs,
            titles,
            store: store_dir(),
            status: Arc::default(),
            job: None,
            retired_jobs: Vec::new(),
            initial_refs,
            updates,
            replace: None,
            stale: Arc::new(AtomicBool::new(false)),
            peeking: false,
            peeked: Arc::new(Mutex::new(None)),
            open_kind: None,
            playlists: playlist::Loader::default(),
            records: varchive::Loader::default(),
            settings_unreadable: false,
            settings_noted: false,
        })));
        {
            let mut guard = app.borrow_mut();
            let a = &mut *guard;
            a.settings_unreadable = !load_settings(&mut a.popup, &settings_path());
            a.popup.records = varchive::Cache::load(&a.store.join(varchive::CACHE_FILE), &a.popup.records.token);
            a.auto.load_judges(&a.store);
            a.auto.load_history(&a.store);
            music::read_member(&mut a.popup);
            a.toast.follow(&a.popup);
            mirror::open();
            a.popup.load_history(store_dir());
            a.popup.warm_up();
        }
        APP.with(|c| c.set(Some(app)));
        SetTimer(Some(hwnd), TIMER_FOREGROUND, 250, None);
        with_app(|a| {
            sync_hotkey(a);
            auto_record::settings_changed(a);
            start_update(a);
            tray::renew_autostart();
            if show && (updated.is_some() || restored) {
                client::open_version(a);
            } else if show {
                client::open(a);
            } else if a.popup.auto_record && a.popup.records.needs_member() {
                // 창 없이 켜지면 [`client::open`]처럼 다시 물어볼 때가 없어서 자동 등록이 시작되지 않음
                request_records(a);
            }
            // 파일을 옮기거나 지우면 설정의 V-Archive를 열어 보기 전엔 멈춘 걸 모름
            // 토큰 연결을 직접 끊어도 자동 등록 값은 켜진 채라 그때는 안 띄움
            if a.popup.auto_record && a.popup.records.connected() && a.popup.account_path.is_some() && a.popup.account_no.is_none() {
                a.toast.show("자동 등록 중단\n설정의 V-Archive에서 계정 파일을 다시 연결해 주세요", Badge::Failed, Some(5.0));
            }
            println!("ready: {} on the song list", a.popup.hotkey.label());
        });

        let mut msg = MSG::default();
        // 기본 타이머는 15.6 ms 단위라 몇 ms만 쉬려다 화면 서너 장을 넘김, 못 만들면 ms로 쉼
        use windows::Win32::System::Threading::{CreateWaitableTimerExW, SetWaitableTimer, CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, INFINITE, TIMER_ALL_ACCESS};
        let timer = CreateWaitableTimerExW(None, windows::core::PCWSTR::null(), CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, TIMER_ALL_ACCESS.0).ok();
        let mut frame_start = std::time::Instant::now();
        if let Some(name) = updated {
            let _ = replace::signal(name);
            if !show {
                let v = env!("CARGO_PKG_VERSION");
                let by = if v.ends_with(['0', '3', '6']) { "으로" } else { "로" };
                with_app(|a| a.toast.show(&format!("업데이트 완료\n새 버전 {v}{by} 다시 켰어요"), Badge::Done, Some(3.0)));
            }
        } else if restored && !show {
            with_app(|a| a.toast.show("업데이트 실패\n쓰던 버전으로 다시 켰어요", Badge::Failed, Some(5.0)));
        }
        loop {
            let animating = with_app(|a| a.popup.animating() || a.toast.animating() || a.side.animating() || a.client.animating() || a.ban_pick.animating() || a.menu.animating()).unwrap_or(false);
            if animating {
                while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                    if msg.message == WM_QUIT {
                        with_app(stop_all);
                        return Ok(());
                    }
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
                let left = with_app(|a| {
                    let popup = a.popup.animating() && !a.popup.idling();
                    let quick = popup || a.client.quick();
                    // 메시지로 일찍 깨어나도 알림과 패널은 다음 프레임 시각까지 그림을 미룸
                    if !quick {
                        let left = frame_wait(false, frame_start.elapsed());
                        if !left.is_zero() {
                            return left;
                        }
                    }
                    frame_start = std::time::Instant::now();
                    if popup {
                        if let Err(e) = a.popup.render() {
                            eprintln!("render error: {e:?}");
                        }
                    }
                    if a.toast.animating() {
                        a.toast.frame();
                    }
                    if a.side.animating() {
                        a.side.frame(&a.popup, a.music.edit_cache(&a.popup.records), a.toast.since());
                    }
                    if a.client.animating() {
                        a.client.step();
                    }
                    if a.ban_pick.animating() {
                        a.ban_pick.frame();
                    }
                    if a.menu.animating() {
                        a.menu.tick();
                    }
                    frame_wait(quick, frame_start.elapsed())
                }).unwrap_or_default();
                if !left.is_zero() {
                    let due = -(left.as_nanos().div_ceil(100) as i64);
                    match timer {
                        Some(t) if SetWaitableTimer(t, &due, 0, None, None, false).is_ok() => {
                            MsgWaitForMultipleObjects(Some(&[t]), false, INFINITE, QS_ALLINPUT);
                        }
                        _ => {
                            MsgWaitForMultipleObjects(None, false, left.as_nanos().div_ceil(1_000_000) as u32, QS_ALLINPUT);
                        }
                    }
                }
            } else {
                if !GetMessageW(&mut msg, None, 0, 0).as_bool() {
                    with_app(stop_all);
                    return Ok(());
                }
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
    }
}
