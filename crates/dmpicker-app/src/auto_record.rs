//! 프리스타일과 온라인 대전의 성과 자동 등록

use std::collections::{BTreeMap, HashSet, VecDeque};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use dmpicker_engine::capture::{self, CaptureMethod};
use dmpicker_engine::proof::{Place, Shrink, COVERED};
use dmpicker_engine::result::names::{Scene, Who};
use dmpicker_engine::result::versus::{self, Judge};
use dmpicker_engine::result::{self, ban, team, Pattern, Record, Screen};
use dmpicker_engine::{best, input, state, ListGeom, Rect, RefSet, Rgb, RgbView, SEL_ROW};
use dmpicker_search::{Diff, Mode};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_LBUTTON};
use windows::Win32::UI::WindowsAndMessaging::WM_APP;

use crate::beam::Glow;
use crate::driver::{frame_method, original, Prover};
use crate::http::FailureKind;
use crate::shots::{self, Shot};
use crate::scores::Score;
use crate::toast::Art;
use crate::upload::{self, Chart, Outcome, Problem};
use crate::varchive::feat::{self, Before, Feats};
use crate::varchive::SongRecords;
use crate::{history, music, scores, side, sys, toast, varchive, App, Badge, Popup};

pub const READY: u32 = WM_APP + 12;
pub(crate) const NO_UPLOADS: &str = "등록한 기록 없음";
pub(crate) const NEEDS_LINK: &str = "V-Archive 연결 후 사용 가능";

/// 자동 등록을 따로 켜고 끄는 종류
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Kind {
    #[default]
    Freestyle,
    OpenMatch,
    TeamMatch,
    /// 래더도 화면이 같음
    Versus,
}

impl Kind {
    pub const ALL: [Self; 4] = [Self::Freestyle, Self::OpenMatch, Self::TeamMatch, Self::Versus];

    /// 종류만 보는 곳에서는 어느 판정이든 하나만 켜면 버서스도 켜짐
    pub fn enabled(mut kinds: [bool; Self::ALL.len()], hard_max: bool) -> [bool; Self::ALL.len()] {
        kinds[Self::Versus as usize] |= hard_max;
        kinds
    }

    /// 설정 파일에 적는 이름
    pub fn key(self) -> &'static str {
        match self {
            Self::Freestyle => "freestyle",
            Self::OpenMatch => "open_match",
            Self::TeamMatch => "team_match",
            Self::Versus => "versus",
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Freestyle => "프리스타일",
            Self::OpenMatch => "프리 매치",
            Self::TeamMatch => "팀 매치",
            Self::Versus => "버서스, 래더",
        }
    }
}

/// 완료창을 놓쳐서 선곡 화면이나 방에서 읽은 최고 기록
const LIST: &str = "list";

#[derive(Debug, PartialEq, Eq)]
struct Entry {
    kind: Kind,
    pattern: Pattern,
    judge: Judge,
    record: Record,
    /// 읽은 화면
    source: &'static str,
    /// 읽은 때, 재시도해도 그대로라 친 때로 침
    at: u64,
    shot: Shot,
    /// 보냈다 실패했거나 보내기 전에 연결이 끊김
    tried: bool,
}

impl Entry {
    fn new(kind: Kind, pattern: Pattern, judge: Judge, record: Record, source: &'static str) -> Self {
        Self { kind, pattern, judge, record, source, at: 0, shot: Shot::default(), tried: false }
    }

    /// 레이트로 줄이기 전 점수, 끝난 판에서 바로 읽었으면 모름
    fn score(&self) -> Option<u32> {
        (self.source != ROUND).then_some(self.record.score)
    }

    fn allowed(&self, kinds: [bool; Kind::ALL.len()], hard_max: bool) -> bool {
        if self.judge == Judge::Standard { kinds[self.kind as usize] } else { hard_max }
    }
}

#[derive(Default)]
struct Watch {
    online: bool,
    /// 곡까지 읽은 마지막 완료창의 종류, 방 화면만으로는 프리 매치와 팀 매치가 구별 안 됨
    kind: Kind,
    /// 떠 있는 완료창의 곡과 그 기록을 적었는지
    shown: Option<Pattern>,
    written: bool,
    /// 막 뜬 완료창의 곡, 알리면 비움
    new: Option<Pattern>,
    /// 적기 전에 넘긴 곡, 돌아온 선곡 화면에서 봄
    missed: Option<Pattern>,
    /// 선곡 화면이나 온라인 결과에서 직전에 읽은 기록
    seen: Option<Record>,
}

impl Watch {
    fn enter(&mut self, screen: Screen) {
        let online = matches!(screen, Screen::Match | Screen::Team | Screen::Room);
        if screen != Screen::Other && self.online != online {
            *self = Self { online, ..Self::default() };
        }
    }

    fn gap(&mut self) {
        if self.online {
            self.seen = None;
        }
    }

    fn result(&mut self, screen: Screen, pattern: Pattern, record: Option<Record>) -> Option<Entry> {
        self.kind = match screen {
            Screen::Match => Kind::OpenMatch,
            Screen::Team => Kind::TeamMatch,
            _ => Kind::Freestyle,
        };
        let last = self.shown.replace(pattern);
        if last != Some(pattern) {
            self.new = Some(pattern);
        }
        if self.online {
            // 온라인 결과엔 판정 합계가 없어 같은 패턴과 기록이 두 장 연속으로 맞아야 함
            let previous = std::mem::replace(&mut self.seen, record);
            self.missed = None;
            if last != Some(pattern) || previous != record {
                return None;
            }
        }
        let record = record?;
        self.written = true;
        Some(Entry::new(self.kind, pattern, Judge::Standard, record, "result"))
    }

    /// 막 뜬 완료창의 곡, 등록을 안 하면 (`register`) 더 읽을 게 없어서 적은 걸로 침
    fn news(&mut self, register: bool) -> Option<Pattern> {
        let new = self.new.take()?;
        self.written |= !register;
        Some(new)
    }

    /// 완료창에서 벗어남, 선곡 화면에서 읽을 게 남았으면 참
    fn passed(&mut self) -> bool {
        let shown = self.shown.take();
        if shown.is_some() {
            self.gap();
        }
        if !std::mem::take(&mut self.written) {
            self.missed = shown.or(self.missed);
        }
        self.missed.is_some()
    }

    /// 완료창이 안 보임, `recent`는 본 지 얼마 안 됐는지
    fn away(&mut self, recent: bool) {
        // 적은 완료창을 커서나 레벨 업 창이 잠깐 가려도 다시 적지 않게 기억함
        if self.written && recent {
            return;
        }
        self.passed();
        self.seen = None;
    }

    /// 본 기록만 잊음, 방에 있던 것까지 잊으면 바로 이어진 팀 매치 결과를 못 찾음
    fn forget(&mut self) {
        *self = Self { online: self.online, ..Self::default() };
    }

    fn list(&mut self, pattern: Pattern, best: Option<Record>) -> Option<Entry> {
        let played = self.missed == Some(pattern);
        // 숫자가 드러나는 동안 오른쪽이 가려져서 같은 값을 두 번 봐야 씀
        let last = std::mem::replace(&mut self.seen, best);
        if played && (best.is_none() || last != best) {
            return None;
        }
        // 다 봤거나 친 곡에서 커서를 옮김
        let kind = self.kind;
        self.forget();
        best.filter(|r| played && r.rate != 0).map(|record| Entry::new(kind, pattern, Judge::Standard, record, LIST))
    }
}

pub(crate) struct Reader {
    refs: Arc<RefSet>,
    jackets: PathBuf,
    prover: Prover,
}

impl Reader {
    pub fn with(refs: Arc<RefSet>, jackets: PathBuf) -> Self {
        Self { refs, prover: Prover::strict(&jackets), jackets }
    }

    fn vouch(&mut self, pattern: Pattern, place: Place, jacket: RgbView) -> Option<Pattern> {
        // PC가 멈칫해 답이 한 번 늦으면 그 뒤로 전부 거절함, 켜 두는 동안 계속 써야 해서 새로 띄움
        if self.prover.lost() {
            self.prover = Prover::strict(&self.jackets);
        }
        self.prover.vouch(pattern.song, place, jacket).then_some(pattern)
    }

    fn selected(&mut self, frame: &Rgb) -> Option<Pattern> {
        let (pattern, geom) = result::selected(frame, &self.refs)?;
        self.check_row(frame, pattern, geom)
    }

    fn check_row(&mut self, frame: &Rgb, pattern: Pattern, geom: ListGeom) -> Option<Pattern> {
        let (rect, place) = state::jacket_place(&geom, SEL_ROW)?;
        self.vouch(pattern, place, frame.sub(rect))
    }

    fn played(&mut self, frame: &Rgb) -> Option<Pattern> {
        let pattern = result::played(frame, &self.refs)?;
        self.check_header(Screen::Result, frame, pattern)
    }

    fn check_header(&mut self, screen: Screen, frame: &Rgb, pattern: Pattern) -> Option<Pattern> {
        let (rect, place) = result::jacket_place(frame.rect(), screen);
        self.vouch(pattern, place, frame.sub(rect))
    }

    /// 밴픽 화면의 `i`번째 곡
    pub fn card(&mut self, frame: &Rgb, i: usize) -> Option<Pattern> {
        let pattern = ban::song(frame, &self.refs, i)?;
        let (rect, place) = ban::jacket_place(frame.rect(), i);
        let jacket = frame.sub(rect);
        self.vouch(pattern, place, jacket).or_else(|| {
            // 커서를 재킷에 두고 고르기도 해서, 덮은 자리만 빼고 다시 견줌
            let art = original(&self.jackets, pattern.song)?;
            (Shrink::new(place).covered_likeness(jacket, art.view())? >= COVERED).then_some(pattern)
        })
    }

    /// 완료창에 뜬 곡, 기록은 안 읽음
    fn finished(&mut self, screen: Screen, frame: &Rgb) -> Option<Pattern> {
        let pattern = match screen {
            Screen::Match => result::match_played(frame, &self.refs)?.0,
            Screen::Team => result::team_played(frame, &self.refs)?.0,
            _ => return self.played(frame),
        };
        self.check_header(screen, frame, pattern)
    }

    fn round(&mut self, im: &Rgb) -> Option<versus::Round> {
        versus::panel(im, &self.refs.clone(), |p, place, crop| self.vouch(p, place, crop).is_some())
    }

    fn read(&mut self, watch: &mut Watch, screen: Screen, frame: &Rgb) -> Option<Entry> {
        let found = match screen {
            // 곡을 모르면 기록을 읽어도 못 씀
            Screen::Result => self.played(frame).map(|p| (p, result::read_result(frame))),
            Screen::List => self.selected(frame).map(|p| (p, best::read_best(frame))),
            Screen::Match => result::match_result(frame, &self.refs)
                .and_then(|(p, record)| Some((self.check_header(screen, frame, p)?, record))),
            Screen::Team => result::team_result(frame, &self.refs)
                .and_then(|(p, record)| Some((self.check_header(screen, frame, p)?, record))),
            Screen::Room => result::room(frame, &self.refs)
                .and_then(|(p, geom, record)| Some((self.check_row(frame, p, geom)?, record))),
            Screen::Other => return None,
        };
        let Some((pattern, record)) = found else {
            watch.gap();
            return None;
        };
        if matches!(screen, Screen::Result | Screen::Match | Screen::Team) {
            watch.result(screen, pattern, record)
        } else {
            watch.list(pattern, record)
        }
    }
}

/// 지금 보는 게임 화면
pub(crate) struct View {
    game: capture::Hwnd,
    pub area: Rect,
    /// 창에서 찍은 조각과 그 자리, 화면에서 찍을 거면 None
    shot: Option<(Rect, Rgb)>,
}

impl View {
    /// 앞 창이 아니면 다른 창이 덮고 있을 수 있어 화면 대신 창에서 `first`를 찍어 두고, 최소화했으면 못 봄
    /// 창에서 찍으면 게임이 한 프레임 늦어서 플레이 중일 수 있는 앞 창에선 화면의 조각만 찍음
    pub fn open(game: capture::Hwnd, first: impl Fn(Rect) -> Rect) -> Option<Self> {
        if input::is_foreground(game) {
            return Some(Self { game, area: capture::frame_rect_screen(game)?, shot: None });
        }
        Self::beneath(game, first)
    }

    /// 앞 창이어도 덮은 게 비치지 않게 창에서 찍음
    pub fn beneath(game: capture::Hwnd, first: impl Fn(Rect) -> Rect) -> Option<Self> {
        let (area, image) = capture::capture_part(game, &first).ok()?;
        Some(Self { game, area, shot: Some((first(area), image)) })
    }

    /// 조각을 찍는 동안 게임이 앞에 그대로 있었는지, 창에서 찍었으면 상관없음
    pub fn steady(&self) -> bool {
        self.shot.is_some() || input::is_foreground(self.game) && !input::is_held(self.game)
    }

    pub fn part(&self, cut: impl Fn(Rect) -> Rect) -> Option<Rgb> {
        let rect = cut(self.area);
        match &self.shot {
            Some((at, image)) if at.intersect(&rect) == Some(rect) => Some(image.crop(Rect::new(rect.x - at.x, rect.y - at.y, rect.w, rect.h))),
            // 알림이 덮은 자리도 창에서 찍음, 안 그러면 다른 화면으로 넘어간 줄 알고 같은 판을 다시 읽음
            shot if shot.is_some() || toast::covers(rect) && frame_method() == CaptureMethod::PrintWindow => capture::capture_part(self.game, cut).ok().map(|(_, image)| image),
            // 찍는 사이 다른 앱이 앞에 왔으면 그 앱을 찍은 것
            _ => capture::capture_screen_rect(rect).ok().filter(|_| input::is_foreground(self.game)),
        }
    }

    /// 창이 모니터 밖으로 나가 있거나 알림이 덮어도 온전한 화면
    pub fn whole(self) -> Option<Rgb> {
        let method = match self.shot {
            Some((at, image)) if at == self.area => return Some(image),
            // 화면엔 덮은 창이 보일 수 있음
            Some(_) => CaptureMethod::PrintWindow,
            None => frame_method(),
        };
        let frame = capture::capture(self.game, method).ok()?;
        (method == CaptureMethod::PrintWindow || input::is_foreground(self.game)).then_some(frame)
    }
}

/// 덮고 있던 창은 게임이 앞에 나온 뒤에도 0.15초쯤 흐려지며 남음, 그때 화면을 찍으면 보던 화면이 끝난 줄 앎
#[derive(Clone, Copy, Default)]
pub(crate) struct Cover {
    /// 앞에 나온 게임을 처음 본 때
    front: Option<Instant>,
}

impl Cover {
    const CLEARING: Duration = Duration::from_millis(300);

    /// 화면 대신 창에서 찍을지, 플레이 중이 아닌 걸 아는 화면을 보던 중이면 (`idle`) 막 앞에 나왔을 때도 참
    pub fn over(&mut self, front: bool, idle: bool, now: Instant) -> bool {
        if !front {
            self.front = None;
            return true;
        }
        now - *self.front.get_or_insert(now) < Self::CLEARING && idle
    }
}

/// 제목 줄을 누르고 움직이기 전에 창에서 찍으면 끌기가 취소됨
pub(crate) fn pressed() -> bool {
    unsafe { GetAsyncKeyState(VK_LBUTTON.0.into()) < 0 }
}

/// `secs`초 뒤의 게임 화면, 사진 스레드에서만 부름
fn shoot_in(secs: u64) -> Option<Rgb> {
    thread::sleep(Duration::from_secs(secs));
    View::open(capture::find_game_window()?, |area| area)?.whole()
}

/// 방금 읽은 완료창의 사진, MAX COMBO 배지는 점수보다 늦게 떠서 `later`로 잠깐 뒤에 다시 찍음
/// 그새 넘어갔거나 다른 창이 덮었으면 처음 읽은 화면을 밝기만 되돌려 씀
fn result_shot(mut frame: Rgb, screen: Screen, record: Record, refs: Arc<RefSet>, later: impl FnOnce() -> Option<Rgb> + Send + 'static) -> Shot {
    let scene = match screen {
        Screen::Match => Scene::Match,
        Screen::Team => Scene::Team,
        _ => Scene::Freestyle,
    };
    Shot::of(scene, move || {
        let read = |f: &Rgb| match screen {
            Screen::Match => result::match_result(f, &refs)?.1,
            Screen::Team => result::team_result(f, &refs)?.1,
            _ => result::read_result(f),
        };
        let glow = if screen == Screen::Team { team::glow(&frame) } else { result::glow(&frame) }?;
        let later = later().filter(|f| result::dimmed(&frame, f, screen) == Some(false) && read(f) == Some(record));
        Some(later.unwrap_or_else(|| {
            versus::brighten(&mut frame, glow);
            frame
        }))
    })
}

/// 점수표를 안 기다리고 끝난 판에서 바로 읽은 기록
const ROUND: &str = "round";

#[derive(Default)]
struct Versus {
    round: Option<versus::Round>,
    at: Option<Instant>,
    /// 라운드 판을 마지막으로 본 때, 판이 사라지면 비움
    shown: Option<Instant>,
    /// `round` 뒤로 판이 바뀌었을 수 있어 점수표에 못 씀, 다시 읽으면 풀림
    unread: bool,
    /// 점수표가 떠 있음
    open: bool,
    seen: Option<(u32, u32)>,
    /// 판의 왼쪽 자리, 판이 이어지는 동안만 있음
    live: Option<i32>,
    /// 읽지 않고 찍어만 둔 마지막 판, 판이 사라질 때 읽음
    shot: Option<(Rgb, Instant)>,
    /// 판이 어두워지기 시작한 때
    dim: Option<Instant>,
    /// 어두워지는 판에서 최종 값을 읽은 때
    ended: Option<Instant>,
    /// 끝난 판의 화면과 그때 읽은 값
    photo: Option<(Shot, Value)>,
}

/// 판에서 치는 동안 바뀌는 값
type Value = (Pattern, u32, u32);

fn value(r: versus::Round) -> Value {
    (r.pattern, r.rate, r.breaks)
}

fn versus_entry(round: versus::Round, score: u32, source: &'static str) -> Entry {
    let record = Record { score, rate: round.rate, max_combo: round.breaks == 0 };
    Entry::new(Kind::Versus, round.pattern, round.judge, record, source)
}

/// 끝까지 쳤을 때만 뜨는 화면, 중간에 나가면 바로 방으로 감
fn finished(view: &View) -> bool {
    view.part(versus::result_rect).is_some_and(|p| versus::result_visible(view.area, p.view())) || board_up(view)
}

fn board_up(view: &View) -> bool {
    view.part(versus::board_probe).is_some_and(|p| versus::board_visible(p.view()))
}

impl Versus {
    fn panel(&mut self, round: Option<versus::Round>, now: Instant) {
        // 라운드 사이는 이보다 길어서 그 안에 본 판은 같은 라운드
        let same = |t: Option<Instant>| t.is_some_and(|t| now - t < Duration::from_secs(5));
        self.seen = None;
        let open = same(self.shown.replace(now));
        let Some(mut round) = round else {
            // 막 나타난 판이면 전 라운드를 그대로 둠, 최종 점수표가 뜰 때 지나가는 RESULT 띠도 판의 띠로 보임
            self.unread |= open;
            return;
        };
        // 다른 창이 배지만 가리면 노말로 읽힘, 한 라운드의 판정은 안 바뀌어서 먼저 본 배지를 따름
        if let Some(last) = self.round.filter(|last| last.pattern == round.pattern && same(self.at)) {
            if round.judge == Judge::Standard {
                round.judge = last.judge;
            }
            round.number = round.number.or(last.number);
        }
        self.round = Some(round);
        self.at = Some(now);
        self.unread = false;
        self.ended = None;
    }

    fn look(&mut self, reader: &mut Reader, im: &Rgb, x: i32, now: Instant) {
        let round = reader.round(im);
        self.panel(round, now);
        self.live = round.map(|_| x);
    }

    /// 찍어 둔 마지막 판을 읽음
    fn settle(&mut self, reader: &mut Reader) {
        if let Some((im, at)) = self.shot.take() {
            self.panel(reader.round(&im), at);
        }
    }

    /// 마지막 노트가 끝나기 직전에 들어오면 앞 장은 옛 값이라 이어진 두 장이 같아야 최종 값
    fn fade(&mut self, round: versus::Round, now: Instant) {
        let last = self.round.map(value);
        self.panel(Some(round), now);
        self.ended = (last == Some(value(round))).then_some(now);
    }

    /// 판이 떠 있는 동안은 다른 화면일 수 없어 판만 찍음, 사라졌으면 None
    fn follow(&mut self, reader: &mut Reader, view: &View, now: Instant) -> Option<Duration> {
        let x = self.live?;
        let im = view.part(|area| versus::panel_rect(area, x));
        match im.and_then(|im| versus::glow(&im, x).map(|glow| (im, glow))) {
            // PC가 멈칫해 까만 화면을 건너뛰면 RESULT의 붉은 띠가 다시 밝아지거나 계속 흐린 판으로 보임
            Some(_) if self.dim.is_some() && finished(view) => self.shown = None,
            Some((im, glow)) if glow > 0.93 => {
                self.dim = None;
                // 배지나 라운드 글자가 가려진 장이 있어도 앞에서 읽은 게 5초는 이어져서 그 안에 한 번씩 읽음
                if self.at.is_some_and(|at| now - at < Duration::from_secs(3)) {
                    self.shown = Some(now);
                    self.ended = None;
                    self.shot = Some((im, now));
                } else {
                    self.shot = None;
                    self.look(reader, &im, x, now);
                }
                return Some(Duration::from_millis(200));
            }
            Some((mut im, glow)) => {
                self.settle(reader);
                if now - *self.dim.get_or_insert(now) < Duration::from_secs(1) {
                    versus::brighten(&mut im, glow);
                    if let Some(round) = reader.round(&im) {
                        self.fade(round, now);
                    }
                    return Some(Duration::from_millis(100));
                }
                // 끝난 판은 0.5초면 사라짐, 더 오래 흐리면 오버레이나 ESC 창 뒤라 값이 더 바뀔 수 있음
                self.away();
                self.photo = None;
            }
            None => self.settle(reader),
        }
        (self.live, self.dim) = (None, None);
        None
    }

    /// 판이 어두워지기 시작하면 찍어서 밝기를 되돌림
    /// 밝을 때 찍으려면 언제 끝날지 몰라 치는 내내 통째로 찍어야 해서 게임이 끊김
    fn snap(&mut self, shoot: impl FnOnce() -> Option<Rgb> + Send + 'static) {
        let Some((x, round)) = self.live.filter(|_| self.dim.is_some()).zip(self.round) else {
            self.photo = None;
            return;
        };
        let now = value(round);
        // 값이 바뀌었으면 앞 장은 마지막 노트가 끝나기 전 화면
        if self.photo.as_ref().is_some_and(|(_, then)| *then == now) {
            return;
        }
        let shot = Shot::of(Scene::Round { x, right: round.right }, move || {
            let mut frame = shoot()?;
            let glow = versus::glow(&frame.crop(versus::panel_rect(frame.rect(), x)), x)?;
            versus::brighten(&mut frame, glow);
            // 늦게 찍혀 RESULT나 점수표로 넘어갔으면 이름 자리가 달라서 버림
            let area = frame.rect();
            let over = versus::result_visible(area, frame.sub(versus::result_rect(area))) || versus::board_visible(frame.sub(versus::board_probe(area)));
            (!over).then_some(frame)
        });
        self.photo = Some((shot, now));
    }

    /// `round`와 값이 같은 화면만
    fn take_shot(&mut self, round: versus::Round) -> Shot {
        self.photo.take().filter(|(_, then)| *then == value(round)).map(|(shot, _)| shot).unwrap_or_default()
    }

    fn finish(&mut self) -> Option<Entry> {
        let round = self.round?;
        let shot = self.take_shot(round);
        *self = Self { at: self.at, ..Self::default() };
        // 점수는 안 봤지만 올릴 땐 레이트만 씀
        Some(Entry { shot, ..versus_entry(round, round.rate * 100, ROUND) })
    }

    /// 치던 판을 제대로 못 보는 동안 레이트는 같은 채 BREAK가 생길 수 있음
    /// 이미 BREAK가 있었으면 MAX COMBO가 아닌 건 그대로라 점수표와 레이트만 맞으면 됨
    fn away(&mut self) {
        if self.shown.is_some() {
            self.unread |= self.round.is_some_and(|r| r.breaks == 0);
            self.ended = None;
        }
    }

    fn board(&mut self, value: Option<(u32, u32)>) -> Option<Entry> {
        // 줄이 차례로 나타나므로 점수가 같아도 줄이 바뀌면 다시 봄
        if std::mem::replace(&mut self.seen, value) != value {
            return None;
        }
        let (number, score) = value?;
        // 동점이면 점수표에 새 줄 없이 다시 쳐서 전 라운드 점수가 마지막에 그대로 남음
        let round = self.round.filter(|r| !self.unread && r.number == Some(number))?;
        if score / 100 != round.rate {
            return None;
        }
        let shot = self.take_shot(round);
        self.round = None;
        self.seen = None;
        Some(Entry { shot, ..versus_entry(round, score, "versus") })
    }

    /// 끝난 판을 등록할 화면이나 점수표 숫자를 기다리는 중, 확인 키를 연타하면 금방 지나감
    /// 최종 값을 못 읽었을 땐 판이 사라졌다고 바로 자주 보면 지나가는 RESULT 띠가 판으로 두 번 잡혀서 마지막 라운드를 버림
    fn waiting(&self) -> bool {
        self.ended.is_some() || self.open && self.round.is_some()
    }

    fn observe(&mut self, reader: &mut Reader, view: View, control: &Control, now: Instant, later: fn(u64) -> Option<Rgb>) -> Option<Entry> {
        self.open = false;
        // RESULT 띠는 판의 띠로도 보여서 먼저 봄
        self.ended = self.ended.filter(|&at| now - at < Duration::from_secs(6));
        if self.ended.is_some() && finished(&view) {
            control.visible.store(true, Ordering::Relaxed);
            let round = self.round?;
            let mut entry = self.finish()?;
            if control.shoots(entry.kind, entry.judge) {
                // 점수표 숫자는 RESULT가 뜨고 3초쯤 뒤에 나옴, 그새 넘어갔으면 안 남김
                // 동점으로 다시 치면 앞 라운드 줄까지만 있어서 번호도 봄
                entry.shot = entry.shot.or(Scene::Board { right: round.right }, move || {
                    let mine = |(number, score): (u32, u32)| round.number == Some(number) && score / 100 == round.rate;
                    later(3).filter(|im| versus::board(im, round.right).is_some_and(mine))
                });
            }
            return Some(entry);
        }
        let probe = view.part(versus::probe_rect)?;
        if let Some(x) = versus::panel_x(probe.view()) {
            let im = view.part(|area| versus::panel_rect(area, x))?;
            self.look(reader, &im, x, now);
            return None;
        }
        self.shown = None;
        if now.duration_since(self.at?) >= Duration::from_secs(30) {
            *self = Self::default();
            return None;
        }
        let Some(round) = self.round else {
            // 등록한 뒤 다음 판이 뜨기 전이라 알림이 플레이를 안 가림
            control.visible.store(true, Ordering::Relaxed);
            return None;
        };
        if !board_up(&view) {
            self.seen = None;
            return None;
        }
        control.visible.store(true, Ordering::Relaxed);
        // 판이 바뀌었을 수 있거나 라운드 번호를 모르면 점수를 읽어도 못 씀
        if self.unread || round.number.is_none() {
            return None;
        }
        self.open = true;
        let im = view.whole();
        let mut entry = self.board(im.as_ref().and_then(|im| versus::board(im, round.right)))?;
        // PC가 멈칫해 어두워지는 판을 놓쳤거나 못 찍었으면 점수표를 남김
        if control.shoots(entry.kind, entry.judge) {
            entry.shot = entry.shot.or(Scene::Board { right: round.right }, move || im);
        }
        Some(entry)
    }
}

#[derive(Default)]
struct Control {
    stop: AtomicBool,
    visible: AtomicBool,
    /// 등록할 기록을 찾음, 꺼져 있으면 앞에 있는 게임의 완료창에서 곡만 봄
    register: bool,
    /// 기록과 함께 화면도 찍는 종류, 맨 뒤는 하드와 맥스 판정
    shots: [AtomicBool; Kind::ALL.len() + 1],
    /// 새 곡 데이터의 재킷 특징과 폴더
    moved: Mutex<Option<(Arc<RefSet>, PathBuf)>>,
}

impl Control {
    fn shoots(&self, kind: Kind, judge: Judge) -> bool {
        let i = if judge == Judge::Standard { kind as usize } else { Kind::ALL.len() };
        self.shots[i].load(Ordering::Relaxed)
    }
}

/// 완료창의 곡을 못 읽었을 때 다시 볼 때까지, `shown`은 완료창이 떠 있던 시간
/// 곡 데이터에 없는 곡은 끝까지 못 읽어서, 등록을 안 하면 (`register`) 창을 계속 통째로 찍지 않음
fn again(register: bool, shown: Duration) -> Duration {
    if register || shown < Duration::from_secs(2) { Duration::from_millis(200) } else { Duration::from_secs(2) }
}

/// `seen`은 완료창이 뜨면 바로, 기록을 읽기 전에 넘긴 판도 알림
fn monitor(mut reader: Reader, control: &Control, mut emit: impl FnMut(Entry) -> io::Result<()>, mut seen: impl FnMut(Pattern)) -> io::Result<()> {
    const SOON: Duration = Duration::from_secs(5);
    // 이미 떠 있는 팀 매치 결과도 봐야 함, 혼자 치는 중이었으면 선곡 화면이나 완료창에서 풀림
    let mut watch = Watch { online: true, ..Watch::default() };
    let mut duel = Versus::default();
    let mut delay = Duration::ZERO;
    // 완료창을 본 뒤 잠깐은 자주 봄
    let (mut result_at, mut away_at) = (None::<Instant>, Instant::now());
    // 떠 있는 완료창이 처음 보인 때
    let mut opened = None::<Instant>;
    // 떠 있는 완료창에 등급 글자가 아직 없던 마지막 때
    let mut bare = None::<Instant>;
    let mut cover = Cover::default();
    loop {
        // `follow`가 깨움
        thread::park_timeout(delay);
        if control.stop.load(Ordering::Acquire) {
            return Ok(());
        }
        if let Some((refs, jackets)) = control.moved.lock().unwrap().take() {
            reader = Reader::with(refs, jackets);
            // 못 읽던 새 곡도 이제 읽힐 수 있어서 다시 자주 봄
            opened = opened.map(|_| Instant::now());
        }
        delay = Duration::from_secs(1);
        let Some(game) = capture::find_game_window() else {
            control.visible.store(false, Ordering::Relaxed);
            watch = Watch::default();
            duel = Versus::default();
            continue;
        };
        let front = input::is_foreground(game);
        let covered = cover.over(front, opened.is_some(), Instant::now());
        if front && covered && pressed() {
            delay = Duration::from_millis(100);
            continue;
        }
        let view = match control.register || front {
            // 창에서 찍을 때마다 게임이 한 프레임 늦어서, 라운드 판을 보던 중이면 판부터 찍음
            true => {
                let first = |area| match duel.live {
                    Some(x) => versus::panel_rect(area, x),
                    // 온라인 결과는 조각 셋을 봐야 알아서 한 장에 담음
                    None if watch.online => result::probe_rect(area).union(&result::power_rect(area)).union(&team::edge_rect(area)),
                    None => result::probe_rect(area),
                };
                if covered { View::beneath(game, first) } else { View::open(game, first) }
            }
            false => None,
        };
        if let Some(soon) = view.as_ref().and_then(|v| duel.follow(&mut reader, v, Instant::now())) {
            if duel.round.is_some_and(|r| control.shoots(Kind::Versus, r.judge)) {
                duel.snap(|| view?.whole());
            }
            delay = soon;
            continue;
        }
        let Some((view, probe)) = view.and_then(|v| v.part(result::probe_rect).map(|p| (v, p))) else {
            watch.gap();
            duel.settle(&mut reader);
            duel.away();
            control.visible.store(false, Ordering::Relaxed);
            away_at = Instant::now();
            continue;
        };
        let screen = result::detect(view.area, probe.view(), || view.part(result::power_rect), || {
            // 방을 거쳐야 나오는 화면이라 온라인이 아니면 조각을 더 찍지 않음
            // 버서스 점수표 위로 판정 띠가 들어올 때 내 줄처럼 보임, 여기서 걸리면 읽어 둔 판을 버림
            (watch.online && duel.at.is_none()).then(|| view.part(team::edge_rect)).flatten()
        });
        if screen != Screen::Other {
            duel = Versus::default();
        }
        watch.enter(screen);
        control.visible.store(screen != Screen::Other, Ordering::Relaxed);
        opened = matches!(screen, Screen::Result | Screen::Match | Screen::Team).then(|| opened.unwrap_or_else(Instant::now));
        bare = bare.filter(|_| opened.is_some());
        match screen {
            Screen::Other => {
                // 한 판은 30초보다 길어서 그 뒤에 뜬 결과는 방 화면을 놓쳤어도 다음 판임
                watch.away(result_at.is_some_and(|t| t.elapsed() <= Duration::from_secs(30)));
                away_at = Instant::now();
                if control.register {
                    if let Some(entry) = duel.observe(&mut reader, view, control, Instant::now(), shoot_in) {
                        emit(entry)?;
                    }
                }
                let soon = result_at.is_some_and(|t| t.elapsed() < SOON);
                delay = Duration::from_millis(if duel.waiting() { 150 } else if soon { 300 } else { 500 });
                continue;
            }
            Screen::Result | Screen::Match | Screen::Team => {
                result_at = Some(Instant::now());
                away_at = Instant::now();
                if watch.written {
                    continue;
                }
                delay = again(control.register, opened.map_or(Duration::ZERO, |at| at.elapsed()));
            }
            Screen::List | Screen::Room => {
                if !watch.passed() {
                    continue;
                }
                if away_at.elapsed() > SOON {
                    watch.forget();
                    continue;
                }
                delay = Duration::from_millis(150);
            }
        }
        let at = Instant::now();
        let Some(frame) = view.whole() else {
            watch.gap();
            continue;
        };
        let entry = if control.register {
            reader.read(&mut watch, screen, &frame)
        } else {
            reader.finished(screen, &frame).and_then(|pattern| watch.result(screen, pattern, None))
        };
        if let Some(pattern) = watch.news(control.register) {
            seen(pattern);
        }
        let kind = if screen == Screen::Match { Kind::OpenMatch } else { Kind::Freestyle };
        if control.shoots(kind, Judge::Standard) && result::letter(&frame, screen) == Some(false) {
            bare = Some(at);
        }
        if let Some(mut entry) = entry {
            // 선곡 화면에서 읽었으면 완료창은 이미 지나감
            if control.shoots(entry.kind, entry.judge) && matches!(screen, Screen::Result | Screen::Match | Screen::Team) {
                // 글자는 나타난 순간부터 늘 같은 속도로 돌아서 1.58초 뒤에 앞면과 오른쪽 옆면이 함께 보임
                // 나타난 때는 다음 장과의 가운데인 0.12초 뒤로 봄
                // 그때를 모르거나 늦게 읽어서 이미 지났으면 1초 뒤
                let turn = bare.map(|bare| bare + Duration::from_millis(1700)).filter(|&turn| turn > Instant::now()).unwrap_or(at + Duration::from_secs(1));
                entry.shot = result_shot(frame, screen, entry.record, reader.refs.clone(), move || {
                    thread::sleep(turn.saturating_duration_since(Instant::now()));
                    shoot_in(0)
                });
            }
            emit(entry)?;
        }
    }
}

struct Monitor {
    refs: Arc<RefSet>,
    jackets: PathBuf,
    control: Arc<Control>,
    thread: thread::Thread,
    rx: Receiver<Entry>,
    /// 완료창에 뜬 곡과 그때
    seen: Receiver<(Pattern, u64)>,
}

impl Monitor {
    fn start(hwnd: isize, refs: Arc<RefSet>, jackets: PathBuf, register: bool) -> Self {
        let (send, rx) = sys::channel(hwnd, READY);
        // 바로 안 알려도 돼서 창 메시지 없이 쌓아 두고 주기 타이머가 가져감
        let (tell, seen) = mpsc::channel();
        let control = Arc::new(Control { register, ..Control::default() });
        let (shared, dir, flag) = (refs.clone(), jackets.clone(), control.clone());
        let handle = thread::spawn(move || {
            let _ = monitor(Reader::with(shared, dir), &flag, |entry| {
                send(Entry { at: varchive::now(), ..entry });
                Ok(())
            }, |pattern| {
                let _ = tell.send((pattern, varchive::now()));
            });
        });
        Self { refs, jackets, control, thread: handle.thread().clone(), rx, seen }
    }

    /// 재킷이 그대로인 갱신은 `refs`를 이어 쓰지만 폴더는 세대마다 바뀌고 옛 폴더는 지워짐
    /// 감시를 새로 시작하면 보던 판을 놓쳐서 바뀐 것만 알려 줌
    fn follow(&mut self, refs: &Arc<RefSet>, jackets: &Path) {
        if !Arc::ptr_eq(&self.refs, refs) || self.jackets != jackets {
            (self.refs, self.jackets) = (refs.clone(), jackets.to_owned());
            *self.control.moved.lock().unwrap() = Some((refs.clone(), jackets.to_owned()));
            self.thread.unpark();
        }
    }
}

impl Drop for Monitor {
    fn drop(&mut self) {
        // 감시마다 수신 통로도 함께 버려 늦게 읽은 기록을 받지 않음
        self.control.stop.store(true, Ordering::Release);
    }
}

const JUDGE_FILE: &str = "varchive-judges.json";

fn judge_key(user: u64, chart: Chart, code: &str) -> String {
    format!("{user}/{}/{}/{}/{code}", chart.song, chart.mode.label(), chart.diff.label())
}

type Reply = Result<Outcome, Problem>;

/// 보내기 직전에 전 기록을 다시 받아서 보낸 기록도 응답과 같이 옴
struct Sending {
    rx: Receiver<(upload::Entry, upload::Sent)>,
    item: Option<Entry>,
    /// 보낼 때 연결돼 있던 회원
    user: u64,
    /// 새로 받기 전 그 곡의 사본
    before: SongRecords,
}

fn notice(entry: &upload::Entry, reply: &Reply) -> Option<(String, Badge)> {
    match reply {
        Ok(Outcome::Success(true)) => {
            Some((format!("{}\n{}", entry.news(), entry.notice_text()), Badge::Done))
        }
        Ok(Outcome::Success(false)) => None,
        Ok(Outcome::Skip(code)) => Some((format!("기록 등록 실패\n{}", side::refusal(*code)), Badge::Failed)),
        Err(problem) => Some((format!("기록 등록 실패\n{}", side::reason(problem)), Badge::Failed)),
    }
}

pub fn glow(judge: Judge) -> Option<Glow> {
    match judge {
        Judge::Standard => None,
        Judge::Hard => Some(Glow::Hard),
        Judge::Max => Some(Glow::Max),
    }
}

pub(crate) fn chart(pattern: Pattern) -> Option<Chart> {
    let mode = Mode::ALL.into_iter().find(|&m| varchive::button(m) == pattern.button)?;
    Some(Chart { song: pattern.song, mode, diff: Diff::ALL[pattern.diff as usize] })
}

/// 전 기록과 견줄 수 있음, 조회 API가 판정을 안 가려서 하드와 맥스는 사본 없이 보냄
/// 다른 버튼은 못 받았어도 이 버튼 사본만 있으면 됨
fn ready(item: &Entry, cache: &varchive::Cache) -> bool {
    item.judge != Judge::Standard || chart(item.pattern).is_some_and(|c| cache.known(c.mode))
}

/// 사본보다 안 좋아도 서버 기록과 견줌
/// 선곡 화면에서 읽은 건 이번 판이 아닌 전 최고 기록일 수 있음, 서버에서 일부러 지운 기록을 다시 올리게 돼서 뺌
fn always_checked(item: &Entry) -> bool {
    item.judge == Judge::Standard && item.source != LIST
}

/// 전 기록과 안 견준 채로 둠
fn uncompared(item: &Entry) -> Option<upload::Entry> {
    let Record { score, max_combo, .. } = item.record;
    upload::Entry::better(chart(item.pattern)?, item.judge, score, max_combo, None)
}

/// 등록한 기록 하나, 못 보냈으면 그 이유
pub struct Done {
    /// 받은 차례 (`Jobs::serial`), 같은 채보의 줄도 이걸로 가림
    pub id: usize,
    user: Option<u64>,
    at: u64,
    /// 등록하거나 못 보낸 날 (`day`)
    pub day: i32,
    /// 친 때, 성과 등록 창에서 올렸으면 없음
    pub played: Option<u64>,
    pub entry: upload::Entry,
    pub failed: Option<String>,
    pub feats: Feats,
}

impl Done {
    fn new(user: Option<u64>, at: u64, entry: upload::Entry, failed: Option<String>) -> Self {
        Self { id: 0, user, at, day: sys::local_day(at).unwrap_or_default(), played: None, entry, failed, feats: Feats::default() }
    }

    /// 파일에 남은 그 기록, 전 기록은 파일에 레이트로만 남아 점수와 다를 수 있어서 안 견줌
    fn matches(&self, saved: &history::Saved) -> bool {
        let key = |user, at, e: &upload::Entry| (user, at, e.chart, e.judge, e.rate, e.max_combo, e.replaces);
        key(self.user, self.at, &self.entry) == key(Some(saved.user), saved.at, &saved.entry)
    }
}

fn saved(raw: &[u8]) -> Vec<Done> {
    history::parse_all(raw).map(|s| Done { feats: s.feats, played: s.played, ..Done::new(Some(s.user), s.at, s.entry, None) }).collect()
}

/// 이룬 것을 아직 안 센 등록
#[derive(Clone)]
struct Fresh {
    user: u64,
    /// `Done::id`
    id: usize,
    chart: Chart,
    before: Before,
}

#[derive(Default)]
pub struct Jobs {
    monitor: Option<Monitor>,
    account: Option<u64>,
    // 보낸 레이트와 맥스 콤보, 서버가 갱신을 확인해 전 기록으로 표시할 수 있는지
    judged: BTreeMap<String, (u16, bool, bool)>,
    pending: VecDeque<Entry>,
    batch: VecDeque<Entry>,
    failed: Vec<Entry>,
    /// 연결이 끊긴 회원의 못 보낸 기록, 같은 회원을 다시 연결하면 `failed`로 돌아옴
    kept: BTreeMap<u64, Vec<Entry>>,
    /// 눌러서 다시 보내는 중, 또 실패하면 알림
    asked: bool,
    sending: Option<Sending>,
    notices: VecDeque<(Instant, String, Badge, upload::Entry)>,
    /// 스크린샷을 저장하지 못함, 저장 스레드가 켬
    unsaved: Arc<AtomicBool>,
    /// 이 앱으로 등록한 기록, 최근 것부터, 못 보낸 줄은 앱을 끄면 사라짐
    done: VecDeque<Done>,
    /// 점수나 레이트를 직접 읽은 판, 최근 것부터, 켜기 전 판은 통계에 보이는 날까지만
    pub scores: VecDeque<Score>,
    /// 켜기 전까지 등록한 기록과 친 판을 푸는 중, 창을 열 때 받음 (`take_history`)
    old: Option<thread::JoinHandle<(Vec<Done>, Vec<Score>)>>,
    /// `done`이 바뀔 때마다 늘어남
    pub serial: usize,
    fresh: Vec<Fresh>,
    /// `fresh`로 이룬 것을 세는 중
    looking: bool,
    /// 방금 등록한 기록을 이룬 것과 한 번에 보이려고 앱 창의 목록이 기다리는 중
    pub held: bool,
}

impl Jobs {
    pub fn done(&self, user: Option<u64>) -> impl Iterator<Item = &Done> {
        self.done.iter().filter(move |d| d.user == user)
    }

    /// 다시 보낸 기록이나 더 좋은 기록이 답을 받으면 못 보냈던 줄은 지움
    fn clear_failed(&mut self, user: Option<u64>, entry: &upload::Entry) {
        self.clear_below(user, entry, &entry.merged());
    }

    /// 못 보낸 줄에서 `best`보다 나은 게 없는 것을 지움
    fn clear_below(&mut self, user: Option<u64>, entry: &upload::Entry, best: &varchive::Record) {
        let kept = self.done.len();
        self.done.retain(|d| {
            d.failed.is_none() || d.user != user || (d.entry.chart, d.entry.judge) != (entry.chart, entry.judge)
                || d.entry.improves(best)
        });
        self.serial += usize::from(self.done.len() < kept);
    }

    /// 이미 올라가 있는 기록의 못 보냈던 줄을 지움
    fn clear_uploaded(&mut self, item: &Entry) {
        if let Some(entry) = uncompared(item) {
            self.clear_failed(self.account, &entry);
        }
    }

    fn waits(&self, item: &Entry, cache: &varchive::Cache) -> bool {
        !ready(item, cache) || self.candidate(item, cache).is_some()
    }

    /// 사본이 바뀐 뒤 부름, 성과 등록 창 등 다른 길로 올라간 기록은 더 기다리지 않음
    pub fn settle(&mut self, cache: &varchive::Cache) {
        let (mut failed, mut batch) = (std::mem::take(&mut self.failed), std::mem::take(&mut self.batch));
        let (mut kept, user) = (std::mem::take(&mut self.kept), cache.verified_member());
        let waits = |item: &Entry| self.waits(item, cache);
        failed.retain(waits);
        batch.retain(waits);
        // 하드와 맥스는 연결된 회원 것만 견줄 수 있어서 다시 연결할 때 봄
        if let Some(items) = user.and_then(|user| kept.get_mut(&user)) {
            items.retain(|item| item.judge != Judge::Standard || waits(item));
        }
        (self.failed, self.batch, self.kept) = (failed, batch, kept);
        // 자동 등록을 직접 끄면 기다리던 기록은 버려도 줄은 남아서 줄도 따로 봄
        let lines = self.done.len();
        self.done.retain(|d| {
            let c = d.entry.chart;
            d.failed.is_none() || user.is_none() || d.user != user || d.entry.judge != Judge::Standard
                || cache.record(c.song, c.mode, c.diff).is_none_or(|r| d.entry.improves(r))
        });
        self.serial += usize::from(self.done.len() < lines);
    }

    /// 성과 등록 창은 자동 등록을 꺼도 쓸 수 있어서 회원을 따로 받음
    pub fn log(&mut self, user: Option<u64>, at: u64, entry: &upload::Entry, failed: Option<String>) {
        self.clear_failed(user, entry);
        self.held = false;
        self.serial += 1;
        self.done.push_front(Done { id: self.serial, ..Done::new(user, at, entry.clone(), failed) });
    }

    /// 서버가 갱신한 기록, 등록 직전 기록을 모르면 이룬 것을 못 셈
    pub fn registered(&mut self, user: u64, (at, played): (u64, Option<u64>), entry: &upload::Entry, before: Before) {
        self.log(Some(user), at, entry, None);
        self.done[0].played = played;
        // 하드와 맥스는 조회 API가 안 줘서 못 셈
        if entry.judge == Judge::Standard {
            self.fresh.push(Fresh { user, id: self.serial, chart: entry.chart, before });
        }
    }

    /// 방금 등록한 기록의 이룬 것을 곧 셀 수 있는지, 보낼 게 더 있으면 다 보낸 뒤에야 셈
    fn soon(&self) -> bool {
        !self.looking && self.batch.is_empty() && self.pending.is_empty()
            && matches!(self.fresh[..], [Fresh { id, before: Some(_), .. }] if id == self.serial)
    }

    /// 센 것을 줄에 붙이고 저장할 것을 돌려줌
    /// 세는 사이 또 등록했으면 받은 기록에 그게 섞였을 수 있어서 버리고 같이 다시 셈
    fn achieved(&mut self, feats: Vec<(usize, Feats)>, busy: bool) -> Vec<(history::Key, Feats)> {
        (self.looking, self.held) = (false, false);
        if busy || !self.fresh.iter().map(|f| f.id).eq(feats.iter().map(|(id, _)| *id)) {
            return Vec::new();
        }
        self.fresh.clear();
        let mut found = Vec::new();
        for (id, feats) in feats.into_iter().filter(|(_, feats)| !feats.is_empty()) {
            // 그사이 지운 줄은 뺌
            let Some(done) = self.done.iter_mut().find(|d| d.id == id) else { continue };
            done.feats = feats.clone();
            found.extend(done.user.map(|user| ((user, done.at, done.entry.chart, done.entry.rate, done.entry.max_combo), feats)));
        }
        self.serial += usize::from(!found.is_empty());
        found
    }

    /// 목록과 저장한 내역에서 지움, 파일에서 못 지우면 목록도 그대로
    /// 서버에 올라간 기록과 다시 보내려고 기다리는 기록은 안 건드림
    pub fn remove(&mut self, store: &Path, ids: &[usize]) -> std::io::Result<()> {
        // 못 보낸 기록은 파일에 없음, 똑같은 기록이 여럿이면 고른 수만큼만 지움
        let ids: HashSet<_> = ids.iter().collect();
        let mut gone: VecDeque<&Done> = self.done.iter().filter(|d| d.failed.is_none() && ids.contains(&d.id)).collect();
        if !gone.is_empty() {
            history::remove(store, gone.len(), |saved| gone.iter().position(|d| d.matches(saved)).and_then(|i| gone.remove(i)).is_some())?;
        }
        self.done.retain(|d| !ids.contains(&d.id));
        self.held = false;
        self.serial += 1;
        Ok(())
    }

    /// 파일은 바로 읽고 푸는 건 다른 스레드에 맡김, 그 뒤에 덧붙는 기록은 따로 알려서 (`music::logger`) 두 번 안 들어감
    pub fn load_history(&mut self, store: &Path) {
        let (raw, plays) = (history::read(store), scores::read(store));
        self.old = Some(thread::spawn(move || (saved(&raw), scores::since(&plays, scores::first_day()).collect())));
    }

    /// 덜 풀렸으면 기다림, 창이 먼저 뜨면 빈 목록이 잠깐 보임
    pub fn take_history(&mut self) {
        if let Some(old) = self.old.take() {
            let (done, scores) = old.join().unwrap_or_default();
            for done in done {
                self.serial += 1;
                self.done.push_back(Done { id: self.serial, ..done });
            }
            self.scores.extend(scores);
        }
    }

    /// 기록을 넘었는지와 상관없이 친 판으로 남기고 파일에 적을 줄을 돌려줌
    fn count(&mut self, item: &Entry) -> Option<String> {
        // 선곡 화면이나 방의 최고 기록은 이번 판 점수인지 몰라 등록 내역으로만 셈
        if item.source == LIST {
            return None;
        }
        // 창 없이 다시 켜면 아직 안 합쳐져서 끄기 전에 센 판을 또 셈
        self.take_history();
        let entry = uncompared(item)?;
        let user = self.account?;
        if self.scores.front().is_some_and(|last| last.same(entry.chart, item.at)) {
            return None;
        }
        let day = sys::local_day(item.at)?;
        let score = Score { user, at: item.at, day, chart: entry.chart, judge: entry.judge, rate: entry.rate, max_combo: entry.max_combo };
        let line = score.line(item.kind.key(), item.score());
        // 파일과 같이 새 판을 남길 때만 지난 판을 버림
        let first = scores::first_day();
        self.scores.retain(|s| s.day >= first);
        self.scores.push_front(score);
        Some(line)
    }

    pub fn load_judges(&mut self, store: &Path) {
        self.judged = std::fs::read(store.join(JUDGE_FILE)).ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        if self.judged.values().any(|&(rate, _, _)| !(1..=10_000).contains(&rate)) {
            self.judged.clear();
        }
    }

    fn candidate(&self, item: &Entry, cache: &varchive::Cache) -> Option<upload::Entry> {
        let chart = chart(item.pattern)?;
        let Record { score, max_combo, .. } = item.record;
        if !ready(item, cache) {
            return None;
        }
        let Some(code) = upload::judge_code(item.judge) else {
            return upload::improvement(cache, chart, score, max_combo);
        };
        let key = judge_key(self.account?, chart, code);
        let last = self.judged.get(&key);
        let previous = last.map(|&(rate, max_combo, _)| varchive::Record::from_rate(rate, max_combo));
        let mut entry = upload::Entry::better(chart, item.judge, score, max_combo, previous.as_ref())?;
        // 갱신되지 않은 값은 재전송을 거르는 데만 씀
        if let Some((_, _, false)) = last {
            entry.previous = None;
        }
        Some(entry)
    }

    fn remember(&mut self, user: u64, entry: &upload::Entry, updated: bool, store: &Path) {
        let Some(code) = upload::judge_code(entry.judge) else { return };
        let key = judge_key(user, entry.chart, code);
        let (rate, had, known) = self.judged.get(&key).copied().unwrap_or((0, false, true));
        // 맥스 콤보만 새로 붙어도 갱신됐다고 답해서, 모르던 전 레이트는 여전히 모름
        let known = updated && (known || had || !entry.max_combo);
        // 서버도 레이트와 맥스 콤보를 따로 좋은 쪽으로 남김
        self.judged.insert(key, (rate.max(entry.rate), entry.max_combo || had, known));
        if let Err(e) = sys::save_file(&store.join(JUDGE_FILE), &serde_json::to_vec(&self.judged).unwrap()) {
            eprintln!("판정별 기록 저장 실패 {e}");
        }
    }

    fn sync_member(&mut self, popup: &mut Popup) -> bool {
        let linked = popup.records.matches_account(popup.account_no);
        let changed = linked && popup.auto_member != popup.account_no;
        if changed {
            // 이전 회원을 모르면 다른 회원으로 바뀌었다고 볼 수 없음
            if popup.auto_member.is_some() {
                popup.auto_record = false;
                // 앱을 끈 사이 계정 파일이 바뀌었으면 켤 때는 앞 계정을 몰라서 여기서 지움
                (popup.music_uploaded_at, popup.music_count) = (0, 0);
            }
            popup.auto_member = popup.account_no;
        }
        popup.sync_auto_record();
        // 다른 회원으로 바뀌어 꺼졌을 때는 전 회원의 못 보낸 기록이 남아야 함
        if linked && self.account == popup.account_no && !popup.auto_record {
            self.forget();
        }
        if self.connect(popup.account_no.filter(|_| linked && popup.auto_record)) {
            // 끊긴 사이 다른 길로 올라간 기록은 더 안 기다림
            self.settle(&popup.records);
        }
        changed
    }

    /// 회원이 바뀌었으면 참
    fn connect(&mut self, account: Option<u64>) -> bool {
        if self.account == account {
            return false;
        }
        self.monitor = None;
        self.notices.clear();
        if let Some(user) = self.account {
            self.put_away(user);
        }
        self.account = account;
        self.failed = account.and_then(|user| self.kept.remove(&user)).unwrap_or_default();
        true
    }

    /// 아직 안 보낸 기록도 실패한 것으로 둠, 다시 연결했을 때 저절로 보내면 안 됨
    fn put_away(&mut self, user: u64) {
        let mut items = std::mem::take(&mut self.failed);
        items.extend(self.batch.drain(..).chain(self.pending.drain(..)));
        for item in items.iter_mut().filter(|item| !item.tried) {
            item.tried = true;
            if let Some(entry) = uncompared(item) {
                self.log(Some(user), varchive::now(), &entry, Some(side::reason(&Problem::Cancelled)));
            }
        }
        self.kept.insert(user, items);
    }

    /// 자동 등록을 직접 끔, 보낸 요청이 끝나야 다음 요청을 시작하되 답은 무시
    fn forget(&mut self) {
        if let Some(sending) = &mut self.sending {
            sending.item = None;
        }
        self.pending.clear();
        self.batch.clear();
        self.failed.clear();
        self.kept.clear();
    }

    /// 끈 종류와 판정은 기다리던 기록도 버림
    /// 보내는 중인 건 등록되면 사본에도 넣어야 해서 답까지 받음
    fn keep(&mut self, kinds: [bool; Kind::ALL.len()], hard_max: bool) {
        let on = |item: &Entry| item.allowed(kinds, hard_max);
        self.pending.retain(on);
        self.batch.retain(on);
        self.failed.retain(on);
        self.kept.values_mut().for_each(|items| items.retain(on));
    }

    fn enqueue(&mut self, item: Entry, cache: &varchive::Cache) {
        if item.record.rate == 0 || !always_checked(&item) && ready(&item, cache) && self.candidate(&item, cache).is_none() {
            return;
        }
        self.pending.push_back(item);
    }

    /// 사본을 기다리거나 다른 회원으로 다시 연결해야 보낼 수 있는 기록도 종료하면 사라짐
    fn blocks_update(&self, cache: &varchive::Cache) -> bool {
        !self.pending.is_empty() || !self.batch.is_empty() || self.sending.is_some()
            || self.kept.values().any(|items| !items.is_empty()) || self.failed.iter().any(|item| self.waits(item, cache))
    }

    /// 더 좋은 기록이 이미 올라간 건 다시 안 보내서 빼고, 같은 채보는 하나로 셈
    fn unsent(&self, cache: &varchive::Cache) -> (usize, bool) {
        let sending = self.sending.as_ref().filter(|s| Some(s.user) == self.account).and_then(|s| s.item.as_ref());
        // 사본을 기다리는 기록까지 보내는 중으로 치면 다른 기록도 못 누름
        let again: Vec<_> = self.batch.iter().chain(sending).filter(|item| item.tried && ready(item, cache)).collect();
        let mut charts: Vec<(Pattern, Judge)> = Vec::new();
        for item in self.failed.iter().chain(again.iter().copied()) {
            let key = (item.pattern, item.judge);
            if !charts.contains(&key) && self.candidate(item, cache).is_some() {
                charts.push(key);
            }
        }
        (charts.len(), !again.is_empty())
    }

    /// 눌러서 보냈는데 서버에 이미 있음, 알림이 없으면 눌린 줄 모름
    fn already(&mut self, item: &Entry, entry: &upload::Entry, at: Instant) {
        if item.tried && self.asked {
            let entry = upload::Entry { previous: Some(entry.merged()), ..entry.clone() };
            self.notices.push_back((at, "기록 등록 완료\n이미 등록된 기록이에요".into(), Badge::Done, entry));
        }
    }

    /// 못 보낸 기록을 새로 보낼 기록이 생길 때까지 안 기다리고 보냄, 보내던 중이면 그 뒤에
    fn resend(&mut self) {
        self.asked |= !self.failed.is_empty();
        for item in std::mem::take(&mut self.failed).into_iter().rev() {
            self.batch.push_front(item);
        }
    }

    /// 마지막 값은 사본보다 좋은지, 아니면 새로 받은 서버 기록보다 좋을 때만 보냄
    fn next(&mut self, cache: &varchive::Cache) -> Option<(Entry, upload::Entry, bool)> {
        let ready = |item: &Entry| ready(item, cache);
        loop {
            if let Some(i) = self.batch.iter().position(ready) {
                let item = self.batch.remove(i)?;
                if let Some(entry) = self.candidate(&item, cache) {
                    return Some((item, entry, true));
                }
                self.clear_uploaded(&item);
                continue;
            }
            self.asked = false;
            // 새로 보낼 기록이 있어야 실패한 기록도 한 번씩 다시 보냄
            let mut new = self.pending.remove(self.pending.iter().position(ready)?)?;
            let Some(entry) = self.candidate(&new, cache) else {
                match uncompared(&new).filter(|_| always_checked(&new)) {
                    Some(entry) => return Some((new, entry, false)),
                    None => continue,
                }
            };
            // 다시 연결하면 떠 있던 완료창을 또 읽어서, 되살린 것과 두 번 보내게 됨
            // 선곡 화면에서 다시 읽은 것엔 사진이 없어서, 그럴 땐 먼저 읽은 것을 보냄
            let same = |old: &Entry, new: &Entry| (old.kind, old.pattern, old.judge, old.record) == (new.kind, new.pattern, new.judge, new.record);
            while let Some(i) = self.failed.iter().rposition(|old| same(old, &new)) {
                let old = self.failed.remove(i);
                if new.shot.is_none() {
                    new = Entry { tried: false, ..old };
                }
            }
            if self.failed.is_empty() {
                return Some((new, entry, true));
            }
            self.batch.extend(self.failed.drain(..));
            self.batch.push_back(new);
        }
    }

    fn next_notice(&mut self, now: Instant, visible: bool) -> Option<(String, Badge, upload::Entry)> {
        while self.notices.front().is_some_and(|(at, ..)| now.duration_since(*at) > Duration::from_secs(5)) {
            self.notices.pop_front();
        }
        if !visible {
            return None;
        }
        self.notices.pop_front().map(|(_, text, badge, entry)| (text, badge, entry))
    }

    /// 보내는 사이 연결이 끊기거나 다른 회원으로 바뀜
    /// 지금 사본과 알림은 다른 회원 것일 수 있어서 보낸 회원의 기록과 줄만 고침
    fn late(&mut self, user: u64, item: Entry, entry: &upload::Entry, reply: Option<&Reply>, latest: Option<&SongRecords>) {
        match reply {
            Some(reply @ (Err(_) | Ok(Outcome::Skip(_)))) => self.finish(user, item, entry, Instant::now(), reply),
            // 서버에 있는 기록보다 안 좋은 건 더 안 기다림
            _ => {
                // 안 보냈으면 `entry`의 전 기록이 옛 사본 것이라 새로 받은 기록을 봄
                let seen = latest.filter(|_| reply.is_none()).and_then(|l| l[entry.chart.diff.index()].clone());
                let best = seen.unwrap_or_else(|| entry.merged());
                if let Some(items) = self.kept.get_mut(&user) {
                    items.retain(|item| (chart(item.pattern), item.judge) != (Some(entry.chart), entry.judge)
                        || uncompared(item).is_some_and(|e| e.improves(&best)));
                }
                self.clear_below(Some(user), entry, &best);
            }
        }
    }

    fn finish(&mut self, user: u64, item: Entry, entry: &upload::Entry, at: Instant, reply: &Reply) {
        let connected = self.account == Some(user);
        let Some((text, badge)) = notice(entry, reply) else {
            // 등록되고 답만 못 받은 기록은 다시 보내면 갱신이 아니라고 옴
            self.clear_failed(Some(user), entry);
            return self.already(&item, entry, at);
        };
        // 다시 보내다 또 실패한 건 이미 알렸음, 눌러서 보냈으면 처음 하나만 알림
        // 서버의 거절은 다시 안 보내는 마지막 답이라 늘 알림
        if connected && (reply.is_ok() || !item.tried || std::mem::take(&mut self.asked)) {
            self.notices.push_back((at, text, badge, entry.clone()));
        }
        let why = Some(match reply {
            // 갱신된 기록은 `music::logger`가 따로 알림, 그사이 자동 등록을 끄거나 계정을 바꿔도 안 빠짐
            Ok(Outcome::Success(_)) => return,
            Ok(Outcome::Skip(code)) => side::refusal(*code).into(),
            Err(problem) => side::reason(problem),
        });
        if !item.tried {
            self.log(Some(user), varchive::now(), entry, why);
        } else if let Some(line) = self.done.iter_mut().find(|d| {
            d.failed.is_some() && d.failed != why && d.user == Some(user)
                && (d.entry.chart, d.entry.judge, d.entry.rate, d.entry.max_combo) == (entry.chart, entry.judge, entry.rate, entry.max_combo)
        }) {
            // 줄을 다시 넣으면 오래된 줄이 방금 친 줄 위로 올라옴
            line.failed = why;
            self.serial += 1;
        }
        // 서버가 거절한 기록은 다시 보내도 같은 답이라 이유만 남김
        if let Err(problem) = reply {
            let item = Entry { tried: true, ..item };
            if !connected {
                self.kept.entry(user).or_default().push(item);
                return;
            }
            self.failed.push(item);
            // 연결이 끊겼거나 서버가 다 거절하면 나머지도 같은 답이라 다음 기록 때로 미룸
            // 방금 친 기록은 알림과 줄이 남게 한 번은 보냄
            // 다른 번호는 그 기록만의 문제일 수 있어서 계속 보냄, 멈추면 맨 앞에서 뒤를 늘 막음
            if matches!(problem, Problem::Network(FailureKind::Network | FailureKind::Timeout) | Problem::Response(401 | 429 | 502..=504)) {
                let (tried, new) = self.batch.drain(..).partition::<VecDeque<_>, _>(|item| item.tried);
                self.failed.extend(tried);
                self.batch = new;
            }
        }
    }
}

/// 자동 등록 토글 값, V-Archive를 연결하지 않아 못 켜면 None
pub fn switch(a: &App) -> Option<bool> {
    a.popup.toggle_status(crate::popup::Toggle::AutoRecord).1
}

pub fn blocks_update(a: &App) -> bool {
    a.side.model.busy() || a.auto.blocks_update(&a.popup.records)
}

/// 못 보낸 기록 수와 지금 다시 보내는 중인지
pub fn unsent(a: &App) -> (usize, bool) {
    if switch(a) == Some(true) { a.auto.unsent(&a.popup.records) } else { (0, false) }
}

/// 트레이 메뉴에서 누름
pub fn resend(a: &mut App) {
    a.auto.resend();
    go_on(a);
}

/// 트레이 메뉴 줄: 연결이 없으면 그 안내, 아니면 쓰고 있는 곡 데이터가 나온 때
pub fn summary(a: &App) -> Option<String> {
    match switch(a) {
        None => Some(NEEDS_LINK.into()),
        _ => a.updates.data_at().map(|at| format!("패턴 업데이트 · {}", varchive::ago(at, varchive::now()))),
    }
}

pub fn sync(a: &mut App) {
    // 감시를 새로 시작하면 아직 안 가져온 곡도 같이 버려짐
    receive_seen(a);
    if a.auto.sync_member(&mut a.popup) {
        crate::save_settings(a);
    }
    let account = a.auto.account;
    // 종류를 다 꺼도 통계에 넣을 점수는 읽음
    let register = account.is_some();
    let Some(refs) = a.refs.as_ref().filter(|_| register || a.popup.played) else {
        a.auto.monitor = None;
        return;
    };
    let jackets = a.popup.jacket_dir();
    match &mut a.auto.monitor {
        // 등록을 켜면 처음부터 다시 봐야 이미 떠 있는 완료창도 등록함
        Some(m) if m.control.register == register => m.follow(refs, jackets),
        monitor => *monitor = Some(Monitor::start(a.popup.hwnd.0 as isize, refs.clone(), jackets.to_owned(), register)),
    }
    if let Some(m) = &a.auto.monitor {
        for (shots, on) in m.control.shots.iter().zip(a.popup.auto_kinds.into_iter().chain([a.popup.auto_hard_max])) {
            shots.store(register && a.popup.screenshots && on, Ordering::Relaxed);
        }
    }
}

pub fn settings_changed(a: &mut App) {
    let was_on = a.auto.account.is_some();
    sync(a);
    a.auto.keep(a.popup.auto_kinds, a.popup.auto_hard_max);
    // MUSIC DATA를 등록하는 중에 다시 받으면 등록해서 고친 사본을 덮음, 등록이 끝나면 어차피 맞춰짐
    let uploading = matches!(a.side.model.phase, side::Phase::Uploading { .. });
    if !was_on && a.auto.account.is_some() && !uploading {
        crate::request_records(a);
    }
}

fn start_next(a: &mut App) {
    if a.auto.sending.is_some() || a.side.model.busy() {
        return;
    }
    let Some(user) = a.auto.account else { return };
    let Some(path) = &a.popup.account_path else { return };
    let Some((item, mut entry, better)) = a.auto.next(&a.popup.records) else { return };
    let (path, token, log) = (path.clone(), a.popup.records.token.clone(), music::logger(a));
    let origin = history::Origin { source: item.source, played: Some(item.at), score: item.score() };
    let body = upload::single_body(&entry, a.popup.songs());
    let (send, rx) = sys::channel(a.popup.hwnd.0 as isize, READY);
    let before = a.popup.records.song(entry.chart.song, entry.chart.mode);
    a.auto.sending = Some(Sending { rx, item: Some(item), user, before });
    thread::spawn(move || {
        let account = upload::read_account(&path).map_err(Problem::Account).and_then(|account| {
            if account.user_no != user {
                return Err(Problem::AccountMismatch);
            }
            Ok((account, body?))
        });
        let sent = match account {
            Ok((account, body)) => upload::upload_one(&account, &token, &mut entry, better, body),
            // 원래 안 보낼 판이면 실패를 알릴 것도 없음
            Err(problem) => (None, better.then_some(Err(problem)), None),
        };
        if matches!(sent.1, Some(Ok(Outcome::Success(true)))) {
            log(user, &entry, &origin, sent.2);
        }
        send((entry, sent));
    });
}

/// 기다리는 기록부터 보내고, 다 보냈으면 등록한 버튼의 기록을 한 번씩만 다시 받아서 이룬 것을 셈
pub(crate) fn go_on(a: &mut App) {
    start_next(a);
    if a.auto.fresh.is_empty() || a.auto.looking || a.auto.sending.is_some() || a.side.model.busy() {
        return;
    }
    // 새 토큰이 누구 것인지 확인하는 동안은 기다림
    if a.popup.records.checking() {
        return;
    }
    // 그사이 다른 회원으로 바꿨으면 조회 토큰도 다른 회원 것
    let user = a.popup.records.verified_member();
    a.auto.fresh.retain(|f| Some(f.user) == user);
    let Some(user) = user.filter(|_| !a.auto.fresh.is_empty()) else { return };
    a.auto.looking = true;
    let (token, songs, fresh, send) = (a.popup.records.token.clone(), a.popup.songs().to_vec(), a.auto.fresh.clone(), music::achiever(a));
    thread::spawn(move || {
        let done: Vec<_> = fresh.iter().map(|f| (f.chart, f.before)).collect();
        let get = |url: &str| {
            let get = || crate::http::varchive(url, &token, crate::http::RECORD_SECS, &AtomicBool::new(false)).ok();
            // 여기서 못 받으면 다시 셀 때가 없어서 한 번 더
            get().or_else(|| {
                thread::sleep(Duration::from_secs(1));
                get()
            })
        };
        send(fresh.iter().map(|f| f.id).zip(feat::look(user, &done, &songs, get)).collect());
    });
}

pub(crate) fn registered(a: &mut App, user: u64, at: (u64, Option<u64>), entry: &upload::Entry, before: Before) {
    let serial = a.auto.serial;
    a.auto.registered(user, at, entry, before);
    a.auto.held = a.auto.soon() && !a.side.model.busy() && a.client.hold(serial);
}

pub(crate) fn achieved(a: &mut App, feats: Vec<(usize, Feats)>) {
    let busy = a.auto.sending.is_some() || a.side.model.busy();
    let found = a.auto.achieved(feats, busy);
    if !found.is_empty() {
        let store = a.store.clone();
        thread::spawn(move || history::achieve(&store, &found));
    }
    crate::client::sync(a);
}

fn records_changed(a: &mut App) {
    // 사본은 다시 낮아질 수 있어서, 이미 올라간 기록이 기다리는 채로 남으면 그때 또 올라감
    a.auto.settle(&a.popup.records);
    crate::save_records(a);
    a.popup.refresh_record_rows();
    music::records_arrived(a);
}

fn received(a: &mut App, user: u64, mut item: Entry, entry: upload::Entry, reply: Reply) {
    if matches!(reply, Ok(Outcome::Success(true))) && a.popup.screenshots {
        let [mine, others] = a.popup.hidden_names.map(|on| a.popup.hide_names && on);
        shots::save(std::mem::take(&mut item.shot), entry.judge, item.at, Who { mine, others }, a.auto.unsaved.clone());
    }
    // 파일을 잠깐 못 읽은 것까지 연결 해제로 치면 자동 등록이 꺼진 채 남음
    if matches!(reply, Err(Problem::AccountMismatch)) && a.auto.account == Some(user) {
        crate::recheck_account(a);
        // 파일이 다른 회원 것이면 여기서 연결이 끊김, 말없이 멈추면 안 됨
        if a.auto.account != Some(user) {
            a.auto.notices.extend(notice(&entry, &reply).map(|(text, badge)| (Instant::now(), text, badge, entry.clone())));
        }
    }
    if a.auto.account != Some(user) {
        a.auto.late(user, item, &entry, Some(&reply), None);
    } else {
        // 답이 늦는 사이 받은 조회에 이미 있으면 등록된 것
        if reply.is_err() && ready(&item, &a.popup.records) && a.auto.candidate(&item, &a.popup.records).is_none() {
            a.auto.clear_uploaded(&item);
            a.auto.already(&item, &entry, Instant::now());
        } else {
            a.auto.finish(user, item, &entry, Instant::now(), &reply);
        }
    }
    // 보내는 사이에 끈 종류나 판정이면 실패해도 다시 안 보냄
    a.auto.keep(a.popup.auto_kinds, a.popup.auto_hard_max);
    if let Ok(Outcome::Success(updated)) = reply {
        if updated && a.auto.account == Some(user) {
            a.popup.music_uploaded_at = varchive::now();
            crate::save_settings(a);
        }
        a.auto.remember(user, &entry, updated, &a.store);
        if entry.judge == Judge::Standard && a.popup.records.verified_member() == Some(user) {
            if updated {
                entry.apply(&mut a.popup.records);
                records_changed(a);
            } else {
                // 서버에 이미 있던 기록이라 사본이 옛 값임
                crate::request_records(a);
            }
        }
    }
}

/// 완료창에 뜬 곡을 최근 플레이에 넣음 (주기 타이머에서 부름)
pub fn receive_seen(a: &mut App) {
    while let Some((pattern, at)) = a.auto.monitor.as_ref().and_then(|m| m.seen.try_recv().ok()) {
        if let Some(chart) = chart(pattern).filter(|_| a.popup.played) {
            a.played.seen(chart, at);
        }
    }
}

pub fn receive(a: &mut App) {
    // 답을 받다가 연결이 끊기면 감시도 없어져서 그 알림을 띄워도 되는지 모름
    let clear = a.auto.monitor.as_ref().is_some_and(|m| m.control.visible.load(Ordering::Relaxed));
    // 먼저 시작한 조회나 성과 등록이 사본을 교체한 뒤에 한 칸만 반영
    if !a.popup.records.loading && !a.side.model.busy() {
        if let Some((entry, (latest, reply, _))) = a.auto.sending.as_ref().and_then(|s| s.rx.try_recv().ok()) {
            if let Some(Sending { item: Some(item), user, before, .. }) = a.auto.sending.take() {
                let Chart { song, mode, .. } = entry.chart;
                // 계정 파일만 끊겼으면 사본은 아직 그 회원 것
                if a.popup.records.verified_member() == Some(user)
                    && latest.clone().is_some_and(|latest| a.popup.records.replace_song(song, mode, &before, latest)) {
                    records_changed(a);
                }
                match reply {
                    Some(reply) => received(a, user, item, entry, reply),
                    None if a.auto.account == Some(user) => a.auto.already(&item, &entry, Instant::now()),
                    None => a.auto.late(user, item, &entry, None, latest.as_ref()),
                }
                if a.auto.account != Some(user) {
                    // 답이 늦는 사이 받은 조회에 이미 있으면 등록된 것
                    a.auto.settle(&a.popup.records);
                }
                if a.popup.visible {
                    let _ = a.popup.render();
                }
            }
        }
    }
    while let Some(item) = a.auto.monitor.as_ref().and_then(|m| m.rx.try_recv().ok()) {
        // 자동 등록을 끈 종류도 이번 판의 점수를 읽었으면 통계에 들어감
        if let Some(line) = a.auto.count(&item) {
            let store = a.store.clone();
            thread::spawn(move || scores::append(&store, &line));
        }
        if !item.allowed(a.popup.auto_kinds, a.popup.auto_hard_max) {
            continue;
        }
        a.auto.enqueue(item, &a.popup.records);
        // 전에 못 받은 사본을 기다리는 기록도 같이 봄
        if !a.popup.records.loading && a.auto.pending.iter().any(|i| !ready(i, &a.popup.records)) {
            crate::request_records(a);
        }
    }
    go_on(a);
    let unsaved = a.auto.unsaved.load(Ordering::Relaxed);
    if a.auto.notices.is_empty() && !unsaved {
        return;
    }
    let now = Instant::now();
    if a.side.model.busy() || a.job.as_ref().is_some_and(|(_, h)| !h.is_finished()) {
        // 다른 일이 끝나길 기다리는 동안 5초가 지나면 못 보고 사라짐
        a.auto.notices.iter_mut().for_each(|(at, ..)| *at = now);
        return;
    }
    // 게임이 앞에 없으면 플레이를 가릴 일이 없어 게임 화면이 바뀌길 안 기다림
    let visible = !crate::game_front() || a.auto.monitor.as_ref().map_or(clear, |m| m.control.visible.load(Ordering::Relaxed));
    if let Some((text, badge, entry)) = a.auto.next_notice(now, visible) {
        // 실패 알림에는 곡만
        let sent = badge == Badge::Done;
        let art = Art {
            jackets: a.popup.jacket_dir().to_owned(),
            song: entry.chart.song,
            marks: (sent && !entry.only_combo()).then(|| entry.marks()),
            judge: glow(entry.judge).filter(|_| sent),
        };
        a.toast.show_record(&text, badge, 5.0, art);
    } else if unsaved && visible && !a.toast.is_shown() {
        // 바로 띄우면 방금 뜬 등록 알림을 덮음
        a.auto.unsaved.store(false, Ordering::Relaxed);
        a.toast.show("스크린샷 저장 실패\n사진 폴더에 저장하지 못했어요", Badge::Failed, Some(5.0));
    }
}

