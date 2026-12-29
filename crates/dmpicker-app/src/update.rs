//! 곡 데이터 선택과 백그라운드 갱신

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use dmpicker_engine::{features::FEATURE_VERSION, RefSet};
use dmpicker_update as feed;
use feed::exe::{ExeRelease, Version};
use feed::notify::{Notice, Snapshot, Summary};
use feed::state::{self, CheckAction, CheckError, UpdateState};
use feed::store::{self, Generation, Pointer, Staging};
use windows::Win32::System::Threading::{
    GetCurrentThread, SetThreadPriority, THREAD_MODE_BACKGROUND_BEGIN,
};

use crate::{catalog::Catalog, http};

const BASELINE_FILE: &str = "notified-baseline.json";
const CHECKED_TEXT: &str = "곡 데이터 확인 완료";
const SAVE_FAILED_TEXT: &str = "곡 데이터 저장 실패";
/// 1.0.0이 쓰던 특징 캐시, 받은 세대를 쓰기 시작하면 지움
const OLD_REFS_CACHE: &str = "refs.cache";

pub struct Active {
    pub generation: Option<Arc<Generation>>,
    pub snapshot: Snapshot,
}

impl Active {
    /// 검색할 곡이 있음
    pub fn has_data(&self) -> bool {
        !self.snapshot.songs.is_empty()
    }

    fn tag(&self) -> Option<&str> {
        self.generation
            .as_ref()
            .map(|g| g.manifest.release_tag.as_str())
    }

    /// 받아 둔 세대의 폴더 이름
    fn name(&self) -> Option<String> {
        self.generation.as_ref().and_then(|g| {
            let name = store::generation_name(&g.manifest.release_tag);
            (g.path.file_name().and_then(|n| n.to_str()) == Some(name.as_str())).then_some(name)
        })
    }
}

pub struct Startup {
    pub catalog: Catalog,
    pub refs: Option<Arc<RefSet>>,
    pub active: Arc<Active>,
    state: UpdateState,
    baseline: Snapshot,
}

/// 특징 계산 전에 곡 목록을 읽어 화면부터 준비
pub fn preview(root: &Path, bundled: &Path) -> Startup {
    load_startup(root, bundled, false)
}

/// 시작 준비는 별도 스레드에서 마침
pub fn start_initial(root: PathBuf, bundled: PathBuf) -> JoinHandle<Startup> {
    std::thread::spawn(move || load_startup(&root, &bundled, true))
}

/// `prepare`면 특징까지 준비한 뒤 pointer를 고치고 남은 세대 정리
/// 아니면 화면을 먼저 띄우려고 곡 목록만 읽음
fn load_startup(root: &Path, bundled: &Path, prepare: bool) -> Startup {
    let data = root.join("data");
    if prepare {
        if let Err(error) = std::fs::create_dir_all(&data) {
            eprintln!("data directory: {error}");
        }
    }
    let state_path = root.join(feed::state::STATE_FILE);
    let mut state = UpdateState::load(&state_path).unwrap_or_default();
    let blocked = state.blocked_generation().map(str::to_owned);
    let loaded = store::choose_generation(&data, blocked.as_deref(), |candidate| {
        let marked = state.begin_loading(&state_path, &candidate.name)?;
        let result = (|| {
            let (generation, refs) = if prepare {
                let generation = candidate.load()?;
                let refs = initial_refs(&generation)?;
                (generation, Some(refs))
            } else {
                (store::read_generation_metadata(&candidate.path)?, None)
            };
            let catalog = feed_catalog(&generation)?;
            let snapshot = Snapshot::from_data(&generation.core, &generation.dynamic);
            Ok((catalog, refs, Some(Arc::new(generation)), snapshot))
        })();
        if prepare && marked {
            state.finish_loading(&state_path);
        } else if !prepare {
            // 미리 보기에서 꺼지면 다음 실행은 이 세대를 뒤로 미룸
            // 다 읽었으면 표식을 원래대로 돌려 판단은 시작 준비에 맡김
            state.loading = blocked.clone();
            if let Err(error) = state.save(&state_path) {
                eprintln!("data loading marker: {error}");
            }
        }
        result
    });
    let (catalog, refs, generation, snapshot) =
        loaded.unwrap_or_else(|| (Catalog::empty(bundled), None, None, Snapshot::default()));
    if generation.is_some() {
        let _ = std::fs::remove_file(root.join(OLD_REFS_CACHE));
    }
    if let Some(generation) = generation.as_ref().filter(|_| prepare) {
        let name = store::generation_name(&generation.manifest.release_tag);
        let previous = store::read_pointers(&data)
            .into_iter()
            .flat_map(|p| std::iter::once(p.active).chain(p.previous))
            .find(|other| {
                other != &name
                    && blocked.as_ref() != Some(other)
                    && store::read_generation_metadata(&data.join(other)).is_ok()
            });
        match Pointer::new(&name, previous.as_deref()).and_then(|pointer| store::write_pointer(&data, &pointer)) {
            Ok(permit) => {
                if state.applied_tag.as_deref() != Some(&generation.manifest.release_tag) {
                    if let Err(error) = state.record_data_applied(&generation.manifest.release_tag) {
                        eprintln!("data applied: {error}");
                    }
                } else if state.loading.as_deref() == Some(&name) {
                    state.loading = None;
                }
                if let Err(error) = state.save(&state_path) {
                    eprintln!("data state: {error}");
                }
                if let Err(error) = store::cleanup(&permit) {
                    eprintln!("data cleanup: {error}");
                }
            }
            Err(error) => eprintln!("data pointer: {error}"),
        }
    }
    let baseline = Snapshot::load(&root.join(BASELINE_FILE)).unwrap_or_else(|_| {
        if prepare && !snapshot.songs.is_empty() {
            let _ = snapshot.save(&root.join(BASELINE_FILE));
        }
        snapshot.clone()
    });
    Startup {
        catalog,
        refs,
        active: Arc::new(Active {
            generation,
            snapshot,
        }),
        state,
        baseline,
    }
}

fn prepare_refs(
    generation: &Generation,
    active: &Active,
    previous: Option<&Arc<RefSet>>,
    cancel: &AtomicBool,
) -> feed::Result<Arc<RefSet>> {
    feed::ensure_running(cancel)?;
    if let Some(refs) = cached_refs(generation) {
        return Ok(refs);
    }
    let jackets = jacket_list(&generation.core);
    let old: Vec<_> = active
        .snapshot
        .songs
        .iter()
        .map(|(&id, hash)| (id, hash.clone()))
        .collect();
    // 재킷이 그대로면 지금 RefSet을 그대로 씀, 레벨만 바뀐 갱신은 다시 계산 안 함
    if jackets == old {
        if let Some(previous) = previous.filter(|refs| whole(refs, &generation.core)) {
            save_refs(generation, previous);
            return Ok(previous.clone());
        }
    }
    // 다시 쓸 특징이 있으면 한 스레드로 바뀐 재킷만 계산
    // 없으면 어차피 전부 계산이라 여러 스레드로
    if previous.is_none() {
        let refs = compute_refs(generation, &jackets)?;
        feed::ensure_running(cancel)?;
        return Ok(refs);
    }
    let reuse = previous.map(|refs| (refs.as_ref(), old.as_slice()));
    let refs = RefSet::update_jackets(&jackets, reuse, cancel, |id| {
        decode_jacket(&generation.path, id)
    })?;
    save_refs(generation, &refs);
    Ok(Arc::new(refs))
}

fn save_refs(generation: &Generation, refs: &RefSet) {
    let result = refs
        .to_cache_bytes(&generation.core.feature_signature(FEATURE_VERSION))
        .and_then(|bytes| crate::sys::save_file(&generation.path.join(store::FEATURES_FILE), &bytes));
    if let Err(error) = result {
        eprintln!("data features: {error}");
    }
}

/// 곡이 다 들어 있는지, 계산할 때 재킷을 못 연 곡은 빠진 채로 저장됨
fn whole(refs: &RefSet, core: &feed::Core) -> bool {
    core.songs.iter().all(|song| refs.contains(song.id))
}

fn cached_refs(generation: &Generation) -> Option<Arc<RefSet>> {
    let signature = generation.core.feature_signature(FEATURE_VERSION);
    let bytes = store::read_limited(
        &generation.path.join(store::FEATURES_FILE),
        dmpicker_engine::features::MAX_CACHE_BYTES,
    )
    .ok()?;
    RefSet::from_cache_bytes(&bytes, &signature)
        .ok()
        .filter(|refs| whole(refs, &generation.core))
        .map(Arc::new)
}

fn initial_refs(generation: &Generation) -> feed::Result<Arc<RefSet>> {
    if let Some(refs) = cached_refs(generation) {
        return Ok(refs);
    }
    compute_refs(generation, &jacket_list(&generation.core))
}

/// 캐시 없이 모든 재킷을 여러 스레드로 계산하고 캐시를 남김
fn compute_refs(generation: &Generation, jackets: &[(u32, String)]) -> feed::Result<Arc<RefSet>> {
    let refs = RefSet::load_jackets(jackets, |id| decode_jacket(&generation.path, id))?;
    save_refs(generation, &refs);
    Ok(Arc::new(refs))
}

fn jacket_list(core: &feed::Core) -> Vec<(u32, String)> {
    core.songs.iter().map(|s| (s.id, s.jacket.clone())).collect()
}

fn decode_jacket(path: &Path, id: u32) -> std::io::Result<dmpicker_engine::img::Rgb> {
    let bytes = store::read_jacket(path, id, None).map_err(std::io::Error::other)?;
    let image = image::load_from_memory_with_format(&bytes, image::ImageFormat::WebP)
        .map_err(std::io::Error::other)?
        .into_rgb8();
    if image.dimensions() != (128, 128) {
        return Err(std::io::Error::other("invalid jacket dimensions"));
    }
    dmpicker_engine::img::Rgb::from_raw(128, 128, image.into_raw())
        .ok_or_else(|| std::io::Error::other("invalid jacket pixels"))
}

fn feed_catalog(generation: &Generation) -> feed::Result<Catalog> {
    Catalog::from_feed(&generation.core, &generation.dynamic, &generation.path)
        .map_err(feed::Error::invalid)
}

pub struct Ready {
    pub catalog: Catalog,
    pub active: Arc<Active>,
    pub refs: Arc<RefSet>,
    pub titles: Arc<HashMap<u32, String>>,
    pub summary: Summary,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    Idle,
    Checking,
    Preparing,
    Ready,
    Applying,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CheckOrigin {
    Startup,
    Search,
    Client,
    /// 앱 창의 업데이트 확인 버튼
    Asked,
}

struct CheckRequest {
    id: u64,
    state: UpdateState,
    active: Arc<Active>,
    refs: Option<Arc<RefSet>>,
    check_data: bool,
    check_exe: bool,
    origin: CheckOrigin,
}

enum Command {
    Check(CheckRequest),
    Apply {
        id: u64,
        state: UpdateState,
        active: Arc<Active>,
        previous: Option<String>,
    },
    Baseline(Snapshot),
    SchemaNoticed(u64),
    Stop,
}

enum Event {
    Preparing(u64),
    Checked {
        id: u64,
        state: UpdateState,
        result: Result<Option<Box<Ready>>, CheckFailure>,
        checked_data: bool,
        /// 최신 버전을 알아냈는지, 안 물어봤거나 취소됐으면 None
        exe: Option<bool>,
    },
    Applied {
        id: u64,
        state: UpdateState,
        result: feed::Result<()>,
    },
}

/// 받아 둔 곡 데이터가 없을 때의 상태
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DataNotice {
    Loading,
    Failed,
    /// 받은 데이터 형식을 이 버전이 못 읽음
    Outdated,
}

impl DataNotice {
    /// 제목, 설명, 버튼, 검색창과 앱 창에 같은 말이 나옴
    pub fn text(self, install: Install) -> (&'static str, &'static str, Option<&'static str>) {
        match self {
            Self::Loading => ("곡 데이터 받는 중", "잠시만 기다려 주세요", None),
            Self::Failed => ("곡 데이터를 받을 수 없음", crate::http::CHECK_INTERNET, Some("다시 시도")),
            Self::Outdated => install.card("업데이트 필요", OUTDATED_TEXT),
        }
    }
}

/// 새 버전을 받는 곳을 여는 버튼
pub const RELEASE: &str = "릴리즈 페이지";
/// 새 데이터 형식을 못 읽을 때의 새 버전 안내
pub const OUTDATED_TEXT: &str = "새 곡 데이터를 읽으려면 새 버전이 필요해요";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Install {
    #[default]
    Unknown,
    Ready,
    Blocked,
    Downloading,
    Retry,
    Page,
}

impl Install {
    pub fn enabled(self) -> bool {
        !matches!(self, Self::Blocked | Self::Downloading)
    }

    pub fn button(self) -> &'static str {
        match self {
            Self::Unknown | Self::Page => RELEASE,
            Self::Retry => "다시 시도",
            _ => "업데이트",
        }
    }

    pub fn description(self, text: &str) -> &str {
        match self {
            Self::Blocked => "못 보낸 기록을 먼저 등록해 주세요",
            Self::Downloading => "업데이트 받는 중",
            Self::Retry => http::CHECK_INTERNET,
            Self::Page => "릴리즈 페이지에서 받아 주세요",
            _ => text,
        }
    }

    pub fn card<'a>(self, title: &'static str, text: &'a str) -> (&'static str, &'a str, Option<&'static str>) {
        let title = if matches!(self, Self::Retry | Self::Page) { "업데이트 실패" } else { title };
        (title, self.description(text), Some(self.button()))
    }

    fn line(self, state: &str, newer: Option<Version>) -> VersionLine {
        let state = match self {
            Self::Downloading => return VersionLine { note: self.description(state).into(), checking: true, install: self, newer },
            Self::Blocked => "못 보낸 기록 등록 후 업데이트 가능",
            Self::Retry | Self::Page => "업데이트 실패",
            _ => state,
        };
        let dot = if state.is_empty() { "" } else { " · " };
        VersionLine { note: format!("{}{dot}{state}", env!("CARGO_PKG_VERSION")), checking: false, install: self, newer }
    }
}

/// 이번 검색창에서 표시할 새 버전 안내, 형식 안내가 있으면 그 설명
pub struct ExeNotice {
    pub schema: Option<u64>,
    pub text: String,
}

/// 앱 창의 버전 줄
#[derive(Clone, Debug, Default, PartialEq)]
pub struct VersionLine {
    pub note: String,
    pub checking: bool,
    pub install: Install,
    pub newer: Option<Version>,
}

fn current_version() -> Option<Version> {
    Version::parse(env!("CARGO_PKG_VERSION")).ok()
}

fn exe_release(state: &UpdateState) -> Option<ExeRelease> {
    let release = ExeRelease::from_tag(state.latest_version.as_deref()?).ok()?;
    (release.version() > current_version()?).then_some(release)
}

/// 버전 뒤 조사는 끝 숫자를 읽은 소리로, 2·4·5·9로 끝나면 "가"
fn version_text(version: Version) -> String {
    let particle = if matches!(version.patch % 10, 2 | 4 | 5 | 9) {
        "가"
    } else {
        "이"
    };
    format!("새 버전 {version}{particle} 나왔어요")
}

fn exe_notice(state: &UpdateState, schema: Option<u64>) -> Option<ExeNotice> {
    let text = match schema {
        Some(_) => OUTDATED_TEXT.to_owned(),
        None => version_text(exe_release(state)?.version()),
    };
    Some(ExeNotice { schema, text })
}

/// 설정 시트 머리 줄 문구
fn exe_status(state: &UpdateState) -> Option<String> {
    exe_release(state).map(|release| format!("새 버전 {}", release.version()))
}

/// 검증한 태그와 고정 경로로 만든 주소, 새 버전을 모르면 최신 릴리스 주소
fn release_page(state: &UpdateState) -> String {
    exe_release(state).map_or_else(|| feed::EXE_LATEST_URL.to_owned(), |r| r.page_url())
}

pub fn open_url(url: &str) -> std::io::Result<()> {
    use windows::core::{w, HSTRING, PCWSTR};
    use windows::Win32::UI::Shell::ShellExecuteW;
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

    let url = HSTRING::from(url);
    let result = unsafe {
        ShellExecuteW(
            None,
            w!("open"),
            &url,
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        )
    };
    if result.0 as isize <= 32 {
        return Err(std::io::Error::other("could not open release page"));
    }
    Ok(())
}

#[derive(Debug)]
struct CheckFailure {
    stage: &'static str,
    status: Option<u16>,
    retry_after: Option<String>,
    schema: Option<u64>,
    cancelled: bool,
}

impl From<feed::Error> for CheckFailure {
    fn from(error: feed::Error) -> Self {
        let schema = match &error {
            feed::Error::UnsupportedSchema(value) => Some(*value),
            _ => None,
        };
        let cancelled =
            matches!(&error, feed::Error::Io(e) if e.kind() == std::io::ErrorKind::Interrupted);
        if !cancelled {
            eprintln!("data check: {error}");
        }
        // 진단 기록에서 디스크 읽기·쓰기 실패를 데이터 검증 실패와 구분
        // 압축이 깨지면 나는 InvalidData·InvalidInput·UnexpectedEof는 검증 쪽
        let storage = matches!(&error, feed::Error::Io(e) if !matches!(
            e.kind(),
            std::io::ErrorKind::InvalidData
                | std::io::ErrorKind::InvalidInput
                | std::io::ErrorKind::UnexpectedEof
        ));
        let stage = if storage { "storage" } else { "validation" };
        Self {
            stage,
            status: None,
            retry_after: None,
            schema,
            cancelled,
        }
    }
}

impl CheckFailure {
    fn http(stage: &'static str, error: http::Failure) -> Self {
        if !error.cancelled() {
            eprintln!("data {stage}: {error:?}");
        }
        Self {
            stage,
            status: error.status,
            cancelled: error.cancelled(),
            retry_after: error.retry_after,
            schema: None,
        }
    }
}

pub struct Updater {
    pub active: Arc<Active>,
    pub install: Install,
    status_text: String,
    exe_status_text: Option<String>,
    pub exe_notice: Option<ExeNotice>,
    pub data_notice: Option<DataNotice>,
    phase: Phase,
    /// 아직 알리지 않은 못 읽는 데이터 형식
    schema_notice: Option<u64>,
    /// 마지막 데이터 확인이 형식 때문에 실패함
    outdated: bool,
    state: UpdateState,
    baseline: Snapshot,
    id: u64,
    ready: Option<Ready>,
    initializing: bool,
    startup_pending: bool,
    /// 앱 창에서 눌렀는데 아직 시작 못 했거나, 하던 확인의 답을 기다림
    asked: bool,
    /// 앱을 켠 뒤 마지막으로 최신 버전과 곡 데이터를 알아냈는지, 안 물어봤으면 None
    exe_ok: Option<bool>,
    data_ok: Option<bool>,
    /// 한 번에 둘 다 알아낸 때
    checked_at: Option<Instant>,
    origin: CheckOrigin,
    commands: mpsc::Sender<Command>,
    events: mpsc::Receiver<Event>,
    cancel: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}

impl Updater {
    pub fn new(root: PathBuf, bundled: PathBuf, startup: &Startup, clean: bool) -> Self {
        let (commands, receive) = mpsc::channel();
        let (send, events) = mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let flag = cancel.clone();
        let worker = std::thread::spawn(move || {
            if clean { crate::replace::clean(); }
            worker(root, bundled, receive, send, flag)
        });
        Self {
            active: startup.active.clone(),
            install: Install::Ready,
            status_text: data_status(&startup.active).unwrap_or_default(),
            exe_status_text: exe_status(&startup.state),
            exe_notice: None,
            data_notice: (!startup.active.has_data()).then_some(DataNotice::Loading),
            phase: Phase::Idle,
            schema_notice: None,
            outdated: false,
            state: startup.state.clone(),
            baseline: startup.baseline.clone(),
            id: 0,
            ready: None,
            initializing: startup.active.has_data(),
            startup_pending: true,
            asked: false,
            exe_ok: None,
            data_ok: None,
            checked_at: None,
            origin: CheckOrigin::Startup,
            commands,
            events,
            cancel,
            worker: Some(worker),
        }
    }

    /// 창과 트레이 준비 뒤 한 번과 앱 창에서 누른 뒤, 초기 특징 계산 중이면 끝날 때까지 보류
    pub fn started(&mut self, busy: bool, refs: Option<Arc<RefSet>>) {
        // 계속 누르는 사람이 있어서 방금 둘 다 알아냈으면 새로 안 물음
        self.asked &= self.checked_at.is_none_or(|at| at.elapsed() >= Duration::from_secs(60));
        if !(self.startup_pending || self.asked) || self.initializing || busy || self.phase != Phase::Idle {
            return;
        }
        let origin = if self.startup_pending { CheckOrigin::Startup } else { CheckOrigin::Asked };
        self.startup_pending = false;
        let asked = std::mem::take(&mut self.asked);
        self.begin(origin, false, refs);
        if asked && self.phase == Phase::Idle {
            // Retry-After가 안 지나 못 물어봄
            self.exe_ok.get_or_insert(false);
        }
    }

    /// 앱 창에서 업데이트 확인을 누름, `started`에서 시작
    /// 이미 확인하는 중이면 둘 다 물어본 답이 왔을 때 끝남
    pub fn ask(&mut self) {
        self.asked = true;
    }

    /// 선곡 화면을 확인하고 검색창이 실제로 열렸을 때 확인 시작
    pub fn opened(&mut self, busy: bool, refs: Option<Arc<RefSet>>) {
        self.exe_notice = exe_notice(&self.state, self.schema_notice);
        if self.initializing {
            return;
        }
        self.begin(CheckOrigin::Search, busy, refs);
    }

    pub fn activated(&mut self, busy: bool, refs: Option<Arc<RefSet>>) {
        if !self.startup_pending {
            self.begin(CheckOrigin::Client, busy, refs);
        }
    }

    /// 안내 카드의 다시 시도, 기한은 무시하되 Retry-After는 지킴
    pub fn retry(&mut self, busy: bool, refs: Option<Arc<RefSet>>) {
        self.begin(CheckOrigin::Search, busy, refs);
    }

    fn begin(&mut self, origin: CheckOrigin, busy: bool, refs: Option<Arc<RefSet>>) {
        if self.initializing || self.phase != Phase::Idle {
            return;
        }
        let action = match origin {
            CheckOrigin::Startup | CheckOrigin::Asked => state::startup(&self.state, now(), busy),
            CheckOrigin::Search | CheckOrigin::Client => {
                state::due(&self.state, now(), busy, self.active.generation.is_none())
            }
        };
        if let CheckAction::Start {
            check_data,
            check_exe,
        } = action
        {
            self.cancel.store(false, Ordering::Relaxed);
            self.id = self.id.wrapping_add(1);
            self.phase = Phase::Checking;
            self.origin = origin;
            if !self.active.has_data() {
                self.data_notice = Some(DataNotice::Loading);
            }
            if self
                .commands
                .send(Command::Check(CheckRequest {
                    id: self.id,
                    state: self.state.clone(),
                    active: self.active.clone(),
                    refs,
                    check_data,
                    check_exe,
                    origin,
                }))
                .is_err()
            {
                self.end_check();
                self.refresh_data_notice();
            }
        }
    }

    fn end_check(&mut self) {
        self.phase = Phase::Idle;
    }

    /// 받은 세대가 있으면 검색창에서 시작한 받기와 준비만 중단
    pub fn closed(&mut self) {
        if self.origin == CheckOrigin::Search
            && self.active.generation.is_some()
            && matches!(self.phase, Phase::Checking | Phase::Preparing)
        {
            self.cancel.store(true, Ordering::Relaxed);
        }
    }

    /// 형식 안내가 화면에 나간 뒤 기록해 다음 열기부터 안 보이게 함
    /// 이번 열기 동안은 안내를 그대로 둠
    pub fn schema_notice_shown(&mut self) {
        let Some(schema) = self
            .exe_notice
            .as_ref()
            .and_then(|notice| notice.schema)
            .filter(|&schema| self.state.needs_schema_notice(schema))
        else {
            return;
        };
        self.state.record_schema_notice(schema);
        if self.schema_notice == Some(schema) {
            self.schema_notice = None;
        }
        let _ = self.commands.send(Command::SchemaNoticed(schema));
    }

    /// 새 데이터를 읽었으면 형식 문제가 풀림, 이번 열기의 형식 안내도 뺌
    /// 새 버전 안내만 있었으면 그대로 둠
    fn schema_resolved(&mut self) {
        self.schema_notice = None;
        self.outdated = false;
        if self.exe_notice.as_ref().is_some_and(|n| n.schema.is_some()) {
            self.exe_notice = exe_notice(&self.state, None);
        }
    }

    /// 안내 카드의 릴리즈 페이지 버튼이 여는 주소
    pub fn release_url(&self) -> String {
        release_page(&self.state)
    }

    pub fn release(&self) -> Option<ExeRelease> {
        exe_release(&self.state)
    }

    pub fn install_state(&self, blocked: bool) -> Install {
        match self.install {
            Install::Downloading | Install::Page => self.install,
            _ if self.exe_status_text.is_none() => Install::Unknown,
            _ if blocked => Install::Blocked,
            _ => self.install,
        }
    }

    /// 설정 시트 머리 줄 문구, 새 버전이 있으면 그 안내 (true면 조금 밝게)
    pub fn status_line(&self) -> Option<(String, bool)> {
        match &self.exe_status_text {
            Some(text) => Some((text.clone(), true)),
            None => (!self.status_text.is_empty()).then(|| (self.status_text.clone(), false)),
        }
    }

    /// 쓰고 있는 곡 데이터가 나온 때, 받은 적 없으면 None
    pub fn data_at(&self) -> Option<u64> {
        published_at(&self.active.generation.as_ref()?.manifest.published_at)
    }

    pub fn version_line(&self, blocked: bool) -> VersionLine {
        let install = self.install_state(blocked);
        let checking = self.asked || matches!(self.phase, Phase::Checking | Phase::Preparing);
        let state = match (&self.exe_status_text, self.exe_ok, self.data_ok) {
            (Some(newer), ..) => newer,
            _ if checking && install == Install::Unknown => return VersionLine { note: "업데이트 확인 중".into(), checking, install, newer: None },
            (None, Some(false), _) | (None, _, Some(false)) => "업데이트 확인 실패",
            (None, Some(true), _) => "최신 버전",
            (None, None, _) => "",
        };
        install.line(state, self.release().map(|r| r.version()))
    }

    /// 알림 기록은 이 스레드에서만 바꿈, worker가 돌려준 상태로 되돌리지 않음
    fn accept_state(&mut self, mut state: UpdateState) {
        state.notified_schema = self.state.notified_schema;
        if self.state.latest_version != state.latest_version && matches!(self.install, Install::Page | Install::Retry) {
            self.install = Install::Ready;
        }
        self.exe_status_text = exe_status(&state);
        if self.exe_notice.as_ref().is_none_or(|notice| notice.schema.is_none()) {
            self.exe_notice = exe_notice(&state, None);
        }
        self.state = state;
    }

    fn refresh_data_notice(&mut self) {
        self.data_notice = if self.active.has_data() {
            None
        } else if self.startup_pending
            || matches!(
                self.phase,
                Phase::Checking | Phase::Preparing | Phase::Ready
            )
        {
            Some(DataNotice::Loading)
        } else if self.outdated {
            Some(DataNotice::Outdated)
        } else {
            Some(DataNotice::Failed)
        };
    }

    pub fn poll(&mut self) {
        while let Ok(event) = self.events.try_recv() {
            match event {
                Event::Preparing(id) if id == self.id => self.phase = Phase::Preparing,
                Event::Checked {
                    id,
                    state,
                    result,
                    checked_data,
                    exe,
                } if id == self.id => {
                    self.accept_state(state);
                    self.exe_ok = exe.or(self.exe_ok);
                    // 검색창을 닫아 멈췄으면 답이 아님
                    let data = checked_data.then_some(&result).filter(|r| !r.as_ref().is_err_and(|e| e.cancelled)).map(Result::is_ok);
                    self.data_ok = data.or(self.data_ok);
                    self.asked &= exe.is_none() || data.is_none();
                    self.checked_at = (exe == Some(true) && data == Some(true)).then(Instant::now);
                    match result {
                        Ok(Some(ready)) => {
                            self.ready = Some(*ready);
                            self.phase = Phase::Ready;
                        }
                        Err(error) => {
                            if let Some(schema) = error.schema {
                                if self.state.needs_schema_notice(schema) {
                                    self.schema_notice = Some(schema);
                                }
                            }
                            if !error.cancelled {
                                self.outdated = error.schema.is_some();
                                self.status_text =
                                    failure_text(&self.state, self.active.generation.is_some());
                            }
                            self.end_check();
                        }
                        Ok(None) => {
                            if checked_data {
                                self.status_text =
                                    data_status(&self.active).unwrap_or_else(|| CHECKED_TEXT.into());
                                self.schema_resolved();
                            }
                            self.end_check();
                        }
                    }
                }
                Event::Applied { id, state, result } if id == self.id => {
                    self.accept_state(state);
                    if result.is_err() {
                        self.status_text = SAVE_FAILED_TEXT.into();
                    }
                    self.end_check();
                }
                _ => {}
            }
        }
        self.refresh_data_notice();
    }

    pub fn take_ready(&mut self) -> Option<Ready> {
        self.ready.take()
    }

    pub fn initial_loaded(&mut self, startup: Startup) -> Option<Arc<RefSet>> {
        let refs = startup.refs.unwrap_or_else(|| Arc::new(RefSet::new()));
        let unchanged = match (&self.active.generation, &startup.active.generation) {
            (Some(old), Some(new)) => old.manifest_hash == new.manifest_hash,
            (None, None) => self.active.snapshot == startup.active.snapshot,
            _ => false,
        };
        self.state = startup.state;
        self.exe_status_text = exe_status(&self.state);
        self.baseline = startup.baseline;
        if unchanged {
            self.active = startup.active;
            self.initializing = false;
            return Some(refs);
        }
        let titles = startup.catalog.titles();
        self.ready = Some(Ready {
            catalog: startup.catalog,
            active: startup.active,
            refs,
            titles,
            summary: Summary::default(),
        });
        self.phase = Phase::Ready;
        None
    }

    pub fn keep_ready(&mut self, ready: Ready) {
        self.ready = Some(ready);
    }

    /// 화면에서 교체한 뒤 pointer와 적용 기록은 worker에서 저장
    pub fn applied(&mut self, active: Arc<Active>, summary: &Summary) {
        let previous = self.active.name();
        if let Some(generation) = &active.generation {
            self.status_text = success_text(&generation.manifest.published_at, summary);
        } else {
            self.status_text.clear();
        }
        self.active = active.clone();
        if self.baseline.songs.is_empty() {
            self.baseline = active.snapshot.clone();
            let _ = self.commands.send(Command::Baseline(self.baseline.clone()));
        }
        self.data_notice = None;
        self.schema_resolved();
        // 시작 준비가 pointer와 적용 기록을 이미 저장함
        if self.initializing {
            self.initializing = false;
            self.phase = Phase::Idle;
            self.refresh_data_notice();
            return;
        }
        self.phase = Phase::Applying;
        if self
            .commands
            .send(Command::Apply {
                id: self.id,
                state: self.state.clone(),
                active,
                previous,
            })
            .is_err()
        {
            self.end_check();
            self.status_text = SAVE_FAILED_TEXT.into();
        }
    }

    pub fn notice(&self, recognized: bool) -> Option<String> {
        notice_text(&self.baseline.changes_to(&self.active.snapshot), recognized)
    }

    pub fn notice_shown(&mut self) {
        self.baseline = self.active.snapshot.clone();
        let _ = self.commands.send(Command::Baseline(self.baseline.clone()));
    }

    pub fn stop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
        let _ = self.commands.send(Command::Stop);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

impl Drop for Updater {
    fn drop(&mut self) {
        self.stop();
    }
}

/// 게임 중에도 도는 일이라 이 스레드의 처리와 디스크 순서를 뒤로 미룸
fn run_in_background() {
    unsafe {
        let _ = SetThreadPriority(GetCurrentThread(), THREAD_MODE_BACKGROUND_BEGIN);
    }
}

fn worker(
    root: PathBuf,
    bundled: PathBuf,
    receive: mpsc::Receiver<Command>,
    send: mpsc::Sender<Event>,
    cancel: Arc<AtomicBool>,
) {
    run_in_background();
    let state_path = root.join(feed::state::STATE_FILE);
    if let Err(error) = std::fs::create_dir_all(root.join("data")) {
        eprintln!("data directory: {error}");
    }
    let source = Source::new();
    while let Ok(command) = receive.recv() {
        match command {
            Command::Stop => break,
            Command::Baseline(snapshot) => {
                if let Err(error) = snapshot.save(&root.join(BASELINE_FILE)) {
                    eprintln!("data notice: {error}");
                }
            }
            Command::SchemaNoticed(schema) => {
                let result = UpdateState::load(&state_path).and_then(|mut state| {
                    state.record_schema_notice(schema);
                    state.save(&state_path)
                });
                if let Err(error) = result {
                    eprintln!("update notice: {error}");
                }
            }
            Command::Apply {
                id,
                mut state,
                active,
                previous,
            } => {
                let result = (|| {
                    let generation = active
                        .generation
                        .as_ref()
                        .ok_or_else(|| feed::Error::invalid("missing generation"))?;
                    let name = store::generation_name(&generation.manifest.release_tag);
                    let pointer = Pointer::new(&name, previous.as_deref())?;
                    let permit = store::write_pointer(&root.join("data"), &pointer)?;
                    state.record_data_applied(&generation.manifest.release_tag)?;
                    // 실행 중에 새 데이터를 적용했으면 지난 중단 표식은 쓸모없음
                    // 안 지우면 표식이 영영 남아 다음 시작의 중단을 못 막음
                    // 막혔던 세대는 아래 정리로 지워짐
                    state.loading = None;
                    if let Err(error) = state.save(&state_path) {
                        eprintln!("data state: {error}");
                    }
                    let _ = std::fs::remove_file(root.join(OLD_REFS_CACHE));
                    if let Err(error) = store::cleanup(&permit) {
                        eprintln!("data cleanup: {error}");
                    }
                    Ok(())
                })();
                let _ = send.send(Event::Applied { id, state, result });
            }
            Command::Check(request) => {
                let event = run_check(&source, &root, &bundled, &cancel, &send, request);
                let _ = send.send(event);
            }
        }
    }
}

/// exe와 데이터를 확인하고 확인 결과를 상태 파일에 남김
fn run_check(
    source: &Source,
    root: &Path,
    bundled: &Path,
    cancel: &AtomicBool,
    events: &mpsc::Sender<Event>,
    request: CheckRequest,
) -> Event {
    let CheckRequest {
        id,
        mut state,
        active,
        refs,
        check_data: wants_data,
        check_exe: wants_exe,
        origin,
    } = request;
    let state_path = root.join(feed::state::STATE_FILE);
    let last_exe_check = state.last_exe_check;
    let exe = (wants_exe && !cancel.load(Ordering::Relaxed))
        .then(|| check_exe_version(&exe_latest_url(), &mut state, cancel))
        .flatten();
    // 직접 눌렀다 실패한 건 자동 확인을 미루지 않음
    let asked = origin == CheckOrigin::Asked;
    if asked && exe == Some(false) {
        state.last_exe_check = last_exe_check;
    }
    // 확인은 기한이 지나야 시작해서 아직 남은 기한은 이번 exe 응답이 준 것뿐, 지난 기한은 버림
    let exe_retry_after_until = state.retry_after_until.filter(|&t| t > now());
    let result = if wants_data {
        if let Err(error) = state.save(&state_path) {
            eprintln!("data state: {error}");
        }
        let job = CheckJob {
            state_path: &state_path,
            id,
            cancel,
            events,
            refs: refs.as_ref(),
            bundled,
        };
        check_data(source, &root.join("data"), &job, &mut state, &active)
    } else {
        Ok(None)
    };
    if wants_data {
        match &result {
            Ok(_) => state.record_success(now()),
            Err(error) if !error.cancelled => {
                let interval = (state.failure_count, state.next_eligible_at);
                state.record_failure(
                    now(),
                    CheckError {
                        stage: error.stage.into(),
                        http_status: error.status,
                    },
                    error.retry_after.as_deref(),
                );
                if asked {
                    (state.failure_count, state.next_eligible_at) = interval;
                }
            }
            Err(_) => {}
        }
        // 데이터 확인 결과가 exe 응답의 재시도 기한을 지우지 않게 함
        state.retry_after_until = state.retry_after_until.max(exe_retry_after_until);
    }
    if let Err(error) = state.save(&state_path) {
        eprintln!("data state: {error}");
    }
    Event::Checked {
        id,
        state,
        result: result.map(|ready| ready.map(Box::new)),
        checked_data: wants_data,
        exe,
    }
}

fn exe_latest_url() -> String {
    feed::EXE_LATEST_URL.into()
}

/// 실패도 확인 시각을 남겨 검색창을 열 때마다 재시도하지 않게 함
/// 최신 버전을 알아냈는지 돌려줌, 취소되면 None
fn check_exe_version(url: &str, state: &mut UpdateState, cancel: &AtomicBool) -> Option<bool> {
    let result = http::first_redirect(url, feed::MANIFEST_TIMEOUT_SECS, cancel);
    if result.as_ref().is_err_and(http::Failure::cancelled) {
        return None;
    }
    let checked_at = now();
    let mut known = false;
    match result {
        Ok(location) => {
            if let (Ok(release), Some(current)) =
                (feed::exe::parse_exe_location(&location), current_version())
            {
                known = state.record_exe_available(release.tag(), current).is_ok();
            }
        }
        // 최신 릴리스가 없어지면 알던 새 버전 안내도 내림
        Err(error) if error.status == Some(404) => state.latest_version = None,
        Err(error) => {
            state.retry_after_until = error
                .retry_after
                .as_deref()
                .and_then(|header| feed::time::retry_after_deadline(header, checked_at));
        }
    }
    state.record_exe_check(checked_at);
    Some(known)
}

struct Source {
    latest: String,
    base: String,
}

impl Source {
    fn new() -> Self {
        Self {
            latest: feed::DATA_LATEST_URL.into(),
            base: feed::DATA_RELEASE_BASE.into(),
        }
    }

    fn tag(&self, location: &str) -> feed::Result<String> {
        feed::model::data_location(location)
    }

    /// 파일 이름은 호출부의 고정 이름만 들어옴
    fn asset(&self, tag: &str, file: &str) -> feed::Result<String> {
        feed::model::validate_release_tag(tag)?;
        Ok(format!("{}{tag}/{file}", self.base))
    }
}

/// 데이터 확인 한 번에 같이 쓰는 값
struct CheckJob<'a> {
    state_path: &'a Path,
    id: u64,
    cancel: &'a AtomicBool,
    events: &'a mpsc::Sender<Event>,
    refs: Option<&'a Arc<RefSet>>,
    bundled: &'a Path,
}

/// 동봉 재킷이 모두 맞으면 복사, 하나라도 없거나 다르면 zip을 받음
fn copy_bundled_jackets(
    staging: &Staging,
    bundled: &Path,
    core: &feed::Core,
    cancel: &AtomicBool,
) -> feed::Result<bool> {
    let mut total = 0usize;
    for song in &core.songs {
        feed::ensure_running(cancel)?;
        let Ok(bytes) = store::read_jacket(bundled, song.id, Some(&song.jacket)) else {
            return Ok(false);
        };
        let Some(size) = total
            .checked_add(bytes.len())
            .filter(|size| *size <= feed::MAX_ZIP_BYTES)
        else {
            return Ok(false);
        };
        total = size;
        staging.write_jacket(song.id, &bytes)?;
    }
    Ok(true)
}

/// 첫 302로 태그를 읽고 바뀐 파일만 받아 준비, 받을 게 없으면 None
fn check_data(
    source: &Source,
    root: &Path,
    job: &CheckJob<'_>,
    state: &mut UpdateState,
    active: &Active,
) -> Result<Option<Ready>, CheckFailure> {
    let cancel = job.cancel;
    feed::ensure_running(cancel)?;
    let location = http::first_redirect(&source.latest, feed::MANIFEST_TIMEOUT_SECS, cancel)
        .map_err(|e| CheckFailure::http("latest", e))?;
    let tag = source.tag(&location)?;
    if !state.needs_manifest(&tag, active.tag())? {
        return Ok(None);
    }
    if let Some(generation) = store::existing_generation(root, &tag, active.name().as_deref())? {
        return prepare_existing(generation, job, state, active);
    }
    let bytes = http::download(
        &source.asset(&tag, store::MANIFEST_FILE)?,
        feed::MAX_MANIFEST_BYTES,
        feed::MANIFEST_TIMEOUT_SECS,
        cancel,
    )
    .map_err(|e| CheckFailure::http("manifest", e))?;
    let manifest = feed::Manifest::for_tag(&bytes, &tag)?;
    let needs = feed::Needs::between(active.generation.as_ref().map(|g| &g.manifest), &manifest);
    if !needs.any() {
        if let Some(active_tag) = active.tag() {
            state.confirm_unchanged(&tag, active_tag)?;
        }
        return Ok(None);
    }
    let manifest_hash = feed::sha256(&bytes);
    if !state.can_prepare(&manifest_hash, active.has_data()) {
        return Ok(None);
    }
    let _ = job.events.send(Event::Preparing(job.id));
    let mut preparing = false;
    let result = (|| {
        let json = |asset: &feed::model::JsonAsset,
                    needed: bool,
                    cap,
                    plain: &str|
         -> Result<Vec<u8>, CheckFailure> {
            feed::ensure_running(cancel)?;
            if !needed {
                let previous = active
                    .generation
                    .as_ref()
                    .ok_or_else(|| feed::Error::invalid("missing active generation"))?;
                return store::read_limited(&previous.path.join(plain), cap)
                    .map_err(CheckFailure::from);
            }
            let gz = http::download(
                &source.asset(&tag, &asset.file)?,
                feed::MAX_GZIP_BYTES,
                feed::JSON_TIMEOUT_SECS,
                cancel,
            )
            .map_err(|e| CheckFailure::http("json", e))?;
            feed::archive::decode_json_gzip(&gz, asset, cap).map_err(CheckFailure::from)
        };
        let core_bytes = json(
            &manifest.core,
            needs.core,
            feed::MAX_CORE_BYTES,
            store::CORE_JSON,
        )?;
        let dynamic_bytes = json(
            &manifest.dynamic,
            needs.dynamic,
            feed::MAX_DYNAMIC_BYTES,
            store::DYNAMIC_JSON,
        )?;
        let core = feed::Core::parse(&core_bytes)?;
        let mut staging = Staging::create(root)?;
        staging.write_data(&bytes, &core_bytes, &dynamic_bytes)?;
        if let Some(spare) = active.name().and_then(|name| store::spare_generation(root, &name)) {
            staging.link_jackets(&spare, &core, cancel, run_in_background)?;
        }
        let bundled = active.generation.is_none()
            && copy_bundled_jackets(&staging, job.bundled, &core, cancel)?;
        if needs.jackets && !bundled {
            let zip = http::download(
                &source.asset(&tag, feed::JACKETS_FILE)?,
                feed::MAX_ZIP_BYTES,
                feed::JACKETS_TIMEOUT_SECS,
                cancel,
            )
            .map_err(|e| CheckFailure::http("jackets", e))?;
            for jacket in feed::archive::read_jackets(&zip, &manifest.jackets, &core)? {
                feed::ensure_running(cancel)?;
                staging.write_jacket(jacket.id, jacket.bytes)?;
            }
        } else if !needs.jackets {
            let previous = active
                .generation
                .as_ref()
                .ok_or_else(|| feed::Error::invalid("missing active jackets"))?;
            staging.copy_jackets(&previous.path, &core, cancel)?;
        }
        let (generation, (mut catalog, refs)) = staging.finish(|generation| {
            state.begin_preparing(job.state_path, &manifest_hash)?;
            preparing = true;
            let refs = prepare_refs(generation, active, job.refs, cancel)?;
            let catalog = feed_catalog(generation)?;
            feed::ensure_running(cancel)?;
            Ok((catalog, refs))
        })?;
        // 준비할 땐 staging 폴더였음, 옮긴 세대 폴더의 재킷을 보게 함
        catalog.jacket_dir = generation.path.join(store::JACKETS_DIR);
        Ok(make_ready(generation, catalog, refs, active))
    })();
    if preparing {
        state.finish_preparing(job.state_path);
    }
    result.map(Some)
}

fn prepare_existing(
    generation: Generation,
    job: &CheckJob<'_>,
    state: &mut UpdateState,
    active: &Active,
) -> Result<Option<Ready>, CheckFailure> {
    if !state.can_prepare(&generation.manifest_hash, active.has_data()) {
        return Ok(None);
    }
    state.begin_preparing(job.state_path, &generation.manifest_hash)?;
    let _ = job.events.send(Event::Preparing(job.id));
    let result = (|| {
        let refs = prepare_refs(&generation, active, job.refs, job.cancel)?;
        let catalog = feed_catalog(&generation)?;
        feed::ensure_running(job.cancel)?;
        Ok(make_ready(generation, catalog, refs, active))
    })();
    state.finish_preparing(job.state_path);
    result.map(Some)
}

fn make_ready(
    generation: Generation,
    catalog: Catalog,
    refs: Arc<RefSet>,
    previous: &Active,
) -> Ready {
    let snapshot = Snapshot::from_data(&generation.core, &generation.dynamic);
    let summary = previous.generation.as_ref().map_or_else(Summary::default, |old| {
        Summary::between(&previous.snapshot, &old.dynamic, &snapshot, &generation.dynamic)
    });
    let titles = catalog.titles();
    Ready {
        catalog,
        refs,
        titles,
        summary,
        active: Arc::new(Active {
            generation: Some(Arc::new(generation)),
            snapshot,
        }),
    }
}

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|d| i64::try_from(d.as_secs()).ok())
        .unwrap_or(0)
}

fn notice_text(notice: &Notice, recognized: bool) -> Option<String> {
    if !notice.any() {
        return None;
    }
    let mut parts = Vec::new();
    if notice.new_songs != 0 {
        parts.push(format!("새 곡 {}개", notice.new_songs));
    }
    if notice.new_patterns != 0 {
        parts.push(format!("새 패턴 {}개", notice.new_patterns));
    }
    // 추가가 있으면 재킷 변경은 뺌, 할 일이 없는 정보고 한 줄이 알림 폭을 넘지 않게
    let mut text = if parts.is_empty() {
        format!("자켓 {}개 변경", notice.changed_jackets)
    } else {
        format!("{} 추가", parts.join(", "))
    };
    // 다시 인식이 필요한 건 새 곡뿐, 새 패턴·재킷은 저장한 목록과 상관없음
    if recognized && notice.new_songs != 0 {
        text.push_str("\nDLC를 샀다면 다시 인식해 주세요");
    }
    Some(text)
}

/// 받아 둔 세대의 상태 줄 문구, 세대가 없으면 None
fn data_status(active: &Active) -> Option<String> {
    active
        .generation
        .as_ref()
        .map(|g| success_text(&g.manifest.published_at, &Summary::default()))
}

fn success_text(published: &str, summary: &Summary) -> String {
    let mut text = published_at(published).and_then(crate::sys::local_label).map_or_else(
        || CHECKED_TEXT.into(),
        |date| format!("곡 데이터 {date}"),
    );
    for (count, label) in [
        (summary.levels, "레벨"),
        (summary.tiers, "서열표"),
        (summary.pattern_info, "패턴 특성"),
    ] {
        if count != 0 {
            text.push_str(&format!(" · {label} {count}개 변경"));
        }
    }
    text
}

/// 발행 시각의 유닉스 초
fn published_at(published: &str) -> Option<u64> {
    use windows::Win32::Foundation::{FILETIME, SYSTEMTIME};
    use windows::Win32::System::Time::SystemTimeToFileTime;
    let part = |range: std::ops::Range<usize>| published.get(range)?.parse::<u16>().ok();
    let utc = SYSTEMTIME {
        wYear: part(0..4)?,
        wMonth: part(5..7)?,
        wDay: part(8..10)?,
        wHour: part(11..13)?,
        wMinute: part(14..16)?,
        wSecond: part(17..19)?,
        ..Default::default()
    };
    let offset = if published.ends_with(['Z', 'z']) {
        0
    } else {
        let start = published.len().checked_sub(6)?;
        let zone = published.get(start..)?;
        let hours = zone.get(1..3)?.parse::<i64>().ok()?;
        let minutes = zone.get(4..6)?.parse::<i64>().ok()?;
        (hours * 3600 + minutes * 60) * if zone.starts_with('-') { -1 } else { 1 }
    };
    let mut stamp = FILETIME::default();
    unsafe {
        SystemTimeToFileTime(&utc, &mut stamp).ok()?;
    }
    let ticks = (u64::from(stamp.dwHighDateTime) << 32) | u64::from(stamp.dwLowDateTime);
    // FILETIME은 1601년부터 100ns 단위
    u64::try_from(i64::try_from(ticks / 10_000_000).ok()? - 11_644_473_600 - offset).ok()
}

/// 받은 세대가 있으면 실패 간격과 Retry-After 중 늦은 쪽까지 확인을 안 함
/// 받은 세대나 남은 기한이 없으면 다음 검색창 열기에서 다시 확인해서 시간을 안 붙임
fn failure_text(state: &UpdateState, has_generation: bool) -> String {
    let seconds = state
        .next_eligible_at
        .max(state.retry_after_until)
        .unwrap_or_else(now)
        .saturating_sub(now())
        .max(0);
    if !has_generation || seconds == 0 {
        return "곡 데이터 확인 실패".into();
    }
    let hours = seconds.saturating_add(3599) / 3600;
    format!("곡 데이터 확인 실패, {hours}시간 뒤 다시 확인")
}
