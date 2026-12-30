//! 끝까지 친 판마다 읽은 점수, 기록을 못 넘은 판도 남음
//! 등록 내역 (`history`)처럼 파일 하나에 한 줄씩 덧붙임

use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;

use dmpicker_engine::result::versus::Judge;
use serde_json::{json, Value};

use crate::played::SAME_SECS;
use crate::upload::{judge_code, Chart};
use crate::{history, sys};

const FILE: &str = "play-scores.jsonl";

/// 켤 때 파일 끝에서 읽는 바이트, 하루 수백 판씩 쳐도 통계에 보이는 날은 다 들어감
const TAIL: u64 = 1 << 20;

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

pub fn append(store: &Path, line: &str) {
    if let Err(e) = history::append_line(&store.join(FILE), line) {
        eprintln!("친 점수 저장 실패 {e}");
    }
}

pub fn read(store: &Path) -> Vec<u8> {
    let tail = || -> io::Result<Vec<u8>> {
        let mut file = File::open(store.join(FILE))?;
        file.seek(SeekFrom::Start(file.metadata()?.len().saturating_sub(TAIL)))?;
        let mut raw = Vec::new();
        file.read_to_end(&mut raw)?;
        Ok(raw)
    };
    tail().unwrap_or_default()
}

/// `first`일부터 친 판, 최근 것부터, 잘리거나 깨진 줄은 건너뜀
pub fn since(raw: &[u8], first: i32) -> impl Iterator<Item = Score> + '_ {
    raw.rsplit(|&b| b == b'\n').filter_map(Score::parse).take_while(move |s| s.day >= first)
}
