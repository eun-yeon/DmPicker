//! 스캔에서 확인된 기록 중 사본보다 나은 칸만 등록

use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

use dmpicker_engine::music_data::{Cell, Table};
use dmpicker_engine::result::versus::Judge;
use dmpicker_engine::SongId;
use dmpicker_search::{Diff, Mode, Song};
use serde_json::{json, Value};

use super::feat::{self, Before, Boards};
use super::{button, Badge, Cache, Record, SongRecords};
use crate::http::{FailureKind, RecordClient};

/// 이전 레이트와 새 레이트 사이, 새 값 강조와 배지 자리도 이 글로 앞뒤를 가름
pub(crate) const RATE_ARROW: &str = " → ";

pub struct Account {
    pub user_no: u64,
    token: String,
}

pub fn read_account(path: &Path) -> Result<Account, &'static str> {
    let text = std::fs::read_to_string(path).map_err(|_| "계정 파일을 읽지 못했어요")?;
    parse_account(&text).ok_or("계정 파일의 회원번호와 토큰을 확인해 주세요")
}

fn parse_account(text: &str) -> Option<Account> {
    let mut fields = text.lines().next()?.split_whitespace();
    let user_no = fields.next()?.parse::<u64>().ok().filter(|n| *n != 0)?;
    let token = fields.next()?;
    let uuid = token.len() == 36
        && token.bytes().enumerate().all(|(i, c)| match i {
            8 | 13 | 18 | 23 => c == b'-',
            _ => c.is_ascii_hexdigit(),
        });
    (uuid && fields.next().is_none()).then(|| Account { user_no, token: token.to_owned() })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Chart {
    pub song: SongId,
    pub mode: Mode,
    pub diff: Diff,
}

#[derive(Clone, PartialEq)]
pub struct Entry {
    pub chart: Chart,
    pub judge: Judge,
    /// 0.01% 단위, 원점수 끝 두 자리는 버림
    pub rate: u16,
    pub max_combo: bool,
    pub previous: Option<Record>,
    /// 전 기록이 있음, 값을 모르면 `previous`는 비어 있음
    pub replaces: bool,
}

impl Entry {
    pub(crate) fn better(chart: Chart, judge: Judge, score: u32, max_combo: bool, previous: Option<&Record>) -> Option<Self> {
        let rate = (score / 100) as u16;
        let max_combo = max_combo || score == 1_000_000;
        let entry = Self { chart, judge, rate, max_combo, previous: previous.cloned(), replaces: previous.is_some() };
        // 게임은 0.00%를 저장하지 않음
        (rate > 0 && previous.is_none_or(|old| entry.improves(old))).then_some(entry)
    }

    /// 서버는 레이트와 MAX COMBO를 따로 견줘서, 레이트가 낮아도 새 MAX COMBO는 붙음
    pub(crate) fn improves(&self, old: &Record) -> bool {
        self.rate > old.rate() || self.max_combo && !old.max_combo
    }

    /// 등록한 뒤 서버에 남는 기록
    pub(crate) fn merged(&self) -> Record {
        let old = self.previous.as_ref();
        Record::from_rate(old.map_or(0, Record::rate).max(self.rate), self.max_combo || old.is_some_and(|r| r.max_combo))
    }

    /// 이전 기록에서 바뀐 레이트, 첫 기록은 0에서 시작하고 전 값을 모르면 새 레이트만
    pub(crate) fn change_text(&self) -> String {
        let new = self.merged().rate_text();
        match &self.previous {
            Some(old) => format!("{}{RATE_ARROW}{new}", old.rate_text()),
            None if self.replaces => new,
            None => format!("0.00%{RATE_ARROW}{new}"),
        }
    }

    /// 전 기록보다 오른 레이트, 전 값을 모르면 0
    pub(crate) fn risen(&self) -> u16 {
        self.previous.as_ref().map_or(0, |old| self.rate.saturating_sub(old.rate()))
    }

    /// 레이트는 그대로고 MAX COMBO만 새로 붙음
    pub(crate) fn only_combo(&self) -> bool {
        self.previous.as_ref().is_some_and(|old| old.rate() >= self.rate)
    }

    /// 알림 아랫줄, 레이트가 그대로면 같은 숫자 둘 대신 까닭을 말함
    pub(crate) fn notice_text(&self) -> String {
        match &self.previous {
            Some(old) if old.rate() == self.rate => "기록이 같아서 맥콤만 등록됐어요".into(),
            Some(old) if old.rate() > self.rate => "기존 기록보다 낮아 맥콤만 등록됐어요".into(),
            _ => self.change_text(),
        }
    }

    /// 알림 제목과 목록 오른쪽 글
    pub(crate) fn news(&self) -> &'static str {
        match &self.previous {
            Some(_) if self.only_combo() => "신규 맥콤",
            None if !self.replaces => "신규 기록",
            _ => "기록 갱신",
        }
    }

    /// 이전 레이트와 새 레이트에 붙는 배지
    /// 서버에 남는 기록 그대로라, 이번 판이 아니어도 전에 한 MAX COMBO는 새 레이트에도 남음
    pub(crate) fn marks(&self) -> [Option<Badge>; 2] {
        [self.previous.as_ref().and_then(Record::badge), self.merged().badge()]
    }

    pub(crate) fn apply(&self, cache: &mut Cache) {
        let Chart { song, mode, diff } = self.chart;
        let Some(snapshot) = &mut cache.modes[mode.index()] else { return };
        // 사본이 모르던 기록은 등록 직전에 받아서 `previous`에 있음
        let mut new = self.merged();
        // 응답을 기다리는 동안 더 좋은 기록을 받았을 수 있음
        if let Some(old) = snapshot.records.get(&(song, diff)) {
            new = Record { score: new.score.max(old.score), max_combo: new.max_combo || old.max_combo };
        }
        snapshot.records.insert((song, diff), new);
    }
}

pub(crate) fn improvement(cache: &Cache, chart: Chart, score: u32, max_combo: bool) -> Option<Entry> {
    let previous = cache.record(chart.song, chart.mode, chart.diff);
    Entry::better(chart, Judge::Standard, score, max_combo, previous)
}

pub(crate) fn judge_code(judge: Judge) -> Option<&'static str> {
    match judge {
        Judge::Standard => None,
        Judge::Hard => Some("HD"),
        Judge::Max => Some("MX"),
    }
}

pub struct Plan {
    user_no: u64,
    pub(crate) entries: Vec<Entry>,
    pub review: Vec<Chart>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Problem {
    MissingMode(Mode),
    Refresh,
    AccountMismatch,
    /// 계정 파일을 못 읽음
    Account(&'static str),
    MissingSong(SongId),
    Network(FailureKind),
    Response(u16),
    Cancelled,
}

pub(super) fn owner(cache: &Cache) -> Result<u64, Problem> {
    for mode in Mode::ALL {
        if !cache.known(mode) {
            return Err(Problem::MissingMode(mode));
        }
    }
    cache.verified_member().ok_or(Problem::Refresh)
}

pub(crate) fn compare_tables<'a>(scan: impl IntoIterator<Item = (&'a SongId, &'a Table)>, cache: &Cache) -> Result<Plan, Problem> {
    let mut plan = Plan { user_no: owner(cache)?, entries: Vec::new(), review: Vec::new() };
    for (&song, table) in scan {
        for mode in Mode::ALL {
            for diff in Diff::ALL {
                let chart = Chart { song, mode, diff };
                match table[mode.index()][diff.index()] {
                    Cell::Empty => {}
                    Cell::Review { .. } => plan.review.push(chart),
                    Cell::Verified { score, max_combo } => {
                        plan.entries.extend(improvement(cache, chart, score, max_combo));
                    }
                }
            }
        }
    }
    Ok(plan)
}

impl Plan {
    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    pub fn retain(&mut self, mut selected: impl FnMut(Chart) -> bool) {
        self.entries.retain(|entry| selected(entry.chart));
    }

    pub fn check_account(&self, account: &Account, cache: &Cache) -> Result<(), Problem> {
        if !cache.refreshed() {
            return Err(Problem::Refresh);
        }
        if !cache.matches_account(Some(account.user_no)) || account.user_no != self.user_no {
            return Err(Problem::AccountMismatch);
        }
        Ok(())
    }
}

// 미보유 곡이나 검색에서 숨긴 곡과도 제목이 겹칠 수 있음
fn titles(songs: &[Song]) -> HashMap<SongId, (&str, Option<&str>)> {
    let mut counts = HashMap::new();
    for song in songs {
        *counts.entry(song.name.to_lowercase()).or_insert(0) += 1;
    }
    songs
        .iter()
        .map(|song| {
            let composer = (counts[&song.name.to_lowercase()] > 1).then_some(song.composer.as_str());
            (song.id, (song.name.as_str(), composer))
        })
        .collect()
}

fn request_body(entry: &Entry, names: &HashMap<SongId, (&str, Option<&str>)>) -> Result<String, Problem> {
    let id = entry.chart.song;
    let &(name, composer) = names.get(&id).ok_or(Problem::MissingSong(id))?;
    let pattern = match entry.chart.diff {
        Diff::NM => "NORMAL",
        Diff::HD => "HARD",
        Diff::MX => "MAXIMUM",
        Diff::SC => "SC",
    };
    let composer = composer.map(|s| format!(r#","composer":{}"#, json!(s))).unwrap_or_default();
    let judge = judge_code(entry.judge).map(|s| format!(r#","judge":"{s}""#)).unwrap_or_default();
    // 문자열은 JSON으로 이스케이프하고 점수는 90.00처럼 끝자리 0까지 숫자로 보냄
    Ok(format!(
        r#"{{"name":{}{composer},"button":{},"pattern":"{pattern}","score":{}.{:02},"maxCombo":{}{judge}}}"#,
        json!(name),
        button(entry.chart.mode),
        entry.rate / 100,
        entry.rate % 100,
        u8::from(entry.max_combo)
    ))
}

pub(crate) enum Outcome {
    Success(bool),
    Skip(u16),
}

fn response(status: u16, body: &[u8]) -> Result<Outcome, Problem> {
    let error = || Problem::Response(status);
    let v: Value = serde_json::from_slice(body).map_err(|_| error())?;
    match status {
        200 if v["success"] == true => v["update"].as_bool().map(Outcome::Success).ok_or_else(error),
        404 => match v["errorCode"].as_u64() {
            Some(code @ (201 | 202 | 211)) => Ok(Outcome::Skip(code as u16)),
            _ => Err(error()),
        },
        _ => Err(error()),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Progress {
    pub chart: Chart,
    /// 404로 건너뛴 칸만 오류 번호가 있고 갱신하지 않은 성공도 등록으로 침
    pub skipped: Option<u16>,
    pub next: Option<Chart>,
}

#[derive(Default)]
pub struct Report {
    pub updated: usize,
    pub unchanged: usize,
    pub stopped: Option<Problem>,
    pub save_error: Option<&'static str>,
}

impl Report {
    pub fn accepted(&self) -> bool {
        self.updated + self.unchanged > 0
    }

    pub fn needs_refresh(&self) -> bool {
        self.unchanged > 0
    }
}

fn client(account: &Account) -> Result<RecordClient, Problem> {
    let url = format!("{}/client/open/{}/score", crate::varchive::SITE, account.user_no);
    RecordClient::new(&url).map_err(|e| Problem::Network(e.kind))
}

fn submit(post: &RecordClient, account: &Account, body: String) -> Result<Outcome, Problem> {
    let (status, reply) = post.send(&account.token, body).map_err(|e| Problem::Network(e.kind))?;
    response(status, &reply)
}

pub(crate) fn single_body(entry: &Entry, songs: &[Song]) -> Result<String, Problem> {
    request_body(entry, &titles(songs))
}

/// 새로 받은 그 곡 기록과 등록 답과 등록 직전 기록, 보낼 만큼 좋지 않아서 안 보냈으면 답이 없음
pub(crate) type Sent = (Option<SongRecords>, Option<Result<Outcome, Problem>>, Before);

/// `better`는 사본보다 좋은지, 그 곡을 새로 못 받았을 때만 씀
pub(crate) fn upload_one(account: &Account, token: &str, entry: &mut Entry, better: bool, body: String) -> Sent {
    match client(account) {
        Ok(client) => check_and_send(entry, account.user_no, better, |url| client.get(url, token).ok(), || submit(&client, account, body)),
        Err(problem) => (None, better.then_some(Err(problem)), None),
    }
}

/// 사본은 다른 곳에서 올리거나 지운 기록을 몰라서 그 곡만 새로 받아 견줌
/// 하드와 맥스는 조회 API가 안 줘서 사본 대신 기억해 둔 값과 견준 `better`대로 보냄
fn check_and_send(
    entry: &mut Entry,
    user: u64,
    better: bool,
    get: impl FnOnce(&str) -> Option<Vec<u8>>,
    post: impl FnOnce() -> Result<Outcome, Problem>,
) -> Sent {
    let Chart { song, mode, diff } = entry.chart;
    let raw = (entry.judge == Judge::Standard).then(|| get(&format!("{}?title={song}", super::url(mode)))).flatten();
    let before = raw.as_ref().and_then(|raw| feat::before(raw, entry.chart, user));
    let latest = raw
        .and_then(|raw| super::parse_response(&raw, mode, 0))
        .filter(|(member, _)| member.no == user)
        .map(|(_, records)| records.song(song));
    let better = match &latest {
        Some(records) => {
            let previous = records[diff.index()].as_ref();
            let fresh = Entry::better(entry.chart, entry.judge, u32::from(entry.rate) * 100, entry.max_combo, previous);
            fresh.map(|fresh| *entry = fresh).is_some()
        }
        None => better,
    };
    (latest, better.then(post), before)
}

/// `updated`는 서버가 갱신했다고 답한 칸마다 바로 부름, 등록 직전 기록은 보내기 전에 버튼마다 한 번만 받음
#[allow(clippy::too_many_arguments)]
pub fn upload(
    plan: &Plan,
    account: &Account,
    songs: &[Song],
    cache: &mut Cache,
    path: &Path,
    mut updated: impl FnMut(&Entry, Before),
    progress: impl FnMut(usize, usize, Progress),
    cancel: &AtomicBool,
) -> Result<Report, Problem> {
    plan.check_account(account, cache)?;
    if plan.entries.is_empty() {
        return Ok(Report::default());
    }
    let names = titles(songs);
    let post = client(account)?;
    let token = cache.token.clone();
    // 못 받아도 이룬 것만 안 나옴, 등록은 오래 안 기다림
    let get = |url: &str| crate::http::varchive(url, &token, 5, cancel).ok();
    let boards = Boards::fetch(account.user_no, |mode| plan.entries.iter().any(|e| e.chart.mode == mode), get);
    let mut report = send(
        plan,
        cache,
        |entry| {
            let reply = submit(&post, account, request_body(entry, &names)?)?;
            if matches!(reply, Outcome::Success(true)) {
                updated(entry, boards.before(entry.chart));
            }
            Ok(reply)
        },
        progress,
        cancel,
    );
    // 중단해도 앞서 성공한 칸은 다음 대조에서 빠져야 함
    if report.accepted() {
        report.save_error = cache.save(path).err();
    }
    Ok(report)
}

fn send(
    plan: &Plan,
    cache: &mut Cache,
    mut post: impl FnMut(&Entry) -> Result<Outcome, Problem>,
    mut progress: impl FnMut(usize, usize, Progress),
    cancel: &AtomicBool,
) -> Report {
    let mut report = Report::default();
    for (i, entry) in plan.entries.iter().enumerate() {
        if cancel.load(Ordering::Acquire) {
            report.stopped = Some(Problem::Cancelled);
            break;
        }
        let skipped = match post(entry) {
            Ok(Outcome::Success(updated)) => {
                if updated {
                    report.updated += 1;
                } else {
                    // 서버에 더 좋은 값이 있을 수 있어 새로 받기 전까지 보낸 값만 반영
                    report.unchanged += 1;
                }
                entry.apply(cache);
                None
            }
            Ok(Outcome::Skip(code)) => Some(code),
            Err(reason) => {
                report.stopped = Some(reason);
                break;
            }
        };
        let next = plan.entries.get(i + 1).map(|e| e.chart);
        progress(i + 1, plan.entries.len(), Progress { chart: entry.chart, skipped, next });
    }
    report
}
