//! 받은 곡 데이터(core·dynamic)로 만든 검색용 곡 목록

pub use dmpicker_update::{Difficulty as Diff, FlatCharts, Mode};

/// 패턴 하나의 특성 (이름, 0..=3)
pub type PatternTags = Vec<(String, u8)>;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Song {
    /// djmax.gg 숫자 곡 id (core.json `id`, 재킷 파일 이름과 같음)
    pub id: u32,
    pub name: String,
    pub composer: String,
    pub dlc: String,
    pub dlc_code: String,
    pub bpm: String,
    /// `bpm`의 최저·최고 BPM, 고정이면 둘이 같고 숫자가 아니면 None
    pub bpm_range: Option<(f32, f32)>,
    pub genres: Vec<String>,
    /// djmax.gg 검색 별칭 (core.json `segments`), 이미 compact 형태
    pub segments: Vec<String>,
    /// djmax.gg 작곡가 별칭 (core.json `composerKeys`)
    pub composer_keys: Vec<String>,
    /// segment 중 djmax.gg 태그 (core.json `tags`: 팩 이름, 장르)
    /// 곡이 속한 그룹이지 곡 자체의 별칭은 아님, 같이 쓰는 곡이 적어도 마찬가지
    pub tags: Vec<String>,
    /// djmax.gg의 곡 자체 이름 (core.json `names`: 읽는 법, 별명)
    /// 같이 쓰는 곡이 많아도 항상 곡 자체의 별칭 (DIE IN과 아티스트 DIEIN 둘 다 "다인")
    pub names: Vec<String>,
    /// 내 키워드, djmax.gg 데이터엔 없고 앱이 따로 읽어 채움
    pub user_keys: Vec<String>,
    /// 패턴이 있으면 `[mode][diff]` 레벨
    /// `Some(0)`은 패턴은 있는데 레벨이 미정
    pub levels: [[Option<u8>; 4]; 4],
    /// 서열표 난이도 `[mode][diff]` (dynamic.json `floor`, 소수 한 자리), 모든 SC와 일부 NM·HD·MX에 있음
    pub floors: [[Option<f32>; 4]; 4],
    /// 패턴 특성 `[mode][diff]` (특성 이름, 0..=3), 평가가 없는 패턴은 None
    pub pattern_tags: [[Option<PatternTags>; 4]; 4],
    pub flat_charts: Option<FlatCharts>,
}

impl Song {
    #[inline]
    pub fn level(&self, mode: Mode, diff: Diff) -> Option<u8> {
        self.levels[mode.index()][diff.index()]
    }

    #[inline]
    pub fn floor(&self, mode: Mode, diff: Diff) -> Option<f32> {
        self.floors[mode.index()][diff.index()]
    }

    #[inline]
    pub fn pattern_tags(&self, mode: Mode, diff: Diff) -> Option<&[(String, u8)]> {
        self.pattern_tags[mode.index()][diff.index()].as_deref()
    }

    /// 평면 채보가 있으면 그 곡의 페이지 이름
    pub fn flat_chart(&self, mode: Mode, diff: Diff) -> Option<&str> {
        self.flat_charts.as_ref().filter(|f| f.charts.contains(&(mode, diff))).map(|f| f.slug.as_str())
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Catalog {
    pub songs: Vec<Song>,
}

/// "142"나 변속곡의 "116~155"에서 최저·최고 BPM
fn bpm_range(bpm: &str) -> Option<(f32, f32)> {
    let mut range: Option<(f32, f32)> = None;
    for part in bpm.split('~') {
        let b = part.trim().parse::<f32>().ok().filter(|b| b.is_finite() && *b > 0.0)?;
        range = Some(range.map_or((b, b), |(lo, hi)| (lo.min(b), hi.max(b))));
    }
    range
}

impl Catalog {
    /// 검증된 곡 정보와 패턴을 검색용 곡으로 변환
    pub fn from_feed(
        core: &dmpicker_update::Core,
        dynamic: &dmpicker_update::Dynamic,
    ) -> Result<Self, String> {
        if core.songs.len() != dynamic.patterns.len()
            || core
                .songs
                .iter()
                .any(|s| !dynamic.patterns.contains_key(&s.id))
        {
            return Err("feed song ids mismatch".into());
        }
        let strings = |values: &[String]| {
            values
                .iter()
                .filter(|s| !s.is_empty() && s.as_str() != "$undefined")
                .cloned()
                .collect()
        };
        let songs = core
            .songs
            .iter()
            .map(|s| {
                if s.name.trim().is_empty() || s.name == "$undefined" {
                    return Err(format!("id {}: missing song name", s.id));
                }
                let mut levels = [[None; 4]; 4];
                let mut floors = [[None; 4]; 4];
                for ((levels, floors), mode) in
                    levels.iter_mut().zip(&mut floors).zip(Mode::ALL)
                {
                    for ((level, floor), difficulty) in
                        levels.iter_mut().zip(floors).zip(Diff::ALL)
                    {
                        if let Some(pattern) = dynamic.pattern(dmpicker_update::PatternKey {
                            id: s.id,
                            mode,
                            difficulty,
                        }) {
                            // 레벨 미정 패턴도 고를 수 있게 칸은 남김
                            *level = Some(pattern.level.unwrap_or(0));
                            *floor = pattern.floor.map(|f| f as f32).filter(|f| *f > 0.0);
                        }
                    }
                }
                let mut pattern_tags: [[Option<PatternTags>; 4]; 4] = Default::default();
                for info in dynamic.pattern_info.get(&s.id).into_iter().flatten() {
                    // 특성이 하나도 없으면 아직 평가 안 된 패턴
                    if info.tags.is_empty() {
                        continue;
                    }
                    pattern_tags[info.mode.index()][info.difficulty.index()] =
                        Some(info.tags.iter().map(|(name, &v)| (name.clone(), v)).collect());
                }
                Ok(Song {
                    id: s.id,
                    name: s.name.clone(),
                    composer: s.composer.clone(),
                    dlc: s.dlc.clone(),
                    dlc_code: s.dlc_code.clone(),
                    bpm: s.bpm.clone(),
                    bpm_range: bpm_range(&s.bpm),
                    genres: strings(&s.genres),
                    segments: strings(&s.segments),
                    composer_keys: strings(&s.composer_keys),
                    tags: strings(&s.tags),
                    names: strings(&s.names),
                    user_keys: Vec::new(),
                    levels,
                    floors,
                    pattern_tags,
                    flat_charts: dynamic.flat_charts.get(&s.id).cloned(),
                })
            })
            .collect::<Result<Vec<_>, String>>()?;
        Ok(Self { songs })
    }
}
