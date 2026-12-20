//! 스캔에서 확인된 기록 중 사본보다 나은 칸만 등록

use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

use dmpicker_engine::music_data::{Cell, Table};
use dmpicker_engine::SongId;
use dmpicker_search::{Diff, Mode, Song};
use serde_json::{json, Value};

use super::{button, Cache, Record};
use crate::http::{FailureKind, JsonPost};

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
    /// 0.01% 단위, 원점수 끝 두 자리는 버림
    pub rate: u16,
    pub max_combo: bool,
    pub previous: Option<Record>,
    /// V-Archive에 없던 칸, 조회 토큰으로 받은 기록과 견준 게 아니면 알 수 없어서 거짓
    pub first: bool,
}

impl Entry {
    pub(crate) fn record(&self) -> Record {
        Record { score: self.rate as f64 / 100.0, max_combo: self.max_combo }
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
    cache.user_no().ok_or(Problem::Refresh)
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
                        let rate = (score / 100) as u16;
                        let max_combo = max_combo || score == 1_000_000;
                        let previous = cache.record(song, mode, diff);
                        // 레이트가 낮으면 MAX COMBO가 새로 생겨도 갱신 안 됨
                        if previous.is_none_or(|r| (rate, max_combo) > (r.rate(), r.max_combo)) {
                            plan.entries.push(Entry { chart, rate, max_combo, previous: previous.cloned(), first: previous.is_none() && cache.connected() });
                        }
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
        if owner(cache)? != self.user_no || account.user_no != self.user_no {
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

fn request_body(entry: &Entry, (name, composer): (&str, Option<&str>)) -> String {
    let pattern = match entry.chart.diff {
        Diff::NM => "NORMAL",
        Diff::HD => "HARD",
        Diff::MX => "MAXIMUM",
        Diff::SC => "SC",
    };
    let composer = composer.map(|s| format!(r#","composer":{}"#, json!(s))).unwrap_or_default();
    // 문자열은 JSON으로 이스케이프하고 점수는 90.00처럼 끝자리 0까지 숫자로 보냄
    format!(
        r#"{{"name":{}{composer},"button":{},"pattern":"{pattern}","score":{}.{:02},"maxCombo":{}}}"#,
        json!(name),
        button(entry.chart.mode),
        entry.rate / 100,
        entry.rate % 100,
        u8::from(entry.max_combo)
    )
}

enum Outcome {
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
    pub skipped: Vec<(Chart, u16)>,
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

pub fn upload(
    plan: &Plan,
    account: &Account,
    songs: &[Song],
    cache: &mut Cache,
    path: &Path,
    progress: impl FnMut(usize, usize, Progress),
    cancel: &AtomicBool,
) -> Result<Report, Problem> {
    plan.check_account(account, cache)?;
    if plan.entries.is_empty() {
        return Ok(Report::default());
    }
    let names = titles(songs);
    let url = format!("https://v-archive.net/client/open/{}/score", account.user_no);
    let post = JsonPost::new(&url).map_err(|e| Problem::Network(e.kind))?;
    let mut report = send(
        plan,
        cache,
        |entry| {
            let id = entry.chart.song;
            let title = names.get(&id).ok_or(Problem::MissingSong(id))?;
            let body = request_body(entry, *title);
            let (status, reply) = post.send(&account.token, body).map_err(|e| Problem::Network(e.kind))?;
            response(status, &reply)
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
                let Chart { song, mode, diff } = entry.chart;
                let snapshot = cache.modes[mode.index()].as_mut().unwrap();
                // 서버는 레이트가 올라도 예전 MAX COMBO를 지우지 않음
                let kept = snapshot.records.get(&(song, diff)).is_some_and(|r| r.max_combo);
                snapshot.records.insert((song, diff), Record { max_combo: entry.max_combo || kept, ..entry.record() });
                None
            }
            Ok(Outcome::Skip(code)) => {
                report.skipped.push((entry.chart, code));
                Some(code)
            }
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
