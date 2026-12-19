//! V-Archive 기록 사본과 수동 갱신

pub mod upload;

use std::collections::BTreeMap;
use std::fmt::Write;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use dmpicker_search::{Diff, Mode};
use serde_json::{json, Value};
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::WindowsAndMessaging::WM_APP;

pub const READY: u32 = WM_APP + 6;

#[derive(Clone, Debug, PartialEq)]
pub struct Record {
    pub score: f64,
    pub max_combo: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Badge {
    MaxCombo,
    Perfect,
}

impl Record {
    pub fn badge(&self) -> Option<Badge> {
        if self.score == 100.0 { Some(Badge::Perfect) } else { self.max_combo.then_some(Badge::MaxCombo) }
    }

    pub fn rate(&self) -> u16 {
        (self.score * 100.0).round() as u16
    }

    pub fn rate_text(&self) -> String {
        format!("{:.2}%", self.score)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Snapshot {
    pub received_at: u64,
    pub records: BTreeMap<(u32, Diff), Record>,
}

/// 앱 곡 목록에 아직 없는 곡도 남김, 거르면 곡 데이터를 받기 전이나 새 DLC 곡 기록이 빠져 기록 없음으로 걸림
fn records(values: &[Value]) -> Option<BTreeMap<(u32, Diff), Record>> {
    let mut records = BTreeMap::new();
    for value in values {
        let title = u32::try_from(value["title"].as_u64()?).ok()?;
        let Some(diff) = value["pattern"].as_str().and_then(Diff::from_label) else {
            continue;
        };
        let score = value["score"].as_f64().filter(|s| valid_rate(*s))?;
        records.insert((title, diff), Record { score, max_combo: value["maxCombo"].as_bool()? });
    }
    Some(records)
}

fn parse_response(raw: &[u8], mode: Mode, received_at: u64) -> Option<(u64, Snapshot)> {
    let value: Value = serde_json::from_slice(raw).ok()?;
    if !value["success"].as_bool()? || value["button"].as_u64()? != button(mode) as u64 {
        return None;
    }
    let values = value["records"].as_array()?;
    if value["count"].as_u64()? != values.len() as u64 {
        return None;
    }
    Some((value["userNo"].as_u64()?, Snapshot { received_at, records: records(values)? }))
}

pub fn button(mode: Mode) -> u8 {
    [4, 5, 6, 8][mode.index()]
}

fn url(nickname: &str, mode: Mode) -> String {
    let mut encoded = String::new();
    for byte in nickname.bytes() {
        if byte.is_ascii_alphanumeric() || b"-._~".contains(&byte) {
            encoded.push(byte as char);
        } else {
            let _ = write!(encoded, "%{byte:02X}");
        }
    }
    format!("https://v-archive.net/api/v2/archive/{encoded}/button/{}", button(mode))
}

pub fn valid_rate(rate: f64) -> bool {
    rate.is_finite() && (0.0..=100.0).contains(&rate)
}

/// 받는 동안의 기록 줄 상태 글
const LOADING: &str = "기록을 불러오고 있어요";

pub fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs()
}

#[derive(Clone)]
pub struct Cache {
    pub nickname: String,
    user_no: Option<u64>,
    pub modes: [Option<Snapshot>; 4],
    pub loading: bool,
    /// 받기 시작한 때, 불러오는 중 글을 훑는 빛이 여기서 시작함
    pub loading_at: Instant,
    failed: [bool; 4],
    generation: u64,
}

impl Default for Cache {
    fn default() -> Self {
        Self { nickname: String::new(), user_no: None, modes: Default::default(), loading: false, loading_at: Instant::now(), failed: [false; 4], generation: 0 }
    }
}

impl Cache {
    /// 다시 받으면 되는 사본이라 못 읽으면 빈 사본으로 시작하고 다음 저장에서 덮어씀
    /// 막아 두면 옛 버전 파일이나 깨진 파일을 지우기 전까지 매번 저장 못 함
    pub fn load(path: &Path, nickname: &str) -> Self {
        let mut cache = Self::saved(path).unwrap_or_default();
        cache.set_nickname(nickname);
        cache
    }

    pub(crate) fn saved(path: &Path) -> Option<Self> {
        Self::from_bytes(&std::fs::read(path).ok()?)
    }

    pub(crate) fn from_bytes(raw: &[u8]) -> Option<Self> {
        let value: Value = serde_json::from_slice(raw).ok()?;
        if value["version"].as_u64()? != 1 {
            return None;
        }
        let mut cache = Self { nickname: value["nickname"].as_str()?.to_owned(), user_no: value["userNo"].as_u64(), ..Self::default() };
        let modes = value["modes"].as_object()?;
        for mode in Mode::ALL {
            if let Some(v) = modes.get(mode.label()) {
                cache.modes[mode.index()] = Some(Snapshot {
                    received_at: v["received_at"].as_u64()?,
                    records: records(v["records"].as_array()?)?,
                });
            }
        }
        Some(cache)
    }

    fn json(&self) -> Value {
        let mut modes = serde_json::Map::new();
        for mode in Mode::ALL {
            if let Some(snapshot) = &self.modes[mode.index()] {
                let records: Vec<_> = snapshot.records.iter().map(|(&(title, diff), record)| json!({
                    "title": title, "pattern": diff.label(), "score": record.score, "maxCombo": record.max_combo,
                })).collect();
                modes.insert(mode.label().to_owned(), json!({ "received_at": snapshot.received_at, "records": records }));
            }
        }
        json!({ "version": 1, "nickname": self.nickname, "userNo": self.user_no, "modes": modes })
    }

    pub fn save(&self, path: &Path) -> Result<(), &'static str> {
        crate::sys::save_file(path, self.json().to_string().as_bytes()).map_err(|_| "기록을 저장하지 못했어요")
    }

    pub fn set_nickname(&mut self, nickname: &str) {
        let nickname = nickname.trim();
        if self.nickname == nickname {
            return;
        }
        self.nickname = nickname.to_owned();
        self.user_no = None;
        self.modes = Default::default();
        self.failed = [false; 4];
        self.loading = false;
        self.generation = self.generation.wrapping_add(1);
    }

    pub fn connected(&self) -> bool {
        !self.nickname.is_empty()
    }

    pub(crate) fn user_no(&self) -> Option<u64> {
        self.user_no
    }

    pub(crate) fn member_changed(&self, previous: Option<u64>) -> bool {
        previous.zip(self.user_no).is_some_and(|(old, new)| old != new)
    }

    pub(crate) fn complete(&self) -> bool {
        upload::owner(self).is_ok()
    }

    // 예전 사본으로 목록은 그릴 수 있어도 등록은 이번 조회가 모두 성공해야 함
    pub(crate) fn refreshed(&self) -> bool {
        !self.loading && !self.failed.contains(&true) && self.complete()
    }

    pub fn known(&self, mode: Mode) -> bool {
        self.connected() && self.modes[mode.index()].is_some()
    }

    pub fn record(&self, title: u32, mode: Mode, diff: Diff) -> Option<&Record> {
        if !self.connected() {
            return None;
        }
        self.modes[mode.index()].as_ref()?.records.get(&(title, diff))
    }

    // 등록을 시작할 때 복제한 사본에서 조회 진행 상태까지 되살리지 않게 기록만 가져옴
    pub(crate) fn apply_upload(&mut self, uploaded: Cache) {
        if self.user_no == uploaded.user_no {
            self.modes = uploaded.modes;
        }
    }

    pub fn apply(&mut self, reply: Reply) -> bool {
        if reply.generation != self.generation || reply.nickname != self.nickname {
            return false;
        }
        self.loading = false;
        // 회원번호 없는 옛 사본에 새 회원의 일부 모드만 섞으면 다음 조회 때 구분할 수 없음
        if self.user_no.is_none() && self.modes.iter().any(Option::is_some) && reply.modes.iter().any(Option::is_none) {
            self.failed = [true; 4];
            return true;
        }
        // 같은 닉네임의 다른 회원 기록을 옛 사본에 섞지 않음
        if reply.user_no.is_some() && self.user_no != reply.user_no {
            self.modes = Default::default();
            self.user_no = reply.user_no;
        }
        for (i, result) in reply.modes.into_iter().enumerate() {
            self.failed[i] = result.is_none();
            if let Some(snapshot) = result {
                self.modes[i] = Some(snapshot);
            }
        }
        true
    }

    pub fn status(&self, mode: Mode, now: u64) -> String {
        if !self.connected() {
            return "닉네임을 넣으면 기록 필터를 쓸 수 있어요".into();
        }
        if self.loading {
            return LOADING.into();
        }
        let snapshot = self.modes[mode.index()].as_ref();
        if self.failed[mode.index()] {
            return snapshot.map_or_else(|| "기록을 불러오지 못했어요".into(), |s| format!("갱신 실패 · {} 기록 사용 중", ago(s.received_at, now)));
        }
        let Some(snapshot) = snapshot else {
            return "새로고침으로 기록을 불러와 주세요".into();
        };
        // 받은 때만, 닉네임은 옆 버튼에 있고 모드는 검색어에 따라 여럿일 수 있어서 안 붙임
        ago(snapshot.received_at, now)
    }
}

/// 시각만 쓰면 며칠 전 사본도 오늘 기록처럼 읽힘
fn ago(received_at: u64, now: u64) -> String {
    let elapsed = now.saturating_sub(received_at);
    match elapsed {
        0..60 => "방금 전".into(),
        60..3600 => format!("{}분 전", elapsed / 60),
        3600..86400 => format!("{}시간 전", elapsed / 3600),
        _ => format!("{}일 전", elapsed / 86400),
    }
}

pub struct Reply {
    user_no: Option<u64>,
    generation: u64,
    nickname: String,
    modes: [Option<Snapshot>; 4],
}

struct Job {
    generation: u64,
    nickname: String,
    hwnd: isize,
}

pub struct Loader {
    active: Option<Arc<AtomicBool>>,
    queued: Option<Job>,
    tx: Sender<Reply>,
    rx: Receiver<Reply>,
}

impl Default for Loader {
    fn default() -> Self {
        let (tx, rx) = mpsc::channel();
        Self { active: None, queued: None, tx, rx }
    }
}

impl Loader {
    pub fn request(&mut self, cache: &mut Cache, hwnd: HWND) {
        if cache.loading {
            return;
        }
        if let Some(cancel) = &self.active {
            cancel.store(true, Ordering::Release);
        }
        self.queued = None;
        if !cache.connected() {
            return;
        }
        cache.loading = true;
        cache.loading_at = Instant::now();
        let job = Job { generation: cache.generation, nickname: cache.nickname.clone(), hwnd: hwnd.0 as isize };
        if self.active.is_some() {
            self.queued = Some(job);
        } else {
            self.start(job);
        }
    }

    fn start(&mut self, job: Job) {
        let cancel = Arc::new(AtomicBool::new(false));
        self.active = Some(cancel.clone());
        let (tx, hwnd) = (self.tx.clone(), job.hwnd);
        let failed = Reply { user_no: None, generation: job.generation, nickname: job.nickname.clone(), modes: Default::default() };
        if std::thread::Builder::new().spawn(move || {
            let reply = receive(job, |url| {
                let got = crate::http::varchive(url, &cancel);
                got.ok()
            });
            let _ = tx.send(reply);
            crate::sys::notify(hwnd, READY);
        }).is_err() {
            let _ = self.tx.send(failed);
            crate::sys::notify(hwnd, READY);
        }
    }

    pub fn take(&mut self) -> Option<Reply> {
        let reply = self.rx.try_recv().ok()?;
        self.active = None;
        if let Some(job) = self.queued.take() {
            self.start(job);
        }
        Some(reply)
    }
}

fn receive(job: Job, get: impl Fn(&str) -> Option<Vec<u8>> + Sync) -> Reply {
    let mut user_no = None;
    let modes = std::thread::scope(|scope| {
        let fetch = &get;
        let pending = Mode::ALL.map(|mode| {
            let path = url(&job.nickname, mode);
            std::thread::Builder::new().spawn_scoped(scope, move || parse_response(&fetch(&path)?, mode, now())).ok()
        });
        // 응답 순서와 상관없이 모드 순서대로 같은 회원인지 확인
        pending.map(|task| {
            let (id, snapshot) = task?.join().ok()??;
            (*user_no.get_or_insert(id) == id).then_some(snapshot)
        })
    });
    Reply { user_no, generation: job.generation, nickname: job.nickname, modes }
}
