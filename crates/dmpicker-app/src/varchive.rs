//! V-Archive 기록 사본과 조회

pub mod feat;
pub mod upload;

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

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
    pub(crate) fn from_rate(rate: u16, max_combo: bool) -> Self {
        Self { score: f64::from(rate) / 100.0, max_combo }
    }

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

/// 한 곡의 난이도별 기록 (`Diff::ALL` 차례)
pub(crate) type SongRecords = [Option<Record>; 4];

impl Snapshot {
    pub(crate) fn song(&self, title: u32) -> SongRecords {
        Diff::ALL.map(|diff| self.records.get(&(title, diff)).cloned())
    }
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

/// 방송 모드에서 가리는 글, `Display`가 없어서 다른 글에 그냥 섞으면 컴파일이 안 됨
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Private(String);

/// 가린 자리에 보이는 글, 원래 글의 길이도 안 드러나게 늘 같음
/// 흐리게만 하면 후보 이름을 같은 글꼴로 그려 견줘서 알아낼 수 있음
const HIDDEN: &str = "비공개";

impl Private {
    /// 화면에 그릴 글, `hide`는 방송 모드
    pub(crate) fn shown(&self, hide: bool) -> &str {
        if hide && !self.0.is_empty() { HIDDEN } else { &self.0 }
    }

    /// 가리지 않은 값, 저장과 사이트 주소에만 씀
    pub(crate) fn real(&self) -> &str {
        &self.0
    }
}

/// 응답에 같이 오는 회원, 닉네임은 회원이 바꿀 수 있어서 화면과 바로가기 주소에만 씀
#[derive(Clone, Debug, PartialEq)]
struct Member {
    no: u64,
    nickname: Private,
}

fn parse_response(raw: &[u8], mode: Mode, received_at: u64) -> Option<(Member, Snapshot)> {
    let value: Value = serde_json::from_slice(raw).ok()?;
    if !value["success"].as_bool()? || value["button"].as_u64()? != button(mode) as u64 {
        return None;
    }
    let values = value["records"].as_array()?;
    if value["count"].as_u64()? != values.len() as u64 {
        return None;
    }
    let member = Member { no: value["userNo"].as_u64()?, nickname: Private(value["nickname"].as_str().unwrap_or_default().to_owned()) };
    Some((member, Snapshot { received_at, records: records(values)? }))
}

pub(crate) const SITE: &str = "https://v-archive.net";
/// 조회 토큰을 복사하는 곳
pub(crate) const MY_PAGE: &str = "https://v-archive.net/mypage";
/// 받아 둔 기록 사본
pub(crate) const CACHE_FILE: &str = "varchive.json";

pub fn button(mode: Mode) -> u8 {
    crate::nav_mode(mode).buttons()
}

fn url(mode: Mode) -> String {
    format!("{SITE}/api/v2/open-token/archive/button/{}", button(mode))
}

pub fn valid_rate(rate: f64) -> bool {
    rate.is_finite() && (0.0..=100.0).contains(&rate)
}

/// 사본이 어느 조회 토큰으로 받은 것인지 가리는 값, 사본 파일을 남에게 줘도 토큰은 안 넘어감
fn mark(token: &str) -> String {
    if token.is_empty() { String::new() } else { dmpicker_update::sha256(token.as_bytes()) }
}

/// 받는 동안의 기록 줄 상태 글
pub(crate) const LOADING: &str = "기록 불러오는 중";
pub(crate) const LOAD_FAILED: &str = "기록을 불러올 수 없음";
const TOKEN_DENIED: &str = "사용할 수 없는 토큰";

pub fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs()
}

#[derive(Clone, Default)]
pub struct Cache {
    pub token: String,
    nickname: Private,
    user_no: Option<u64>,
    pub modes: [Option<Snapshot>; 4],
    pub loading: bool,
    failed: [bool; 4],
    /// 서버가 조회 토큰을 안 받아 줌
    denied: bool,
    generation: u64,
}

impl Cache {
    /// 다시 받으면 되는 사본이라 못 읽으면 빈 사본으로 시작하고 다음 저장에서 덮어씀
    /// 막아 두면 옛 버전 파일이나 깨진 파일을 지우기 전까지 매번 저장 못 함
    pub fn load(path: &Path, token: &str) -> Self {
        let token = token.trim();
        let mut cache = Self::saved(path).filter(|c| c.token == mark(token)).unwrap_or_default();
        cache.token = token.to_owned();
        cache
    }

    pub(crate) fn saved(path: &Path) -> Option<Self> {
        Self::from_bytes(&std::fs::read(path).ok()?)
    }

    /// 파일엔 토큰이 없어서 `token`엔 대신 저장한 값 (`mark`)이 들어감
    pub(crate) fn from_bytes(raw: &[u8]) -> Option<Self> {
        let value: Value = serde_json::from_slice(raw).ok()?;
        // 1은 닉네임으로 받던 사본
        if value["version"].as_u64()? != 2 {
            return None;
        }
        let text = |key: &str| value[key].as_str().map(str::to_owned);
        let mut cache = Self {
            token: text("tokenHash")?,
            nickname: Private(text("nickname")?),
            user_no: value["userNo"].as_u64(),
            denied: value["denied"].as_bool().unwrap_or_default(),
            ..Self::default()
        };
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
                let records: Vec<Value> = snapshot.records.iter().map(|(&(title, diff), record)| json!({
                    "title": title, "pattern": diff.label(), "score": record.score, "maxCombo": record.max_combo,
                })).collect();
                // json!에 넣으면 기록 수천 개를 통째로 한 번 더 복사함
                let mut mode_json = json!({ "received_at": snapshot.received_at });
                mode_json["records"] = records.into();
                modes.insert(mode.label().to_owned(), mode_json);
            }
        }
        let mut all = json!({ "version": 2, "tokenHash": mark(&self.token), "nickname": self.nickname.real(), "userNo": self.user_no, "denied": self.denied });
        all["modes"] = modes.into();
        all
    }

    pub fn save(&self, path: &Path) -> Result<(), &'static str> {
        crate::sys::save_file(path, self.json().to_string().as_bytes()).map_err(|_| "기록 저장 실패")
    }

    pub fn set_token(&mut self, token: &str) {
        let token = token.trim();
        if self.token != token {
            *self = Self { token: token.to_owned(), generation: self.generation.wrapping_add(1), ..Self::default() };
        }
    }

    pub fn connected(&self) -> bool {
        !self.token.is_empty()
    }

    /// 누구 토큰인지 아직 모름
    pub(crate) fn checking(&self) -> bool {
        self.connected() && self.loading && (self.denied || self.user_no.is_none())
    }

    /// 연결 시트의 조회 토큰 줄 설명, `account`는 계정 파일의 회원번호
    pub(crate) fn link_note(&self, account: Option<u64>, hide: bool) -> &str {
        self.link_problem(account).unwrap_or_else(|| self.nickname.shown(hide))
    }

    /// 조회 토큰을 못 쓰는 까닭
    pub(crate) fn link_problem(&self, account: Option<u64>) -> Option<&'static str> {
        if !self.connected() {
            return Some("마이페이지에서 복사 후 등록");
        }
        if self.checking() {
            return Some("확인하는 중");
        }
        if self.denied {
            return Some(TOKEN_DENIED);
        }
        if self.user_no.is_none() {
            return Some(LOAD_FAILED);
        }
        account.zip(self.user_no).is_some_and(|(a, b)| a != b).then_some("계정 파일과 조회 토큰 불일치")
    }

    pub(crate) fn matches_account(&self, account: Option<u64>) -> bool {
        account.is_some() && self.verified_member() == account
    }

    /// 회원을 모른 채 조회가 끊겼으면 다음에 열 때 다시 확인
    pub(crate) fn needs_member(&self) -> bool {
        self.connected() && !self.denied && self.user_no.is_none() && !self.loading
    }

    pub(crate) fn verified_member(&self) -> Option<u64> {
        self.user_no.filter(|_| self.connected() && !self.denied)
    }

    /// 확인된 회원의 닉네임, 아직 모르거나 거절된 토큰이면 None
    pub(crate) fn member_name(&self) -> Option<&Private> {
        self.verified_member().map(|_| &self.nickname)
    }

    pub(crate) fn complete(&self) -> bool {
        upload::owner(self).is_ok()
    }

    // 예전 사본으로 목록은 그릴 수 있어도 등록은 이번 조회가 모두 성공해야 함
    pub(crate) fn refreshed(&self) -> bool {
        !self.loading && !self.failed.contains(&true) && self.complete()
    }

    pub fn known(&self, mode: Mode) -> bool {
        self.modes[mode.index()].is_some()
    }

    pub fn record(&self, title: u32, mode: Mode, diff: Diff) -> Option<&Record> {
        self.modes[mode.index()].as_ref()?.records.get(&(title, diff))
    }

    pub(crate) fn song(&self, title: u32, mode: Mode) -> SongRecords {
        self.modes[mode.index()].as_ref().map_or_else(Default::default, |s| s.song(title))
    }

    /// 그 곡만 새로 받은 기록으로 바꿈, 서버에서 지운 기록은 사본에서도 지움
    /// 받는 동안 사본이 `before`에서 바뀌었으면 새로 받은 쪽이 옛 값일 수 있어서 그대로 둠
    pub(crate) fn replace_song(&mut self, title: u32, mode: Mode, before: &SongRecords, latest: SongRecords) -> bool {
        let Some(snapshot) = self.modes[mode.index()].as_mut().filter(|s| latest != *before && s.song(title) == *before) else {
            return false;
        };
        for (diff, record) in Diff::ALL.into_iter().zip(latest) {
            match record {
                Some(record) => snapshot.records.insert((title, diff), record),
                None => snapshot.records.remove(&(title, diff)),
            };
        }
        true
    }

    // 등록을 시작할 때 복제한 사본에서 조회 진행 상태까지 되살리지 않게 기록만 가져옴
    pub(crate) fn apply_upload(&mut self, uploaded: Cache) {
        if self.user_no == uploaded.user_no {
            self.modes = uploaded.modes;
        }
    }

    pub fn apply(&mut self, reply: Reply) -> bool {
        if reply.generation != self.generation {
            return false;
        }
        self.loading = false;
        // 거절 뒤 통신만 끊겼을 때 옛 회원번호로 다시 연결되면 안 됨
        self.denied = reply.denied || self.denied && reply.member.is_none();
        if let Some(member) = reply.member {
            // 다른 회원 기록을 옛 사본에 섞지 않음
            if self.user_no != Some(member.no) {
                self.modes = Default::default();
                self.user_no = Some(member.no);
            }
            self.nickname = member.nickname;
        }
        for (i, result) in reply.modes.into_iter().enumerate() {
            self.failed[i] = result.is_none();
            if let Some(snapshot) = result {
                self.modes[i] = Some(snapshot);
            }
        }
        true
    }

    pub fn status(&self, mode: Mode, now: u64, hide: bool) -> String {
        if !self.connected() {
            return "마이페이지에서 조회 토큰 복사 후 등록".into();
        }
        if self.loading {
            return LOADING.into();
        }
        if self.denied {
            return TOKEN_DENIED.into();
        }
        let snapshot = self.modes[mode.index()].as_ref();
        if self.failed[mode.index()] {
            return snapshot.map_or_else(|| LOAD_FAILED.into(), |s| format!("갱신 실패 · {} 기록 사용 중", ago(s.received_at, now)));
        }
        let Some(snapshot) = snapshot else {
            return "새로고침으로 기록 불러오기".into();
        };
        // 모드는 검색어에 따라 여럿일 수 있어서 안 붙임
        format!("{} · {}", self.nickname.shown(hide), ago(snapshot.received_at, now))
    }
}

/// 시각만 쓰면 며칠 전 사본도 오늘 기록처럼 읽힘
pub(crate) fn ago(received_at: u64, now: u64) -> String {
    let elapsed = now.saturating_sub(received_at);
    match elapsed {
        0..60 => "방금 전".into(),
        60..3600 => format!("{}분 전", elapsed / 60),
        3600..86400 => format!("{}시간 전", elapsed / 3600),
        _ => format!("{}일 전", elapsed / 86400),
    }
}

#[derive(Default)]
pub struct Reply {
    generation: u64,
    member: Option<Member>,
    denied: bool,
    modes: [Option<Snapshot>; 4],
}

struct Job {
    generation: u64,
    token: String,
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
        let job = Job { generation: cache.generation, token: cache.token.clone(), hwnd: hwnd.0 as isize };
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
        let failed = Reply { generation: job.generation, ..Reply::default() };
        if std::thread::Builder::new().spawn(move || {
            let reply = receive(job.generation, |url| {
                // 헤더에 못 싣는 글자가 섞인 글은 보내지 않아도 거절될 걸 앎
                if !job.token.bytes().all(|b| b.is_ascii_graphic()) {
                    return Err(Some(401));
                }
                let got = crate::http::varchive(url, &job.token, crate::http::RECORD_SECS, &cancel);
                got.map_err(|e| e.status)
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

/// `get`은 주소를 받아 본문이나 실패한 HTTP 상태를 줌
fn receive(generation: u64, get: impl Fn(&str) -> Result<Vec<u8>, Option<u16>> + Sync) -> Reply {
    let mut member: Option<Member> = None;
    let denied = AtomicBool::new(false);
    let modes = std::thread::scope(|scope| {
        let (fetch, denied) = (&get, &denied);
        let pending = Mode::ALL.map(|mode| {
            let task = move || match fetch(&url(mode)) {
                Ok(raw) => parse_response(&raw, mode, now()),
                Err(status) => {
                    if status == Some(401) {
                        denied.store(true, Ordering::Relaxed);
                    }
                    None
                }
            };
            std::thread::Builder::new().spawn_scoped(scope, task).ok()
        });
        // 응답 순서와 상관없이 모드 순서대로 같은 회원인지 확인
        pending.map(|task| {
            let (who, snapshot) = task?.join().ok()??;
            let no = who.no;
            (member.get_or_insert(who).no == no).then_some(snapshot)
        })
    });
    Reply { generation, member, denied: denied.into_inner(), modes }
}
