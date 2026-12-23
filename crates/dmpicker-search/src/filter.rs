//! 조건 검색: 검색어 전체가 레벨·서열표·BPM·패턴 특성·작곡가 조건이면 맞는 곡이나 패턴을 모두 모음
//! ("sc15", "bpm:150~180", "4b sc14-15 bpm200~", "트릴:2~ 연타:1~", "작곡가:TAK sc14~")
//!
//! * 레벨 조건은 [`LevelQuery`]
//! * 모드는 레벨·서열표 조건과 같이 씀, 없으면 설정 모드
//! * 모드를 여러 개 적으면 패턴을 합침, 순서·중복은 상관없음 ("4b 5b sc10~")
//! * 모드 토큰은 공백으로 나누고 레벨·서열표 앞에 붙여 써도 됨 ("4bsc14", "5B15.1~")
//! * 서열표 조건은 소수 한 자리 값이나 범위 ("15.2", "15.1~", "~13.3", "14.1~15.3"), 정수 부분은 앞자리 0 없이 한두 자리
//! * 서열표는 NM부터 SC까지 같은 잣대, 값이 없는 패턴은 제외하고 레벨 조건과는 같이 못 씀
//! * 서열표 조건은 하나만
//! * 서열표 조건과 다른 조건은 공백으로 구분, 범위 안 공백은 허용 ("트릴:1~ 15.1~", "14.1 ~ 15.3 bpm180~")
//! * 양쪽 조건에 붙을 수 있는 범위 기호는 서열표 쪽으로 읽음 ("트릴:1 ~ 15.1"은 특성 1, 서열표 15.1 이하)
//! * BPM 조건은 `bpm` 뒤에 BPM 하나나 범위, ':'는 써도 되고 안 써도 됨 ("bpm150", "bpm:150~180")
//! * 패턴 특성 조건은 `이름:값`, 값은 0..=3 하나나 범위 ("트릴:2", "트릴:1~2")
//! * 범위 구분은 '-' 또는 '~', 양 끝 포함, 거꾸로 쓴 범위도 받음
//! * 한쪽 끝을 비우면 그 이상·이하 ("bpm200~", "bpm~120", "트릴:1~")
//! * 변속곡은 최저·최고 BPM이 둘 다 범위 안이어야 맞음, 그래서 "bpm100"은 BPM이 100으로 고정된 곡만
//! * 소수 BPM은 반올림해서 비교 (123.8은 124)
//! * 레벨·BPM 조건은 하나씩, 어느 쪽을 먼저 써도 됨 ("sc14 bpm150", "bpm150 4b sc14")
//! * 패턴 특성 조건은 아무 데나 몇 개든 ("트릴:2~ sc14 연타:1~")
//! * 작곡가 조건은 `작곡가:이름`, 이름은 뒤에 붙은 다른 조건 앞까지고 띄어 써도 됨 ("작곡가:Forte Escape sc14")
//! * 이름이나 별칭이 똑같은 작곡가의 곡만, 똑같은 이름이 없으면 이름이나 그 안의 단어가 그렇게 시작하는 작곡가의 곡
//! * 작곡가 조건을 여러 번 쓰면 다 같이 참여한 곡
//! * 같이 쓰면 전부 맞는 같은 패턴, 레벨 조건이 없으면 아무 난이도
//! * 대소문자 무시, 공백은 서열표 조건 앞뒤와 서열 값 안을 빼면 무시, 한글 모드로 친 것도 받음 ("ㅠㅔㅡ150")
//! * 결과는 게임 목록의 제목순 (영문, 한자·가나, 한글, 기호, 숫자), 같은 곡은 NM부터, 같은 난이도는 4B·5B·6B·8B순

use std::collections::{BTreeMap, BTreeSet};

use crate::catalog::{Diff, Mode, Song};
use crate::hangul;
use crate::level::{LevelQuery, MODE_KEYS};
use crate::normalize::normalize_into;
use crate::search::Query;

/// 공백을 빼고 영문 소문자·숫자·'-'·'~'·':'·'.'로, 한글은 그 자모를 치는 2벌식 자판의 영문 키로
/// 다른 글자가 있으면 None
pub(crate) fn keys(raw: &str) -> Option<String> {
    let mut keys = String::with_capacity(raw.len());
    for c in raw.chars() {
        if c.is_whitespace() {
            continue;
        }
        if c.is_ascii_alphanumeric() || matches!(c, '-' | '~' | ':' | '.') {
            keys.push(c.to_ascii_lowercase());
        } else if hangul::is_hangul(c) {
            let mut ok = true;
            hangul::push_keystrokes(c, &mut |j| match hangul::jamo_to_qwerty(j) {
                Some(k) => keys.push(k),
                None => ok = false,
            });
            if !ok {
                return None;
            }
        } else {
            return None;
        }
    }
    Some(keys)
}

/// "a", "a~b", "a~", "~b" ('-'도 됨), 비운 끝은 `min`·`max`, 거꾸로 쓴 범위는 바로잡음
pub(crate) fn range<T: Ord + Copy>(s: &str, one: impl Fn(&str) -> Option<T>, min: T, max: T) -> Option<(T, T)> {
    let (a, b) = match s.split_once(['-', '~']) {
        None => (one(s)?, one(s)?),
        Some(("", "")) => return None,
        Some((a, "")) => (one(a)?, max),
        Some(("", b)) => (min, one(b)?),
        // 구분자가 더 있으면 뒤쪽이 숫자가 아니라서 걸림
        Some((a, b)) => (one(a)?, one(b)?),
    };
    Some((a.min(b), a.max(b)))
}

/// BPM 범위 `lo..=hi`, BPM 하나면 둘이 같음
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BpmRange {
    /// 비워 둔 끝은 0
    pub lo: u16,
    /// 비워 둔 끝은 `u16::MAX`
    pub hi: u16,
}

impl BpmRange {
    /// "150", "150~180", "200~", "~120" (':'는 뺀 뒤)
    fn parse(s: &str) -> Option<BpmRange> {
        // `u16` 파싱이 받는 '+'는 `keys`에서 이미 걸러짐
        let bpm = |t: &str| t.parse::<u16>().ok().filter(|&b| b > 0);
        let (lo, hi) = range(s, bpm, 0, u16::MAX)?;
        Some(BpmRange { lo, hi })
    }

    /// 곡의 최저·최고 BPM이 둘 다 범위 안, BPM을 모르는 곡은 안 맞음
    pub fn matches(&self, song: &Song) -> bool {
        song.bpm_range.is_some_and(|(lo, hi)| f32::from(self.lo) <= lo.round() && hi.round() <= f32::from(self.hi))
    }
}

/// 서열표 조건 `lo..=hi`, 서열 값 하나면 둘이 같음
/// 소수 비교 오차를 피하려고 0.1 단위 정수 (15.1은 151)
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FloorRange {
    /// 비워 둔 끝은 0
    pub lo: u16,
    /// 비워 둔 끝은 `u16::MAX`
    pub hi: u16,
}

impl FloorRange {
    /// 공백으로 나눈 낱말들이 "15.1", "14.1~15.3", "15.1~", "~13.3"이나 앞에 모드를 붙인 꼴 ("4b15.1~")
    fn parse(words: &[&str]) -> Option<(Option<Mode>, FloorRange)> {
        // 숫자 사이 공백까지 지우면 앞 조건의 끝값을 서열 값의 앞자리로 읽음
        let numeric = |c: char| c.is_ascii_digit() || c == '.';
        if words.windows(2).any(|w| w[0].ends_with(numeric) && w[1].starts_with(numeric)) {
            return None;
        }
        let text = keys(&words.concat())?;
        let (mode, s) = match MODE_KEYS.iter().find(|(k, _)| text.starts_with(k)) {
            Some(&(k, m)) => (Some(m), &text[k.len()..]),
            None => (None, text.as_str()),
        };
        // `u16` 파싱이 받는 '+'는 `keys`에서 이미 걸러짐
        let one = |s: &str| {
            let (whole, tenth) = s.split_once('.')?;
            let &[tenth @ b'0'..=b'9'] = tenth.as_bytes() else { return None };
            let whole = whole.parse::<u16>().ok().filter(|_| whole.len() <= 2 && !whole.starts_with('0'))?;
            Some(whole * 10 + u16::from(tenth - b'0'))
        };
        let (lo, hi) = range(s, one, 0, u16::MAX)?;
        Some((mode, FloorRange { lo, hi }))
    }

    /// 모드 `mode`의 `diff` 패턴 서열 값이 범위 안, 값이 없는 패턴은 안 맞음
    pub fn matches(&self, song: &Song, mode: Mode, diff: Diff) -> bool {
        song.floor(mode, diff).is_some_and(|f| (self.lo..=self.hi).contains(&((f * 10.0).round() as u16)))
    }
}

/// 공백을 빼고 영문은 소문자로
fn squeeze(s: &str) -> String {
    s.chars().filter(|c| !c.is_whitespace()).map(|c| c.to_ascii_lowercase()).collect()
}

/// 조건 이름 바로 앞 글자까지의 글, 맨 앞이거나 앞말과 안 이어질 때만 조건 이름으로 봄 (풀사이드의 사이드는 안 잡음)
fn at_boundary(before: &str) -> bool {
    before.chars().next_back().is_none_or(|c| c.is_whitespace() || c.is_ascii_digit() || matches!(c, '~' | '-'))
}

/// 검색어에 쓸 수 있는 패턴 특성 이름, 공백을 빼고 소문자로 바꾼 이름과 그 이름으로 찾는 특성들
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TagNames(BTreeMap<String, Vec<String>>);

impl TagNames {
    /// 전체 이름, '/'를 뺀 이름, '/'로 나눈 조각 어느 것으로도 찾음
    /// ("레이저 / 가변"은 "레이저/가변", "레이저가변", "레이저", "가변")
    /// 숫자나 ':'·'~'·'-'가 든 이름은 값과 헷갈려서 뺌
    pub fn new<'a>(names: impl IntoIterator<Item = &'a str>) -> TagNames {
        let mut map: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for name in names {
            let joined = name.replace('/', "");
            for form in [name, joined.as_str()].into_iter().chain(name.split('/')) {
                let key = squeeze(form);
                if key.is_empty() || key.contains(|c: char| c.is_ascii_digit() || matches!(c, ':' | '~' | '-')) {
                    continue;
                }
                let found = map.entry(key).or_default();
                if !found.iter().any(|n| n == name) {
                    found.push(name.to_owned());
                }
            }
        }
        TagNames(map)
    }

    /// `songs`의 패턴 특성에 나오는 이름 전부
    pub fn from_songs(songs: &[Song]) -> TagNames {
        TagNames::new(songs.iter().flat_map(|s| s.pattern_tags.iter().flatten().flatten().flatten()).map(|(n, _)| n.as_str()))
    }

    /// 특성 이름 뒤에 ':'가 있는 검색어, 값이 비었거나 틀려도 일반 검색으로 안 넘기려고 값은 안 봄
    pub fn has_tag_syntax(&self, raw: &str) -> bool {
        let text = squeeze(raw);
        text.match_indices(':').any(|(at, _)| self.suffix(&text[..at]).is_some())
    }

    /// `s` 끝에 붙은 이름 중 가장 긴 것의 (키 길이, 특성들), 겹계단이 계단으로 안 읽히게
    fn suffix(&self, s: &str) -> Option<(usize, &[String])> {
        self.0.iter().filter(|(k, _)| s.strip_suffix(k.as_str()).is_some_and(at_boundary))
            .max_by_key(|(k, _)| k.len()).map(|(k, n)| (k.len(), n.as_slice()))
    }
}

/// 작곡가 조건 이름, 뒤는 영문 모드로 친 것
const COMPOSER: [&str; 2] = ["작곡가", "wkrrhrrk"];

/// `작곡가:`마다 이름이 시작하는 자리와 ':' 다음 자리
fn composer_marks(raw: &str) -> Vec<(usize, usize)> {
    let raw = raw.to_ascii_lowercase();
    raw.match_indices(':').filter_map(|(at, _)| {
        let typed = raw[..at].trim_end();
        let before = COMPOSER.iter().find_map(|name| typed.strip_suffix(name))?;
        at_boundary(before).then_some((before.len(), at + 1))
    }).collect()
}

/// 작곡가 이름으로 찾는 곡 id
/// 키는 이름 전체 (true)나 이름 안 단어부터 끝까지 (false)의 타자 자모, 조합 중인 한글도 앞부분으로 맞음
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct ComposerNames(BTreeMap<(String, bool), BTreeSet<u32>>);

impl ComposerNames {
    fn from_songs(songs: &[Song]) -> ComposerNames {
        let mut map: BTreeMap<_, BTreeSet<u32>> = BTreeMap::new();
        let mut name = Vec::new();
        for song in songs {
            // 협업 표기는 데이터의 별칭에 이미 사람별로 나뉘어 있음
            for raw in song.composer_keys.iter().chain([&song.composer]) {
                name.clear();
                normalize_into(raw, &mut name);
                for (at, _) in name.iter().enumerate().filter(|(_, c)| c.word_start) {
                    let mut key = String::new();
                    name[at..].iter().for_each(|n| hangul::push_keystrokes(n.c, &mut |k| key.push(k)));
                    map.entry((key, at == 0)).or_default().insert(song.id);
                }
            }
        }
        ComposerNames(map)
    }

    /// 이름이 `name`인 작곡가의 곡, 없으면 `name`으로 시작하는 작곡가의 곡
    /// 그것도 없으면 한/영 모드를 잘못 두고 친 걸로 보고 다시 찾음
    fn find(&self, name: &str) -> Option<BTreeSet<u32>> {
        let query = Query::parse(name);
        let typed = [Some(query.keys), query.latin_from_jamo, query.jamo_from_latin];
        typed.into_iter().flatten().filter(|keys| !keys.is_empty()).find_map(|keys| {
            let from = (String::from_iter(keys), false);
            if let Some(songs) = self.0.get(&(from.0.clone(), true)) {
                return Some(songs.clone());
            }
            let songs: BTreeSet<u32> =
                self.0.range(&from..).take_while(|((key, _), _)| key.starts_with(&from.0)).flat_map(|(_, songs)| songs).copied().collect();
            (!songs.is_empty()).then_some(songs)
        })
    }
}

/// 조건 검색에 쓸 수 있는, 곡 데이터에 있는 이름들
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Names {
    pub tags: TagNames,
    composers: ComposerNames,
}

impl Names {
    pub fn from_songs(songs: &[Song]) -> Names {
        Names { tags: TagNames::from_songs(songs), composers: ComposerNames::from_songs(songs) }
    }

    /// 특성이나 작곡가 조건을 쓴 검색어, 값이 비었거나 틀려도 일반 검색으로 안 넘기려고 값은 안 봄
    pub fn has_syntax(&self, raw: &str) -> bool {
        self.tags.has_tag_syntax(raw) || !composer_marks(raw).is_empty()
    }
}

/// 패턴 특성 조건 `lo..=hi`
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TagRange {
    /// 검색어 이름에 맞는 특성, 한 패턴에 여럿 있으면 큰 값으로 봄
    pub names: Vec<String>,
    /// 비워 둔 끝은 0
    pub lo: u8,
    /// 비워 둔 끝은 `u8::MAX`
    pub hi: u8,
}

impl TagRange {
    /// ':' 뒤 "2", "1~2", "1~", "~1"과 그 길이
    /// 값은 0..=3 한 자리만 받아서 바로 뒤에 붙은 "4b" 같은 모드와 안 헷갈림
    fn parse(s: &str) -> Option<(u8, u8, usize)> {
        let b = s.as_bytes();
        let digit = |i: usize| b.get(i).filter(|c| (b'0'..=b'3').contains(c)).map(|c| c - b'0');
        let lo = digit(0);
        let mut len = usize::from(lo.is_some());
        if !matches!(b.get(len), Some(b'-' | b'~')) {
            return lo.map(|v| (v, v, len));
        }
        let hi = digit(len + 1);
        len += 1 + usize::from(hi.is_some());
        if lo.is_none() && hi.is_none() {
            return None;
        }
        let (lo, hi) = (lo.unwrap_or(0), hi.unwrap_or(u8::MAX));
        Some((lo.min(hi), lo.max(hi), len))
    }

    /// 평가된 패턴에 그 특성이 없으면 0, 평가가 없는 패턴은 안 맞음
    pub fn matches(&self, tags: Option<&[(String, u8)]>) -> bool {
        tags.is_some_and(|tags| {
            let v = tags.iter().filter(|(n, _)| self.names.contains(n)).map(|&(_, v)| v).max().unwrap_or(0);
            (self.lo..=self.hi).contains(&v)
        })
    }
}

/// 조건 검색어, 모드 말고 하나는 꼭 있음
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Filter {
    /// 비어 있으면 설정 모드
    pub modes: Vec<Mode>,
    pub level: Option<LevelQuery>,
    pub floor: Option<FloorRange>,
    pub bpm: Option<BpmRange>,
    pub tags: Vec<TagRange>,
    /// 작곡가 조건마다 맞는 곡 id
    pub composers: Vec<BTreeSet<u32>>,
}

impl Filter {
    /// 검색어 전체가 조건으로만 이뤄졌으면 Some
    /// 패턴 특성과 작곡가 이름은 `names`에 있는 것만 받음
    pub fn parse(raw: &str, names: &Names) -> Option<Filter> {
        let mut modes = Vec::new();
        let mut words = Vec::new();
        for word in raw.split_whitespace() {
            let mode = keys(word).and_then(|key| MODE_KEYS.iter().find(|(k, _)| *k == key).map(|&(_, m)| m));
            if let Some(mode) = mode {
                modes.push(mode);
            } else {
                words.push(word);
            }
        }
        let mut filter = Self::parse_composers(&words.join(" "), names)?;
        filter.modes.extend(modes);
        filter.modes.sort_unstable();
        filter.modes.dedup();
        if !filter.modes.is_empty() && filter.level.is_none() && filter.floor.is_none() {
            return None;
        }
        Some(filter)
    }

    /// 다른 조각의 조건을 합침, 레벨·서열표·BPM은 하나씩만이고 레벨과 서열표는 같이 못 씀
    fn and(mut self, other: Filter) -> Option<Filter> {
        let pattern = |f: &Filter| f.level.is_some() || f.floor.is_some();
        if (pattern(&self) && pattern(&other)) || (self.bpm.is_some() && other.bpm.is_some()) {
            return None;
        }
        self.modes.extend(other.modes);
        self.level = self.level.or(other.level);
        self.floor = self.floor.or(other.floor);
        self.bpm = self.bpm.or(other.bpm);
        self.tags.extend(other.tags);
        Some(self)
    }

    /// 작곡가 이름엔 공백이나 점도 들어서 다른 조건보다 먼저 뗌
    fn parse_composers(raw: &str, names: &Names) -> Option<Filter> {
        let marks = composer_marks(raw);
        let Some(&(first, _)) = marks.first() else { return Self::parse_body(raw, &names.tags) };
        let conditions = |raw: &str| if raw.is_empty() { Some(Filter::default()) } else { Self::parse_body(raw, &names.tags) };
        let mut filter = conditions(raw[..first].trim())?;
        for (i, &(_, from)) in marks.iter().enumerate() {
            let end = marks.get(i + 1).map_or(raw.len(), |next| next.0);
            let words: Vec<_> = raw[from..end].split_whitespace().collect();
            let (rest, songs) = (1..=words.len()).find_map(|n| {
                let rest = conditions(&words[n..].join(" "))?;
                Some((rest, names.composers.find(&words[..n].join(" "))?))
            })?;
            filter = filter.and(rest)?;
            filter.composers.push(songs);
        }
        Some(filter)
    }

    fn parse_body(raw: &str, names: &TagNames) -> Option<Filter> {
        if raw.contains('.') {
            let words: Vec<_> = raw.split_whitespace().collect();
            // 먼저 떼어야 "트릴:1~ 15.1~"의 15를 특성 범위 끝값으로 안 읽음
            // 앞뒤가 조건이 아니면 다른 자리를 봄 ("트릴:1 ~ 15.1 ~"는 "15.1 ~"가 서열표)
            // 점 든 글은 조건이 안 돼서 서열표 둘은 어느 자리로도 안 맞음
            for start in 0..words.len() {
                'span: for end in (start + 1..=words.len()).rev() {
                    let Some((mode, floor)) = FloorRange::parse(&words[start..end]) else { continue };
                    let mut filter = Filter { modes: mode.into_iter().collect(), floor: Some(floor), ..Default::default() };
                    // 앞뒤를 이으면 "bp 15.1 m150"이 bpm150으로 읽혀서 따로 봄
                    for part in [&words[..start], &words[end..]].into_iter().filter(|p| !p.is_empty()) {
                        let rest = Self::parse_conditions(&part.join(" "), names);
                        let Some(both) = rest.and_then(|rest| filter.and(rest)) else { continue 'span };
                        filter = both;
                    }
                    return Some(filter);
                }
            }
        }
        Self::parse_conditions(raw, names)
    }

    fn parse_conditions(raw: &str, names: &TagNames) -> Option<Filter> {
        // 특성 이름은 친 글자 그대로 비교, 자판 키로 바꾸면 "게단"이 계단으로 읽힘
        let text = squeeze(raw);
        let mut rest = Vec::new();
        let mut tags = Vec::new();
        let mut from = 0;
        for (at, _) in text.match_indices(':') {
            // 이름이 안 맞는 ':'는 "bpm:150"처럼 남은 글에 그대로 둠
            let Some((len, found)) = names.suffix(&text[from..at]) else { continue };
            let (lo, hi, used) = TagRange::parse(&text[at + 1..])?;
            rest.push(&text[from..at - len]);
            tags.push(TagRange { names: found.to_vec(), lo, hi });
            from = at + 1 + used;
        }
        rest.push(&text[from..]);
        let mut filter = Filter { tags, ..Default::default() };
        // 남은 글을 이어 붙이면 "sc1트릴:24"가 sc14로 읽혀서 조각마다 따로 봄
        for part in rest.into_iter().filter(|p| !p.is_empty()) {
            filter = filter.and(Self::level_and_bpm(&keys(part)?)?)?;
        }
        (filter.level.is_some() || filter.bpm.is_some() || !filter.tags.is_empty()).then_some(filter)
    }

    /// 레벨 조건, BPM 조건 또는 둘을 이은 꼴
    fn level_and_bpm(keys: &str) -> Option<Filter> {
        let filter = |mode: Option<Mode>, level, bpm| Filter { modes: mode.into_iter().collect(), level, bpm, ..Default::default() };
        let Some(at) = keys.find("bpm") else {
            let (mode, level) = LevelQuery::parse_keys(keys)?;
            return Some(filter(mode, Some(level), None));
        };
        let (before, after) = (&keys[..at], &keys[at + 3..]);
        // BPM 뒤에 레벨 조건이 오면 첫 영문자부터, 모드로 시작하면 ("bpm150 4bsc14") 그 숫자부터 레벨
        let split = match after.find(|c: char| c.is_ascii_alphabetic()) {
            Some(p) if p > 0 && after[p..].starts_with('b') && matches!(after.as_bytes()[p - 1], b'4' | b'5' | b'6' | b'8') => p - 1,
            Some(p) => p,
            None => after.len(),
        };
        let (range, rest) = after.split_at(split);
        // 레벨 조건은 BPM 조건의 앞이나 뒤 한쪽에만
        let (mode, level) = match (before, rest) {
            ("", "") => (None, None),
            (l, "") | ("", l) => {
                let (mode, level) = LevelQuery::parse_keys(l)?;
                (mode, Some(level))
            }
            _ => return None,
        };
        let bpm = BpmRange::parse(range.strip_prefix(':').unwrap_or(range))?;
        Some(filter(mode, level, Some(bpm)))
    }

    fn has_patterns(&self) -> bool {
        self.level.is_some() || self.floor.is_some() || !self.tags.is_empty()
    }

    pub fn uses_mode_setting(&self) -> bool {
        self.modes.is_empty() && self.has_patterns()
    }

    /// 조건에 맞는 곡 인덱스와 패턴, BPM·작곡가만 있으면 패턴 None
    /// `mode`는 검색어에 모드가 없을 때 쓰는 설정 모드
    pub fn find(&self, songs: &[Song], mode: Mode, allow: impl Fn(usize) -> bool) -> Vec<(usize, Option<(Mode, Diff)>)> {
        let default = [mode];
        let modes = if self.modes.is_empty() { &default[..] } else { &self.modes };
        let mut hits = Vec::new();
        for (i, song) in songs.iter().enumerate() {
            if !self.bpm.is_none_or(|b| b.matches(song)) || !self.composers.iter().all(|ids| ids.contains(&song.id)) || !allow(i) {
                continue;
            }
            let key = dmpicker_nav::order_key(&song.name);
            if !self.has_patterns() {
                hits.push((key, i, None));
                continue;
            }
            for diff in Diff::ALL {
                for &mode in modes {
                    if song.level(mode, diff).is_some()
                        && self.level.is_none_or(|l| l.diff == diff && l.matches(song, mode))
                        && self.floor.is_none_or(|f| f.matches(song, mode, diff))
                        && self.tags.iter().all(|t| t.matches(song.pattern_tags(mode, diff)))
                    {
                        hits.push((key.clone(), i, Some((mode, diff))));
                    }
                }
            }
        }
        // 안정 정렬로 같은 곡의 난이도·모드 순서를 유지함
        hits.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| songs[a.1].name.cmp(&songs[b.1].name)));
        hits.into_iter().map(|(_, i, pattern)| (i, pattern)).collect()
    }
}
