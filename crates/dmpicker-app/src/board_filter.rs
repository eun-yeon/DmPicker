//! 성과표 필터: 검색바 오른쪽 버튼 위로 메뉴가 뜨고, 줄마다 옆에 고르는 판이 뜸
//! 안 고른 종류는 다 보임, 한 종류에서 여럿을 고르면 하나라도 맞는 채보가 남고 종류끼리는 모두 맞아야 남음

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use dmpicker_search::{Diff, Song};
use windows::core::Result;
use windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F;

use crate::anim::Tween;
use crate::catalog::DlcPack;
use crate::gfx::{alpha_step, rect, white, DISABLED, FILL_HOVER, TEXT};
use crate::playlist::Library;
use crate::popup::{self, lay, Paint};
use crate::recent_filter::{above, beside_rect, draw_line, draw_more, draw_row, highlight, nth_row, row_at, row_rect, rows_h, Flyouts, Opener, EDGE, GAP, MENU_W, STEP};
use crate::side::inside;
use crate::upload::Chart;

/// 이름, SC인지, 가장 낮은 레벨과 가장 높은 레벨
const LEVELS: [(&str, bool, [u8; 2]); 6] =
    [("SC 11~15", true, [11, 15]), ("SC 6~10", true, [6, 10]), ("SC 1~5", true, [1, 5]), ("패드 12~15", false, [12, 15]), ("패드 6~11", false, [6, 11]), ("패드 1~5", false, [1, 5])];
/// 판의 줄과 메뉴에 적는 이름
const NOTES: [(&str, &str); 2] = [("메모 있는 채보", "메모"), ("키워드 있는 곡", "키워드")];
/// 이름에 번호가 붙어 이어지는 팩, 새 팩이 나와도 같은 묶음에 듦
const SERIES: [(&str, &str); 4] = [("VS", "V STAGE"), ("VL", "V LIBERTY"), ("VE", "V EXTENSION"), ("PLI", "SPECIAL")];
const GROUPS: [(&str, &[&str]); 7] = [
    ("기본", &["RV", "R"]),
    ("TECHNIKA", &["TQ", "T3", "T2", "T1"]),
    ("CLASSIC", &["ES", "TR", "BS", "CE"]),
    ("PORTABLE", &["P3", "P2", "P1"]),
    ("COLLAB - RHYTHM", &["ARC", "CHU", "CY", "DM", "EZ2", "GC", "MD", "OGK"]),
    ("COLLAB - VARIETY", &["BA", "DNF", "ESTI", "FAL", "GF", "GG", "MAP", "NXN", "TEK"]),
    ("SPECIAL", &["CP"]),
];

/// 레벨과 메모 판의 폭
const NARROW: f32 = 136.0;
/// 필터 초기화 줄, 위 구분선 위아래로 `EDGE`씩 띄움
const RESET_Y: f32 = rows_h(Flyout::ALL.len()) + 1.0 + EDGE;
const MENU_H: f32 = RESET_Y + STEP;

/// 메뉴 줄에 머무르면 옆에 뜨는 판
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Flyout {
    Levels,
    Packs,
    Notes,
}

impl Flyout {
    pub const ALL: [Self; 3] = [Self::Levels, Self::Packs, Self::Notes];
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Part {
    Button,
    /// 판 빈 곳, 눌러도 안 닫힘
    Body,
    /// 옆에 판이 뜨는 줄
    More(Flyout),
    Reset,
    /// 옆 판의 줄, 0은 그 종류를 다 보는 줄
    Side(Flyout, usize),
    /// 팩 묶음에서 뜬 판의 줄, 0은 그 묶음을 다 보는 줄
    Pack(usize, usize),
}

/// 떠 있는 판
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Panel {
    Menu,
    Side(Flyout),
    Packs(usize),
}

impl Panel {
    fn part(self, i: usize) -> Part {
        match self {
            Self::Menu => Flyout::ALL.get(i).map_or(Part::Reset, |&f| Part::More(f)),
            Self::Side(f) => Part::Side(f, i),
            Self::Packs(g) => Part::Pack(g, i),
        }
    }

    fn width(self) -> f32 {
        if matches!(self, Self::Side(Flyout::Levels | Flyout::Notes)) { NARROW } else { MENU_W }
    }

    /// 판 왼쪽 위에서 본 줄 자리
    fn row(self, i: usize, s: f32) -> D2D_RECT_F {
        if self.part(i) == Part::Reset { row_rect(RESET_Y, MENU_W, s) } else { nth_row(i, self.width(), s) }
    }
}

#[derive(Clone, Default, PartialEq, Debug)]
struct Filter {
    levels: BTreeSet<usize>,
    /// 고른 묶음마다 고른 팩 코드, 비어 있으면 묶음 전체
    packs: BTreeMap<String, BTreeSet<String>>,
    notes: BTreeSet<usize>,
}

#[derive(PartialEq)]
struct Group {
    name: String,
    /// 코드와 이름
    packs: Vec<(String, String)>,
}

/// `pack`이 드는 묶음, 모르는 팩은 제 이름으로 따로 섬
fn group_name(pack: &DlcPack) -> &str {
    let listed = GROUPS.iter().find(|(_, codes)| codes.contains(&pack.code.as_str()));
    let series = || SERIES.iter().find(|(head, _)| pack.code.starts_with(head)).map(|(_, name)| *name);
    listed.map(|(name, _)| *name).or_else(series).unwrap_or(&pack.name)
}

pub struct Menu {
    filter: Filter,
    /// 고른 게 바뀔 때마다 늘어남
    pub rev: u32,
    pub button: Opener,
    groups: Vec<Group>,
    side: Flyouts<Flyout>,
    packs: Flyouts<usize>,
    /// 줄마다 글이 밝은 정도와 체크
    looks: HashMap<Part, [Tween; 2]>,
}

impl Menu {
    pub fn new(place: popup::Place) -> Self {
        Self { filter: Filter::default(), rev: 0, button: Opener::new(place), groups: Vec::new(), side: Flyouts::new(Flyout::ALL), packs: Flyouts::new([]), looks: HashMap::new() }
    }

    /// `packs`는 게임 차례, 묶음은 첫 팩의 차례로 놓임
    pub fn load(&mut self, packs: Vec<DlcPack>) {
        let mut groups: Vec<Group> = Vec::new();
        for pack in packs {
            let (name, pack) = (group_name(&pack).to_owned(), (pack.code, pack.name));
            match groups.iter_mut().find(|g| g.name == name) {
                Some(group) => group.packs.push(pack),
                None => groups.push(Group { name, packs: vec![pack] }),
            }
        }
        // 있던 팩에 곡만 늘었으면 떠 있던 판을 그대로 둠
        if self.groups != groups {
            self.packs = Flyouts::new(0..groups.len());
            self.groups = groups;
        }
    }

    fn active(&self) -> bool {
        self.filter != Filter::default()
    }

    fn change(&mut self, by: impl FnOnce(&mut Filter)) {
        let was = self.filter.clone();
        by(&mut self.filter);
        self.rev += (self.filter != was) as u32;
    }

    /// 메모나 키워드 하나만 고름 (`NOTES` 차례)
    pub fn only_note(&self) -> Option<usize> {
        let f = &self.filter;
        if f.levels.is_empty() && f.packs.is_empty() && f.notes.len() == 1 { f.notes.first().copied() } else { None }
    }

    /// 남길 채보를 가림, 채보의 레벨도 받음
    pub fn keeper<'a>(&'a self, library: &'a Library) -> impl Fn(Chart, &Song, u8) -> bool + 'a {
        let f = &self.filter;
        let codes: HashSet<_> = self.all_chosen().map(|(code, _)| code.as_str()).collect();
        move |chart, song, level| {
            let fits = |&i: &usize| {
                let (_, sc, [low, high]) = LEVELS[i];
                sc == (chart.diff == Diff::SC) && (low..=high).contains(&level)
            };
            let noted = |&i: &usize| if i == 0 { library.memo(chart.song, chart.mode, chart.diff).is_some() } else { !song.user_keys.is_empty() };
            (f.levels.is_empty() || f.levels.iter().any(fits)) && (codes.is_empty() || codes.contains(song.dlc_code.as_str())) && (f.notes.is_empty() || f.notes.iter().any(noted))
        }
    }

    /// 묶음 `g`에서 고른 팩
    fn chosen(&self, g: usize) -> impl Iterator<Item = &(String, String)> {
        let codes = self.filter.packs.get(&self.groups[g].name);
        self.groups[g].packs.iter().filter(move |(code, _)| codes.is_some_and(|codes| codes.is_empty() || codes.contains(code)))
    }

    fn all_chosen(&self) -> impl Iterator<Item = &(String, String)> {
        (0..self.groups.len()).flat_map(|g| self.chosen(g))
    }

    /// 메뉴 줄에 적는 고른 것, 여럿이면 개수
    fn value(&self, f: Flyout) -> String {
        let names: Vec<_> = match f {
            Flyout::Levels => self.filter.levels.iter().map(|&i| LEVELS[i].0).collect(),
            Flyout::Packs => self.all_chosen().map(|(_, name)| name.as_str()).collect(),
            Flyout::Notes => self.filter.notes.iter().map(|&i| NOTES[i].1).collect(),
        };
        match names[..] {
            [] => "전체".into(),
            [one] => one.into(),
            _ => format!("{}개", names.len()),
        }
    }

    fn rows(&self, panel: Panel) -> usize {
        match panel {
            Panel::Menu => Flyout::ALL.len() + 1,
            Panel::Side(Flyout::Levels) => 1 + LEVELS.len(),
            Panel::Side(Flyout::Packs) => 1 + self.groups.len(),
            Panel::Side(Flyout::Notes) => 1 + NOTES.len(),
            Panel::Packs(g) => 1 + self.groups[g].packs.len(),
        }
    }

    fn name(&self, part: Part) -> String {
        match part {
            Part::More(Flyout::Levels) => "레벨".into(),
            Part::More(Flyout::Packs) => "DLC".into(),
            Part::More(Flyout::Notes) => "메모와 키워드".into(),
            Part::Reset => "필터 초기화".into(),
            Part::Side(Flyout::Levels, 0) => "모든 레벨".into(),
            Part::Side(Flyout::Packs, 0) => "모든 DLC".into(),
            Part::Side(Flyout::Notes, 0) => "모든 채보".into(),
            Part::Side(Flyout::Levels, i) => LEVELS[i - 1].0.into(),
            Part::Side(Flyout::Packs, i) => self.groups[i - 1].name.clone(),
            Part::Side(Flyout::Notes, i) => NOTES[i - 1].0.into(),
            Part::Pack(g, 0) => format!("모든 {}", self.groups[g].name),
            Part::Pack(g, i) => self.groups[g].packs[i - 1].1.clone(),
            Part::Button | Part::Body => String::new(),
        }
    }

    /// 줄의 글이 밝은지와 체크가 있는지, 목록에 나오는 것과 맨 위 줄이 밝음
    fn state(&self, part: Part) -> [bool; 2] {
        let f = &self.filter;
        let pick = |chosen: &BTreeSet<usize>, i: usize| match i {
            0 => [true, chosen.is_empty()],
            _ => [chosen.is_empty() || chosen.contains(&(i - 1)), chosen.contains(&(i - 1))],
        };
        match part {
            Part::Reset => [self.active(), false],
            Part::Side(Flyout::Levels, i) => pick(&f.levels, i),
            Part::Side(Flyout::Notes, i) => pick(&f.notes, i),
            Part::Side(Flyout::Packs, 0) => [true, f.packs.is_empty()],
            Part::Side(Flyout::Packs, i) => {
                let on = f.packs.contains_key(&self.groups[i - 1].name);
                [f.packs.is_empty() || on, on]
            }
            Part::Pack(g, i) => {
                let codes = f.packs.get(&self.groups[g].name);
                let whole = codes.is_some_and(BTreeSet::is_empty);
                let Some(i) = i.checked_sub(1) else { return [true, whole] };
                let on = codes.is_some_and(|codes| codes.contains(&self.groups[g].packs[i].0));
                [f.packs.is_empty() || whole || on, on]
            }
            _ => [true, false],
        }
    }

    /// 켜고 끄는 줄 모두
    pub fn picks(&self) -> Vec<Part> {
        let sides = Flyout::ALL.into_iter().flat_map(|f| (0..self.rows(Panel::Side(f))).map(move |i| Part::Side(f, i)));
        let packs = (0..self.groups.len()).flat_map(|g| (0..self.rows(Panel::Packs(g))).map(move |i| Part::Pack(g, i)));
        sides.chain(packs).chain([Part::Reset]).collect()
    }

    /// 팩이 여럿인 묶음의 줄이면 그 묶음, 눌러도 옆 판만 뜸
    fn group(&self, part: Part) -> Option<usize> {
        let Part::Side(Flyout::Packs, i) = part else { return None };
        i.checked_sub(1).filter(|&g| self.groups[g].packs.len() > 1)
    }

    pub fn set_open(&mut self, open: bool) {
        if !self.button.set_open(open) {
            return;
        }
        if open {
            // 닫혀 있던 동안 달라진 줄은 열자마자 그 모습
            self.looks.clear();
        } else {
            self.show(None);
        }
    }

    /// 여닫던 메뉴를 움직임 없이 닫음
    pub fn rest(&mut self) {
        self.button.reset(self.active());
        self.side = Flyouts::new(Flyout::ALL);
        self.packs = Flyouts::new(0..self.groups.len());
    }

    /// Esc, 옆 판부터 하나씩 닫음, 닫을 게 없으면 거짓
    pub fn back(&mut self) -> bool {
        if self.packs.current.is_some() {
            self.packs.show(None);
        } else if self.side.current.is_some() {
            self.show(None);
        } else if self.button.open {
            self.set_open(false);
        } else {
            return false;
        }
        true
    }

    fn show(&mut self, to: Option<Flyout>) {
        self.side.show(to);
        self.drop_packs();
    }

    /// DLC 판이 없으면 거기서 뜬 판도 없음
    fn drop_packs(&mut self) {
        if self.side.current != Some(Flyout::Packs) {
            self.packs.show(None);
        }
    }

    fn settled(&self) -> bool {
        !self.side.moving() && !self.packs.moving() && self.looks.values().flatten().all(Tween::done)
    }

    pub fn moving(&self) -> bool {
        self.button.moving() || !self.settled()
    }

    pub fn step(&mut self, dt: f32, s: f32) {
        if self.button.shown().is_some() {
            for part in self.picks() {
                let to = self.state(part);
                for (look, on) in self.looks.entry(part).or_insert_with(|| to.map(|on| Tween::new(on as u8 as f32))).iter_mut().zip(to) {
                    look.go(on as u8 as f32, popup::QUICK_SECS, popup::QUICK_EASE);
                }
            }
        }
        self.button.step(dt, self.active(), self.settled(), s);
        if let Some(to) = self.side.due() {
            self.show(to);
        }
        if let Some(to) = self.packs.due() {
            self.packs.show(to);
        }
    }

    /// `bar`는 버튼까지 덮는 자리
    fn place(&self, panel: Panel, bar: D2D_RECT_F, s: f32) -> D2D_RECT_F {
        let beside = |of| beside_rect(self.place(of, bar, s), (panel.width(), rows_h(self.rows(panel))), s);
        match panel {
            Panel::Menu => above(bar, MENU_H, s),
            Panel::Side(_) => beside(Panel::Menu),
            Panel::Packs(g) => {
                let (from, r) = (Panel::Side(Flyout::Packs), beside(Panel::Side(Flyout::Packs)));
                // 첫 줄이 묶음 줄 옆에 옴, 아래가 넘치는 판은 DLC 판과 아래를 맞춤
                let top = self.place(from, bar, s).top + from.row(g + 1, s).top - from.row(0, s).top;
                let up = (r.top - top).max(0.0);
                rect(r.left, r.top - up, r.right, r.bottom - up)
            }
        }
    }

    /// 조금이라도 보이는 판의 자리와 불투명도, 뒤가 위에 뜸
    /// 사라지는 앞 판이 새 판을 덮어 못 누르는 일이 없게, 떠 있는 판이 뒤에 옴
    pub fn panels(&self, bar: D2D_RECT_F, s: f32) -> Vec<(Panel, D2D_RECT_F, f32)> {
        let menu = self.button.shown().map(|alpha| (Panel::Menu, alpha));
        let (mut sides, mut packs) = (Flyout::ALL, Vec::from_iter(0..self.groups.len()));
        sides.sort_by_key(|&f| self.side.current == Some(f));
        packs.sort_by_key(|&g| self.packs.current == Some(g));
        let sides = sides.into_iter().filter_map(|f| Some((Panel::Side(f), self.side.alpha(f)?)));
        let packs = packs.into_iter().filter_map(|g| Some((Panel::Packs(g), self.packs.alpha(g)?)));
        menu.into_iter().chain(sides).chain(packs).map(|(panel, alpha)| (panel, self.place(panel, bar, s), alpha)).collect()
    }

    pub fn hit(&self, at: (f32, f32), bar: D2D_RECT_F, s: f32) -> Option<Part> {
        if self.button.beads.hit(at, s).is_some() {
            return Some(Part::Button);
        }
        // 사라지는 판도 다 사라질 때까지 뒤를 막음
        let (panel, r, _) = self.panels(bar, s).into_iter().rev().find(|(_, r, _)| inside(r, at))?;
        let live = match panel {
            Panel::Menu => true,
            Panel::Side(f) => self.side.current == Some(f),
            Panel::Packs(g) => self.packs.current == Some(g),
        };
        // 줄 사이도 가까운 줄로 침, 오갈 때 강조가 끊기지 않음
        let (y, half) = (at.1 - r.top, EDGE / 2.0 * s);
        let row = match panel {
            Panel::Menu => (0..self.rows(panel)).find(|&i| {
                let r = panel.row(i, s);
                (r.top - half..r.bottom + half).contains(&y)
            }),
            _ => Some(row_at(r, at.1, self.rows(panel), s)),
        };
        let part = row.filter(|_| live && self.button.open).map(|i| panel.part(i));
        Some(part.filter(|&part| part != Part::Reset || self.active()).unwrap_or(Part::Body))
    }

    pub fn track(&mut self, at: (f32, f32), over: Option<Part>, bar: D2D_RECT_F, s: f32) {
        self.button.beads.drag(at, s);
        if !self.button.open {
            return;
        }
        let beside = self.packs.current.map(|g| self.place(Panel::Packs(g), bar, s));
        self.packs.track(at, over.and_then(|part| self.group(part)), beside, s);
        if self.packs.current.is_some() {
            // 묶음에서 뜬 판에 있거나 그쪽으로 가는 중, DLC 판 밖이어도 둠
            self.side.stay(at);
            return;
        }
        let row = if let Some(Part::More(f)) = over { Some(f) } else { None };
        // 묶음에서 뜬 판에서 돌아올 때 두 판 사이 틈을 지나도 DLC 판이 남음
        let beside = self.side.current.map(|f| self.place(Panel::Side(f), bar, s)).map(|r| rect(r.left - GAP * s, r.top, r.right, r.bottom));
        self.side.track(at, row, beside, s);
        self.drop_packs();
    }

    pub fn left(&mut self) {
        self.side.left();
        self.packs.left();
    }

    pub fn press(&mut self, part: Part) {
        fn flip<T: Ord>(set: &mut BTreeSet<T>, item: T) {
            if !set.remove(&item) {
                set.insert(item);
            }
        }
        match part {
            Part::Button => self.set_open(!self.button.open),
            Part::Body => {}
            Part::More(f) => self.show(Some(f)),
            Part::Reset => self.change(|f| *f = Filter::default()),
            Part::Side(Flyout::Levels, 0) => self.change(|f| f.levels.clear()),
            Part::Side(Flyout::Packs, 0) => self.change(|f| f.packs.clear()),
            Part::Side(Flyout::Notes, 0) => self.change(|f| f.notes.clear()),
            Part::Side(Flyout::Levels, i) => self.change(|f| flip(&mut f.levels, i - 1)),
            Part::Side(Flyout::Notes, i) => self.change(|f| flip(&mut f.notes, i - 1)),
            Part::Side(Flyout::Packs, i) => match self.group(part) {
                Some(g) => _ = self.packs.show(Some(g)),
                None => self.flip_group(i - 1),
            },
            Part::Pack(g, 0) => self.flip_group(g),
            Part::Pack(g, i) => {
                let (name, code) = (self.groups[g].name.clone(), self.groups[g].packs[i - 1].0.clone());
                self.change(|f| {
                    let codes = f.packs.entry(name.clone()).or_default();
                    flip(codes, code);
                    if codes.is_empty() {
                        f.packs.remove(&name);
                    }
                });
            }
        }
    }

    /// 묶음 전체를 고르거나 풂, 팩 몇 개만 골라 뒀으면 전체로 넓힘
    fn flip_group(&mut self, g: usize) {
        let name = self.groups[g].name.clone();
        self.change(|f| {
            if f.packs.insert(name.clone(), BTreeSet::new()).is_some_and(|codes| codes.is_empty()) {
                f.packs.remove(&name);
            }
        });
    }

    /// 판 왼쪽 위가 (0, 0)
    pub fn draw(&self, panel: Panel, p: &Paint, over: Option<Part>) -> Result<()> {
        if panel == Panel::Menu {
            draw_line(p, RESET_Y, MENU_W)?;
        }
        for i in 0..self.rows(panel) {
            let (part, r) = (panel.part(i), panel.row(i, p.s));
            let (name, lit) = (self.name(part), over == Some(part));
            let [bright, check] = self.looks.get(&part).map_or([1.0, 0.0], |[bright, check]| [bright.value(), check.value()]);
            match (part, self.group(part)) {
                (Part::More(f), _) => draw_more(p, r, &name, &self.value(f), 1.0, lit || self.side.current == Some(f))?,
                (Part::Reset, _) => {
                    if lit {
                        highlight(p, r, FILL_HOVER)?;
                    }
                    let ink = p.g.brush(white(DISABLED.a + (TEXT.a - DISABLED.a) * alpha_step(bright)))?;
                    p.text_line(&name, &p.f.item, (r.top, r.bottom - r.top), &ink, (r.left + p.px(lay::PAD), r.right))?;
                }
                (_, Some(g)) => {
                    let count = self.chosen(g).count();
                    let value = if count > 0 { format!("{count}개") } else { String::new() };
                    draw_more(p, r, &name, &value, bright, lit || self.packs.current == Some(g))?;
                }
                _ => draw_row(p, r, &name, bright, check, lit)?,
            }
        }
        Ok(())
    }
}
