//! 등록으로 새로 이룬 것: 층 달성, TOP 50 순위, 티어 승급
//! 사본은 사이트에서 고치거나 지운 기록을 몰라서 등록 직전과 직후에 받은 서버 기록만 씀

use std::collections::BTreeMap;

use dmpicker_engine::SongId;
use dmpicker_search::{Diff, Mode, Song};
use serde_json::{json, Value};

use super::upload::Chart;
use super::{button, SITE};

const TOP: usize = 50;
const FULL: u16 = 10_000;

/// 환산 점수 높은 것부터, 응답엔 지금 티어만 있어서 등록 전 이름은 여기서 찾음
const TIERS: [(&str, u32); 33] = [
    ("Grand Master", 9950),
    ("Master I", 9900), ("Master II", 9800), ("Master III", 9700),
    ("Diamond I", 9600), ("Diamond II", 9400), ("Diamond III", 9200), ("Diamond IV", 9000),
    ("Platinum I", 8800), ("Platinum II", 8600), ("Platinum III", 8400), ("Platinum IV", 8200),
    ("Gold I", 8000), ("Gold II", 7800), ("Gold III", 7600), ("Gold IV", 7400),
    ("Silver I", 7200), ("Silver II", 7000), ("Silver III", 6800), ("Silver IV", 6600),
    ("Bronze I", 6300), ("Bronze II", 6000), ("Bronze III", 5650), ("Bronze IV", 5300),
    ("Iron I", 4900), ("Iron II", 4600), ("Iron III", 4300), ("Iron IV", 4000),
    ("Amateur I", 3000), ("Amateur II", 2000), ("Amateur III", 1000), ("Amateur IV", 500),
    ("Beginner", 0),
];

/// 서버에 있는 채보 하나의 기록
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Scored {
    rate: u16,
    max_combo: bool,
    /// 티어 점수에 드는 값, 90 % 아래 기록은 없어서 0
    rating: f64,
    place: Option<Place>,
}

/// 한 버튼의 서버 기록
type Board = BTreeMap<(SongId, Diff), Scored>;

fn board(raw: &[u8], mode: Mode, user: u64) -> Option<Board> {
    let v: Value = serde_json::from_slice(raw).ok()?;
    if v["success"] != true || v["button"] != button(mode) || v["userNo"] != user {
        return None;
    }
    let mut board = Board::new();
    for r in v["records"].as_array()? {
        let Some(diff) = r["pattern"].as_str().and_then(Diff::from_label) else { continue };
        let scored = Scored {
            rate: (r["score"].as_f64().filter(|&s| super::valid_rate(s))? * 100.0).round() as u16,
            max_combo: r["maxCombo"].as_bool()?,
            rating: r["rating"].as_f64().unwrap_or_default(),
            place: Place::new(r["floor"].as_u64().and_then(|f| u16::try_from(f).ok()), r["level"].as_u64().and_then(|l| u8::try_from(l).ok())),
        };
        board.insert((r["title"].as_u64()?.try_into().ok()?, diff), scored);
    }
    Some(board)
}

/// 등록 직전에 있던 기록, 없었으면 안쪽이 비고 못 읽었으면 바깥이 빔
pub type Before = Option<Option<Scored>>;

pub(super) fn before(raw: &[u8], chart: Chart, user: u64) -> Before {
    board(raw, chart.mode, user).map(|b| b.get(&(chart.song, chart.diff)).copied())
}

/// 고른 버튼을 동시에 받음
fn each<T: Send>(wanted: impl Fn(Mode) -> bool, get: impl Fn(Mode) -> Option<T> + Sync) -> [Option<T>; 4] {
    let get = &get;
    std::thread::scope(|scope| {
        let tasks = Mode::ALL.map(|mode| wanted(mode).then(|| std::thread::Builder::new().spawn_scoped(scope, move || get(mode)).ok()).flatten());
        tasks.map(|task| task?.join().ok()?)
    })
}

/// 여러 건을 보내기 직전의 버튼별 서버 기록
pub struct Boards([Option<Board>; 4]);

impl Boards {
    pub fn fetch(user: u64, wanted: impl Fn(Mode) -> bool, get: impl Fn(&str) -> Option<Vec<u8>> + Sync) -> Self {
        Self(each(wanted, |mode| board(&get(&super::url(mode))?, mode, user)))
    }

    pub fn before(&self, chart: Chart) -> Before {
        self.0[chart.mode.index()].as_ref().map(|b| b.get(&(chart.song, chart.diff)).copied())
    }
}

/// 넘은 단계, 레이트는 0.01 % 단위
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Goal {
    Perfect,
    MaxCombo,
    Rate(u16),
    Clear,
}

impl Goal {
    fn met(self, r: &Scored) -> bool {
        match self {
            Self::Perfect => r.rate == FULL,
            Self::MaxCombo => r.max_combo || r.rate == FULL,
            Self::Rate(rate) => r.rate >= rate,
            Self::Clear => true,
        }
    }

    fn text(self) -> String {
        match self {
            Self::Perfect => "PERFECT 달성".into(),
            Self::MaxCombo => "MAX COMBO 달성".into(),
            Self::Rate(rate) => format!("{} 달성", goal_rate(rate)),
            Self::Clear => "클리어".into(),
        }
    }

    fn json(self) -> Value {
        match self {
            Self::Perfect => "perfect".into(),
            Self::MaxCombo => "maxCombo".into(),
            Self::Rate(rate) => rate.into(),
            Self::Clear => "clear".into(),
        }
    }

    fn parse(v: &Value) -> Option<Self> {
        Some(match v.as_str() {
            Some("perfect") => Self::Perfect,
            Some("maxCombo") => Self::MaxCombo,
            Some("clear") => Self::Clear,
            _ => Self::Rate(small(v)?),
        })
    }
}

/// 높은 것부터, 한 층을 다 채울 때는 서버도 98, 99.95, 99.99까지 나눔
const FIRST: [Goal; 6] = [Goal::Perfect, Goal::Rate(9990), Goal::Rate(9950), Goal::Rate(9900), Goal::Rate(9700), Goal::Clear];
const ALL: [Goal; 10] = [
    Goal::Perfect, Goal::MaxCombo, Goal::Rate(9999), Goal::Rate(9995), Goal::Rate(9990), Goal::Rate(9950), Goal::Rate(9900), Goal::Rate(9800), Goal::Rate(9700), Goal::Clear,
];
const MEAN: [u16; 7] = [9999, 9995, 9990, 9950, 9900, 9800, 9700];
const COUNT: [Goal; 3] = [Goal::Clear, Goal::MaxCombo, Goal::Perfect];

/// 채보 수를 알리는 때, 서버와 같음
fn milestone(count: usize) -> bool {
    matches!(count, 5 | 10 | 20) || count >= 50 && count % 50 == 0
}

/// 서열표 자리 (0.1층 단위), 층이 없는 채보는 레벨로 말하고 층이 있으면 어떤 레벨보다도 위
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Place {
    Level(u8),
    Floor(u16),
}

impl Place {
    /// 레벨 0은 미정
    fn new(floor: Option<u16>, level: Option<u8>) -> Option<Self> {
        floor.filter(|&f| f > 0).map(Self::Floor).or(level.filter(|&l| l > 0).map(Self::Level))
    }

    fn text(self) -> String {
        match self {
            Self::Level(level) => format!("{level}레벨"),
            Self::Floor(floor) => floor_text(floor),
        }
    }
}

type Places = BTreeMap<(SongId, Diff), Place>;

/// 곡 줄 아래에 한 줄씩 붙는 것, 층은 0.1층, 레이트는 0.01 %, 점수는 0.1점 단위
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Feat {
    /// 그 층이나 레벨 이상에서 처음
    First(Place, Goal),
    /// 그 층의 모든 채보
    All(u16, Goal),
    Best(u16, u16, u16),
    Mean(u16, u16),
    /// 네 버튼을 더한 채보 수
    Count(u16, Goal),
    /// 전 순위, 새 순위, 오른 티어 점수
    Top(Option<u8>, u8, u32),
}

fn floor_text(floor: u16) -> String {
    format!("{}.{}층", floor / 10, floor % 10)
}

/// 기준값은 끝자리 0을 뺌
fn goal_rate(rate: u16) -> String {
    format!("{}%", f64::from(rate) / 100.0)
}

fn rate_text(rate: u16) -> String {
    format!("{}.{:02}%", rate / 100, rate % 100)
}

fn small(v: &Value) -> Option<u16> {
    v.as_u64()?.try_into().ok()
}

impl Feat {
    pub fn text(self, mode: Mode) -> String {
        let button = button(mode);
        match self {
            Self::First(place, goal) => format!("처음으로 {button}버튼 {} 이상 {}", place.text(), goal.text()),
            Self::All(floor, goal) => format!("{button}버튼 {} 전 패턴 {}", floor_text(floor), goal.text()),
            Self::Best(floor, old, new) => format!("{button}버튼 {} 최고 기록 {} → {}", floor_text(floor), rate_text(old), rate_text(new)),
            Self::Mean(floor, rate) => format!("{button}버튼 {} 평균 정확도 {} 달성", floor_text(floor), goal_rate(rate)),
            Self::Count(count, goal) if count < 1000 => format!("총 {count}개 패턴 {}", goal.text()),
            Self::Count(count, goal) => format!("총 {},{:03}개 패턴 {}", count / 1000, count % 1000, goal.text()),
            Self::Top(old, new, gain) => {
                let rank = match old {
                    None => format!("{new}등 진입"),
                    Some(old) if old != new => format!("{old}등 → {new}등"),
                    Some(_) => format!("{new}등"),
                };
                let gain = if gain > 0 { format!(" · 티어 점수 +{}.{}", gain / 10, gain % 10) } else { String::new() };
                format!("TOP 50 갱신! {rank}{gain}")
            }
        }
    }

    fn json(self) -> Value {
        match self {
            Self::First(Place::Floor(floor), goal) => json!(["first", floor, goal.json()]),
            Self::First(Place::Level(level), goal) => json!(["level", level, goal.json()]),
            Self::All(floor, goal) => json!(["all", floor, goal.json()]),
            Self::Best(floor, old, new) => json!(["best", floor, old, new]),
            Self::Mean(floor, rate) => json!(["mean", floor, rate]),
            Self::Count(count, goal) => json!(["count", count, goal.json()]),
            Self::Top(old, new, gain) => json!(["top", old, new, gain]),
        }
    }

    fn parse(v: &Value) -> Option<Self> {
        let rank = |v: &Value| v.as_u64().and_then(|n| u8::try_from(n).ok());
        Some(match v[0].as_str()? {
            "first" => Self::First(Place::Floor(small(&v[1])?), Goal::parse(&v[2])?),
            "level" => Self::First(Place::Level(rank(&v[1])?), Goal::parse(&v[2])?),
            "all" => Self::All(small(&v[1])?, Goal::parse(&v[2])?),
            "best" => Self::Best(small(&v[1])?, small(&v[2])?, small(&v[3])?),
            "mean" => Self::Mean(small(&v[1])?, small(&v[2])?),
            "count" => Self::Count(small(&v[1])?, Goal::parse(&v[2])?),
            "top" => Self::Top(rank(&v[1]), rank(&v[2])?, v[3].as_u64()?.try_into().ok()?),
            _ => return None,
        })
    }
}

/// 티어 하나와 그때의 환산 점수 (0.1점 단위)
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tier {
    pub name: String,
    pub points: u32,
}

impl Tier {
    /// 천 단위 쉼표
    pub fn points_text(&self) -> String {
        let (whole, tenth) = (self.points / 10, self.points % 10);
        if whole < 1000 { format!("{whole}.{tenth}") } else { format!("{},{:03}.{tenth}", whole / 1000, whole % 1000) }
    }
}

/// 등록 하나로 이룬 것
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Feats {
    pub lines: Vec<Feat>,
    /// 전 티어와 새 티어
    pub promotion: Option<[Tier; 2]>,
}

impl Feats {
    pub fn is_empty(&self) -> bool {
        self.lines.is_empty() && self.promotion.is_none()
    }

    pub fn json(&self) -> Value {
        let mut v = json!({ "lines": self.lines.iter().map(|f| f.json()).collect::<Vec<_>>() });
        if let Some(tiers) = &self.promotion {
            v["tiers"] = tiers.iter().map(|t| json!([t.name, t.points])).collect();
        }
        v
    }

    /// 나중 판이 남긴 모르는 줄은 빼고 읽음
    pub fn parse(v: &Value) -> Option<Self> {
        let lines = v["lines"].as_array()?.iter().filter_map(Feat::parse).collect();
        let tier = |v: &Value| Some(Tier { name: v[0].as_str()?.to_owned(), points: v[1].as_u64()?.try_into().ok()? });
        let promotion = tier(&v["tiers"][0]).zip(tier(&v["tiers"][1])).map(|(old, new)| [old, new]);
        Some(Self { lines, promotion })
    }
}

/// 갱신된 등록 하나, `before`는 등록 직전 서버 기록
struct Step {
    chart: Chart,
    before: Option<Scored>,
}

/// 조회 한 번으로 받은 환산 비율과 지금 티어, 비율은 버튼마다 다르고 새 곡이 나오면 바뀜
struct Now {
    ratio: f64,
    tier: String,
    /// 지금 티어가 시작하는 점수
    from: f64,
}

fn now(raw: &[u8], user: u64) -> Option<Now> {
    let v: Value = serde_json::from_slice(raw).ok()?;
    let (sum, points) = (v["top50sum"].as_f64()?, v["tierPoint"].as_f64()?);
    (v["success"] == true && v["userNo"] == user && sum > 0.0).then_some(())?;
    Some(Now { ratio: points / sum, tier: v["tier"]["name"].as_str()?.to_owned(), from: v["tier"]["rating"].as_f64()? })
}

/// 높은 것부터 50개, 점수가 같으면 곡 번호가 작은 쪽이 위
fn top(board: &Board) -> Vec<((SongId, Diff), f64)> {
    let mut top: Vec<_> = board.iter().filter(|(_, r)| r.rating > 0.0).map(|(&key, r)| (key, r.rating)).collect();
    top.sort_by(|a, b| b.1.total_cmp(&a.1));
    top.truncate(TOP);
    top
}

fn sum(top: &[((SongId, Diff), f64)]) -> f64 {
    top.iter().map(|(_, rating)| rating).sum()
}

fn tenths(points: f64) -> u32 {
    (points * 10.0).round() as u32
}

/// 층 하나의 지금 모습, `charts`는 그 층의 모든 채보
struct Floor {
    /// 기록이 있는 채보 수
    done: usize,
    best: u16,
    /// 레이트 합, 평균을 나누지 않고 견줌
    total: u32,
    all: [bool; ALL.len()],
}

impl Floor {
    fn of(board: &Board, charts: &[(SongId, Diff)]) -> Self {
        let done: Vec<&Scored> = charts.iter().filter_map(|key| board.get(key)).collect();
        let full = done.len() == charts.len();
        Self {
            done: done.len(),
            best: done.iter().map(|r| r.rate).max().unwrap_or_default(),
            total: done.iter().map(|r| u32::from(r.rate)).sum(),
            all: ALL.map(|goal| full && done.iter().all(|r| goal.met(r))),
        }
    }
}

/// 서버 값이 먼저, 기록이 없어 응답에 안 나온 채보만 곡 데이터로 채움
fn places(board: &Board, songs: &[Song], mode: Mode) -> Places {
    let mut places = Places::new();
    for song in songs {
        for diff in Diff::ALL {
            let floor = song.floor(mode, diff).map(|f| (f * 10.0).round() as u16);
            places.extend(Place::new(floor, song.level(mode, diff)).map(|place| ((song.id, diff), place)));
        }
    }
    places.extend(board.iter().filter_map(|(&key, r)| Some((key, r.place?))));
    places
}

fn place_feats(old: &Board, new: &Board, place: Place, places: &Places) -> Vec<Feat> {
    let met = |board: &Board, goal: Goal| board.iter().any(|(key, r)| places.get(key) >= Some(&place) && goal.met(r));
    let first = |goals: &[Goal]| goals.iter().copied().find(|&goal| met(new, goal) && !met(old, goal));
    // 맥스 콤보는 레이트와 다른 기록이라 같이 넘으면 둘 다
    let mut feats: Vec<_> = [first(&FIRST), first(&[Goal::MaxCombo])].into_iter().flatten().map(|goal| Feat::First(place, goal)).collect();
    let Place::Floor(floor) = place else { return feats };
    let charts: Vec<_> = places.iter().filter(|(_, &p)| p == place).map(|(&key, _)| key).collect();
    let (was, is) = (Floor::of(old, &charts), Floor::of(new, &charts));
    // 채보가 하나뿐인 층은 그 기록 하나라 따로 안 알림
    if charts.len() < 2 {
        return feats;
    }
    // 최고 기록과 평균은 절반을 넘게 친 층만, 막 다 채운 판은 전 패턴 한 줄로 끝남
    let filled = is.done == charts.len() && was.done < is.done;
    let mut passed = ALL.into_iter().enumerate().filter(|&(i, _)| is.all[i] && !was.all[i]).map(|(_, goal)| goal);
    let all = passed.next();
    // 이미 다 채운 층은 맥스 콤보와 레이트를 같이 넘으면 둘 다
    let rate = passed.next().filter(|_| all == Some(Goal::MaxCombo) && !filled);
    feats.extend(rate.into_iter().chain(all).map(|goal| Feat::All(floor, goal)));
    if is.done * 2 > charts.len() && !filled {
        // 100 %가 되면 서버도 안 알림
        if is.best > was.best && is.best < FULL {
            feats.push(Feat::Best(floor, was.best, is.best));
        }
        let over = |floor: &Floor, rate: u16| floor.total >= u32::from(rate) * floor.done as u32;
        let mean = MEAN.into_iter().find(|&rate| over(&is, rate) && !over(&was, rate));
        // 모두 100 %면 평균도 뻔함
        feats.extend(mean.filter(|_| all != Some(Goal::Perfect)).map(|rate| Feat::Mean(floor, rate)));
    }
    feats
}

/// 등록 직후의 서버 기록, 같은 채보를 또 등록했으면 그 직전 값
fn result(last: &Board, steps: &[Step], i: usize) -> Option<Scored> {
    let chart = steps[i].chart;
    steps[i + 1..].iter().find(|s| s.chart == chart).map_or_else(|| last.get(&(chart.song, chart.diff)).copied(), |s| s.before)
}

/// 이 등록으로 처음 넘었는지
fn passed(goal: Goal, before: Option<Scored>, after: Option<Scored>) -> bool {
    let met = |r: Option<Scored>| r.is_some_and(|r| goal.met(&r));
    met(after) && !met(before)
}

/// 다 등록한 뒤의 수에서 마지막 등록부터 하나씩 빼며 셈, 기록은 나빠지지 않아서 줄기만 함
fn count_feats(boards: [&Board; 4], steps: &[Step], mut found: impl FnMut(usize, Feat)) {
    for goal in COUNT {
        let mut count = boards.iter().flat_map(|b| b.values()).filter(|r| goal.met(r)).count();
        for (i, step) in steps.iter().enumerate().rev() {
            if !passed(goal, step.before, result(boards[step.chart.mode.index()], steps, i)) {
                continue;
            }
            if milestone(count) {
                found(i, Feat::Count(count as u16, goal));
            }
            count -= 1;
        }
    }
}

/// `after`에서 등록을 하나씩 되돌렸다가 차례로 다시 넣으며 그때마다 이룬 것을 봄
/// 승급은 처음과 끝만 견줘서 마지막 등록에 붙임, 한꺼번에 많이 올리면 거쳐 간 티어가 줄줄이 나옴
fn feats(last: Board, steps: &[Step], places: &Places, now: Option<&Now>) -> Vec<Feats> {
    let mut board = last.clone();
    for step in steps.iter().rev() {
        let key = (step.chart.song, step.chart.diff);
        match step.before {
            Some(before) => board.insert(key, before),
            None => board.remove(&key),
        };
    }
    let first = sum(&top(&board));
    let mut all: Vec<Feats> = Vec::with_capacity(steps.len());
    for (i, step) in steps.iter().enumerate() {
        let key = (step.chart.song, step.chart.diff);
        let mut feats = Feats::default();
        if let Some(result) = result(&last, steps, i) {
            let old = board.clone();
            board.insert(key, result);
            if let Some(&place) = places.get(&key) {
                feats.lines = place_feats(&old, &board, place, places);
            }
            let (was, is) = (top(&old), top(&board));
            let rank = |top: &[((SongId, Diff), f64)]| top.iter().position(|(k, _)| *k == key).map(|i| i as u8 + 1);
            let gain = sum(&is) - sum(&was);
            // 50개까지는 칠 때마다 들어감, 티어 점수가 없는 기록도 서버가 개수에 넣음
            if let Some(new) = rank(&is).filter(|_| old.len() >= TOP && gain > 1e-6) {
                feats.lines.push(Feat::Top(rank(&was), new, now.map_or(0, |n| tenths(gain * n.ratio))));
            }
        }
        all.push(feats);
    }
    if let (Some(now), Some(feats)) = (now, all.last_mut()) {
        let (old, new) = (first * now.ratio, sum(&top(&board)) * now.ratio);
        let name = TIERS.iter().find(|(_, from)| old >= f64::from(*from)).map_or("", |(name, _)| name);
        if old < now.from && new >= now.from && name != now.tier {
            let tier = |name: &str, points: f64| Tier { name: name.to_owned(), points: tenths(points) };
            feats.promotion = Some([tier(name, old), tier(&now.tier, new)]);
        }
    }
    all
}

/// 등록이 다 끝난 뒤 갱신된 버튼의 기록과 티어를 받아 등록마다 이룬 것을 셈, 못 받은 버튼은 아무것도 안 붙임
/// `get`은 주소를 받아 본문을 줌
pub fn look(user: u64, done: &[(Chart, Before)], songs: &[Song], get: impl Fn(&str) -> Option<Vec<u8>> + Sync) -> Vec<Feats> {
    // 등록 직전 기록을 모르면 되돌릴 수 없어서, 그 버튼은 그 뒤에 등록한 것부터 셈
    let known = |i: usize| done[i..].iter().all(|(chart, before)| chart.mode != done[i].0.mode || before.is_some());
    let (at, steps): (Vec<usize>, Vec<Step>) =
        done.iter().enumerate().filter(|&(i, _)| known(i)).filter_map(|(i, &(chart, before))| Some((i, Step { chart, before: before? }))).unzip();
    let changed = |mode| steps.iter().any(|s| s.chart.mode == mode);
    let (mut boards, tiers) = std::thread::scope(|scope| {
        let tier = |mode| get(&format!("{SITE}/api/v2/open-token/archive/tier/{}", button(mode)));
        let tiers = std::thread::Builder::new().spawn_scoped(scope, move || each(changed, tier)).ok();
        (Boards::fetch(user, changed, &get), tiers.and_then(|t| t.join().ok()).unwrap_or_default())
    });
    let mut all = vec![Feats::default(); done.len()];
    for (mode, tier) in Mode::ALL.into_iter().zip(tiers) {
        let Some(board) = &boards.0[mode.index()] else { continue };
        let (at, steps): (Vec<usize>, Vec<Step>) =
            at.iter().zip(&steps).filter(|(_, s)| s.chart.mode == mode).map(|(&i, s)| (i, Step { ..*s })).unzip();
        let now = tier.and_then(|raw| now(&raw, user));
        for (i, feats) in at.into_iter().zip(feats(board.clone(), &steps, &places(board, songs, mode), now.as_ref())) {
            all[i] = feats;
        }
    }
    // 채보 수는 네 버튼을 다 되돌려야 해서, 직전 기록을 모르는 등록이 어느 버튼에든 있으면 그 뒤부터
    let from = done.iter().rposition(|(_, before)| before.is_none()).map_or(0, |last| at.partition_point(|&i| i < last));
    let (at, steps) = (&at[from..], &steps[from..]);
    // 레이트만 오른 등록은 채보 수가 그대로라 다른 버튼은 안 받음
    let more = |(i, step): (usize, &Step)| {
        boards.0[step.chart.mode.index()].as_ref().is_some_and(|b| COUNT.iter().any(|&goal| passed(goal, step.before, result(b, steps, i))))
    };
    if steps.iter().enumerate().any(more) {
        let rest = Boards::fetch(user, |mode| !changed(mode), &get);
        for (board, rest) in boards.0.iter_mut().zip(rest.0) {
            *board = board.take().or(rest);
        }
        if let [Some(a), Some(b), Some(c), Some(d)] = &boards.0 {
            count_feats([a, b, c, d], steps, |i, count| {
                let lines = &mut all[at[i]].lines;
                let top = lines.iter().position(|f| matches!(f, Feat::Top(..))).unwrap_or(lines.len());
                lines.insert(top, count);
            });
        }
    }
    all
}
