//! 끝까지 친 판마다 읽은 점수, 기록을 못 넘은 판도 남음
//! 등록 내역 (`history`)처럼 파일 하나에 한 줄씩 덧붙이고, 통계에 안 보이게 된 날은 버림

use std::io;
use std::path::Path;
use std::sync::Mutex;

use dmpicker_engine::result::versus::Judge;
use serde_json::{json, Value};

use crate::played::SAME_SECS;
use crate::upload::{judge_code, Chart};
use crate::{history, stats, sys, varchive};

const FILE: &str = "play-scores.jsonl";

/// 다시 쓰는 사이에 덧붙은 판이 사라지지 않게 함
static LOCK: Mutex<()> = Mutex::new(());

pub struct Score {
    pub user: u64,
    pub at: u64,
    /// 친 날 (`day`)
    pub day: i32,
    pub chart: Chart,
    pub judge: Judge,
    /// 0.01% 단위
    pub rate: u16,
    pub max_combo: bool,
}

impl Score {
    /// 가렸다 다시 보인 화면에서 또 읽은 그 판
    pub fn same(&self, chart: Chart, at: u64) -> bool {
        self.chart == chart && at.abs_diff(self.at) < SAME_SECS
    }

    /// 파일에 남길 한 줄, `kind`는 친 곳, 레이트만 읽었으면 `score`가 없음
    pub fn line(&self, kind: &str, score: Option<u32>) -> String {
        let Chart { song, mode, diff } = self.chart;
        let mut v = json!({
            "v": 1, "user": self.user, "at": self.at, "kind": kind,
            "song": song, "mode": mode.label(), "diff": diff.label(), "rate": self.rate, "maxCombo": self.max_combo,
        });
        if let Some(code) = judge_code(self.judge) {
            v["judge"] = code.into();
        }
        if let Some(score) = score {
            v["score"] = score.into();
        }
        format!("{v}\n")
    }

    fn parse(raw: &[u8]) -> Option<Self> {
        let v: Value = serde_json::from_slice(raw).ok()?;
        if v["v"].as_u64()? != 1 {
            return None;
        }
        let at = v["at"].as_u64()?;
        Some(Self {
            user: v["user"].as_u64()?,
            at,
            day: sys::local_day(at)?,
            chart: history::chart(&v)?,
            judge: history::judge(&v)?,
            rate: history::rate(&v)?,
            max_combo: v["maxCombo"].as_bool()?,
        })
    }
}

/// 통계에 보이는 첫날
pub fn first_day() -> i32 {
    sys::local_day(varchive::now()).unwrap_or_default() + 1 - stats::DAYS as i32
}

/// 지난 판은 새 판을 남길 때만 버림, 켤 때 버리면 PC 시계가 잠깐 틀린 날 켜기만 해도 다 지워짐
pub fn append(store: &Path, line: &str) {
    let _guard = LOCK.lock();
    let path = store.join(FILE);
    if let Err(e) = history::append_line(&path, line).and_then(|()| drop_old(&path, first_day())) {
        eprintln!("친 점수 저장 실패 {e}");
    }
}

/// `first`일보다 먼저 친 판을 뺌, 깨진 줄과 모르는 형식은 그대로 남김
fn drop_old(path: &Path, first: i32) -> io::Result<()> {
    let raw = std::fs::read(path)?;
    let kept: Vec<&[u8]> = raw.split_inclusive(|&b| b == b'\n').filter(|line| Score::parse(line).is_none_or(|s| s.day >= first)).collect();
    let kept = kept.concat();
    if kept.len() == raw.len() { Ok(()) } else { sys::save_file(path, &kept) }
}

pub fn read(store: &Path) -> Vec<u8> {
    std::fs::read(store.join(FILE)).unwrap_or_default()
}

/// `first`일부터 친 판, 최근 것부터, 잘리거나 깨진 줄은 건너뜀
/// PC 시계가 틀렸던 날의 줄이 사이에 낄 수 있어서 끝까지 봄
pub fn since(raw: &[u8], first: i32) -> impl Iterator<Item = Score> + '_ {
    raw.rsplit(|&b| b == b'\n').filter_map(Score::parse).filter(move |s| s.day >= first)
}
