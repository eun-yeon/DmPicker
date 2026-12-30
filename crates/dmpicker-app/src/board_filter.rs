//! 성과표 필터: 검색바 오른쪽 버튼 위로 메뉴가 뜨고, 줄마다 옆에 고르는 판이 뜸
//! 안 고른 종류는 다 보임, 한 종류에서 여럿을 고르면 하나라도 맞는 채보가 남고 종류끼리는 모두 맞아야 남음

use std::collections::{BTreeSet, HashMap};

use dmpicker_search::{Diff, Song};
use windows::core::Result;
use windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F;

use crate::anim::Tween;
use crate::catalog::DlcPack;
use crate::gfx::{alpha_step, rect, white, DISABLED, FILL_HOVER, TEXT};
use crate::playlist::Library;
use crate::popup::{self, lay, Paint};
use crate::recent_filter::{above, beside_rect, draw_line, draw_more, draw_row, highlight, nth_row, row_at, row_rect, rows_h, Flyouts, Opener, EDGE, MENU_W, NARROW, STEP};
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
    /// 옆 판의 줄
    Side(Flyout, usize),
    /// 팩 묶음에서 뜬 판의 줄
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
    /// 고른 팩 코드
    packs: BTreeSet<String>,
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
    /// 줄마다 체크가 보이는 정도, 초기화 줄은 글이 밝은 정도
    marks: HashMap<Part, Tween>,
}

impl Menu {
    pub fn new(place: popup::Place) -> Self {
        Self { filter: Filter::default(), rev: 0, button: Opener::new(place), groups: Vec::new(), side: Flyouts::new(), packs: Flyouts::new(), marks: HashMap::new() }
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
            self.packs = Flyouts::new();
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
        move |chart, song, level| {
            let fits = |&i: &usize| {
                let (_, sc, [low, high]) = LEVELS[i];
                sc == (chart.diff == Diff::SC) && (low..=high).contains(&level)
            };
            let noted = |&i: &usize| if i == 0 { library.memo(chart.song, chart.mode, chart.diff).is_some() } else { !song.user_keys.is_empty() };
            (f.levels.is_empty() || f.levels.iter().any(fits)) && (f.packs.is_empty() || f.packs.contains(&song.dlc_code)) && (f.notes.is_empty() || f.notes.iter().any(noted))
        }
    }

    /// 묶음 `g`에서 고른 팩
    fn chosen(&self, g: usize) -> impl Iterator<Item = &(String, String)> {
        self.groups[g].packs.iter().filter(|(code, _)| self.filter.packs.contains(code))
    }

    /// 메뉴 줄에 적는 고른 것, 여럿이면 개수
    fn value(&self, f: Flyout) -> String {
        let names: Vec<_> = match f {
            Flyout::Levels => self.filter.levels.iter().map(|&i| LEVELS[i].0).collect(),
            Flyout::Packs => (0..self.groups.len()).flat_map(|g| self.chosen(g)).map(|(_, name)| name.as_str()).collect(),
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
            Panel::Side(Flyout::Levels) => LEVELS.len(),
            Panel::Side(Flyout::Packs) => self.groups.len(),
            Panel::Side(Flyout::Notes) => NOTES.len(),
            Panel::Packs(g) => self.groups[g].packs.len(),
        }
    }

    fn name(&self, part: Part) -> String {
        match part {
            Part::More(Flyout::Levels) => "레벨".into(),
            Part::More(Flyout::Packs) => "DLC".into(),
            Part::More(Flyout::Notes) => "메모와 키워드".into(),
            Part::Reset => "필터 초기화".into(),
            Part::Side(Flyout::Levels, i) => LEVELS[i].0.into(),
            Part::Side(Flyout::Packs, g) => self.groups[g].name.clone(),
            Part::Side(Flyout::Notes, i) => NOTES[i].0.into(),
            Part::Pack(g, i) => self.groups[g].packs[i].1.clone(),
            Part::Button | Part::Body => String::new(),
        }
    }

    /// 고른 줄, 묶음은 낱개를 다 골랐으면, 초기화 줄은 누를 수 있으면 참
    fn on(&self, part: Part) -> bool {
        let f = &self.filter;
        match part {
            Part::Reset => self.active(),
            Part::Side(Flyout::Levels, i) => f.levels.contains(&i),
            Part::Side(Flyout::Packs, g) => self.chosen(g).count() == self.groups[g].packs.len(),
            Part::Side(Flyout::Notes, i) => f.notes.contains(&i),
            Part::Pack(g, i) => f.packs.contains(&self.groups[g].packs[i].0),
            Part::Button | Part::Body | Part::More(_) => false,
        }
    }

    /// 켜고 끄는 줄 모두
    pub fn picks(&self) -> Vec<Part> {
        let sides = Flyout::ALL.into_iter().flat_map(|f| (0..self.rows(Panel::Side(f))).map(move |i| Part::Side(f, i)));
        let packs = (0..self.groups.len()).flat_map(|g| (0..self.rows(Panel::Packs(g))).map(move |i| Part::Pack(g, i)));
        sides.chain(packs).chain([Part::Reset]).collect()
    }

    pub fn set_open(&mut self, open: bool) {
        if !self.button.set_open(open) {
            return;
        }
        if open {
            // 닫혀 있던 동안 달라진 줄은 열자마자 그 모습
            self.marks.clear();
        } else {
            self.show(None);
        }
    }

    /// 여닫던 메뉴를 움직임 없이 닫음
    pub fn rest(&mut self) {
        self.button.reset(self.active());
        (self.side, self.packs) = (Flyouts::new(), Flyouts::new());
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
        // DLC 판이 없으면 거기서 뜬 판도 없음
        if to != Some(Flyout::Packs) {
            self.packs.show(None);
        }
    }

    fn settled(&self) -> bool {
        !self.side.moving() && !self.packs.moving() && self.marks.values().all(Tween::done)
    }

    pub fn moving(&self) -> bool {
        self.button.moving() || !self.settled()
    }

    pub fn step(&mut self, dt: f32, s: f32) {
        if self.button.shown().is_some() {
            // 묶음 줄엔 체크 대신 고른 수를 적음
            for part in self.picks().into_iter().filter(|part| !matches!(part, Part::Side(Flyout::Packs, _))) {
                let to = self.on(part) as u8 as f32;
                self.marks.entry(part).or_insert_with(|| Tween::new(to)).go(to, popup::QUICK_SECS, popup::QUICK_EASE);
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
                let top = self.place(from, bar, s).top + from.row(g, s).top - from.row(0, s).top;
                let up = (r.top - top).max(0.0);
                rect(r.left, r.top - up, r.right, r.bottom - up)
            }
        }
    }

    /// 조금이라도 보이는 판의 자리와 불투명도, 뒤가 위에 뜸
    pub fn panels(&self, bar: D2D_RECT_F, s: f32) -> Vec<(Panel, D2D_RECT_F, f32)> {
        let menu = self.button.shown().map(|alpha| (Panel::Menu, alpha));
        let side = self.side.seen().map(|(f, alpha)| (Panel::Side(f), alpha));
        let packs = self.packs.seen().map(|(g, alpha)| (Panel::Packs(g), alpha));
        [menu, side, packs].into_iter().flatten().map(|(panel, alpha)| (panel, self.place(panel, bar, s), alpha)).collect()
    }

    pub fn hit(&self, at: (f32, f32), bar: D2D_RECT_F, s: f32) -> Option<Part> {
        if self.button.beads.hit(at, s).is_some() {
            return Some(Part::Button);
        }
        // 사라지는 판도 다 사라질 때까지 뒤를 막음
        let (panel, r, _) = self.panels(bar, s).into_iter().rev().find(|(_, r, _)| inside(r, at))?;
        let live = match panel {
            Panel::Menu => true,
            Panel::Side(_) => self.side.current.is_some(),
            Panel::Packs(_) => self.packs.current.is_some(),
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
        let group = if let Some(Part::Side(Flyout::Packs, g)) = over { Some(g) } else { None };
        let beside = self.packs.current.map(|g| self.place(Panel::Packs(g), bar, s));
        if self.packs.track(at, group, beside, s) {
            self.side.stay(at);
        } else {
            let row = if let Some(Part::More(f)) = over { Some(f) } else { None };
            let beside = self.side.current.map(|f| self.place(Panel::Side(f), bar, s));
            self.side.track(at, row, beside, s);
        }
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
            Part::Side(Flyout::Levels, i) => self.change(|f| flip(&mut f.levels, i)),
            Part::Side(Flyout::Notes, i) => self.change(|f| flip(&mut f.notes, i)),
            Part::Side(Flyout::Packs, g) => {
                let (whole, codes) = (self.on(part), self.groups[g].packs.iter().map(|(code, _)| code.clone()).collect::<BTreeSet<_>>());
                self.change(|f| f.packs = if whole { &f.packs - &codes } else { &f.packs | &codes });
            }
            Part::Pack(g, i) => {
                let code = self.groups[g].packs[i].0.clone();
                self.change(|f| flip(&mut f.packs, code));
            }
        }
    }

    /// 판 왼쪽 위가 (0, 0)
    pub fn draw(&self, panel: Panel, p: &Paint, over: Option<Part>) -> Result<()> {
        if panel == Panel::Menu {
            draw_line(p, RESET_Y, MENU_W)?;
        }
        for i in 0..self.rows(panel) {
            let (part, r) = (panel.part(i), panel.row(i, p.s));
            let (name, lit) = (self.name(part), over == Some(part));
            let mark = self.marks.get(&part).map_or(0.0, Tween::value);
            match part {
                Part::More(f) => draw_more(p, r, &name, &self.value(f), lit || self.side.holds(f))?,
                Part::Reset => {
                    if lit {
                        highlight(p, r, FILL_HOVER)?;
                    }
                    let ink = p.g.brush(white(DISABLED.a + (TEXT.a - DISABLED.a) * alpha_step(mark)))?;
                    p.text_line(&name, &p.f.item, (r.top, r.bottom - r.top), &ink, (r.left + p.px(lay::PAD), r.right))?;
                }
                Part::Side(Flyout::Packs, g) => {
                    let count = self.chosen(g).count();
                    let value = if count > 0 { format!("{count}개") } else { String::new() };
                    draw_more(p, r, &name, &value, lit || self.packs.holds(g))?;
                }
                _ => draw_row(p, r, &name, 1.0, mark, lit)?,
            }
        }
        Ok(())
    }
}
