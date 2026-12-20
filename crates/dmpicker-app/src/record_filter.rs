//! 기록 조건·정렬과 필터 시트의 입력 상태

use std::cmp::Ordering;

use dmpicker_search::{Diff, Mode, Song};
use serde_json::{json, Value};

use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Input::KeyboardAndMouse::{VIRTUAL_KEY, VK_BACK, VK_DELETE, VK_END, VK_HOME, VK_LEFT, VK_RIGHT};

use crate::edit::Editor;
use crate::sys;
use crate::varchive::{valid_rate, Cache};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Sort {
    #[default]
    Title,
    Level,
    Floor,
    Bpm,
    Rate,
}

impl Sort {
    pub const ALL: [Self; 5] = [Self::Title, Self::Level, Self::Floor, Self::Bpm, Self::Rate];

    pub fn label(self) -> &'static str {
        ["제목", "레벨", "서열", "BPM", "레이트"][self as usize]
    }

    fn key(self) -> &'static str {
        ["title", "level", "floor", "bpm", "rate"][self as usize]
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Direction {
    #[default]
    Ascending,
    Descending,
}

impl Direction {
    fn apply(self, order: Ordering) -> Ordering {
        if self == Self::Descending { order.reverse() } else { order }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Play {
    #[default]
    All,
    Missing,
    NoMaxCombo,
    NoPerfect,
}

impl Play {
    pub const ALL: [Self; 4] = [Self::All, Self::Missing, Self::NoMaxCombo, Self::NoPerfect];

    pub fn label(self) -> &'static str {
        ["전체", "기록 없음", "MAX COMBO 아님", "PERFECT 아님"][self as usize]
    }

    fn key(self) -> &'static str {
        ["all", "missing", "no_max_combo", "no_perfect"][self as usize]
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Options {
    pub sort: Sort,
    pub direction: Direction,
    pub lower: Option<f64>,
    pub upper: Option<f64>,
    pub play: Play,
}

pub type PatternRef<'a> = (&'a Song, Mode, Diff);

impl Options {
    pub fn from_json(value: &Value) -> Self {
        let mut options = Self {
            sort: Sort::ALL.into_iter().find(|s| value["sort"].as_str() == Some(s.key())).unwrap_or_default(),
            direction: if value["direction"].as_str() == Some("descending") {
                Direction::Descending
            } else {
                Direction::Ascending
            },
            lower: value["lower"].as_f64().filter(|s| valid_rate(*s)),
            upper: value["upper"].as_f64().filter(|s| valid_rate(*s)),
            play: Play::ALL.into_iter().find(|s| value["play"].as_str() == Some(s.key())).unwrap_or_default(),
        };
        options.normalize(Bound::Lower);
        options
    }

    pub fn json(&self) -> Value {
        let direction = if self.direction == Direction::Ascending {
            "ascending"
        } else {
            "descending"
        };
        json!({
            "sort": self.sort.key(), "direction": direction,
            "lower": self.lower, "upper": self.upper, "play": self.play.key(),
        })
    }

    pub fn active(&self) -> bool {
        self.lower.is_some() || self.upper.is_some() || self.play != Play::All
    }

    pub fn reset(&mut self) -> bool {
        let changed = self.active();
        self.lower = None;
        self.upper = None;
        self.play = Play::All;
        changed
    }

    pub fn effective_sort(&self, cache: &Cache) -> (Sort, Direction) {
        if self.sort == Sort::Rate && !cache.connected() {
            (Sort::Title, Direction::Ascending)
        } else {
            (self.sort, self.direction)
        }
    }

    pub fn select_sort(&mut self, sort: Sort) {
        self.direction = if self.sort == sort && self.direction == Direction::Ascending {
            Direction::Descending
        } else {
            Direction::Ascending
        };
        self.sort = sort;
    }

    pub fn bound(&self, bound: Bound) -> Option<f64> {
        match bound {
            Bound::Lower => self.lower,
            Bound::Upper => self.upper,
        }
    }

    pub fn set_bound(&mut self, bound: Bound, value: Option<f64>) -> bool {
        let before = *self;
        let value = value.filter(|s| valid_rate(*s));
        match bound {
            Bound::Lower => self.lower = value,
            Bound::Upper => self.upper = value,
        }
        self.normalize(bound);
        before != *self
    }

    pub fn step_rate(&mut self, bound: Bound, delta: i32) -> bool {
        // 빈 칸은 제한 없음과 같은 끝값에서 시작
        let from = self.bound(bound).unwrap_or(match bound {
            Bound::Lower => 0.0,
            Bound::Upper => 100.0,
        });
        // 칠 수 있는 자리인 소수 둘째 자리에서 반올림, 안 하면 32.3 - 1이 31.299999999999997로 보임
        let next = (((from + delta as f64) * 100.0).round() / 100.0).clamp(0.0, 100.0);
        next != from && self.set_bound(bound, Some(next))
    }

    /// 범위가 뒤집히면 `kept` 쪽 값으로 반대쪽을 맞춤
    fn normalize(&mut self, kept: Bound) {
        if let (Some(lower), Some(upper)) = (self.lower, self.upper) {
            if lower > upper {
                match kept {
                    Bound::Lower => self.upper = Some(lower),
                    Bound::Upper => self.lower = Some(upper),
                }
            }
        }
    }

    pub fn allows(&self, (song, mode, diff): PatternRef<'_>, cache: &Cache) -> bool {
        // 아직 못 받은 모드는 기록 없음으로 판정하지 않음
        if !self.active() || !cache.known(mode) {
            return true;
        }
        if song.level(mode, diff).is_none() {
            return false;
        }
        let record = cache.record(song.id, mode, diff);
        if (self.lower.is_some() || self.upper.is_some()) && !record.is_some_and(|r| {
            self.lower.is_none_or(|lo| r.score >= lo) && self.upper.is_none_or(|hi| r.score <= hi)
        }) {
            return false;
        }
        match self.play {
            Play::All => true,
            Play::Missing => record.is_none(),
            Play::NoMaxCombo => record.is_none_or(|r| !r.max_combo),
            Play::NoPerfect => record.is_none_or(|r| r.score < 100.0),
        }
    }

    /// `title`은 두 줄의 제목 순서, 비교마다 제목 키를 만들면 넓은 검색에서 정렬이 느려서 부르는 쪽이 미리 매긴 순번으로 줌
    pub fn compare(&self, a: PatternRef<'_>, b: PatternRef<'_>, title: Ordering, cache: &Cache) -> Ordering {
        let (sort, direction) = self.effective_sort(cache);
        let number = |pattern: PatternRef<'_>| -> Option<(f64, f64)> {
            let (song, mode, diff) = pattern;
            match sort {
                Sort::Title => None,
                Sort::Level => song.level(mode, diff).filter(|&l| l != 0).map(|l| (l as f64, 0.0)),
                Sort::Floor => song.floor(mode, diff).filter(|f| f.is_finite()).map(|f| (f as f64, 0.0)),
                Sort::Bpm => song.bpm_range.filter(|(lo, hi)| lo.is_finite() && hi.is_finite()).map(|(lo, hi)| (hi as f64, lo as f64)),
                Sort::Rate => song.level(mode, diff).and_then(|_| cache.record(song.id, mode, diff)).map(|r| (r.score, 0.0)),
            }
        };
        let primary = if sort == Sort::Title {
            direction.apply(title)
        } else {
            match (number(a), number(b)) {
                (Some(a), Some(b)) => direction.apply(a.0.total_cmp(&b.0).then_with(|| a.1.total_cmp(&b.1))),
                (Some(_), None) => Ordering::Less,
                (None, Some(_)) => Ordering::Greater,
                (None, None) => Ordering::Equal,
            }
        };
        primary.then(title).then_with(|| a.2.cmp(&b.2)).then_with(|| a.1.cmp(&b.1))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Bound {
    Lower,
    Upper,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Control {
    Reset,
    Sort(Sort),
    Token,
    Refresh,
    Rate(Bound),
    Play(Play),
}

impl Control {
    pub fn row(self) -> usize {
        match self {
            Self::Reset => 0,
            Self::Sort(_) => 1,
            Self::Token | Self::Refresh => 2,
            Self::Rate(_) => 3,
            Self::Play(_) => 4,
        }
    }
}

pub struct Choice {
    pub control: Control,
    pub text: String,
    enabled: bool,
    selected: bool,
}

pub struct SheetRow {
    pub label: &'static str,
    pub choices: Vec<Choice>,
}

#[derive(Default)]
pub struct FilterInput {
    pub focus: Option<Control>,
    pub rate_edit: Option<RateEdit>,
}

pub struct RateEdit {
    pub bound: Bound,
    pub edit: Editor,
}

impl FilterInput {
    pub fn enabled(control: Control, options: &Options, cache: &Cache) -> bool {
        match control {
            Control::Reset => options.active(),
            Control::Refresh => cache.connected() && !cache.loading,
            Control::Sort(Sort::Rate) | Control::Rate(_) | Control::Play(_) => cache.connected(),
            _ => true,
        }
    }

    pub fn rows(&self, options: &Options, cache: &Cache) -> Vec<SheetRow> {
        let choice = |control, text: String, selected| Choice { control, text, selected, enabled: Self::enabled(control, options, cache) };
        // 닉네임은 기록과 같이 와서 첫 조회가 끝나야 앎
        let member = match (cache.connected(), cache.nickname.as_str()) {
            (false, _) => "기록 연동",
            (true, "") => "조회 토큰",
            (true, nickname) => nickname,
        };
        let mut archive = vec![choice(Control::Token, member.into(), false)];
        if cache.connected() {
            archive.push(choice(Control::Refresh, "새로고침".into(), false));
        }
        let (sort, _) = options.effective_sort(cache);
        vec![
            SheetRow { label: "필터", choices: vec![choice(Control::Reset, "초기화".into(), false)] },
            SheetRow { label: "정렬", choices: Sort::ALL.map(|s| choice(Control::Sort(s), s.label().into(), s == sort)).into() },
            SheetRow { label: "V-Archive 기록", choices: archive },
            SheetRow { label: "레이트", choices: [Bound::Lower, Bound::Upper].map(|b| choice(Control::Rate(b), self.rate_text(b, options), false)).into() },
            SheetRow { label: "기록 상태", choices: Play::ALL.map(|p| choice(Control::Play(p), p.label().into(), p == options.play)).into() },
        ]
    }

    pub fn rate_text(&self, bound: Bound, options: &Options) -> String {
        if let Some(edit) = self.rate_edit.as_ref().filter(|e| e.bound == bound) {
            edit.edit.text().to_owned()
        } else {
            options.bound(bound).map(|n| n.to_string()).unwrap_or_default()
        }
    }

    pub fn begin_rate(&mut self, bound: Bound, options: &Options) {
        let mut edit = Editor::default();
        edit.insert(&options.bound(bound).map(|n| n.to_string()).unwrap_or_default());
        edit.select_all();
        self.focus = Some(Control::Rate(bound));
        self.rate_edit = Some(RateEdit { bound, edit });
    }

    pub fn commit_rate(&mut self, options: &mut Options) -> bool {
        let Some(edit) = self.rate_edit.take() else {
            return false;
        };
        let text = edit.edit.text().trim();
        if text.is_empty() {
            return options.set_bound(edit.bound, None);
        }
        let Some(value) = text.parse::<f64>().ok().filter(|r| valid_rate(*r)) else {
            return false;
        };
        options.set_bound(edit.bound, Some(value))
    }

    pub fn insert_rate(&mut self, text: &str) {
        if let Some(field) = &mut self.rate_edit {
            insert_rate(&mut field.edit, text);
        }
    }

    pub fn step_rate(&mut self, bound: Bound, delta: i32, options: &mut Options) -> bool {
        if let Some(field) = &self.rate_edit {
            let mut draft = *options;
            let text = field.edit.text().trim();
            if text.is_empty() {
                draft.set_bound(bound, None);
            } else if let Some(value) = text.parse::<f64>().ok().filter(|r| valid_rate(*r)) {
                draft.set_bound(bound, Some(value));
            }
            draft.step_rate(bound, delta);
            self.begin_rate(bound, &draft);
            return false;
        }
        options.step_rate(bound, delta)
    }

    pub fn move_row(&mut self, delta: i32, options: &Options, cache: &Cache) {
        let rows = self.rows(options, cache);
        let start = match self.focus {
            Some(control) => control.row() as i32,
            None if delta > 0 => Control::Reset.row() as i32,
            None => rows.len() as i32,
        };
        let mut at = start + delta.signum();
        while (0..rows.len() as i32).contains(&at) {
            let row = &rows[at as usize];
            if let Some(choice) = row.choices.iter().find(|c| c.enabled && c.selected).or_else(|| row.choices.iter().find(|c| c.enabled)) {
                self.focus = Some(choice.control);
                break;
            }
            at += delta.signum();
        }
    }

    pub fn adjacent(&self, delta: i32, options: &Options, cache: &Cache) -> Option<Control> {
        let focus = self.focus?;
        let rows = self.rows(options, cache);
        let choices: Vec<_> = rows[focus.row()].choices.iter().filter(|c| c.enabled).map(|c| c.control).collect();
        let at = choices.iter().position(|&c| c == focus)? as i32;
        choices.get((at + delta).rem_euclid(choices.len() as i32) as usize).copied()
    }
}

pub(crate) fn insert_rate(edit: &mut Editor, text: &str) {
    // 공백만 붙여넣어도 선택한 숫자가 지워지지 않게 함
    if text.is_empty() {
        return;
    }
    let old = edit.text();
    let (a, b) = edit.selection().unwrap_or((edit.caret(), edit.caret()));
    let candidate = format!("{}{text}{}", &old[..a], &old[b..]);
    if rate_draft(&candidate) {
        edit.insert(text);
    }
}

pub(crate) fn rate_key(edit: &mut Editor, hwnd: HWND, vk: VIRTUAL_KEY, ctrl: bool, shift: bool) -> bool {
    match vk {
        VK_LEFT => edit.left(ctrl, shift),
        VK_RIGHT => edit.right(ctrl, shift),
        VK_HOME => edit.home(shift),
        VK_END => edit.end(shift),
        VK_BACK => {
            edit.backspace(ctrl);
        }
        VK_DELETE => {
            edit.delete(ctrl);
        }
        _ if ctrl && !shift => match vk.0 as u8 {
            b'A' => edit.select_all(),
            b'C' | b'X' => {
                if !edit.selected().is_empty() && sys::set_clipboard_text(hwnd, edit.selected()) && vk.0 as u8 == b'X' {
                    edit.delete_selection();
                }
            }
            b'V' => {
                if let Some(text) = sys::clipboard_text(hwnd) {
                    insert_rate(edit, text.trim());
                }
            }
            _ => return false,
        },
        _ => return false,
    }
    true
}

/// 입력 도중엔 빈 칸이나 점 하나도 허용
pub(crate) fn rate_draft(text: &str) -> bool {
    let (int, frac) = text.split_once('.').unwrap_or((text, ""));
    int.len() <= 3 && frac.len() <= 2 && int.bytes().chain(frac.bytes()).all(|b| b.is_ascii_digit())
        && (text.is_empty() || text == "." || text.parse::<f64>().is_ok_and(valid_rate))
}
