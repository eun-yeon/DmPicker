//! 성과 등록 작업과 창 메시지

use std::path::Path;
use std::sync::mpsc::{self, Receiver, Sender};

use dmpicker_engine::music_data::Table;
use dmpicker_engine::SongId;
use windows::Win32::Foundation::{LPARAM, WPARAM};
use windows::Win32::UI::Input::KeyboardAndMouse::{VIRTUAL_KEY, VK_PROCESSKEY};
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::driver::{music_data, Stop};
use crate::popup::Popup;
use crate::side::{Command, Model, Phase};
use crate::toast::{self, Badge};
use crate::upload::{self, Chart, Progress, Report};
use crate::varchive::Cache;
use crate::{hand_over, request_records, save_settings, spawn_job, sys, After, App};

pub const READY: u32 = WM_APP + 11;
/// 이 앱이 올린 기록을 남기는 파일
const UPLOADED: &str = "varchive-uploaded.json";

enum Event {
    Position(music_data::Position),
    Song(SongId, Table),
    Read(Box<music_data::Scan>, Result<(), Stop>),
    Sent(usize, usize, Progress),
    Uploaded(Box<Cache>, Result<Report, String>),
}

pub struct Jobs {
    tx: Sender<Event>,
    rx: Receiver<Event>,
}

impl Default for Jobs {
    fn default() -> Self {
        let (tx, rx) = mpsc::channel();
        Self {
            tx,
            rx,
        }
    }
}

/// 올릴 기록과 견줄 사본: 조회 토큰으로 받은 기록이 계정 파일과 같은 회원 것이면 그 기록, 아니면 이 앱이 올린 기록
/// 등록은 계정 파일만 있으면 됨, 조회 토큰이 없거나 다른 회원 것이어도 막지 않음
pub(crate) fn base(popup: &Popup) -> &Cache {
    if popup.records.covers(popup.uploaded.user_no()) { &popup.records } else { &popup.uploaded }
}

/// 계정 파일을 다시 읽어 누구 계정인지 맞춤, 못 읽으면 연결 안 된 것으로 침
/// 알던 회원이 바뀌었거나 못 읽게 됐으면 참
pub(crate) fn read_member(popup: &mut Popup, store: &Path) -> bool {
    let (before, user_no) = (popup.uploaded.user_no(), popup.account_path.as_deref().and_then(|file| upload::read_account(file).ok()).map(|account| account.user_no));
    if before != user_no {
        popup.uploaded = user_no.map_or_else(Cache::default, |no| Cache::uploaded(&store.join(UPLOADED), no));
    }
    before.is_some() && before != user_no
}

/// 조회 토큰으로 견주며 올린 줄도 이 앱이 올린 기록에 남김, 안 남기면 토큰을 뺐을 때 올린 줄이 다시 올릴 줄로 나옴
pub(crate) fn keep_sent(popup: &mut Popup, model: &Model, cache: &Cache, path: &Path) {
    // 올리는 사이 계정 파일이 바뀌었을 수 있음
    if popup.uploaded.user_no() != cache.user_no() {
        return;
    }
    for entry in model.registered() {
        let Chart { song, mode, diff } = entry.chart;
        // 예전 MAX COMBO를 남긴 값은 등록하며 고친 사본에 있음
        if let (Some(saved), Some(record)) = (&mut popup.uploaded.modes[mode.index()], cache.record(song, mode, diff)) {
            saved.records.insert((song, diff), record.clone());
        }
    }
    // 저장에 실패해도 다음에 같은 기록을 한 번 더 보낼 뿐이라 안 알림
    let _ = popup.uploaded.save(path);
}

/// 견줄 사본이 조회 토큰으로 받는 것일 때만 새로 받음
fn refresh_base(a: &mut App) {
    if base(&a.popup).connected() {
        request_records(a);
    }
}

fn sender(a: &App) -> impl Fn(Event) + Send + 'static {
    let hwnd = a.popup.hwnd.0 as isize;
    let tx = a.music.tx.clone();
    move |event| {
        if tx.send(event).is_ok() {
            sys::notify(hwnd, READY);
        }
    }
}

fn read_progress(a: &mut App) {
    let header = a.side.header(&a.popup);
    // 첫 읽기엔 전에 센 곡 수가 없어서 전체 곡으로 고리만 어림함
    let total = if a.popup.music_count == 0 { a.popup.songs().len() } else { a.popup.music_count };
    let badge = Badge::progress(a.side.model.read_count(), total);
    a.toast.show(&format!("{}\n{}", header.title, header.note), badge, None);
}

fn finish_read(a: &mut App) {
    let model = &a.side.model;
    let text = format!("{}곡 읽기 완료\n올릴 기록 {}개", model.read_count(), model.selected_count());
    a.toast.show_done(&text, toast::MORPH_MS / 1000.0);
    a.side.finish_read();
}

fn run_reader(a: &mut App) {
    a.side.leave();
    let Some(ctx) = hand_over(a) else {
        a.side.close();
        return;
    };
    a.side.show(&a.popup);
    read_progress(a);
    let mut scan = a.side.model.scan.clone();
    scan.tabs = a.popup.music_tabs;
    let send = sender(a);
    spawn_job(a, move |cancel, _| {
        let result = music_data::run(
            &ctx.refs,
            ctx.hotkey,
            &mut scan,
            cancel,
            |p| send(Event::Position(p)),
            |id, table, _| send(Event::Song(id, *table)),
        );
        send(Event::Read(Box::new(scan), result));
    });
}

fn register(a: &mut App) {
    let Some(file) = a.popup.account_path.clone() else { return };
    let mut cache = Box::new(base(&a.popup).clone());
    let Ok(plan) = a.side.model.begin_upload(&cache) else {
        a.side.model.records_arrived(&cache);
        a.side.render(&a.popup);
        return;
    };
    a.side.render(&a.popup);
    let path = a.store.join(if cache.connected() { "varchive.json" } else { UPLOADED });
    let songs = a.popup.songs().to_vec();
    let send = sender(a);
    spawn_job(a, move |cancel, _| {
        let progress = |done, total, sent| send(Event::Sent(done, total, sent));
        let result = upload::read_account(&file).map_err(str::to_owned).and_then(|account| {
            upload::upload(&plan, &account, &songs, &mut cache, &path, progress, cancel).map_err(|e| crate::side::reason(&e))
        });
        send(Event::Uploaded(cache, result));
    });
}

fn read_done(a: &mut App, result: Result<(), Stop>) {
    let tabs_changed = a.popup.music_tabs != a.side.model.scan.tabs;
    a.popup.music_tabs = a.side.model.scan.tabs;
    if let Err(stop) = result {
        if tabs_changed {
            save_settings(a);
        }
        a.side.close();
        let message = match stop {
            Stop::Touched(why) => format!("읽기 중단\n{why}"),
            Stop::Cancelled => "읽기 취소".into(),
            Stop::Failed(reason) => format!("읽기 실패\n{reason}"),
        };
        a.toast.show(&message, Badge::Failed, Some(4.0));
        return;
    }
    a.popup.music_count = a.side.model.scan.songs.len();
    save_settings(a);
    finish_read(a);
}

fn upload_done(a: &mut App, result: Result<Report, String>) {
    let hidden = !a.side.focused();
    let mut save_error = None;
    let refresh = match result {
        Ok(report) => {
            a.side.model.finish_upload(&report);
            if report.accepted() {
                a.popup.music_uploaded_at = crate::varchive::now();
                save_settings(a);
            }
            save_error = report.save_error;
            report.needs_refresh()
        }
        Err(reason) => {
            a.side.model.stop_upload(reason);
            false
        }
    };
    // 다시 받기 시작하면 머리글이 등록 결과에서 조회 안내로 넘어감
    if hidden {
        let (text, badge, secs) = upload_notice(&a.side.model, save_error.is_some());
        a.toast.show(&text, badge, Some(secs));
    } else if let Some(error) = save_error {
        a.toast.show(error, Badge::Failed, Some(3.0));
    }
    if refresh {
        refresh_base(a);
        a.side.model.records_arrived(base(&a.popup));
    }
    if hidden {
        close(a);
        return;
    }
    a.side.render(&a.popup);
}

fn upload_notice(model: &crate::side::Model, save_failed: bool) -> (String, Badge, f32) {
    let mut header = model.header(0, "");
    // 알림은 하나만 남고 완료 창을 닫으면 건너뛴 줄도 사라짐
    if save_failed {
        header.note = "받아 둔 기록은 저장하지 못했어요".into();
    } else if let Some((_, skipped)) = model.outcome() {
        if skipped > 0 {
            header.note = format!("{skipped}개는 등록하지 못했어요");
        }
    }
    let done = !save_failed && matches!(model.outcome(), Some((_, 0)));
    let (badge, secs) = if done { (Badge::Done, 3.0) } else { (Badge::Failed, 4.0) };
    (format!("{}\n{}", header.title, header.note), badge, secs)
}

pub fn receive(a: &mut App) {
    let mut reading = false;
    while let Ok(event) = a.music.rx.try_recv() {
        match event {
            Event::Position(p) => {
                a.side.model.positioned(p, base(&a.popup));
                a.side.render(&a.popup);
                reading = true;
            }
            Event::Song(id, table) => {
                a.side.model.queue_read(id, table, base(&a.popup));
                reading = true;
            }
            Event::Read(scan, result) => {
                a.side.model.scan = *scan;
                read_done(a, result);
                reading = false;
            }
            Event::Sent(done, total, sent) => {
                a.side.model.sent(done, total, sent);
                a.side.render(&a.popup);
            }
            Event::Uploaded(cache, result) => {
                if cache.connected() {
                    // 하나도 못 올렸는데 저장하면 파일에 있던 다른 회원 것만 지워짐
                    if result.as_ref().is_ok_and(Report::accepted) {
                        keep_sent(&mut a.popup, &a.side.model, &cache, &a.store.join(UPLOADED));
                    }
                    a.popup.records.apply_upload(*cache);
                } else {
                    a.popup.uploaded.apply_upload(*cache);
                }
                upload_done(a, result);
            }
        }
    }
    // 한 구간이 한꺼번에 확정돼도 알림은 마지막 곡 수로 한 번만 그림
    if reading {
        read_progress(a);
    }
}

pub fn records_arrived(a: &mut App) {
    // 창 비활성화 메시지보다 조회 결과가 먼저 도착해도 포커스를 뺏지 않음
    if a.side.model.phase == Phase::Card(crate::side::Card::Loading) && unsafe { GetForegroundWindow() } != a.side.hwnd {
        close(a);
        return;
    }
    if a.side.model.records_arrived(base(&a.popup)) {
        run_reader(a);
    } else if a.side.model.visible() {
        a.side.render(&a.popup);
    }
}

impl Jobs {
    pub(crate) fn edit_cache<'a>(&'a self, fallback: &'a Cache) -> &'a Cache {
        fallback
    }
}

pub fn close(a: &mut App) {
    let _ = a.side.model.save_edit(a.music.edit_cache(base(&a.popup)));
    a.side.close();
}

fn command(a: &mut App, cmd: Command) -> Option<After> {
    let cache = a.music.edit_cache(base(&a.popup));
    let model = &mut a.side.model;
    match cmd {
        Command::Hover(index) => {
            let hover = index.and_then(|i| model.rows.get(i)).map(|r| r.chart());
            if hover == model.hover {
                return None;
            }
            model.hover = hover;
        }
        Command::Toggle(index) => {
            // 편집을 끝내며 줄이 빠지면 같은 자리에 다른 칸이 올 수 있음
            let chart = model.rows.get(index)?.chart();
            if model.save_edit(cache) {
                if let Some(i) = model.rows.iter().position(|r| r.chart() == chart) {
                    model.toggle(i);
                }
            }
        }
        Command::Tab(index) => {
            if model.save_edit(cache) {
                model.select_tab(index);
            }
        }
        Command::View => {
            if model.save_edit(cache) {
                model.cycle_view();
            }
        }
        Command::Settings => {
            if model.save_edit(cache) {
                model.hover = None;
                a.side.toggle_settings();
            }
        }
        // 시작 카드의 파일 고르기와 같음, 다른 파일이면 읽은 목록을 버림 (`set_account_path`)
        Command::Account => {
            if model.can_open_settings() {
                return Some(crate::choose_account(a));
            }
        }
        Command::Disconnect => {
            if model.can_open_settings() {
                crate::disconnect_account(a);
            }
            return None;
        }
        Command::ToggleAll(select) => {
            if model.save_edit(cache) {
                model.toggle_all(select);
            }
        }
        Command::Edit(chart) => model.begin_edit(chart, cache),
        Command::ToggleMax(chart) => model.toggle_max(chart, cache),
        Command::SaveEdit => {
            model.save_edit(cache);
        }
        Command::CancelEdit => model.cancel_edit(),
        Command::Close => {
            if !model.busy() {
                close(a);
            }
            return None;
        }
        _ => {
            // 고치던 값이 저장되며 올릴 줄이 바뀌면 버튼에 보이던 개수와 달라서 바뀐 목록만 보여 줌
            if cmd == Command::Upload && !model.save_for_upload(cache) {
                a.side.render(&a.popup);
                return None;
            }
            let allowed = if cmd == Command::Rescan { model.can_rescan() } else { a.side.header(&a.popup).primary == Some(cmd) };
            if !allowed {
                a.side.render(&a.popup);
                return None;
            }
            match cmd {
                Command::File => return Some(crate::choose_account(a)),
                Command::Start | Command::Resume | Command::Rescan | Command::Refresh => {
                    if cmd != Command::Refresh {
                        a.side.model.start();
                    }
                    refresh_base(a);
                    records_arrived(a);
                }
                Command::Upload => register(a),
                _ => {}
            }
            return None;
        }
    }
    a.side.render(&a.popup);
    None
}

pub fn message(a: &mut App, msg: u32, wp: WPARAM, lp: LPARAM) -> (Option<windows::Win32::Foundation::LRESULT>, Option<After>) {
    use windows::Win32::Foundation::LRESULT;
    let handled = Some(LRESULT(0));
    if msg == WM_CLOSE {
        return (handled, command(a, Command::Close));
    }
    if !a.side.model.visible() {
        return (None, None);
    }
    let (editing, typing) = (a.side.model.editing.is_some(), a.side.typing());
    // 바에 칠 수 없으면 조합도 버림, 남으면 다음에 친 글에 붙음
    if (editing || !typing) && crate::popup::cancel_rate_ime(a.side.hwnd, msg, lp) {
        return (handled, None);
    }
    let cmd = match msg {
        WM_IME_STARTCOMPOSITION | WM_IME_COMPOSITION | WM_IME_ENDCOMPOSITION => {
            a.side.ime(&a.popup, msg, lp);
            return (handled, None);
        }
        WM_MOUSEACTIVATE if a.side.model.phase == Phase::Reading => return (Some(LRESULT(MA_NOACTIVATE as isize)), None),
        WM_ACTIVATE if (wp.0 & 0xffff) as u32 == WA_INACTIVE && !a.side.model.busy() && !a.choosing_file => Some(Command::Close),
        WM_KEYDOWN => {
            let mut key = VIRTUAL_KEY(wp.0 as u16);
            // 한글 조합 중에도 Enter·화살표는 창에서 처리하고 자모와 Backspace는 입력기에 맡김
            if (editing || typing) && key == VK_PROCESSKEY {
                let Some(real) = crate::popup::ime_key(a.side.hwnd, false) else { return (None, None) };
                key = real;
                a.side.complete_composition(&a.popup);
            }
            a.side.key(&a.popup, key, lp.0 & (1 << 30) != 0)
        }
        WM_CHAR if a.side.char(&a.popup, wp.0 as u32) => return (handled, None),
        WM_TIMER if wp.0 == crate::popup::TIMER_CARET => {
            a.side.blink();
            return (handled, None);
        }
        WM_TIMER if wp.0 == crate::popup::TIMER_SEARCH => {
            a.side.search_now(&a.popup);
            return (handled, None);
        }
        WM_MOUSEFIRST..=WM_MOUSELAST | crate::popup::WM_MOUSELEAVE | WM_CAPTURECHANGED => a.side.pointer(msg, wp, lp),
        WM_SETCURSOR if (lp.0 & 0xFFFF) as u32 == HTCLIENT && a.side.wants_ibeam() => {
            unsafe {
                SetCursor(LoadCursorW(None, IDC_IBEAM).ok());
            }
            return (Some(LRESULT(1)), None);
        }
        _ => None,
    };
    if let Some(cmd) = cmd {
        return (handled, command(a, cmd));
    }
    (None, None)
}
