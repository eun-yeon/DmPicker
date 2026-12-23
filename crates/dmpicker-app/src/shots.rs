//! 등록된 판의 화면을 사진 폴더에 날짜별로 저장

use std::ffi::OsString;
use std::io;
use std::os::windows::ffi::OsStringExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::{self, JoinHandle};

use dmpicker_engine::result::versus::Judge;
use dmpicker_engine::Rgb;
use image::codecs::png::PngEncoder;
use image::{ExtendedColorType, ImageEncoder};
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::UI::Shell::{FOLDERID_Pictures, SHGetKnownFolderPath, KF_FLAG_CREATE};

use crate::upload::Entry;
use crate::{day, sys, APP_NAME};

/// 기록과 같이 다니는 PNG, 못 찍었으면 None
/// 다 찍기 전에 등록이 끝날 수 있어서 저장할 때 기다림
#[derive(Debug, Default)]
pub struct Shot(Option<JoinHandle<Option<Vec<u8>>>>);

/// 사진이 달라도 같은 기록
impl PartialEq for Shot {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl Eq for Shot {}

impl Shot {
    /// 4K는 한 장 찍는 데 75 ms쯤 걸려서 기록 읽기가 안 기다리게 따로 찍음
    pub fn of(shoot: impl FnOnce() -> Option<Rgb> + Send + 'static) -> Self {
        Self(start(move || encode(&shoot()?)))
    }

    /// 못 찍었으면 `spare`를 대신 남김, 찍는 중일 수 있어서 그 결과도 따로 기다림
    pub fn or(self, spare: impl FnOnce() -> Option<Rgb> + Send + 'static) -> Self {
        Self(start(move || self.png().or_else(|| encode(&spare()?))))
    }

    /// 다 찍힐 때까지 기다림, 못 찍었으면 None
    pub fn png(self) -> Option<Vec<u8>> {
        self.0?.join().ok()?
    }
}

/// 스레드를 못 띄우면 사진만 빠짐, thread::spawn은 앱까지 꺼짐
fn start<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> Option<JoinHandle<T>> {
    thread::Builder::new().spawn(work).ok()
}

fn encode(frame: &Rgb) -> Option<Vec<u8>> {
    let mut png = Vec::new();
    PngEncoder::new(&mut png).write_image(&frame.data, frame.width as u32, frame.height as u32, ExtendedColorType::Rgb8).ok()?;
    Some(png)
}

/// `day`는 친 날, 저장하지 못하면 `failed`를 켬
pub fn save(shot: Shot, entry: &Entry, title: &str, day: i32, failed: Arc<AtomicBool>) {
    let (dir, name) = (folder(entry.judge, day), name(title, entry));
    start(move || {
        let Some(png) = shot.png() else { return };
        let saved = pictures().and_then(|root| write(&root.join(dir), &name, &png));
        if let Err(e) = saved {
            eprintln!("스크린샷 저장 실패 {e}");
            failed.store(true, Ordering::Relaxed);
        }
    });
}

/// 한 장도 안 찍었으면 아직 없어서 만들어 둠
pub fn open_dir() -> io::Result<PathBuf> {
    let dir = pictures()?.join(home());
    std::fs::create_dir_all(&dir)?;
    Ok(dir)
}

fn home() -> PathBuf {
    Path::new(APP_NAME).join("Screenshots")
}

fn folder(judge: Judge, day: i32) -> PathBuf {
    let (y, m, d) = day::date(day);
    let dir = home().join(format!("{y}-{m:02}-{d:02}"));
    match judge {
        Judge::Standard => dir,
        Judge::Hard => dir.join("HARD JUDGEMENT"),
        Judge::Max => dir.join("MAX JUDGEMENT"),
    }
}

/// "OBLIVION - 4B SC - 98.56%"
fn name(title: &str, entry: &Entry) -> String {
    // 파일 이름에 못 쓰는 글자는 모양이 같은 전각으로
    let title: String = title.chars().map(|c| match c {
        '"' | '*' | '/' | ':' | '<' | '>' | '?' | '\\' | '|' => char::from_u32(c as u32 + 0xFEE0).unwrap_or(' '),
        c if c.is_control() => ' ',
        c => c,
    }).collect();
    format!("{} - {} {} - {}", title.trim(), entry.chart.mode.label(), entry.chart.diff.label(), entry.record().rate_text())
}

/// 맥스 콤보만 새로 나면 같은 날 같은 이름이 또 나와서 번호를 붙임
fn write(dir: &Path, name: &str, png: &[u8]) -> io::Result<()> {
    let mut path = dir.join(format!("{name}.png"));
    let mut n = 1;
    while path.try_exists()? {
        n += 1;
        path = dir.join(format!("{name} ({n}).png"));
    }
    sys::save_file(&path, png)
}

/// 사용자가 다른 드라이브로 옮긴 사진 폴더도 따라가고, 지웠으면 다시 만듦
fn pictures() -> io::Result<PathBuf> {
    unsafe {
        let raw = SHGetKnownFolderPath(&FOLDERID_Pictures, KF_FLAG_CREATE, None)?;
        let path = OsString::from_wide(raw.as_wide());
        CoTaskMemFree(Some(raw.0.cast()));
        Ok(path.into())
    }
}
