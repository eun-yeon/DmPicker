//! 실행 파일 받기와 재시작

use std::fs;
use std::io;
use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};
use std::process::{self, Child, Command};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::thread;
use std::time::{Duration, Instant};

use dmpicker_update as feed;
use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Foundation::{GetLastError, ERROR_ALREADY_EXISTS, HANDLE, WAIT_OBJECT_0, WAIT_TIMEOUT};
use windows::Win32::System::Threading::*;
use windows_core::Owned;

use crate::{auto_record, http, sys, tray, update::Install, After, App, Badge};

const MUTEX: PCWSTR = w!("Local\\DmPickerUpdate");

fn folder() -> PathBuf {
    crate::store_dir().join("update")
}

pub fn clean() {
    let _ = fs::remove_dir_all(folder());
}

pub struct Job {
    tray: bool,
    cancel: Arc<AtomicBool>,
    go: mpsc::SyncSender<bool>,
    worker: thread::JoinHandle<Result<Child, Install>>,
}

impl Job {
    pub fn stop(self) {
        self.cancel.store(true, Ordering::Relaxed);
        drop(self.go);
        if let Ok(Ok(mut child)) = self.worker.join() { stop_child(&mut child); }
    }
}

fn writable(exe: &Path) -> bool {
    let probe = exe.with_extension("exe.new");
    fs::File::create(&probe).map(drop).is_ok() && fs::remove_file(probe).is_ok()
}

pub fn start(a: &mut App, tray: bool) -> Option<After> {
    let state = a.updates.install_state(auto_record::blocks_update(a));
    if !state.enabled() { return None; }
    let Some(release) = a.updates.release().filter(|_| state != Install::Page) else {
        return Some(After::Open(a.updates.release_url()));
    };
    // 켜 둔 채 exe를 옮기면 옛 경로가 나와서 백업도 다시 켜기도 안 됨
    let Some(exe) = std::env::current_exe().ok().filter(|p| p.is_file() && writable(p)) else {
        a.updates.install = Install::Page;
        crate::sync_notices(a);
        return None;
    };
    if tray { crate::return_to_game(a); }
    let (slot, hwnd) = (a.status.clone(), a.popup.hwnd.0 as isize);
    let cancel = Arc::new(AtomicBool::new(false));
    let flag = cancel.clone();
    // 저장이 끝나 받는 쪽이 기다릴 때만 타이머가 재시작 여부를 넘김
    let (go, rx) = mpsc::sync_channel(0);
    let worker = thread::spawn(move || {
        let progress = |n| {
            if tray {
                let text = "업데이트 받는 중\n다 받으면 앱이 다시 켜져요";
                crate::post_status(&slot, hwnd, text, Badge::progress(n as usize, 100), None);
            }
        };
        progress(0);
        let fail = |e: http::Failure| if e.status == Some(404) { Install::Page } else { Install::Retry };
        let url = release.download_url();
        let bytes = http::download_progress(&url, feed::MAX_EXE_BYTES, feed::EXE_TIMEOUT_SECS, &flag, &progress).map_err(fail)?;
        let path = folder().join("DmPicker.exe");
        sys::save_file(&path, &bytes).map_err(|_| Install::Page)?;
        if rx.recv() != Ok(true) { return Err(Install::Blocked); }
        let mut cmd = Command::new(path);
        cmd.arg("--apply").arg(exe).arg(process::id().to_string());
        launch(cmd, tray, 30, &flag).ok_or(Install::Page)
    });
    a.replace = Some(Job { tray, cancel, go, worker });
    a.updates.install = Install::Downloading;
    None
}

pub fn tick(a: &mut App) {
    let Some(job) = &a.replace else { return };
    if crate::jobs_busy(a) { return; }
    let _ = job.go.try_send(!auto_record::blocks_update(a));
    let Some(job) = a.replace.take_if(|j| j.worker.is_finished()) else { return };
    let error = match job.worker.join().unwrap_or(Err(Install::Page)) {
        // 새 exe가 켜지길 기다리는 동안에도 등록할 기록이 생길 수 있음
        Ok(mut child) if auto_record::blocks_update(a) => {
            stop_child(&mut child);
            Install::Blocked
        }
        Ok(_) => return crate::quit(a),
        Err(error) => error,
    };
    a.updates.install = if error == Install::Blocked { Install::Ready } else { error };
    if job.tray {
        let note = error.description("");
        crate::post_status(&a.status, a.popup.hwnd.0 as isize, format!("업데이트 실패\n{note}"), Badge::Failed, Some(5.0));
    }
}

fn stop_child(child: &mut Child) {
    let _ = child.kill();
    let _ = child.wait();
}

fn launch(mut cmd: Command, tray: bool, secs: u64, cancel: &AtomicBool) -> Option<Child> {
    let name = format!("Local\\DmPickerReady{}", process::id());
    let event = unsafe { Owned::new(CreateEventW(None, true, false, &HSTRING::from(&name)).ok()?) };
    cmd.arg(name);
    if tray { cmd.arg(tray::QUIET); }
    let mut child = cmd.spawn().ok()?;
    // 둘 다 신호가 왔으면 종료를 먼저 봄
    let handles = [HANDLE(child.as_raw_handle()), *event];
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(secs) && !cancel.load(Ordering::Relaxed) {
        match unsafe { WaitForMultipleObjects(&handles, false, 50) } {
            WAIT_TIMEOUT => continue,
            r if r.0 == WAIT_OBJECT_0.0 + 1 => return Some(child),
            _ => break,
        }
    }
    stop_child(&mut child);
    None
}

pub fn signal(name: &str) -> windows::core::Result<()> {
    unsafe {
        let event = Owned::new(OpenEventW(EVENT_MODIFY_STATE, false, &HSTRING::from(name))?);
        SetEvent(*event)
    }
}

pub fn busy() -> bool {
    unsafe { OpenMutexW(SYNCHRONIZATION_SYNCHRONIZE, false, MUTEX).map(|h| Owned::new(h)).is_ok() }
}

// --apply와 --restored는 다른 버전끼리 주고받으므로 인자 순서와 뜻을 유지해야 함
pub fn apply(args: &[String], tray: bool) {
    let [_, _, path, pid, name, ..] = args else { return };
    let (Ok(pid), Ok(me)) = (pid.parse(), std::env::current_exe()) else { return };
    let mutex = unsafe {
        let Ok(lock) = CreateMutexW(None, false, MUTEX) else { return };
        let lock = Owned::new(lock);
        if GetLastError() == ERROR_ALREADY_EXISTS { return; }
        let Ok(parent) = OpenProcess(PROCESS_SYNCHRONIZE, false, pid) else { return };
        let parent = Owned::new(parent);
        if signal(name).is_err() || WaitForSingleObject(*parent, INFINITE) != WAIT_OBJECT_0 { return; }
        lock
    };
    let exe = Path::new(path);
    let back = folder().join("previous.exe");
    let same = || matches!((fs::read(exe), fs::read(&back)), (Ok(a), Ok(b)) if a == b);
    if fs::copy(exe, &back).is_ok() && same() && put(&me, exe).is_ok() {
        let mut cmd = Command::new(exe);
        cmd.arg("--updated");
        if launch(cmd, tray, 60, &AtomicBool::new(false)).is_some() { return; }
        if put(&back, exe).is_err() || !same() { return; }
    }
    drop(mutex);
    let mut cmd = Command::new(exe);
    cmd.arg("--restored");
    if tray { cmd.arg(tray::QUIET); }
    let _ = cmd.spawn();
}

fn put(from: &Path, exe: &Path) -> io::Result<()> {
    let new = exe.with_extension("exe.new");
    let mut file = fs::File::create(&new)?;
    let result = (|| {
        io::copy(&mut fs::File::open(from)?, &mut file)?;
        file.sync_all()?;
        drop(file);
        // 백신이 잠깐 잡아도 원래 이름이 비는 틈 없이 교체
        let start = Instant::now();
        loop {
            match fs::rename(&new, exe) {
                Err(e) if matches!(e.raw_os_error(), Some(5 | 32)) && start.elapsed() < Duration::from_secs(5) => {
                    thread::sleep(Duration::from_millis(50));
                }
                result => return result,
            }
        }
    })();
    if result.is_err() { let _ = fs::remove_file(new); }
    result
}
