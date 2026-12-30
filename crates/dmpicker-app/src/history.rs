//! 이 앱으로 등록해 갱신된 기록, 파일 하나에 한 줄씩 덧붙임
//! 통째로 다시 쓰면 쌓일수록 느려짐

use std::collections::BTreeMap;
use std::fs::OpenOptions;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::Path;
use std::sync::Mutex;

use dmpicker_engine::result::versus::Judge;
use dmpicker_search::{Diff, Mode};
use serde_json::{json, Value};

use crate::sys;
use crate::upload::{judge_code, Chart, Entry};
use crate::varchive::feat::Feats;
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
    pub played: Option<u64>,
    pub entry: Entry,
    pub feats: Feats,
}

/// 이룬 것은 등록한 뒤에 알아서 따로 한 줄, 어느 기록의 것인지 가리는 값
/// 밀린 기록까지 보내면 같은 채보가 1초 안에 두 번 올라가기도 해서 레이트와 맥스 콤보도 봄
pub type Key = (u64, u64, Chart, u16, bool);

impl Saved {
    /// 하드와 맥스는 이룬 것을 안 세서 없음
    fn key(&self) -> Option<Key> {
        (self.entry.judge == Judge::Standard).then_some((self.user, self.at, self.entry.chart, self.entry.rate, self.entry.max_combo))
    }
}

enum Line {
    Record(Saved),
    Feats(Key, Feats),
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

/// 이룬 것을 모르는 판은 `rate`가 없는 줄을 건너뛰어서 그 기록의 레이트는 `of`에 둠
fn feats_line((user, at, chart, rate, max_combo): Key, feats: &Feats) -> String {
    let Chart { song, mode, diff } = chart;
    let v = json!({ "v": 1, "user": user, "at": at, "song": song, "mode": mode.label(), "diff": diff.label(), "feats": feats.json(), "of": [rate, max_combo] });
    format!("{v}\n")
}

pub fn chart(v: &Value) -> Option<Chart> {
    Some(Chart {
        song: v["song"].as_u64()?.try_into().ok()?,
        mode: Mode::ALL.into_iter().find(|m| v["mode"] == m.label())?,
        diff: Diff::ALL.into_iter().find(|d| v["diff"] == d.label())?,
    })
}

pub fn judge(v: &Value) -> Option<Judge> {
    match &v["judge"] {
        Value::Null => Some(Judge::Standard),
        code => [Judge::Hard, Judge::Max].into_iter().find(|&j| judge_code(j).is_some_and(|c| code == c)),
    }
}

pub fn rate(v: &Value) -> Option<u16> {
    v["rate"].as_u64().and_then(|n| u16::try_from(n).ok()).filter(|n| *n <= 10_000)
}

fn parse(raw: &[u8]) -> Option<Line> {
    let v: Value = serde_json::from_slice(raw).ok()?;
    if v["v"].as_u64()? != 1 {
        return None;
    }
    let chart = chart(&v)?;
    let (user, at) = (v["user"].as_u64()?, v["at"].as_u64()?);
    if let Some(feats) = v.get("feats") {
        let key = (user, at, chart, v["of"][0].as_u64()?.try_into().ok()?, v["of"][1].as_bool()?);
        return Some(Line::Feats(key, Feats::parse(feats)?));
    }
    let previous = match &v["old"] {
        Value::Null => None,
        old => Some(Record::from_rate(rate(old)?, old["maxCombo"].as_bool()?)),
    };
    let entry = Entry { chart, judge: judge(&v)?, rate: rate(&v)?, max_combo: v["maxCombo"].as_bool()?, previous, replaces: v["replaces"].as_bool()? };
    Some(Line::Record(Saved { user, at, played: v["played"].as_u64(), entry, feats: Feats::default() }))
}

/// 서버가 갱신했다고 답한 직후에 등록한 스레드가 부름, 창에 알리기 전에 앱이 꺼져도 남음
pub fn append(store: &Path, user: u64, at: u64, entry: &Entry, origin: &Origin) {
    if let Err(e) = append_line(&store.join(FILE), &line(user, at, entry, origin)) {
        eprintln!("등록 내역 저장 실패 {e}");
    }
}

/// 등록으로 이룬 것을 그 기록 뒤에 덧붙임, 그사이 지운 기록이면 안 남김
pub fn achieve(store: &Path, feats: &[(Key, Feats)]) {
    let _guard = LOCK.lock();
    let raw = read(store);
    // 방금 등록한 기록이라 끝 쪽에 있음, 다 찾으면 앞은 안 풂
    let (mut left, mut lines): (Vec<_>, _) = (feats.iter().collect(), String::new());
    let mut saved = parse_all(&raw);
    while !left.is_empty() {
        let Some(key) = saved.next().map(|s| s.key()) else { break };
        if let Some(i) = left.iter().position(|(k, _)| Some(*k) == key) {
            let (key, feats) = left.swap_remove(i);
            lines += &feats_line(*key, feats);
        }
    }
    if lines.is_empty() {
        return;
    }
    if let Err(e) = append_line(&store.join(FILE), &lines) {
        eprintln!("달성 내역 저장 실패 {e}");
    }
}

pub fn append_line(path: &Path, line: &str) -> io::Result<()> {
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

/// 최근 것부터 봐서 `gone`인 기록 `count`개만 빼고 다시 씀, 깨진 줄과 모르는 형식은 그대로 남김
/// 대개 오늘 것을 지워서 다 찾으면 앞은 안 풂
pub fn remove(store: &Path, mut count: usize, mut gone: impl FnMut(&Saved) -> bool) -> io::Result<()> {
    let _guard = LOCK.lock();
    let path = store.join(FILE);
    let raw = match std::fs::read(&path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        raw => raw?,
    };
    let mut lines: Vec<&[u8]> = raw.split_inclusive(|&b| b == b'\n').collect();
    // 이룬 것은 그 기록보다 뒤에 적혀서 먼저 나옴
    let mut feats = BTreeMap::new();
    for i in (0..lines.len()).rev() {
        if count == 0 {
            break;
        }
        match parse(lines[i]) {
            Some(Line::Record(saved)) => {
                let feats = saved.key().and_then(|key| feats.remove(&key));
                if gone(&saved) {
                    count -= 1;
                    for i in feats.into_iter().chain([i]) {
                        lines[i] = b"";
                    }
                }
            }
            Some(Line::Feats(key, _)) => {
                feats.insert(key, i);
            }
            None => {}
        }
    }
    let kept = lines.concat();
    if kept.len() == raw.len() { Ok(()) } else { sys::save_file(&path, &kept) }
}

/// 쌓이면 읽는 것보다 푸는 게 오래 걸려서 (`parse_all`) 둘로 나눔
pub fn read(store: &Path) -> Vec<u8> {
    std::fs::read(store.join(FILE)).unwrap_or_default()
}

/// 최근 것부터, 깨진 줄과 모르는 형식은 건너뜀
pub fn parse_all(raw: &[u8]) -> impl Iterator<Item = Saved> + '_ {
    // 이룬 것은 그 기록보다 뒤에 적혀서 거꾸로 읽으면 먼저 나옴
    let mut feats = BTreeMap::new();
    raw.rsplit(|&b| b == b'\n').filter_map(move |line| match parse(line)? {
        Line::Record(saved) => Some(Saved { feats: saved.key().and_then(|key| feats.remove(&key)).unwrap_or_default(), ..saved }),
        Line::Feats(key, found) => {
            feats.insert(key, found);
            None
        }
    })
}
