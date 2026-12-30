//! 앱을 켜 둔 동안 밴픽에 나온 곡과 끝까지 친 곡

use std::collections::VecDeque;

use dmpicker_engine::result::Pattern;

use crate::upload::Chart;
use crate::{auto_record, ban_pick, App};

pub const NAME: &str = "최근 플레이";

/// 며칠씩 켜 둬도 끝없이 쌓이지 않게만 둠, 하루 종일 쳐도 곡은 삼백 개쯤
const MATCHES: usize = 200;
const PLAYS: usize = 1000;

/// 한 곡이 이보다 길어서 그 안에 같은 곡이 또 뜨면 가렸다 다시 보인 완료창이나 밴픽
pub const SAME_SECS: u64 = 60;

/// 밴픽에 나온 곡과 내가 제외했는지, 못 읽은 곡은 None
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Lineup {
    pub songs: [Option<Pattern>; 5],
    pub bans: [bool; 5],
    /// 내가 고르는 밴픽, 아니면 구경한 판
    pub mine: bool,
}

impl Lineup {
    /// 같은 밴픽을 이어서 읽은 것, 겹쳐서 읽은 곡이 없으면 알 수 없어서 아닌 걸로 침
    pub fn follows(&self, last: &Self) -> bool {
        let mut both = self.songs.iter().zip(last.songs).filter_map(|(new, old)| new.zip(old)).peekable();
        both.peek().is_some() && both.all(|(new, old)| new == old)
    }
}

pub struct Match {
    pub lineup: Lineup,
    /// 밴픽을 처음 본 때 (`varchive::now`)
    pub at: u64,
    /// 마지막으로 본 때
    seen: u64,
}

pub struct Play {
    pub chart: Chart,
    pub at: u64,
}

/// 둘 다 최근 것부터
#[derive(Default)]
pub struct Played {
    pub matches: VecDeque<Match>,
    pub plays: VecDeque<Play>,
    /// 바뀔 때마다 늘어남
    pub serial: usize,
}

impl Played {
    /// `at`에 읽은 밴픽, `last`는 감시가 그 전에 밴픽을 마지막으로 본 때
    /// 감시는 바뀔 때만 알려서, 오래 안 바뀐 밴픽은 여기 남은 때만 보면 다른 판이 됨
    pub fn lineup(&mut self, lineup: Lineup, at: u64, last: u64) {
        let same = |m: &&mut Match| at.saturating_sub(m.seen.max(last)) < SAME_SECS && lineup.follows(&m.lineup);
        if let Some(m) = self.matches.front_mut().filter(same) {
            m.seen = at;
            // 감시를 새로 시작하면 제외한 곡은 X가 덮어서 다시 못 읽기도 하고, 커서가 가린 X나 노란 테두리는 아직 못 봤을 수 있음
            let lineup = Lineup {
                songs: std::array::from_fn(|i| lineup.songs[i].or(m.lineup.songs[i])),
                bans: std::array::from_fn(|i| lineup.bans[i] || m.lineup.bans[i]),
                mine: lineup.mine || m.lineup.mine,
            };
            if m.lineup != lineup {
                m.lineup = lineup;
                self.serial += 1;
            }
            return;
        }
        self.matches.push_front(Match { lineup, at, seen: at });
        self.matches.truncate(MATCHES);
        self.serial += 1;
    }

    /// 완료창이 뜸
    pub fn seen(&mut self, chart: Chart, at: u64) {
        if self.plays.front().is_none_or(|last| last.chart != chart || at.saturating_sub(last.at) >= SAME_SECS) {
            self.plays.push_front(Play { chart, at });
            self.plays.truncate(PLAYS);
            self.serial += 1;
        }
    }

    pub fn clear(&mut self) {
        *self = Self { serial: self.serial + 1, ..Self::default() };
    }
}

/// 토글을 켜고 끈 뒤 부름
pub fn switched(a: &mut App) {
    if !a.popup.played {
        a.played.clear();
        a.client.forget_played();
    }
    auto_record::sync(a);
    ban_pick::sync(a);
}
