use std::sync::mpsc::{channel, sync_channel, Receiver, SyncSender};

use super::*;

const BLOCK: usize = 30;

// 캡처가 50ms를 넘는 화면에서도 누름 시간을 따로 더하지 않음
// 다음 요청은 앞 키를 뗀 시각과 판독 결과를 모두 받은 뒤에만 보냄
struct Down {
    request: SyncSender<u32>,
    times: Receiver<Result<Instant, Abort>>,
}

impl Down {
    fn press(&self, hold: u32) -> Result<Instant, Stop> {
        self.request.send(hold).map_err(|_| Stop::Cancelled)?;
        self.time()
    }

    fn time(&self) -> Result<Instant, Stop> {
        self.times.recv().map_err(|_| Stop::Cancelled)?.map_err(Stop::from)
    }
}

fn with_down<T>(press: impl Fn(u32, &dyn Fn()) -> Result<(), Abort> + Send, read: impl FnOnce(&Down) -> T) -> T {
    std::thread::scope(|scope| {
        let (request, holds) = sync_channel(0);
        let (event, times) = channel();
        scope.spawn(move || {
            for hold in holds {
                let result = press(hold, &|| { let _ = event.send(Ok(Instant::now())); });
                let _ = event.send(result.map(|_| Instant::now()));
            }
        });
        read(&Down { request, times })
    })
}

// 다음 입력 전에 판독할 4ms를 남기되 늦어도 키를 뗄 때부터는 캡처
fn capture_delay(hold: u32, period: u32, last_capture: Duration, elapsed: Duration) -> Duration {
    let target = Duration::from_millis((period - 4).into()).saturating_sub(last_capture);
    target.min(Duration::from_millis(hold.into())).saturating_sub(elapsed)
}

// 누락 뒤에도 같은 속도를 되풀이하지 않도록 상한에서는 한 칸씩 확인
fn adjust(tuner: &mut TimingTuner, missed: bool, clean: bool) -> bool {
    if missed {
        if tuner.hold_ms() as f32 >= tuner.ceil_ms {
            return false;
        }
        // 앞 곡들은 맞췄으므로 움직이지 않은 키 하나만 누락으로 셈
        tuner.on_drops(1, 1);
    } else if clean {
        tuner.on_success();
    }
    true
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Issue {
    Same,
    Empty,
    Review,
    Pointer,
    Unclear,
    Unknown,
    Gap,
    Duplicate,
    Lag,
    Count,
    Mismatch,
}

impl Issue {
    fn retry_table(self, attempt: usize) -> bool {
        // 30프레임에선 두 번째 장(130ms)까지 직전 표였다가 세 번째에 갱신되기도 함
        match self {
            Self::Same => attempt < 2,
            Self::Empty | Self::Review => attempt == 0,
            _ => false,
        }
    }

}

#[derive(Debug, PartialEq, Eq)]
enum Decision {
    Confirm,
    Missed,
    Back(Issue),
    Reset(Issue),
    Stop,
}

// 양쪽 첫 칸은 직전 구간에서 확정한 곡, 구간 끝을 맞추기 전에는 밖으로 내보내지 않음
#[derive(Clone)]
pub(super) struct Block {
    ids: Vec<SongId>,
    tables: Vec<Reading>,
    presses: usize,
    clean: bool,
}

impl Block {
    fn new(song: &Song) -> Self {
        let start = Reading { counts: song.counts.clone(), ..Reading::anchor(song.table) };
        Self { ids: vec![song.selection.id], tables: vec![start], presses: 0, clean: true }
    }

    pub(super) fn one_step(song: &Song) -> Self {
        Self { presses: 1, ..Self::new(song) }
    }

    fn join(&mut self, seen: &BTreeSet<SongId>, rows: &[SongId]) -> Result<(), Issue> {
        let last = *self.ids.last().unwrap();
        let fits = |&at: &usize| rows[at] == last && self.ids.ends_with(&rows[(at + 1).saturating_sub(self.ids.len())..=at]);
        let at = if last == md::UNKNOWN {
            // 번호 없는 줄이 잇따르면 앞줄까지 맞는 곳이 마지막 자리
            (0..rows.len()).rev().find(fits)
        } else {
            // 아래에 같은 번호가 또 있으면 닮은 신곡일 수 있음, 첫 줄만 봐야 중복으로 걸림
            rows.iter().position(|&id| id == last).filter(fits)
        }
        .ok_or(Issue::Gap)?;
        let new = &rows[at + 1..];
        for (i, id) in new.iter().enumerate() {
            if *id != md::UNKNOWN && (self.ids.contains(id) || seen.contains(id) || rows[..at + 1 + i].contains(id)) {
                return Err(Issue::Duplicate);
            }
        }
        self.ids.extend_from_slice(new);
        Ok(())
    }

    // 누른 수와 눈에 보인 순서가 모두 맞을 때만 중단 지점에서 거슬러 올라감
    fn resume_path(&mut self, scan: &Scan, end: &Checkpoint) -> bool {
        self.presses > 0
            && self.ids.first() == scan.last.as_ref()
            && self.join(&scan.seen, &end.rows).is_ok()
            && self.ids.len() == self.presses + 1
            && self.ids.last() == Some(&end.song.selection.id)
    }

    fn push(&mut self, seen: &BTreeSet<SongId>, reading: Reading, rows: &[SongId]) -> Result<usize, Issue> {
        let table = &reading.table;
        if *table == EMPTY {
            return Err(Issue::Empty);
        }
        if has_review(table) {
            return Err(Issue::Review);
        }
        // 점수가 같은 이웃은 보조 숫자로 가름, 이전 곡 표 위를 게임 커서가 스치면 커서 자리만 바뀌어서 서로 먼 두 칸이 바뀌어야 인정
        let last = self.tables.last().unwrap();
        if !md::table_changed(&last.table, table) && !md::counts_spread(&last.counts, &reading.counts) {
            return Err(Issue::Same);
        }
        // 순간적으로 재킷이 끊겨도 멈춘 뒤 대조할 마지막 표는 필요함
        self.tables.push(reading);
        self.attach(seen, rows)
    }

    // 재킷만 다시 본 장면에서 표가 바뀌었다면 같은 키의 결과로 볼 수 없음
    fn recheck(&mut self, seen: &BTreeSet<SongId>, table: Table, rows: &[SongId]) -> Result<usize, Issue> {
        if self.tables.last().unwrap().table != table {
            return Err(Issue::Mismatch);
        }
        self.attach(seen, rows)
    }

    fn attach(&mut self, seen: &BTreeSet<SongId>, rows: &[SongId]) -> Result<usize, Issue> {
        if rows.is_empty() {
            return Err(Issue::Unclear);
        }
        self.join(seen, rows)?;
        let lag = self.tables.len().checked_sub(self.ids.len()).ok_or(Issue::Count)?;
        if lag > 4 {
            return Err(Issue::Lag);
        }
        Ok(lag)
    }

    fn decide(
        &mut self,
        seen: &BTreeSet<SongId>,
        rows: &[SongId],
        end: &Song,
        last: bool,
        issue: Option<Issue>,
    ) -> Decision {
        let joined = self.join(seen, rows);
        let matches = joined.is_ok() && self.ids.last() == Some(&end.selection.id);
        let n = self.tables.len();
        let same = self.ids.len() == n && self.tables.last().unwrap().table == end.table;
        if issue == Some(Issue::Pointer) {
            // 포인터를 비킨 뒤에도 방금 누른 한 칸 밖으로 벗어났으면 복귀 키도 보내지 않음
            return if matches && (same || self.ids.len() == n + 1) {
                Decision::Back(Issue::Pointer)
            } else {
                Decision::Stop
            };
        }
        if !matches {
            return Decision::Reset(joined.err().unwrap_or(Issue::Mismatch));
        }
        // 빈자리가 있으면 되짚어 올라감, 그 앞의 표는 [`Self::keep_known`]이 남김
        if self.ids.contains(&md::UNKNOWN) {
            // 끝에서 마지막 Down만 제자리인 경우도 구간 시작까지 되짚을 수 있음
            let at_end = last && issue == Some(Issue::Same) && same && n == self.presses;
            return if self.ids.len() == self.presses + 1 || at_end {
                Decision::Back(Issue::Unknown)
            } else {
                Decision::Reset(Issue::Count)
            };
        }
        match issue {
            // 빈 표는 미리 세지 않고 멈춘 화면에서 누른 수와 마지막 재킷까지 맞춘 뒤 붙임
            Some(Issue::Empty) if end.table == EMPTY && n == self.presses && self.ids.len() == n + 1 => {
                self.tables.push(Reading::anchor(EMPTY));
                Decision::Confirm
            }
            // 끝에서 움직이지 않은 키는 표 개수에 넣지 않음, 끝 판정은 한 칸 읽기에서 다시 함
            Some(Issue::Same | Issue::Empty) if same && last => Decision::Confirm,
            // 출발 곡까지 세어 누름 수와 같으면 마지막 키만 제자리
            // 앞쪽은 정상 구간과 똑같이 선택 재킷과 마지막 표까지 일치함
            Some(Issue::Same) if same && n == self.presses => Decision::Missed,
            // 마지막 재킷까지 이어지고 표만 다르면 출발 곡의 재킷과 표를 다시 확인하고 내려옴
            None | Some(Issue::Same) if last && self.ids.len() == n && !same => Decision::Back(Issue::Mismatch),
            // 멈춘 화면에서 다시 이어졌어도 이 구간의 표는 쓰지 않고 한 칸씩 다시 읽음
            Some(Issue::Gap) if same && n == self.presses + 1 => Decision::Back(Issue::Gap),
            Some(why @ (Issue::Same | Issue::Empty | Issue::Review | Issue::Unclear))
                if same || self.ids.len() == n + 1 => Decision::Back(why),
            Some(why) => Decision::Reset(why),
            None if self.ids.len() != n => Decision::Reset(Issue::Count),
            None if !same => Decision::Reset(Issue::Mismatch),
            None => Decision::Confirm,
        }
    }

    /// 기준 재킷과 안 맞는 자리는 번호를 버림, 구간을 되짚어 밝은 줄에서 다시 읽게 됨
    /// 곡 데이터에 없는 곡은 닮은 곡으로 이어져 있음, 이미 읽은 곡과 닮았으면 중복으로 보이기도 함
    /// `hold`는 멈춘 화면의 줄마다 기준 재킷과 맞는지
    fn doubt(&mut self, end: &mut Checkpoint, hold: &[bool], mut proven: impl FnMut(usize, SongId) -> bool) {
        for (i, id) in self.ids.iter_mut().enumerate().skip(1) {
            // 구간의 마지막 곡들은 지나가며 몇 장 안 보여서 멈춘 화면의 줄도 봄
            // 같은 번호로 읽힌 줄이 둘이면 어느 줄인지 모르니 둘 다 맞아야 함
            let mut shown = end.rows.iter().zip(hold).filter(|(row, _)| **row == *id).map(|(_, ok)| *ok).peekable();
            if !proven(i, *id) && (shown.peek().is_none() || !shown.all(|ok| ok)) {
                *id = md::UNKNOWN;
            }
        }
        for (row, _) in end.rows.iter_mut().zip(hold).filter(|(_, ok)| !**ok) {
            *row = md::UNKNOWN;
        }
        if hold.last() == Some(&false) {
            end.song.selection.id = md::UNKNOWN;
        }
    }

    /// 첫 번호 없는 자리 앞까지 기록하고 구간을 그 바로 앞 곡부터로 줄임, 보통 한두 줄만 되짚게 됨
    /// 끝 곡은 [`Self::decide`]에서 이미 맞았고, 곡 수와 표 수, 끝 표까지 맞아야 [`Decision::Confirm`]과 근거가 같음
    fn keep_known(&mut self, scan: &mut Scan, end: &Checkpoint, progress: &mut impl FnMut(SongId, &Table, usize)) {
        let matches = self.ids.len() == self.tables.len() && self.tables.last().is_some_and(|reading| reading.table == end.song.table);
        let Some(at) = self.ids.iter().position(|&id| id == md::UNKNOWN).filter(|&at| matches && at > 1) else { return };
        for (&id, reading) in self.ids[1..at].iter().zip(&self.tables[1..at]) {
            scan.record(id, reading.clone(), progress);
        }
        self.ids.drain(..at - 1);
        self.tables.drain(..at - 1);
    }

    fn finish(
        &mut self,
        scan: &mut Scan,
        checkpoint: Option<&Checkpoint>,
        issue: Option<Issue>,
        progress: &mut impl FnMut(SongId, &Table, usize),
    ) -> Decision {
        let Some(end) = checkpoint else {
            return if issue == Some(Issue::Pointer) { Decision::Stop } else { Decision::Reset(Issue::Unclear) };
        };
        let decision = self.decide(&scan.seen, &end.rows, &end.song, end.last, issue);
        if matches!(decision, Decision::Confirm | Decision::Missed) {
            for (&id, reading) in self.ids.iter().zip(&self.tables).skip(1) {
                scan.record(id, reading.clone(), progress);
            }
        }
        decision
    }
}

struct Checkpoint {
    song: Song,
    rows: Vec<SongId>,
    last: bool,
}

fn checkpoint_ready(previous: &mut Option<(SongId, Table, bool)>, song: &Song, last: bool, wait_end: bool, elapsed: Duration) -> bool {
    // 720p에서 재킷이 다 보여도 선택 띠 끝 1px이 다음 줄 검사 위치에 걸림
    let sample = (song.selection.id, song.table, wait_end && last);
    previous.replace(sample) == Some(sample) && (!wait_end || last || elapsed >= WAIT_TABLE)
}

// 다른 줄이 한 번이라도 보였다면 늦게 움직였을 수 있어 추가 입력 금지
fn retry_up(retry: &mut Option<u32>, still: bool, elapsed: Duration) -> Option<u32> {
    if !still {
        *retry = None;
    }
    if elapsed >= WAIT_KEY { retry.take() } else { None }
}

fn resume_fast(why: Issue, recovered: bool, last: bool) -> bool {
    !last && (why == Issue::Unknown || !recovered && matches!(why, Issue::Gap | Issue::Empty | Issue::Review | Issue::Unclear | Issue::Same))
}

fn returned(v: RgbView<'_>, from: &Selection, now: &Selection, id: SongId, anchor: Option<&Table>) -> bool {
    (id == md::UNKNOWN || now.id == id) && md::movement(v, from, now, Direction::Up) == Some(1)
        && anchor.is_none_or(|table| md::read_table(v) == *table && visible(v, table))
}

impl Reader<'_> {
    /// 이어진 곡 `count`개의 끝에 맞춰 화면 줄들을 확인에 넘김, 구간 앞의 곡은 이미 확인됨
    fn show_rows(&mut self, count: usize, rows: &[SongId], v: RgbView<'_>) {
        for (back, (r, &id)) in md::tail_rows(v, None).into_iter().rev().zip(rows.iter().rev()).enumerate() {
            if back + 1 < count {
                self.prover.show((self.spot + (count - 1 - back) as i64, id), self.place, v.sub(r));
            }
        }
    }

    fn collect(&mut self, scan: &mut Scan, block: &mut Block, down: &Down) -> Result<Option<Issue>, Stop> {
        let hold = self.tuner.hold_ms();
        let gap = self.tuner.gap_ms();
        let period = hold + gap;
        for _ in 0..BLOCK {
            self.before_press()?;
            if self.pointer.retries > 0 {
                return Ok(Some(Issue::Pointer));
            }
            let start = down.press(hold)?;
            block.presses += 1;
            let mut freeze = Freeze::default();
            let mut recheck = false;
            let wait = capture_delay(hold, period, self.last_capture, start.elapsed());
            if !wait.is_zero() {
                std::thread::sleep(wait);
            }
            // 키 하나에 바뀐 표 하나만 받음, 표가 그대로인 채 다음 키를 보내면 누락을 구별할 수 없음
            for attempt in 0..3 {
                let (frame, _) = self.next_all(start, &mut freeze)?;
                if attempt == 0 {
                    let released = down.time()?;
                    self.next_press = Some(released + Duration::from_millis(gap.into()));
                }
                let v = md::area(&frame).unwrap();
                if self.pointer.retries > 0 {
                    return Ok(Some(Issue::Pointer));
                }
                let table = md::read_table(v);
                let rows = md::tail(v, self.refs, None);
                let rows = rows.as_deref().unwrap_or_default();
                let added = if recheck {
                    block.recheck(&scan.seen, table, rows)
                } else {
                    block.push(&scan.seen, Reading::capture(v, table), rows)
                };
                if added.is_ok() {
                    self.show_rows(block.ids.len(), rows, v);
                }
                let lag = match added {
                    Ok(lag) => lag,
                    Err(why) if why.retry_table(attempt) => continue,
                    // 겹쳐야 할 줄이 아직 안 보이면 같은 키로 한 장 더 확인
                    // 겹치는 곡이 있는데 순서가 다르거나 중복이면 그대로 중단
                    Err(Issue::Gap | Issue::Unclear) if attempt == 0 && !rows.contains(block.ids.last().unwrap()) => {
                        recheck = true;
                        continue;
                    }
                    Err(why) => return Ok(Some(why)),
                };
                let delayed = lag >= 4;
                let second = attempt > 0 && start.elapsed() >= Duration::from_millis(period.into());
                let frozen = !freeze.spent().is_zero();
                // 표가 늦어도 구간 내내 한 칸씩 움직였다면 늘렸던 누름은 줄여 봄
                block.clean &= !delayed && !frozen && (!second || hold > SAFE_MS);
                break;
            }
        }
        Ok(None)
    }

    fn checkpoint(&mut self, wait_end: bool) -> Result<Option<Checkpoint>, Stop> {
        // 표보다 늦게 뜨는 밝은 재킷까지 연속 두 장에서 확인
        let start = Instant::now();
        let mut freeze = Freeze::default();
        let mut previous = None;
        let mut empty_since = None;
        loop {
            let (frame, elapsed) = self.next_all(start, &mut freeze)?;
            let v = md::area(&frame).unwrap();
            let selected = self.selected(v, elapsed);
            if let Some(selection) = selected {
                let last = md::is_last_row(v, &selection);
                let song = Song::read(v, selection);
                let empty = empty_ready(&mut empty_since, v, song.selection.id, &song.table, elapsed);
                if checkpoint_ready(&mut previous, &song, last, wait_end, elapsed) && (song.table != EMPTY || empty) {
                    let rows = md::tail_slots(v, self.refs, Some(&song.selection));
                    // 맨 아래 줄은 막 올라온 장면이면 아래쪽이 흐려서 제 곡도 기준 재킷과 안 맞음
                    let mut clear = || self.prover.vouch(song.selection.id, self.place, v.sub(song.selection.jacket));
                    if elapsed >= WAIT_TABLE || (!rows.contains(&md::UNKNOWN) && clear()) {
                        self.settled = md::tail_rows(v, Some(&song.selection)).into_iter().map(|r| v.sub(r).to_rgb()).collect();
                        self.before_press()?;
                        if !self.pointer.discard {
                            return Ok(Some(Checkpoint { song, rows, last }));
                        }
                    }
                }
            } else {
                previous = None;
                empty_since = None;
            }
            if elapsed >= WAIT_KEY {
                return Ok(None);
            }
        }
    }

    pub(super) fn resume_block(&mut self, scan: &Scan, pending: Option<Block>) -> Result<Option<Song>, Stop> {
        let Some(mut block) = pending else { return Ok(None) };
        let Some(end) = self.checkpoint(false)? else { return Ok(None) };
        if !block.resume_path(scan, &end) {
            return Ok(None);
        }
        // 중단한 사이 해상도를 바꿨으면 남겨 둔 보조 숫자는 크기가 달라 비교가 안 됨, 돌아온 장면에서 다시 읽음
        let table = block.tables.swap_remove(0).table;
        Ok(self.rewind(end.song.selection, &block.ids, &table)?.map(|(selection, counts)| Song { selection, table, counts }))
    }

    /// 구간 첫 곡까지 한 칸씩 올라감, 첫 곡으로 돌아온 장면의 보조 숫자도 돌려줌
    fn rewind(&mut self, mut from: Selection, ids: &[SongId], anchor: &Table) -> Result<Option<(Selection, Vec<u8>)>, Stop> {
        let mut counts = Vec::new();
        'row: for &id in ids.iter().rev().skip(1) {
            self.pointer.retries = 0;
            let target = (id == ids[0]).then_some(anchor);
            let mut hold = self.step_hold();
            let mut retry = Some(hold.max(MAX_MS));
            'press: loop {
                let (start, sent) = self.move_key(NKey::Up, hold)?;
                let mut freeze = Freeze::default();
                loop {
                    let (frame, elapsed) = self.next_all(start, &mut freeze)?;
                    let v = md::area(&frame).unwrap();
                    // 닮은 곡끼리는 제목도 이웃할 때가 많음, 번호가 같으면 안 움직인 것으로 보임
                    let selected = self.selected(v, elapsed).map(|s| self.vouch(v, s));
                    if let Some(now) = selected {
                        if returned(v, &from, &now, id, target) {
                            if target.is_some() {
                                counts = md::counts(v);
                            }
                            if hold > self.step_hold() && self.pointer.retries == 0 {
                                self.missed_step();
                            }
                            from = now;
                            continue 'row;
                        }
                        let still = md::same_jacket(&from, &now);
                        if !sent && still {
                            continue 'press;
                        }
                        if let Some(longer) = retry_up(&mut retry, still, elapsed) {
                            hold = longer;
                            continue 'press;
                        }
                        if self.pointer.retries > 0 && !still && now.id != id {
                            return Err(Stop::Failed(MOUSE_SELECTION.into()));
                        }
                    }
                    if elapsed >= WAIT_KEY {
                        return if self.pointer.retries > 0 { Err(Stop::Failed(MOUSE_SELECTION.into())) } else { Ok(None) };
                    }
                }
            }
        }
        Ok(Some((from, counts)))
    }

    pub(super) fn fast(
        &mut self,
        current: Song,
        scan: &mut Scan,
        height: i32,
        filter: &mut impl FnMut(Position),
        progress: &mut impl FnMut(SongId, &Table, usize),
    ) -> Result<Song, Stop> {
        let game = self.screen.game;
        with_down(
            |hold, pressed| input::press_music_down(game, hold, pressed).map_err(|_| Abort::FocusLost),
            |down| self.blocks(down, current, scan, height, filter, progress),
        )
    }

    fn blocks(
        &mut self,
        down: &Down,
        mut current: Song,
        scan: &mut Scan,
        height: i32,
        filter: &mut impl FnMut(Position),
        progress: &mut impl FnMut(SongId, &Table, usize),
    ) -> Result<Song, Stop> {
        let mut recovered = false;
        loop {
            self.pointer.retries = 0;
            let mut block = Block::new(&current);
            let attempt = self.collect(scan, &mut block, down);
            let (issue, mut checkpoint) = match attempt.and_then(|issue| {
                self.checkpoint(issue == Some(Issue::Same)).map(|end| (issue, end))
            }) {
                Ok(pair) => pair,
                Err(stop) => {
                    // 미확정 표는 버리고 복귀에 필요한 첫 표와 재킷 순서만 보관
                    block.tables.truncate(1);
                    scan.unfinished = Some(block);
                    return Err(stop);
                }
            };
            let cause = if self.pointer.retries > 0 { Some(Issue::Pointer) } else { issue };
            if let Some(end) = &mut checkpoint {
                let (prover, place, base) = (&mut self.prover, self.place, self.spot);
                let hold: Vec<bool> = end.rows.iter().zip(&self.settled).map(|(&id, crop)| id == md::UNKNOWN || prover.vouch(id, place, crop.view())).collect();
                block.doubt(end, &hold, |i, id| prover.proven((base + i as i64, id)));
            }
            let decision = block.finish(scan, checkpoint.as_ref(), cause, progress);
            self.spot += BLOCK as i64;
            match decision {
                Decision::Confirm | Decision::Missed => {
                    let end = checkpoint.unwrap();
                    let missed = decision == Decision::Missed;
                    if end.last {
                        return Ok(end.song);
                    }
                    if !adjust(&mut self.tuner, missed, issue.is_none() && block.clean) {
                        return Ok(end.song);
                    }
                    current = end.song;
                }
                Decision::Stop => return Err(Stop::Failed(MOUSE_SELECTION.into())),
                Decision::Back(why) | Decision::Reset(why) => {
                    if matches!(decision, Decision::Back(_)) {
                        self.pointer.retries = 0;
                        let end = checkpoint.unwrap();
                        if why == Issue::Unknown {
                            block.keep_known(scan, &end, progress);
                            current.table = block.tables[0].table;
                            current.counts.clone_from(&block.tables[0].counts);
                        }
                        if let Some((selection, _)) = self.rewind(end.song.selection, &block.ids, &current.table)? {
                            current.selection = selection;
                            for &expected in &block.ids[1..] {
                                // 어두운 줄에서만 놓친 재킷은 밝은 선택 줄에서 다시 식별
                                let known = (expected != md::UNKNOWN).then_some(expected);
                                current = self.step(&current, known, scan, progress)?.ok_or_else(unreadable)?;
                            }
                            if !resume_fast(why, recovered, end.last) {
                                return Ok(current);
                            }
                            recovered |= why != Issue::Unknown;
                            if !self.to_scroll_row(&mut current, scan, height, progress)? {
                                return Ok(current);
                            }
                            continue;
                        }
                    }
                    // 목록이 어긋나면 같은 자리에서 천천히 내려도 복구되지 않음
                    scan.reset_filter = true;
                    let (frame, _) = self.next_frame(Instant::now(), &mut Freeze::default())?;
                    let mut first = self.first(frame, scan, filter, progress)?;
                    self.to_scroll_row(&mut first, scan, height, progress)?;
                    return Ok(first);
                }
            }
        }
    }
}
