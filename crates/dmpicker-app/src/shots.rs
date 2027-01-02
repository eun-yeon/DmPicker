//! 등록된 판의 화면을 사진 폴더에 날짜별로 저장

use std::ffi::OsString;
use std::io;
use std::os::windows::ffi::OsStringExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::{self, JoinHandle};

use dmpicker_engine::result::names::{self, Scene, Who};
use dmpicker_engine::result::versus::Judge;
use dmpicker_engine::Rgb;
use image::codecs::png::PngEncoder;
use image::{ExtendedColorType, ImageEncoder};
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::UI::Shell::{FOLDERID_Pictures, SHGetKnownFolderPath, KF_FLAG_CREATE};

use crate::{day, sys, APP_NAME};

/// 압축한 화면
#[derive(Debug)]
pub struct Photo {
    pub png: Vec<u8>,
    scene: Scene,
}

impl Photo {
    fn new(frame: &Rgb, scene: Scene) -> Option<Self> {
        Some(Self { png: encode(frame)?, scene })
    }

    /// 닉네임을 가린 것, 안 가리거나 가릴 자리를 못 찾았으면 None
    /// 못 보낸 기록이 쌓여도 한 장씩만 들고 있게 저장할 때 만듦
    fn hidden(&self, who: Who) -> Option<Vec<u8>> {
        // 프리스타일엔 내 이름만 있음
        if who == Who::default() || matches!(self.scene, Scene::Freestyle) && !who.mine {
            return None;
        }
        encode(&names::hidden(Rgb::decode(&self.png).ok()?, self.scene, who)?)
    }
}

/// 기록과 같이 다니는 사진, 못 찍었으면 None
/// 다 찍기 전에 등록이 끝날 수 있어서 저장할 때 기다림
#[derive(Debug, Default)]
pub struct Shot(Option<JoinHandle<Option<Photo>>>);

/// 사진이 달라도 같은 기록
impl PartialEq for Shot {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl Eq for Shot {}

impl Shot {
    /// 4K는 한 장 찍는 데 75 ms쯤 걸려서 기록 읽기가 안 기다리게 따로 찍음
    pub fn of(scene: Scene, shoot: impl FnOnce() -> Option<Rgb> + Send + 'static) -> Self {
        Self(start(move || Photo::new(&shoot()?, scene)))
    }

    /// 찍은 적이 없음, 다 찍을 때까지 안 기다리려고 결과는 안 봄
    pub fn is_none(&self) -> bool {
        self.0.is_none()
    }

    /// 못 찍었으면 `spare`를 대신 남김, 찍는 중일 수 있어서 그 결과도 따로 기다림
    pub fn or(self, scene: Scene, spare: impl FnOnce() -> Option<Rgb> + Send + 'static) -> Self {
        Self(start(move || self.photo().or_else(|| Photo::new(&spare()?, scene))))
    }

    /// 다 찍힐 때까지 기다림, 못 찍었으면 None
    pub fn photo(self) -> Option<Photo> {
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

/// `at`은 기록을 읽은 때, `who`는 가린 사진을 따로 남길 닉네임, 저장하지 못하면 `failed`를 켬
pub fn save(shot: Shot, judge: Judge, at: u64, who: Who, failed: Arc<AtomicBool>) {
    let (day, name) = (sys::local_day(at).unwrap_or_default(), sys::local_stamp(at).unwrap_or_default());
    start(move || {
        let Some(photo) = shot.photo() else { return };
        let saved = pictures().and_then(|root| {
            write(&root.join(folder(judge, day, false)), &name, &photo.png)?;
            photo.hidden(who).map_or(Ok(()), |png| write(&root.join(folder(judge, day, true)), &name, &png))
        });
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

/// `hidden`은 닉네임을 가린 사진
fn folder(judge: Judge, day: i32, hidden: bool) -> PathBuf {
    let (y, m, d) = day::date(day);
    let mut dir = home().join(format!("{y}-{m:02}-{d:02}"));
    if hidden {
        dir.push("Names Hidden");
    }
    match judge {
        Judge::Standard => dir,
        Judge::Hard => dir.join("HARD JUDGEMENT"),
        Judge::Max => dir.join("MAX JUDGEMENT"),
    }
}

/// 시계가 뒤로 맞춰져 같은 이름이 또 나와도 앞 사진을 안 덮게 번호를 붙임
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
