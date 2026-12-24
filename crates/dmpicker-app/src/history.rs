//! 이 앱으로 등록해 갱신된 기록, 파일 하나에 한 줄씩 덧붙임
//! 통째로 다시 쓰면 쌓일수록 느려짐

use std::fs::OpenOptions;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::Path;
use std::sync::Mutex;

use dmpicker_engine::result::versus::Judge;
use dmpicker_search::{Diff, Mode};
use serde_json::{json, Value};

use crate::sys;
use crate::upload::{judge_code, Chart, Entry};
use crate::varchive::Record;

const FILE: &str = "varchive-history.jsonl";

/// 파일을 고치는 동안 잡음, 지우려고 다시 쓰는 사이에 덧붙인 줄은 사라짐
pub static LOCK: Mutex<()> = Mutex::new(());

/// 등록할 때만 알고 나중에 못 채우는 것
pub struct Origin {
    /// 기록을 읽은 화면
    pub source: &'static str,
    /// 친 때, 성과 등록 창에선 모름
    pub played: Option<u64>,
    /// 레이트로 줄이기 전 점수
    pub score: Option<u32>,
}

pub struct Saved {
    pub user: u64,
    pub at: u64,
    pub entry: Entry,
}

fn line(user: u64, at: u64, entry: &Entry, origin: &Origin) -> String {
    let Chart { song, mode, diff } = entry.chart;
    let mut v = json!({
        "v": 1, "user": user, "at": at, "source": origin.source,
        "song": song, "mode": mode.label(), "diff": diff.label(), "rate": entry.rate, "maxCombo": entry.max_combo,
        // 전 기록이 있는데 값을 모르면 `old` 없이 이것만 참
        "replaces": entry.replaces,
    });
    if let Some(code) = judge_code(entry.judge) {
        v["judge"] = code.into();
    }
    if let Some(played) = origin.played {
        v["played"] = played.into();
    }
    if let Some(score) = origin.score {
        v["score"] = score.into();
    }
    if let Some(old) = &entry.previous {
        v["old"] = json!({ "rate": old.rate(), "maxCombo": old.max_combo });
    }
    format!("{v}\n")
}

fn parse(raw: &[u8]) -> Option<Saved> {
    let v: Value = serde_json::from_slice(raw).ok()?;
    if v["v"].as_u64()? != 1 {
        return None;
    }
    let rate = |v: &Value| v["rate"].as_u64().and_then(|n| u16::try_from(n).ok()).filter(|n| *n <= 10_000);
    let chart = Chart {
        song: v["song"].as_u64()?.try_into().ok()?,
        mode: Mode::ALL.into_iter().find(|m| v["mode"] == m.label())?,
        diff: Diff::ALL.into_iter().find(|d| v["diff"] == d.label())?,
    };
    let judge = match &v["judge"] {
        Value::Null => Judge::Standard,
        code => [Judge::Hard, Judge::Max].into_iter().find(|&j| judge_code(j).is_some_and(|c| code == c))?,
    };
    let previous = match &v["old"] {
        Value::Null => None,
        old => Some(Record::from_rate(rate(old)?, old["maxCombo"].as_bool()?)),
    };
    let entry = Entry { chart, judge, rate: rate(&v)?, max_combo: v["maxCombo"].as_bool()?, previous, replaces: v["replaces"].as_bool()? };
    Some(Saved { user: v["user"].as_u64()?, at: v["at"].as_u64()?, entry })
}

/// 서버가 갱신했다고 답한 직후에 등록한 스레드가 부름, 창에 알리기 전에 앱이 꺼져도 남음
pub fn append(store: &Path, user: u64, at: u64, entry: &Entry, origin: &Origin) {
    if let Err(e) = write(&store.join(FILE), &line(user, at, entry, origin)) {
        eprintln!("등록 내역 저장 실패 {e}");
    }
}

fn write(path: &Path, line: &str) -> io::Result<()> {
    let mut file = OpenOptions::new().read(true).append(true).create(true).open(path)?;
    let mut last = *b"\n";
    if file.seek(SeekFrom::End(0))? > 0 {
        file.seek(SeekFrom::End(-1))?;
        file.read_exact(&mut last)?;
    }
    // 쓰다 꺼져서 끊긴 줄에 이어 붙이면 새 줄까지 못 읽음
    let gap = if last == *b"\n" { "" } else { "\n" };
    file.write_all(format!("{gap}{line}").as_bytes())?;
    file.sync_data()
}

/// `gone`인 기록만 빼고 다시 씀, 깨진 줄과 모르는 형식은 그대로 남김
pub fn remove(store: &Path, mut gone: impl FnMut(&Saved) -> bool) -> io::Result<()> {
    let _guard = LOCK.lock();
    let path = store.join(FILE);
    let raw = match std::fs::read(&path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        raw => raw?,
    };
    let kept: Vec<&[u8]> = raw.split_inclusive(|&b| b == b'\n').filter(|line| !parse(line).is_some_and(|s| gone(&s))).collect();
    let kept = kept.concat();
    if kept.len() == raw.len() { Ok(()) } else { sys::save_file(&path, &kept) }
}

/// 쌓이면 읽는 것보다 푸는 게 오래 걸려서 (`parse_all`) 둘로 나눔
pub fn read(store: &Path) -> Vec<u8> {
    std::fs::read(store.join(FILE)).unwrap_or_default()
}

/// 최근 것부터, 깨진 줄과 모르는 형식은 건너뜀
pub fn parse_all(raw: &[u8]) -> impl Iterator<Item = Saved> + '_ {
    raw.rsplit(|&b| b == b'\n').filter_map(parse)
}
