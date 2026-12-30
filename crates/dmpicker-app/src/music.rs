//! 성과 등록 작업과 창 메시지

use std::sync::mpsc::{self, Receiver, Sender};

use dmpicker_engine::music_data::Table;
use dmpicker_engine::SongId;
use windows::Win32::Foundation::{LPARAM, WPARAM};
use windows::Win32::UI::Input::KeyboardAndMouse::{VIRTUAL_KEY, VK_PROCESSKEY};
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::driver::{music_data, Stop};
use crate::popup::Popup;
use crate::link;
use crate::side::{Card, Command, Phase};
use crate::toast::{self, Badge};
use crate::upload::{self, Progress, Report};
use crate::varchive::feat::{Before, Feats};
use crate::varchive::Cache;
use crate::{hand_over, history, request_records, save_settings, spawn_job, sys, After, App};

pub const READY: u32 = WM_APP + 11;

enum Event {
    Position(music_data::Position),
    Song(SongId, Table),
    Read(Box<music_data::Scan>, Result<(), Stop>),
    Sent(usize, usize, Progress),
    /// 서버가 갱신한 칸 하나, 등록한 회원과 때, 친 때 (`Origin::played`), 등록 직전 기록
    Registered(u64, u64, Option<u64>, upload::Entry, Before),
    /// 등록한 줄 번호 (`auto_record::Done`)와 그 등록으로 이룬 것
    Achieved(Vec<(usize, Feats)>),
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

/// 계정 파일을 다시 읽어 알던 회원이 바뀌었거나 파일을 못 읽게 됐으면 참
pub(crate) fn read_member(popup: &mut Popup) -> bool {
    let before = popup.account_no;
    popup.account_no = popup.account_path.as_deref().and_then(|file| upload::read_account(file).ok()).map(|account| account.user_no);
    before.is_some() && before != popup.account_no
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
    a.toast.show(&header.notice(), badge, None);
}

fn finish_read(a: &mut App) {
    let model = &a.side.model;
    let text = format!("{}\n올릴 기록 {}개", crate::side::read_title(model.read_count()), model.selected_count());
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
            &ctx.jackets,
            ctx.hotkey,
            &mut scan,
            cancel,
            |p| send(Event::Position(p)),
            |id, table, _| send(Event::Song(id, *table)),
        );
        send(Event::Read(Box::new(scan), result));
    });
}

/// 갱신된 기록을 내역에 남김, 자동 등록을 끄거나 계정을 바꿔도 안 빠지게 두 등록이 한 통로로 알림
pub(crate) fn logger(a: &App) -> impl Fn(u64, &upload::Entry, &history::Origin, Before) + Send + 'static {
    let (store, send) = (a.store.clone(), sender(a));
    move |user, entry, origin, before| {
        // 자동 등록이 답을 받는 사이 성과 등록 창이 등록을 시작할 수 있음, 파일과 목록의 차례와 날이 같게 묶음
        let _guard = history::LOCK.lock();
        let at = crate::varchive::now();
        history::append(&store, user, at, entry, origin);
        send(Event::Registered(user, at, origin.played, entry.clone(), before));
    }
}

/// 이룬 것은 등록이 다 끝난 뒤 다른 스레드에서 세어 알림
pub(crate) fn achiever(a: &App) -> impl Fn(Vec<(usize, Feats)>) + Send + 'static {
    let send = sender(a);
    move |feats| send(Event::Achieved(feats))
}

fn register(a: &mut App) {
    let Some(file) = a.popup.account_path.clone() else { return };
    let mut cache = Box::new(a.popup.records.clone());
    let Ok(plan) = a.side.model.begin_upload(&cache) else {
        a.side.model.records_arrived(&cache);
        a.side.render(&a.popup);
        return;
    };
    a.side.render(&a.popup);
    let path = a.store.join(crate::varchive::CACHE_FILE);
    let songs = a.popup.songs().to_vec();
    let (send, log) = (sender(a), logger(a));
    spawn_job(a, move |cancel, _| {
        let progress = |done, total, sent| send(Event::Sent(done, total, sent));
        let result = upload::read_account(&file).map_err(str::to_owned).and_then(|account| {
            let updated = |entry: &upload::Entry, before| {
                log(account.user_no, entry, &history::Origin { source: "info", played: None, score: None }, before);
            };
            upload::upload(&plan, &account, &songs, &mut cache, &path, updated, progress, cancel).map_err(|e| crate::side::reason(&e))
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
            Stop::Cancelled => "읽기 취소\n등록된 기록은 없어요".into(),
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
        request_records(a);
        a.side.model.records_arrived(&a.popup.records);
    }
    if hidden {
        close(a);
        return;
    }
    a.side.render(&a.popup);
}

fn upload_notice(model: &crate::side::Model, save_failed: bool) -> (String, Badge, f32) {
    let mut header = model.header("");
    // 알림은 하나만 남음
    if save_failed {
        header.note = "받아 둔 기록은 저장하지 못했어요".into();
    }
    let badge = if save_failed { Badge::Failed } else { crate::side::head_badge(model) };
    let secs = if badge == Badge::Done { 3.0 } else { 4.0 };
    (header.notice(), badge, secs)
}

pub fn receive(a: &mut App) {
    let mut reading = false;
    while let Ok(event) = a.music.rx.try_recv() {
        match event {
            Event::Position(p) => {
                a.side.model.positioned(p, &a.popup.records);
                a.side.render(&a.popup);
                reading = true;
            }
            Event::Song(id, table) => {
                a.side.model.queue_read(id, table, &a.popup.records);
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
            Event::Registered(user, at, played, entry, before) => crate::auto_record::registered(a, user, (at, played), &entry, before),
            Event::Achieved(feats) => crate::auto_record::achieved(a, feats),
            Event::Uploaded(cache, result) => {
                a.popup.records.apply_upload(*cache);
                a.auto.settle(&a.popup.records);
                upload_done(a, result);
            }
        }
    }
    // 한 구간이 한꺼번에 확정돼도 알림은 마지막 곡 수로 한 번만 그림
    if reading {
        read_progress(a);
    }
    crate::auto_record::go_on(a);
}

pub fn records_arrived(a: &mut App) {
    // 대화상자가 닫히면 고른 파일과 그동안 받은 사본을 같이 확인
    if a.choosing_file || !a.side.model.visible() {
        return;
    }
    if let Phase::Card(card) = a.side.model.phase {
        if card != Card::Loading {
            a.side.account_changed(&a.popup);
            return;
        }
        // 창 비활성화보다 응답이 먼저 와도 게임에 키가 나가면 안 됨
        if unsafe { GetForegroundWindow() } != a.side.hwnd {
            close(a);
            return;
        }
        if crate::recheck_account(a) {
            a.side.account_changed(&a.popup);
            return;
        }
    }
    if a.side.model.records_arrived(&a.popup.records) {
        run_reader(a);
    } else {
        a.side.render(&a.popup);
    }
}

impl Jobs {
    pub(crate) fn edit_cache<'a>(&'a self, fallback: &'a Cache) -> &'a Cache {
        fallback
    }
}

pub fn close(a: &mut App) {
    let _ = a.side.model.save_edit(a.music.edit_cache(&a.popup.records));
    a.side.close();
}

fn command(a: &mut App, cmd: Command) -> Option<After> {
    let cache = a.music.edit_cache(&a.popup.records);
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
                    a.side.begin_swipe(i);
                }
            }
        }
        Command::Reach(index) => {
            if !model.reach(index) {
                return None;
            }
            model.hover = model.rows.get(index).map(|r| r.chart());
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
        Command::Settings | Command::Connect => {
            // 연결이 덜 끝난 첫 화면에는 돌아갈 카드가 없음
            if model.phase != Phase::Card(Card::Account) && model.save_edit(cache) {
                model.hover = None;
                a.popup.link_rejected = None;
                a.side.toggle_settings(&a.popup);
            }
        }
        Command::Link(button) => {
            let after = crate::press_link(a, button, a.side.hwnd);
            if button != link::Button::File {
                a.side.account_changed(&a.popup);
            }
            return after;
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
            if crate::recheck_account(a) || !a.popup.records.matches_account(a.popup.account_no) {
                a.side.account_changed(&a.popup);
                return None;
            }
            match cmd {
                Command::Start | Command::Resume | Command::Rescan | Command::Refresh => {
                    if cmd != Command::Refresh {
                        a.side.model.start();
                    }
                    request_records(a);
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
