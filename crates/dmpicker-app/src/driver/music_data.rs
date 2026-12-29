mod fast;

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

pub use dmpicker_engine::music_data::{CellInk, Ink};
use dmpicker_engine::music_data::{self as md, Cell, Direction, Selection, Table};
use dmpicker_engine::proof::Place;
use dmpicker_engine::{capture, input, RefSet, Rgb, RgbView, SongId};

use super::prover::{original, Prover};
use super::{focused_screen, movement_tuner, press_engine, Abort, Freeze, HandsOff, Hwnd, NKey, Screen, Stop, TimingTuner, FROZEN_MAX};
use crate::hotkey::Hotkey;
use crate::pace::{MAX_MS, SAFE_MS};
use crate::sys::{Contact, MusicPointer};

// 60프레임의 한 장보다 길고 누름과 뗌을 합쳐 목록이 밀리는 26ms를 넘김
const MIN_HOLD: u32 = 17;
static TIMING: LazyLock<Mutex<TimingTuner>> = LazyLock::new(|| Mutex::new(music_tuner()));

fn music_tuner() -> TimingTuner {
    let mut tuner = movement_tuner(MIN_HOLD);
    // 긴 목록에서 두 번 놓친 속도를 몇 구간 뒤 또 시험하면 같은 자리에서 자꾸 멈춤
    tuner.bad_decay = 1.0;
    tuner
}

const WAIT_KEY: Duration = Duration::from_secs(1);
const READ_LIMIT: Duration = WAIT_KEY.saturating_add(WAIT_TABLE);
const WAIT_TABLE: Duration = Duration::from_millis(300);
const FILTER_HOLD: u64 = 50;
// 이름이 보통 207~230ms에 멈춰서 누른 순간부터 240ms 뒤에 첫 장을 찍음
const FILTER_SETTLE: Duration = Duration::from_millis(240);
const FILTER_LIMIT: usize = 64;
const POINTER_LIMIT: u8 = 5;
pub(super) const MIN_HEIGHT: i32 = 720;
pub(crate) const RESOLUTION_NOTE: &str = "1280×720 이상에서 기록을 읽을 수 있어요";
const COVERED: &str = "마우스가 기록을 가렸어요";
const MOUSE_SELECTION: &str = "마우스가 곡 목록을 건드렸어요";

#[derive(Clone, Default)]
pub struct Scan {
    pub songs: BTreeMap<SongId, Table>,
    ink: BTreeMap<SongId, TableInk>,
    pub last: Option<SongId>,
    pub(crate) tabs: usize,
    unfinished: Option<fast::Block>,
    seen: BTreeSet<SongId>,
    // 번호 없는 줄은 앞에서 확정한 곡 수가 같으면 연속으로 건너뛴 것
    skipped_at: Vec<usize>,
    page_verified: bool,
    // 목록이 어긋난 채 중단하면 같은 재킷이 보여도 탭을 다시 돌아야 함
    reset_filter: bool,
}

const EMPTY: Table = [[Cell::Empty; 4]; 4];

fn has_verified(table: &Table) -> bool {
    table.iter().flatten().any(|c| matches!(c, Cell::Verified { .. }))
}

struct Song {
    selection: Selection,
    table: Table,
    counts: Vec<u8>,
}

impl Song {
    fn read(v: RgbView<'_>, selection: Selection) -> Self {
        Self { selection, table: md::read_table(v), counts: md::counts(v) }
    }
}

// 이어 읽기를 작업 스레드에 넘길 때 그림은 다시 복사하지 않음
type TableInk = [[Option<std::sync::Arc<md::StoredInk>>; 4]; 4];

#[derive(Clone)]
struct Reading {
    table: Table,
    ink: TableInk,
    counts: Vec<u8>,
}

impl Reading {
    fn anchor(table: Table) -> Self {
        Self { table, ink: TableInk::default(), counts: Vec::new() }
    }

    fn capture(v: RgbView<'_>, table: Table) -> Self {
        let ink = std::array::from_fn(|m| std::array::from_fn(|d| {
            (table[m][d] != Cell::Empty).then(|| std::sync::Arc::new(md::StoredInk::capture(v, m, d)))
        }));
        Self { table, ink, counts: md::counts(v) }
    }
}

impl Scan {
    /// 그 칸을 읽은 장면의 글자 (곡, 모드 0..4, 난이도 0..4)
    pub fn ink(&self, song: SongId, mode: usize, diff: usize) -> Option<CellInk> {
        self.ink.get(&song)?.get(mode)?.get(diff)?.as_ref()?.open()
    }

    pub fn unknown_count(&self) -> usize {
        self.skipped_at.len()
    }

    // 빠른 구간의 첫 여섯 줄에 모르는 재킷이 남아 있으면 같은 구간에서 또 복귀하게 됨
    fn needs_known_tail(&self) -> bool {
        self.skipped_at.last().is_some_and(|&at| self.seen.len() - at < md::TAIL_ROWS)
    }

    // 첫 곡이 확정되기 전에 취소하면 이전 이어 읽기 지점을 유지
    pub(crate) fn start_pass(&mut self) {
        self.songs.clear();
        self.ink.clear();
        self.last = None;
        self.unfinished = None;
        self.seen.clear();
        self.skipped_at.clear();
        self.page_verified = false;
        self.reset_filter = false;
    }

    // 첫 화면은 이미 한 칸씩 다시 찍으며 내려와서 전부 보류면 뒤의 곡도 읽기 어려움
    fn check_first_page(&self) -> Result<(), Stop> {
        if self.page_verified || self.songs.values().all(|t| *t == EMPTY) {
            Ok(())
        } else {
            Err(Stop::Failed("기록 숫자를 읽지 못했어요. 게임 해상도를 바꾼 뒤 다시 시도해 주세요".into()))
        }
    }

    fn record_step(
        &mut self,
        v: RgbView<'_>,
        next: &Song,
        expected: Option<SongId>,
        progress: &mut impl FnMut(SongId, &Table, usize),
    ) -> Result<(), Stop> {
        if expected.is_some_and(|id| id != next.selection.id) {
            return Err(unreadable());
        }
        if next.selection.id == md::UNKNOWN {
            self.unfinished = None;
            self.last = None;
            let at = self.seen.len();
            self.skipped_at.push(at);
            // 한 화면 아홉 줄을 연속으로 못 읽으면 곡 데이터부터 확인
            let count = self.unknown_count();
            if count >= 9 && self.skipped_at[count - 9] == at {
                return Err(Stop::Failed("곡을 계속 확인하지 못했어요. 곡 데이터를 확인해 주세요".into()));
            }
            return Ok(());
        }
        self.record(next.selection.id, Reading::capture(v, next.table), progress);
        Ok(())
    }

    fn record(&mut self, id: SongId, reading: Reading, progress: &mut impl FnMut(SongId, &Table, usize)) {
        let Reading { mut table, mut ink, .. } = reading;
        self.page_verified |= has_verified(&table);
        // 같은 읽기에서 다시 본 칸은 검산에 성공한 값과 그때의 그림을 함께 보존
        if let Some(old) = self.songs.get(&id) {
            for (m, mode) in table.iter_mut().enumerate() {
                for (d, new) in mode.iter_mut().enumerate() {
                    if matches!(new, Cell::Review { .. }) && matches!(old[m][d], Cell::Verified { .. }) {
                        *new = old[m][d];
                        ink[m][d] = self.ink.get(&id).and_then(|prev| prev[m][d].clone());
                    }
                }
            }
        }
        self.unfinished = None;
        self.songs.insert(id, table);
        self.ink.insert(id, ink);
        self.last = Some(id);
        self.seen.insert(id);
        progress(id, &table, self.seen.len());
    }
}

#[derive(Default)]
struct Pointer {
    retries: u8,
    discard: bool,
}

impl Pointer {
    /// `moved`는 플레이어가 직접 움직였는지, 다른 프로그램이 옮긴 포인터는 곡이 바뀌었는지 뒤에서 확인함
    fn should_park(&mut self, contact: Contact, moved: bool) -> Result<bool, Stop> {
        if contact == Contact::Clear {
            return Ok(false);
        }
        if contact == Contact::List && moved {
            return Err(Stop::Touched(MOUSE_SELECTION));
        }
        if self.retries >= POINTER_LIMIT {
            return Err(Stop::Touched(COVERED));
        }
        self.retries += 1;
        Ok(true)
    }

    fn accepts(&mut self, before: u8) -> bool {
        // 캡처 도중 비켰으면 다음 장까지 버리고 새로 그려진 화면을 기다림
        self.retries == before && !std::mem::take(&mut self.discard)
    }

    fn park(&mut self, cursor: &MusicPointer) -> Result<(), Stop> {
        if !cursor.park() {
            return Err(Stop::Failed("마우스 포인터를 옮기지 못했어요".into()));
        }
        // 게임이 그린 커서가 사라지기까지 52~55ms, 이동 도중 찍힌 장면도 버림
        self.discard = true;
        std::thread::sleep(Duration::from_millis(60));
        Ok(())
    }
}

fn look(cursor: &MusicPointer) -> Result<Contact, Stop> {
    cursor.contact().map_err(|_| Stop::Failed("마우스 위치를 확인하지 못했어요".into()))
}

struct Reader<'a> {
    screen: Screen,
    hands: HandsOff,
    refs: &'a RefSet,
    cancel: &'a AtomicBool,
    cursor: MusicPointer,
    pointer: Pointer,
    tuner: TimingTuner,
    next_press: Option<Instant>,
    last_capture: Duration,
    prover: Prover,
    jackets: &'a Path,
    place: Place,
    size: (usize, usize),
    /// 빠른 구간 첫 줄의 자리 번호, 구간마다 겹치지 않게 늘림
    spot: i64,
    /// 구간 끝에서 멈춘 화면의 재킷들
    settled: Vec<Rgb>,
}

pub(super) fn inspect(frame: &Rgb) -> Option<RgbView<'_>> {
    md::area(frame).filter(|v| md::is_music_data(*v) || md::is_play_data(frame))
}

fn area(frame: &Rgb) -> Result<RgbView<'_>, Stop> {
    md::area(frame).filter(|v| md::can_scan(*v)).ok_or_else(|| Stop::Failed("MUSIC DATA 화면을 확인해 주세요".into()))
}

enum Entry {
    Read,
    Right,
    Wait,
}

fn entry(frame: &Rgb, presses: u8, elapsed: Duration) -> Result<Entry, Stop> {
    let Err(reason) = area(frame) else { return Ok(Entry::Read) };
    if presses > 0 && elapsed < WAIT_KEY {
        return Ok(Entry::Wait);
    }
    // 카드가 열린 뒤 게임 화면이 달라질 수 있어 재입력 직전에도 PLAY DATA 확인
    if presses < 2 && md::can_switch(frame) {
        return Ok(Entry::Right);
    }
    Err(reason)
}

fn all_area(frame: &Rgb) -> Result<RgbView<'_>, Stop> {
    let v = area(frame)?;
    md::is_all(v).then_some(v).ok_or_else(|| Stop::Failed("ALL 필터를 확인하지 못했어요".into()))
}

struct Filter {
    all: bool,
    label: Vec<f32>,
}

impl Filter {
    fn read(v: RgbView<'_>) -> Self {
        Self { all: md::is_all(v), label: md::filter_label(v) }
    }
}

fn settled_filter(previous: &mut Option<Filter>, taken: Duration, now: Filter) -> Option<bool> {
    if taken < FILTER_SETTLE {
        return None;
    }
    // 이동 중인 두 장 모두 ALL이 아닐 수 있어 같은 키 입력 뒤에 찍은 글자 자리까지 비교
    // 저장 장면에서 정지한 두 장은 0.997 이상, 전환 도중 두 장은 0.45 미만
    let stable = previous.as_ref().is_some_and(|p| p.all == now.all && dmpicker_engine::features::dot(&p.label, &now.label) >= 0.98);
    let result = stable.then_some(now.all);
    *previous = Some(now);
    result
}

// 처음부터 ALL이면 첫 입력이 씹혀도 다른 탭을 거친 뒤에만 멈춤
fn cycle_to_all(from_all: bool, mut advance: impl FnMut(usize) -> Result<(bool, bool), Stop>) -> Result<Option<usize>, Stop> {
    let mut left = !from_all;
    let mut changes = 0;
    for n in 1..=FILTER_LIMIT {
        let (all, changed) = advance(n)?;
        if all && !left {
            continue;
        }
        changes += usize::from(changed);
        if all {
            return Ok(from_all.then_some(changes));
        }
        left = true;
    }
    Err(Stop::Failed("ALL 필터를 찾지 못했어요".into()))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Position {
    First,
    Resume,
    Burst,
    All(usize),
}

// 한 칸씩 확인한 이름을 ALL 바로 앞부터 저장해 배열 순서가 곧 남은 거리
fn saved_filters(path: &Path) -> Vec<md::FilterName> {
    let data = std::fs::read(path).unwrap_or_default();
    let (names, rest) = data.as_chunks();
    if !rest.is_empty() || names.len() > FILTER_LIMIT {
        return Vec::new();
    }
    names.to_vec()
}

fn burst_count(scan: &Scan, from_all: bool, known: &[md::FilterName], here: &md::FilterName) -> Option<usize> {
    // 목록이 어긋나서 다시 맞추는 경우에는 ALL을 벗어난 것부터 확인
    if scan.reset_filter {
        return None;
    }
    if from_all {
        return (2..=FILTER_LIMIT).contains(&scan.tabs).then_some(scan.tabs);
    }
    let mut matches = known.iter().enumerate().filter(|(_, name)| md::same_filter(name, here));
    let distance = matches.next()?.0 + 1;
    // 두 칸까지는 연타 뒤 목록이 멈추기를 기다리는 것과 시간이 비슷함
    (distance >= 3 && matches.next().is_none()).then_some(distance)
}

fn save_filters(path: &Path, mut seen: Vec<md::FilterName>, replace: bool) {
    seen.reverse();
    if !replace {
        // 이미 아는 구간의 일부만 다시 봤으면 더 먼 탭까지 담긴 기억을 유지
        let old = saved_filters(path);
        if old.len() >= seen.len() && old.iter().zip(&seen).all(|(a, b)| md::same_filter(a, b)) {
            return;
        }
    }
    let _ = crate::sys::save_file(path, seen.as_flattened());
}

fn selected_first(v: RgbView<'_>, refs: &RefSet) -> Option<Selection> {
    md::selected_row(v, refs).filter(|s| md::is_first_row(v, s))
}

enum Start {
    Resume(Song),
    First,
    Cycle { from_all: bool, up: usize },
}

fn start_position(scan: &Scan, v: RgbView<'_>, refs: &RefSet) -> Start {
    let all = md::is_all(v);
    let mut up = 0;
    if all && !scan.reset_filter {
        if let Some(selection) = md::selected_row(v, refs) {
            if scan.last == Some(selection.id) {
                let table = md::read_table(v);
                if scan.songs.get(&selection.id) == Some(&table) && visible(v, &table) {
                    return Start::Resume(Song { selection, table, counts: md::counts(v) });
                }
            }
            if let Some(steps) = md::steps_to_first(v, &selection) {
                if steps == 0 {
                    return Start::First;
                }
                up = steps;
            }
        }
    }
    Start::Cycle { from_all: all, up }
}

fn unreadable() -> Stop {
    Stop::Failed("선택한 곡을 확인하지 못했어요".into())
}

impl Scan {
    fn movement(
        &self,
        v: RgbView<'_>,
        prev: &Selection,
        now: &Selection,
        skipped: Option<&Song>,
        parked: bool,
    ) -> Result<Option<usize>, Stop> {
        let down = md::movement(v, prev, now, Direction::Down);
        // 목록은 마우스가 지나가기만 해도 선택이 바뀌고 포인터를 치워도 그대로 남음
        if parked && !md::same_jacket(prev, now) && (down != Some(1) || self.seen.contains(&now.id)) {
            return Err(Stop::Failed(MOUSE_SELECTION.into()));
        }
        if let Some(over) = skipped {
            let up = md::movement(v, &over.selection, now, Direction::Up);
            // 복귀한 곡 위에도 마지막으로 확정한 곡이 있어야 함
            if up == Some(1) && down != Some(1) {
                return Ok(None);
            }
            return Ok(up);
        }
        Ok(down)
    }

    fn steps_after_wait(&self, id: SongId, steps: Option<usize>, elapsed: Duration) -> Result<Option<usize>, Stop> {
        // 직전 곡이 그대로 보일 때만 같은 곡을 허용, 다른 줄도 이웃 재킷까지 일치할 수 있음
        if steps != Some(0) && self.seen.contains(&id) {
            if elapsed >= WAIT_KEY {
                return Err(Stop::Failed("이미 읽은 곡이 다시 보였어요".into()));
            }
            return Ok(None);
        }
        match steps {
            Some(0) if elapsed < WAIT_TABLE => Ok(None),
            None if elapsed >= READ_LIMIT => Err(unreadable()),
            _ => Ok(steps),
        }
    }

    // 대기를 줄이는 경우엔 확정한 16칸과 완전히 같아야 함
    fn same_table(&self, from: &Song, table: &Table, allow_partial: bool) -> bool {
        if from.selection.id == md::UNKNOWN {
            self.last.is_none() && from.table == *table
        } else if allow_partial {
            !md::table_changed(&from.table, table)
        } else {
            self.last == Some(from.selection.id) && self.songs.get(&from.selection.id) == Some(table) && from.table == *table
        }
    }
}

// 1초를 넘긴 첫 장이 흐릴 수 있어 같은 선택과 표를 두 장 확인할 여유를 둠
fn still_ready(previous: bool, elapsed: Duration, same_table: bool, last_ok: bool) -> Result<bool, Stop> {
    if previous && same_table && last_ok {
        return Ok(true);
    }
    if elapsed >= READ_LIMIT {
        return Err(if last_ok { unreadable() } else { Stop::Failed("마지막 곡을 확인하지 못했어요".into()) });
    }
    Ok(false)
}

fn visible(v: RgbView<'_>, table: &Table) -> bool {
    *table != EMPTY || md::has_empty_marks(v)
}

// 선택 표시가 분명하고 같은 재킷과 표가 계속 보일 때만 번호 없는 줄로 넘김
fn selection_ready(
    pending: &mut Option<(Selection, Table, Duration)>,
    selected: Option<&Selection>,
    v: RgbView<'_>,
    elapsed: Duration,
) -> bool {
    let Some(row) = selected.filter(|s| s.id == md::UNKNOWN) else {
        *pending = None;
        return true;
    };
    let table = md::read_table(v);
    if let Some((old, before, since)) = pending {
        if md::same_jacket(old, row) && *before == table {
            return elapsed.saturating_sub(*since) >= WAIT_TABLE;
        }
    }
    *pending = Some((row.clone(), table, elapsed));
    false
}

// 표가 잠깐 지워진 장면과 구분하려고 같은 곡에 미플레이 표시가 계속 보일 때만 인정
fn empty_ready(
    since: &mut Option<(SongId, Duration)>,
    v: RgbView<'_>,
    id: SongId,
    table: &Table,
    elapsed: Duration,
) -> bool {
    if *table != EMPTY || !md::has_empty_marks(v) {
        *since = None;
        return false;
    }
    if let Some((old, start)) = *since {
        if old == id {
            return elapsed.saturating_sub(start) >= WAIT_TABLE;
        }
    }
    *since = Some((id, elapsed));
    false
}

fn updated(before: (&Table, &[u8]), now: (&Table, &[u8])) -> bool {
    *now.0 != EMPTY && (md::table_changed(before.0, now.0) || md::counts_changed(before.1, now.1))
}

fn has_review(table: &Table) -> bool {
    table.iter().flatten().any(|c| matches!(c, Cell::Review { .. }))
}

fn table_ready(
    waiting: &mut Option<Duration>,
    elapsed: Duration,
    prev: &Song,
    skipped: Option<&Song>,
    table: &Table,
    counts: &[u8],
) -> Result<bool, Stop> {
    // 두 칸 이동에서 돌아오면 건너뛴 직후의 표도 걸러야 함
    let changed = [Some(prev), skipped].into_iter().flatten().all(|s| updated((&s.table, &s.counts), (table, counts)));
    if changed && skipped.is_none() && !has_review(table) {
        return Ok(true);
    }
    if elapsed.saturating_sub(*waiting.get_or_insert(elapsed)) < WAIT_TABLE {
        return Ok(false);
    }
    // 직전 표를 다음 비교에 쓰면 뒤늦게 도착한 표가 한 곡씩 밀림
    if !changed {
        return Err(Stop::Failed("곡의 기록이 바뀌었는지 확인하지 못했어요".into()));
    }
    Ok(true)
}

struct Before {
    id: SongId,
    table: Table,
    counts: Vec<u8>,
}

fn before_move(v: RgbView<'_>, refs: &RefSet) -> Before {
    Before { id: md::selected(v, refs).map_or(md::UNKNOWN, |s| s.id), table: md::read_table(v), counts: md::counts(v) }
}

fn first_ready(previous: &mut Option<(SongId, Table)>, song: &Song, elapsed: Duration, before: Option<&Before>) -> bool {
    let (id, table) = (song.selection.id, song.table);
    // 탭 전환 직후엔 이전 표가 남을 수 있음
    // 첫 곡이 같으면 표도 같지만 번호 없는 두 곡은 구별할 수 없음
    let other = before.filter(|b| id == md::UNKNOWN || b.id != id);
    if elapsed < WAIT_TABLE || table == EMPTY || other.is_some_and(|b| !updated((&b.table, &b.counts), (&table, &song.counts))) {
        *previous = None;
        return false;
    }
    previous.replace((id, table)) == Some((id, table))
}

impl Reader<'_> {
    /// 원래 어두운 재킷은 선택돼도 밝은 곳이 없음, 화면이 멈출 만큼 지나도 못 찾으면 원본 재킷과 견줌
    fn selected(&self, v: RgbView<'_>, elapsed: Duration) -> Option<Selection> {
        let row = md::selected_row(v, self.refs);
        if row.is_some() || elapsed < WAIT_TABLE {
            return row;
        }
        md::vivid_row(v, self.refs, |id| original(self.jackets, id))
    }

    /// 선택한 곡이 기준 재킷과도 맞는지 이 장면에서 확인, 안 맞으면 번호 없는 줄로 봄
    /// 목록이 아직 움직이는 장면이면 제 곡도 안 맞아서 다음 장에서 다시 봄
    fn vouch(&mut self, v: RgbView<'_>, mut selection: Selection) -> Selection {
        if selection.id != md::UNKNOWN && !self.prover.vouch(selection.id, self.place, v.sub(selection.jacket)) {
            selection.id = md::UNKNOWN;
        }
        selection
    }

    fn check(&mut self) -> Result<(), Stop> {
        loop {
            if self.cancel.load(Ordering::Relaxed) {
                return Err(Stop::Cancelled);
            }
            // 시간 초과 뒤에는 다음 재킷도 확인할 수 없음
            if self.prover.lost() {
                return Err(unreadable());
            }
            let contact = look(&self.cursor)?;
            self.hands.check()?;
            if !self.pointer.should_park(contact, self.hands.mouse_moved())? {
                return Ok(());
            }
            self.pointer.park(&self.cursor)?;
        }
    }

    fn next_frame(&mut self, start: Instant, freeze: &mut Freeze) -> Result<(Rgb, Duration), Stop> {
        loop {
            self.check()?;
            let before = self.pointer.retries;
            let capture_start = Instant::now();
            let frame = self.screen.grab()?;
            self.last_capture = capture_start.elapsed();
            self.check()?;
            // 재킷 대조와 마우스 자리는 시작할 때 크기로 정해 둠
            if (frame.width, frame.height) != self.size {
                return Err(Stop::Failed("게임 화면 크기가 바뀌었어요".into()));
            }
            if !self.pointer.accepts(before) {
                continue;
            }
            if freeze.same(self.screen.repeated()) {
                std::thread::sleep(Duration::from_millis(15));
                continue;
            }
            if freeze.spent() >= FROZEN_MAX {
                return Err(Stop::Failed("게임 화면이 움직이지 않아요".into()));
            }
            return Ok((frame, start.elapsed().saturating_sub(freeze.waited())));
        }
    }

    fn next_all(&mut self, start: Instant, freeze: &mut Freeze) -> Result<(Rgb, Duration), Stop> {
        loop {
            let (frame, elapsed) = self.next_frame(start, freeze)?;
            // 목록이 움직일 때 큰 흰 글자가 ALL 위에 한 프레임 겹치기도 함
            // 같은 키에서 다시 확인할 때까지 표도 재킷도 쓰지 않음
            match all_area(&frame) {
                Ok(_) => return Ok((frame, elapsed)),
                // 곡명이 넘친 채 남으면 다른 곡으로 옮기기 전엔 ALL이 안 보임
                Err(_) if elapsed >= WAIT_TABLE && area(&frame).is_ok_and(md::title_spills) => return Ok((frame, elapsed)),
                Err(reason) if elapsed >= WAIT_KEY => return Err(reason),
                Err(_) => {}
            }
        }
    }

    fn before_press(&mut self) -> Result<(), Stop> {
        if let Some(rest) = self.next_press.and_then(|t| t.checked_duration_since(Instant::now())) {
            std::thread::sleep(rest);
        }
        self.check()
    }

    fn press(&mut self, gap: u32, send: impl FnOnce(Hwnd) -> Result<(), Abort>) -> Result<Instant, Stop> {
        let start = Instant::now();
        send(self.screen.game)?;
        self.next_press = Some(Instant::now() + Duration::from_millis(gap.into()));
        Ok(start)
    }

    fn step_hold(&self) -> u32 {
        self.tuner.hold_ms().max(SAFE_MS)
    }

    fn missed_step(&mut self) {
        // 한 칸 이동은 빠른 구간보다 길게 눌렀으므로 실제로 놓친 시간에서 늘림
        if self.tuner.hold_ms() < SAFE_MS {
            self.tuner = music_tuner();
        }
        self.tuner.on_drops(1, 1);
    }

    fn move_key(&mut self, key: NKey, hold: u32) -> Result<(Instant, bool), Stop> {
        self.before_press()?;
        // 키를 보내기 전 포인터가 들어왔으면 현재 곡부터 다시 확인
        if self.pointer.discard {
            return Ok((Instant::now(), false));
        }
        Ok((self.press(hold, |game| press_engine(game, key, hold, 0))?, true))
    }

    fn advance_filter(&mut self, count: usize) -> Result<(Rgb, bool), Stop> {
        self.pointer.retries = 0;
        let mut start = Instant::now();
        for _ in 0..count {
            self.before_press()?;
            // 탭은 중간에 몇 번 놓쳤는지 알 수 없어 이동에서 확인한 시간만 가져옴
            let gap = self.step_hold();
            let hold = if count == 1 { FILTER_HOLD.max(gap.into()) } else { gap.into() };
            start = self.press(gap, |game| input::press_music_filter(game, hold).map_err(|_| Abort::FocusLost))?;
        }
        // 연타 뒤에는 첫 줄까지 자리 잡는 데 최대 476ms
        let wait = if count == 1 { FILTER_SETTLE } else { FILTER_SETTLE * 2 };
        std::thread::sleep(wait.saturating_sub(start.elapsed()));
        let mut freeze = Freeze::default();
        let mut previous = None;
        loop {
            let taken = start.elapsed();
            let (frame, elapsed) = self.next_frame(start, &mut freeze)?;
            if let Some(all) = settled_filter(&mut previous, taken, Filter::read(area(&frame)?)) {
                return Ok((frame, all));
            }
            if elapsed >= WAIT_KEY {
                return Err(Stop::Failed("필터 이름을 확인하지 못했어요".into()));
            }
        }
    }

    fn entry_frame(&mut self) -> Result<Rgb, Stop> {
        let mut presses = 0;
        let mut start = Instant::now();
        let mut freeze = Freeze::default();
        loop {
            let (frame, elapsed) = self.next_frame(start, &mut freeze)?;
            match entry(&frame, presses, elapsed)? {
                Entry::Read => return Ok(frame),
                Entry::Wait => continue,
                Entry::Right => {
                    let hold = if presses == 0 { SAFE_MS } else { MAX_MS };
                    let (pressed, sent) = self.move_key(NKey::Right, hold)?;
                    if sent {
                        presses += 1;
                        start = pressed;
                        freeze = Freeze::default();
                        // 두 화면이 겹치는 전환을 피해 입력 후 0.5초부터 확인
                        std::thread::sleep(Duration::from_millis(500).saturating_sub(start.elapsed()));
                    }
                }
            }
        }
    }

    fn up_to_first(&mut self, count: usize) -> Result<Rgb, Stop> {
        for _ in 0..count {
            let (_, sent) = self.move_key(NKey::Up, self.step_hold())?;
            if !sent {
                break;
            }
        }
        // 마지막 Up 직후에는 선택 표시가 아직 아래 줄에 남아 있음
        self.before_press()?;
        self.next_frame(Instant::now(), &mut Freeze::default()).map(|(frame, _)| frame)
    }

    fn first(
        &mut self,
        mut frame: Rgb,
        scan: &mut Scan,
        mut filter: impl FnMut(Position),
        progress: &mut impl FnMut(SongId, &Table, usize),
    ) -> Result<Song, Stop> {
        let v = area(&frame)?;
        let mut before = None;
        let pending = scan.unfinished.take();
        let mut position = start_position(scan, v, self.refs);
        // 직전 곡과 표가 같은 닮은 신곡일 수 있음
        if let Start::Resume(song) = &position {
            if !self.prover.vouch(song.selection.id, self.place, v.sub(song.selection.jacket)) {
                scan.reset_filter = true;
                position = start_position(scan, v, self.refs);
            }
        }
        let mut learned = None;
        let path = crate::store_dir().join("music_tabs.bin");
        let mut visited = Vec::new();
        let mut missed = false;
        match position {
            Start::Resume(song) => {
                filter(Position::Resume);
                return Ok(song);
            }
            Start::First => {}
            Start::Cycle { mut from_all, up } => {
                let mut at_top = false;
                if from_all && !scan.reset_filter {
                    if let Some(block) = pending {
                        if let Some(anchor) = self.resume_block(scan, block)? {
                            filter(Position::Resume);
                            return Ok(anchor);
                        }
                    } else if up > 0 {
                        filter(Position::Burst);
                        before = Some(before_move(area(&frame)?, self.refs));
                        frame = self.up_to_first(up)?;
                        at_top = selected_first(all_area(&frame)?, self.refs).is_some();
                    }
                }
                let mut here = md::filter_name(area(&frame)?);
                let known = if from_all { Vec::new() } else { saved_filters(&path) };
                if let Some(count) = burst_count(scan, from_all, &known, &here).filter(|_| !at_top) {
                    filter(Position::Burst);
                    before = Some(before_move(area(&frame)?, self.refs));
                    let (next, all) = self.advance_filter(count)?;
                    let v = area(&next)?;
                    at_top = all && selected_first(v, self.refs).is_some();
                    if !at_top {
                        here = md::filter_name(v);
                        missed = true;
                        if from_all {
                            scan.tabs = 0;
                        }
                    }
                    frame = next;
                    from_all = all;
                }
                if !at_top {
                    let mut was_all = from_all;
                    learned = cycle_to_all(from_all, |n| {
                        filter(Position::All(n));
                        let (next, all) = self.advance_filter(1)?;
                        let name = md::filter_name(area(&next)?);
                        let changed = was_all != all || !md::same_filter(&here, &name);
                        if !was_all && changed {
                            visited.push(here);
                        }
                        if all {
                            // 빈 탭에도 앞 탭의 표가 남을 수 있음
                            before = Some(before_move(area(&frame)?, self.refs));
                        }
                        frame = next;
                        here = name;
                        was_all = all;
                        Ok((all, changed))
                    })?;
                }
            }
        }
        drop(frame);

        // 표와 목록은 Space 뒤 476ms까지 움직임, ALL 확인 뒤 300ms를 더 기다린 다음 두 장 확인
        let start = Instant::now();
        std::thread::sleep(WAIT_TABLE);
        let mut freeze = Freeze::default();
        let mut previous = None;
        let mut empty_since = None;
        let mut unknown = None;
        loop {
            let before_move = self.pointer.retries;
            let (frame, elapsed) = self.next_all(start, &mut freeze)?;
            if before_move != self.pointer.retries {
                previous = None;
                empty_since = None;
                unknown = None;
            }
            let v = md::area(&frame).unwrap();
            let current = self.selected(v, elapsed).filter(|s| md::is_first_row(v, s)).map(|s| self.vouch(v, s));
            let ready = selection_ready(&mut unknown, current.as_ref(), v, elapsed);
            if let Some(selection) = current.filter(|_| ready) {
                let first = Song::read(v, selection);
                if empty_ready(&mut empty_since, v, first.selection.id, &first.table, elapsed)
                    || first_ready(&mut previous, &first, elapsed, before.as_ref())
                {
                    self.check()?;
                    if self.pointer.discard {
                        previous = None;
                        empty_since = None;
                        unknown = None;
                        continue;
                    }
                    if let Some(count) = learned {
                        scan.tabs = count;
                    }
                    if !visited.is_empty() || missed {
                        save_filters(&path, visited, learned.is_some() || missed);
                    }
                    scan.start_pass();
                    filter(Position::First);
                    scan.record_step(v, &first, None, progress)?;
                    return Ok(first);
                }
            } else {
                previous = None;
                empty_since = None;
            }
            if elapsed >= WAIT_KEY {
                return Err(Stop::Failed("ALL의 첫 곡을 확인하지 못했어요".into()));
            }
        }
    }

    fn step(
        &mut self,
        prev: &Song,
        expected: Option<SongId>,
        scan: &mut Scan,
        progress: &mut impl FnMut(SongId, &Table, usize),
    ) -> Result<Option<Song>, Stop> {
        self.pointer.retries = 0;
        let mut retry = false;
        let mut skipped: Option<Song> = None;
        'press: loop {
            // 두 칸을 건너뛴 경우에만 한 칸 복귀
            let key = if skipped.is_some() { NKey::Up } else { NKey::Down };
            let hold = if retry { MAX_MS.max(self.step_hold()) } else { self.step_hold() };
            let (start, sent) = self.move_key(key, hold)?;
            // Down 뒤 표를 확정하기 전에 취소되면 마지막 곡에서 한 칸 앞서 있을 수 있음
            if sent && skipped.is_none() && prev.selection.id != md::UNKNOWN {
                scan.unfinished = Some(fast::Block::one_step(prev));
            }
            let mut freeze = Freeze::default();
            let mut waiting = None;
            let mut empty_since = None;
            let mut unknown = None;
            let mut still = false;
            loop {
                let before_move = self.pointer.retries;
                let (frame, elapsed) = self.next_all(start, &mut freeze)?;
                let previous_still = std::mem::take(&mut still) && before_move == self.pointer.retries;
                if before_move != self.pointer.retries {
                    waiting = None;
                    empty_since = None;
                    unknown = None;
                }
                let v = md::area(&frame).unwrap();
                let from = skipped.as_ref().unwrap_or(prev);
                let selected = self.selected(v, elapsed).map(|s| self.vouch(v, s));
                if !selection_ready(&mut unknown, selected.as_ref(), v, elapsed) {
                    if elapsed >= READ_LIMIT {
                        return Err(unreadable());
                    }
                    continue;
                }
                if empty_since.is_some_and(|(id, _)| selected.as_ref().is_none_or(|s| s.id != id)) {
                    empty_since = None;
                }
                let Some(now) = selected else {
                    // 선택을 못 찾으면 움직였는지 모름, 표가 같은 이웃이면 마지막 곡을 남기고 끝난 것으로 보게 됨
                    if elapsed >= READ_LIMIT {
                        return Err(unreadable());
                    }
                    continue;
                };
                let movement = scan.movement(v, &prev.selection, &now, skipped.as_ref(), self.pointer.retries > 0)?;
                if !sent && movement == Some(0) {
                    continue 'press;
                }
                let Some(steps) = scan.steps_after_wait(now.id, movement, elapsed)? else {
                    continue;
                };
                if steps == 0 {
                    // 다음 줄이 없을 때만 대기를 줄이고, 키가 씹힐 수 있어 긴 누름까지 두 번 확인
                    let early = elapsed < WAIT_KEY;
                    let last_ok = (!early && !retry) || md::is_last_row(v, &now);
                    if early && (!last_ok || skipped.is_some() || self.pointer.retries > 0) {
                        continue;
                    }
                    let table = md::read_table(v);
                    let same = waiting.is_none() && !(retry && skipped.is_some())
                        && visible(v, &table) && scan.same_table(from, &table, !early);
                    if !still_ready(previous_still, elapsed, same, last_ok)? {
                        still = same && last_ok;
                        continue;
                    }
                    if retry {
                        return Ok(None);
                    }
                    retry = true;
                    continue 'press;
                }
                if retry {
                    if steps == 1 && self.pointer.retries == 0 {
                        self.missed_step();
                    }
                    retry = false;
                }
                if steps == 2 && skipped.is_some() {
                    if elapsed >= WAIT_KEY {
                        return Err(unreadable());
                    }
                    continue;
                }
                if md::same_jacket(&now, &prev.selection) {
                    return Err(unreadable());
                }
                let next = Song::read(v, now);
                let table = next.table;
                let ready = if empty_ready(&mut empty_since, v, next.selection.id, &table, elapsed) {
                    Ok(true)
                } else if empty_since.is_some() && elapsed < READ_LIMIT {
                    continue;
                } else {
                    table_ready(&mut waiting, elapsed, prev, skipped.as_ref(), &table, &next.counts)
                };
                if !ready? {
                    continue;
                }
                self.check()?;
                if self.pointer.discard {
                    waiting = None;
                    empty_since = None;
                    unknown = None;
                    continue;
                }
                if steps == 2 {
                    // 표가 뒤늦게 바뀌어 복귀한 곡의 기록으로 붙지 않게 갱신을 확인한 뒤에만 올라감
                    scan.unfinished = None;
                    skipped = Some(next);
                    continue 'press;
                }
                scan.record_step(v, &next, expected, progress)?;
                return Ok(Some(next));
            }
        }
    }

    fn to_scroll_row(
        &mut self,
        current: &mut Song,
        scan: &mut Scan,
        height: i32,
        progress: &mut impl FnMut(SongId, &Table, usize),
    ) -> Result<bool, Stop> {
        while !md::at_scroll_row(&current.selection, height) || scan.needs_known_tail() {
            let Some(next) = self.step(current, None, scan, progress)? else {
                scan.check_first_page()?;
                return Ok(false);
            };
            *current = next;
        }
        scan.check_first_page()?;
        Ok(true)
    }

    fn sweep(
        &mut self,
        scan: &mut Scan,
        height: i32,
        mut filter: impl FnMut(Position),
        mut progress: impl FnMut(SongId, &Table, usize),
    ) -> Result<(), Stop> {
        let frame = self.entry_frame()?;
        let mut current = self.first(frame, scan, &mut filter, &mut progress)?;
        if !self.to_scroll_row(&mut current, scan, height, &mut progress)? {
            return Ok(());
        }
        current = self.fast(current, scan, height, &mut filter, &mut progress)?;
        while let Some(next) = self.step(&current, None, scan, &mut progress)? {
            current = next;
        }
        Ok(())
    }
}

/// 중간에 멈춰도 마지막으로 읽은 곡과 표는 그대로 남김
pub fn run(
    refs: &RefSet,
    jackets: &Path,
    stop: Hotkey,
    scan: &mut Scan,
    cancel: &AtomicBool,
    filter: impl FnMut(Position),
    progress: impl FnMut(SongId, &Table, usize),
) -> Result<(), Stop> {
    let screen = focused_screen()?;
    let hands = HandsOff::begin(screen.game, stop);
    let frame = capture::frame_rect_screen(screen.game).ok_or_else(|| Stop::Failed(super::NO_FRAME.into()))?;
    if frame.h < MIN_HEIGHT {
        return Err(Stop::Failed(RESOLUTION_NOTE.into()));
    }
    let cursor = MusicPointer::new(md::pointer_rect(frame), md::list_rect(frame)).ok_or_else(|| Stop::Failed(super::NO_FRAME.into()))?;
    hands.check()?;
    let mut pointer = Pointer::default();
    if look(&cursor)? != Contact::Clear {
        pointer.park(&cursor)?;
    }
    let mut reader = Reader {
        screen,
        hands,
        refs,
        cancel,
        cursor,
        pointer,
        tuner: TIMING.lock().unwrap().clone(),
        next_press: None,
        last_capture: Duration::ZERO,
        prover: Prover::strict(jackets),
        jackets,
        place: md::jacket_place(frame),
        size: (frame.w as usize, frame.h as usize),
        spot: 0,
        settled: Vec::new(),
    };
    let result = reader.sweep(scan, frame.h, filter, progress);
    *TIMING.lock().unwrap() = reader.tuner;
    result
}
