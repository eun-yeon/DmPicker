//! 밴픽 화면의 재킷 위 BPM과 별 옆 서열표 층수, 안내 줄 아래에 뜨는 고르는 곡의 패턴 특성

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use dmpicker_engine::result::{ban, Pattern};
use dmpicker_engine::{capture, input, Rect, RefSet, REF_H};
use dmpicker_search::Song;
use windows::core::{w, Result};
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Direct2D::Common::D2D1_COLOR_F;
use windows::Win32::Graphics::Direct2D::{D2D1_DRAW_TEXT_OPTIONS_NONE, D2D1_DRAW_TEXT_OPTIONS_NO_SNAP};
use windows::Win32::Graphics::DirectWrite::{IDWriteTextFormat, DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_PARAGRAPH_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_TRAILING};
use windows::Win32::UI::Accessibility::{SetWinEventHook, UnhookWinEvent, HWINEVENTHOOK};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows_numerics::Matrix3x2;

use crate::anim::{Ease, Tween};
use crate::auto_record::{chart, pressed, Cover, Reader, View};
use crate::gfx::{self, alpha_step, color, rect, with_alpha, Drawing, Gfx};
use crate::played::Lineup;
use crate::playlist::Library;
use crate::popup::{baseline, draw_right, QUICK_EASE, QUICK_SECS};
use crate::recent_filter::fade;
use crate::{sys, traits, varchive, App};

pub const READY: u32 = WM_APP + 13;

const TIMER_FOLLOW: usize = 1;

const IDLE: Duration = Duration::from_millis(500);
/// 곡을 읽는 중이거나 층수가 떠 있을 때
const LIVE: Duration = Duration::from_millis(100);
/// 그때 게임이 뒤에 있으면 화면 대신 창에서 찍어 더 무거워서 덜 봄
const BEHIND: Duration = Duration::from_millis(200);
/// 새로 나온 곡이나 커서가 많이 가린 곡은 못 읽음, 이만큼 본 뒤엔 읽은 곡만 띄우고 나머지는 이만큼에 한 번만 다시 봄
const TRIES: usize = 5;

enum News {
    Up(Board),
    Turn(Turn),
    Down,
    /// 최근 플레이에 남길 것 (`Played::lineup`), 다 읽힌 뒤엔 바뀔 때마다 보냄
    Lineup { lineup: Lineup, at: u64, last: u64 },
}

#[derive(Clone, Copy, Default, PartialEq)]
struct Turn {
    bans: [bool; 5],
    /// 내가 고르는 화면에서 노란 테두리가 있는 곡
    picked: Option<usize>,
}

struct Board {
    songs: [Option<Pattern>; 5],
    turn: Turn,
}

#[derive(Default)]
struct Watch {
    area: Option<Rect>,
    /// 원본 재킷과 다시 맞춰 본 곡만 둠, 곡 데이터에 없는 곡은 가장 닮은 곡으로 읽힘
    /// 제외한 곡은 재킷을 X가 덮어서 다시 못 읽기도 함, 창을 최소화했다 펴도 제외됐는지와 함께 남겨 둠
    songs: [Option<Pattern>; 5],
    turn: Turn,
    tries: usize,
    up: bool,
    /// 게임이 다른 창 뒤에 있거나, 층수를 띄운 채 막 앞으로 나옴
    behind: bool,
    cover: Cover,
    /// 제외한 걸 확실히 본 곡, 게임에서 한 번 제외하면 못 바꿔서 밴픽이 끝날 때까지 그대로
    crossed: [bool; 5],
    /// 마지막으로 남긴 것과, 곡을 아는 밴픽을 마지막으로 본 때
    kept: Lineup,
    last: u64,
    /// 아직 못 읽은 곡이 있어서 안 남긴 것과 마지막으로 본 때
    waiting: Option<(Lineup, u64)>,
}

impl Watch {
    /// `show`는 `Want`와 같음
    fn look(&mut self, reader: &mut Reader, show: bool) -> Option<News> {
        let game = capture::find_game_window();
        let front = game.is_some_and(input::is_foreground);
        self.behind = self.cover.over(front, self.live(), Instant::now());
        // 제목 줄을 누르고 움직이기 전엔 아직 잡은 걸로 안 나와서, 새로 띄우거나 창에서 찍는 건 단추를 뗀 뒤에 함
        if front && (!self.up || self.behind) && pressed() {
            return None;
        }
        // 창을 잡고 있는 동안엔 최소화했을 때처럼 내려 둠
        let open = |game| if self.behind { View::beneath(game, ban::area_rect) } else { View::open(game, ban::area_rect) };
        self.see(game.filter(|&game| !input::is_held(game)).and_then(open), reader, show)
    }

    /// 곡을 읽는 중이거나 층수가 떠 있음
    fn live(&self) -> bool {
        self.up || self.tries > 0
    }

    fn see(&mut self, view: Option<View>, reader: &mut Reader, show: bool) -> Option<News> {
        let area = view.as_ref().map(|v| v.area);
        let last = std::mem::replace(&mut self.area, area);
        let resized = area.zip(last).is_some_and(|(a, b)| (a.w, a.h) != (b.w, b.h));
        let found = view.as_ref().filter(|_| !resized).and_then(|v| {
            let bans = v.part(ban::probe_rect).and_then(|f| ban::bans(v.area, f.view()))?;
            let dark = |i: usize| bans[i] == Some(true);
            // 층수를 안 띄우면 테두리를 한 번 본 뒤엔 막 제외한 곡이 있을 때만 찍음
            let seek = show || self.turn.picked.is_none() || (0..5).any(|i| dark(i) && !self.crossed[i]);
            // 구경하러 들어갈 때도 테두리가 잠깐 떠서, 처음 보였을 땐 내가 고르는 화면인지도 봄
            let mine = || self.turn.picked.is_some() || v.part(ban::guide_rect).is_some_and(|f| ban::choosing(f.view()));
            let picked = seek.then(|| v.part(ban::edge_rect)).flatten().and_then(|f| ban::picked(v.area, f.view())).filter(|_| mine());
            // 캐릭터 커서는 X를 다 가리기도 해서, 꼬리표가 어둡고 노란 테두리가 있어도 제외한 걸로 봄
            // 뒤늦게 나타나는 곡은 꼬리표만 어둡고 테두리는 없음
            let crosses = v.part(ban::cross_rect).map(|f| ban::crosses(v.area, f.view(), bans)).unwrap_or_default();
            Some((bans, picked, std::array::from_fn(|i| crosses[i] || dark(i) && picked == Some(i))))
        });
        let Some((bans, picked, crosses)) = found else {
            // 찍는 사이에 다른 창으로 가면 그 창이 찍혀서 다음에 다시 봄
            if !resized && view.as_ref().is_some_and(|v| !v.steady()) {
                return None;
            }
            let up = self.up;
            *self = if area.is_some() && last == area {
                // 안 보이다 막 돌아온 게 아니면 밴픽이 끝난 것
                Self { area, last: self.last, waiting: self.waiting, cover: self.cover, ..Self::default() }
            } else {
                Self { turn: Turn { picked: None, ..self.turn }, tries: 0, up: false, ..*self }
            };
            return up.then_some(News::Down);
        };
        let before = self.turn;
        self.crossed = std::array::from_fn(|i| self.crossed[i] || crosses[i]);
        self.turn = Turn {
            // 제외한 걸 확실히 본 곡은 커서가 꼬리표를 밝게 덮어도 그대로 둠
            bans: std::array::from_fn(|i| self.crossed[i] || bans[i].unwrap_or(before.bans[i])),
            // 옮겨 가는 순간엔 어느 곡에도 안 보일 수 있어서 보던 곡을 그대로 둠
            picked: picked.or(before.picked),
        };
        if !self.up || self.missing() {
            if self.tries >= TRIES && !(self.tries + 1).is_multiple_of(TRIES) {
                // 통째로 찍을 때마다 게임이 한 프레임 늦음
                self.tries += 1;
            } else if let Some(frame) = view.filter(View::steady).and_then(View::whole) {
                let old = self.songs;
                let read: [_; 5] = std::array::from_fn(|i| old[i].filter(|_| self.tries > 0).or_else(|| reader.card(&frame, i)));
                // 막 돌아와서 앞에서 본 곡이 한 자리도 안 읽히면 어느 밴픽인지 몰라서 다음에 다시 봄
                if self.tries == 0 && old != [None; 5] && read.iter().zip(old).all(|(new, old)| new.zip(old).is_none()) {
                    return None;
                }
                // 하나라도 다른 곡이면 안 보이던 사이 다음 밴픽으로 넘어간 것
                if read.iter().zip(old).all(|(new, old)| new.zip(old).is_none_or(|(new, old)| new == old)) {
                    self.songs = std::array::from_fn(|i| read[i].or(old[i]));
                } else {
                    (self.songs, self.turn.bans, self.crossed) = (read, std::array::from_fn(|i| crosses[i] || bans[i] == Some(true)), crosses);
                }
                self.tries += 1;
                let ready = !self.missing() || self.tries >= TRIES;
                // 커서가 가렸던 곡은 나중에 읽히는 대로 채움
                if ready && (!self.up || self.songs != old) {
                    self.up = true;
                    return Some(self.board());
                }
            }
        }
        (self.up && self.turn != before).then_some(News::Turn(self.turn))
    }

    fn board(&self) -> News {
        News::Up(Board { songs: self.songs, turn: self.turn })
    }

    /// 제외한 곡은 못 읽어도 됨
    fn missing(&self) -> bool {
        self.songs.iter().zip(self.turn.bans).any(|(song, banned)| song.is_none() && !banned)
    }

    /// 최근 플레이에 남길 것이 바뀌었으면 알림
    /// 곡이 하나씩 나타나고 커서에 가리기도 해서, 다 읽히거나 밴픽이 끝날 때까지 기다렸다 한 번에 남김
    fn record(&mut self) -> Option<News> {
        let mut lineup = Lineup { songs: self.songs, bans: self.crossed, mine: self.turn.picked.is_some() };
        if let Some((lineup, at)) = self.waiting.take_if(|(old, _)| !lineup.follows(old)) {
            let last = std::mem::replace(&mut self.last, at);
            return Some(News::Lineup { lineup, at, last });
        }
        // 한 곡도 모르면 어느 판인지 가릴 수 없고, 막 돌아왔으면 곡을 다시 봐야 같은 밴픽인지 앎
        if self.songs == [None; 5] || self.tries == 0 {
            return None;
        }
        let at = varchive::now();
        lineup.mine |= self.waiting.take().is_some_and(|(old, _)| old.mine);
        // 제외한 곡은 X가 덮어서 더 기다려도 못 읽기 쉬움
        if lineup.songs.iter().zip(lineup.bans).any(|(song, banned)| song.is_none() && !banned) {
            self.waiting = Some((lineup, at));
            return None;
        }
        let last = std::mem::replace(&mut self.last, at);
        (std::mem::replace(&mut self.kept, lineup) != lineup).then_some(News::Lineup { lineup, at, last })
    }
}

/// 감시가 도는 동안 바뀌는 것, 새로 시작하면 X가 덮은 곡을 다시 못 읽기도 해서 넘겨주기만 함
#[derive(Clone)]
struct Want {
    /// 층수를 띄울지
    show: bool,
    /// 최근 플레이에 남길지
    keep: bool,
    refs: Arc<RefSet>,
    /// 재킷이 그대로인 갱신에도 바뀌고 옛 폴더는 지워짐
    jackets: PathBuf,
}

impl PartialEq for Want {
    fn eq(&self, other: &Self) -> bool {
        (self.show, self.keep, &self.jackets) == (other.show, other.keep, &other.jackets) && Arc::ptr_eq(&self.refs, &other.refs)
    }
}

struct Monitor {
    want: Want,
    tell: Sender<Want>,
    stop: Arc<AtomicBool>,
    rx: Receiver<News>,
}

impl Monitor {
    fn start(hwnd: HWND, want: Want) -> Self {
        let (send, rx) = sys::channel(hwnd.0 as isize, READY);
        let (tell, changes) = mpsc::channel::<Want>();
        let stop = Arc::new(AtomicBool::new(false));
        let (flag, mut now) = (stop.clone(), want.clone());
        thread::spawn(move || {
            let mut reader = Reader::with(now.refs.clone(), now.jackets.clone());
            let mut watch = Watch::default();
            while !flag.load(Ordering::Acquire) {
                let changed = changes.try_iter().last();
                let again = changed.is_some();
                if let Some(want) = changed {
                    reader = Reader::with(want.refs.clone(), want.jackets.clone());
                    watch.kept = Lineup::default();
                    // 못 읽던 새 곡도 이제 읽힐 수 있어서 쉬지 않고 바로 다시 봄
                    watch.tries = watch.tries.min(TRIES - 1);
                    // 층수만 켜고 끈 거면 최소화하기 전에 덜 읽은 판은 그대로 남겨야 함
                    watch.waiting.take_if(|_| !want.keep);
                    now = want;
                }
                let news = watch.look(&mut reader, now.show);
                // 밴픽 중에 켜면 떠 있는 밴픽부터 알림
                let news = if again && watch.up { Some(watch.board()) } else { news };
                if let Some(news) = news.filter(|_| now.show) {
                    send(news);
                }
                if let Some(news) = now.keep.then(|| watch.record()).flatten() {
                    send(news);
                }
                thread::sleep(if !watch.live() { IDLE } else if watch.behind { BEHIND } else { LIVE });
            }
        });
        Self { want, tell, stop, rx }
    }

    fn follow(&mut self, want: Want) {
        if self.want != want {
            self.want = want.clone();
            let _ = self.tell.send(want);
        }
    }
}

impl Drop for Monitor {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
    }
}

const INK: D2D1_COLOR_F = color(0.835, 0.835, 0.827, 1.0);
/// 곡이 놓인 게임의 검은 판과 같은 짙기
/// 게임이 직접 그리는 커서가 뒤로 들어가서, 다 덮으면 마우스를 놓침
const BAND: D2D1_COLOR_F = color(0.0, 0.0, 0.0, 0.787);
/// 제외한 곡을 게임이 어둡게 하는 만큼
const BANNED: f32 = 0.5;

// 아래는 모두 1440p에서의 크기
/// 숫자는 별의 몸통, `층`은 별의 뾰족한 끝까지와 높이가 같아지는 크기
const FONT: f32 = 24.0;
const LINE_H: f32 = 30.0;
const BPM_INSET: f32 = 9.0;
const BPM_BASELINE: f32 = 572.0;
/// 1080p에서 1px
const BPM_OUTLINE: f32 = 1.333;
/// 별 둘째 줄의 가운데
const CENTER_Y: f32 = 883.0;
/// 곡이 올라오며 나타나는 거리
const RISE: f32 = 20.0;
/// 게임이 SELECT와 OK 안내를 띄우는 줄 바로 아래에 같은 높이로
/// 게임 줄의 끝이 픽셀에 걸치면 사이로 배경이 비쳐서 1만큼 겹침
const BAND_Y: (f32, f32) = (1104.0, 1211.0);
/// 메모 줄, 특성 막대 아래와 메모 위아래가 모두 특성 위 여백과 같아짐
const MEMO_BOTTOM: f32 = 1264.0;
/// 특성 하나의 폭과 특성 사이, 가장 긴 이름이 들어가고 열세 개까지 한 줄에 놓임
const TAG_W: f32 = 128.0;
const TAG_GAP: f32 = 44.0;
const TAG_H: f32 = 21.0;
/// 특성 이름의 위 끝에서 막대까지
const BAR_Y: f32 = 32.0;
const BAR_H: f32 = 10.0;
/// 비스듬히 자른 막대 사이
const BAR_GAP: f32 = 4.0;

struct Tags {
    /// `traits::strongest`
    list: Vec<(String, u8)>,
    hues: [D2D1_COLOR_F; 3],
}

/// 곡 하나에 붙이는 것
struct Mark {
    floor: Option<String>,
    bpm: Option<String>,
    tags: Tags,
    memo: Option<String>,
    rise: Tween,
    light: Tween,
}

impl Mark {
    /// 아직 못 읽었거나 곡 데이터에 없는 곡은 None
    fn new(board: &Board, i: usize, songs: &[Song], library: &Library) -> Option<Self> {
        let c = chart(board.songs[i]?)?;
        let song = songs.iter().find(|s| s.id == c.song)?;
        let floor = song.floor(c.mode, c.diff).map(|f| format!("{f:.1}층"));
        let bpm = (!song.bpm.is_empty()).then(|| format!("{} BPM", song.bpm));
        let list = traits::strongest(song.pattern_tags(c.mode, c.diff)).into_iter().map(|(name, level)| (name.to_owned(), level)).collect();
        let tags = Tags { list, hues: traits::hues(c.diff) };
        let memo = library.memo(c.song, c.mode, c.diff).map(str::to_owned);
        Some(Self { floor, bpm, tags, memo, rise: Tween::new(0.0), light: Tween::new(if board.turn.bans[i] { BANNED } else { 1.0 }) })
    }
}

struct Marks {
    gfx: Gfx,
    floor_font: IDWriteTextFormat,
    tag_font: IDWriteTextFormat,
    scale: f32,
    /// 게임 화면에서 창이 시작하는 자리
    top: i32,
    /// 층수는 곡 칸 끝에, BPM은 그보다 좁은 재킷에 맞춤
    edges: [(f32, f32); 5],
    songs: [Option<Mark>; 5],
    /// 특성이 뜬 정도와 어느 곡의 특성인지
    band: Tween,
    /// 메모 줄이 뜬 정도와 거기 적힌 메모의 곡
    memo: Tween,
    noted: usize,
    told: usize,
    moving: bool,
    leaving: bool,
}

impl Marks {
    /// `gfx`에 지난번 장치가 있으면 가져다 씀
    fn new(hwnd: HWND, game: Rect, songs: [Option<Mark>; 5], gfx: &mut Option<Gfx>) -> Result<Self> {
        let scale = game.h as f32 / REF_H;
        let px = |v: f32| (v * scale).round();
        // 특성이 뜰 때 창 크기를 바꾸면 한 번 깜빡여서 처음부터 다 잡아 둠
        let frame = Rect::new(0, 0, game.w, game.h);
        let top = ban::jacket_rect(frame, 0).y;
        let (w, h) = (game.w, px(MEMO_BOTTOM) as i32 - top);
        unsafe { SetWindowPos(hwnd, Some(HWND_TOPMOST), game.x, game.y + top, w, h, SWP_NOACTIVATE)? };
        // 장치를 매번 새로 만들면 드라이버가 핸들을 조금씩 남김
        let kept = gfx.take().and_then(|mut g| g.fit(w as u32, h as u32).then_some(g));
        let gfx = match kept {
            Some(g) => {
                g.retune(hwnd);
                g
            }
            // 합성기에 올려야 방송용 창에도 비침
            None => Gfx::new(hwnd, w as u32, h as u32, gfx::TOAST_MAX_FPS, Some((0, false)))?,
        };
        let (floor_font, tag_font) = (gfx.floor_format(FONT * scale)?, gfx.ui_format(FONT * scale, DWRITE_FONT_WEIGHT_SEMI_BOLD)?);
        let edges = std::array::from_fn(|i| {
            let (r, place) = ban::jacket_place(frame, i);
            let right = r.x as f32 + place.left + place.size;
            (ban::jacket_rect(frame, i).right() as f32, (right - BPM_INSET * scale).round())
        });
        // 장치를 만드는 동안 앞부분이 지나가지 않게 다 준비된 뒤 움직임
        let mut marks = Self { gfx, floor_font, tag_font, scale, top, edges, songs, band: Tween::new(0.0), memo: Tween::new(0.0), noted: 0, told: 0, moving: true, leaving: false };
        marks.rise();
        Ok(marks)
    }

    /// 뒤늦게 읽은 곡을 채움, 떠 있던 곡은 하던 움직임을 이어 감
    fn fill(&mut self, board: &Board, songs: &[Song], library: &Library) {
        for (i, song) in self.songs.iter_mut().enumerate() {
            match (song, Mark::new(board, i, songs, library)) {
                // 밴픽 중에 곡 데이터를 새로 받으면 값만 바뀜
                (Some(mark), Some(new)) => (mark.floor, mark.bpm, mark.tags, mark.memo) = (new.floor, new.bpm, new.tags, new.memo),
                (song, Some(new)) => *song = Some(new),
                _ => {}
            }
        }
        self.rise();
    }

    fn rise(&mut self) {
        for (i, song) in self.songs.iter_mut().enumerate() {
            if let Some(mark) = song {
                mark.rise.go_delayed(1.0, i as f32 * 0.08, 0.3, Ease::OUT);
            }
        }
    }

    fn px(&self, v: f32) -> f32 {
        (v * self.scale).round()
    }

    /// 1440p에서의 높이가 창 안에서 오는 자리
    fn y(&self, v: f32) -> f32 {
        self.px(v) - self.top as f32
    }

    /// 제외한 곡의 층수와 BPM을 어둡게 하고, 고르는 곡의 특성과 메모를 띄움
    fn turn(&mut self, turn: Turn) {
        for (song, banned) in self.songs.iter_mut().zip(turn.bans) {
            if let Some(mark) = song {
                mark.light.go(if banned { BANNED } else { 1.0 }, QUICK_SECS, QUICK_EASE);
            }
        }
        let told = turn.picked.filter(|&i| self.songs[i].is_some());
        self.told = told.unwrap_or(self.told);
        fade(&mut self.band, told.is_some());
        let noted = told.filter(|&i| self.songs[i].as_ref().is_some_and(|m| m.memo.is_some()));
        self.noted = noted.unwrap_or(self.noted);
        fade(&mut self.memo, noted.is_some());
        self.moving = true;
    }

    /// 올라오던 중이었어도 그 자리에서 흐려짐
    fn leave(&mut self) {
        for mark in self.songs.iter_mut().flatten() {
            mark.rise.snap(mark.rise.value());
            fade(&mut mark.light, false);
        }
        fade(&mut self.band, false);
        fade(&mut self.memo, false);
        (self.moving, self.leaving) = (true, true);
    }

    fn gone(&self) -> bool {
        self.leaving && self.songs.iter().flatten().all(|m| m.light.done())
    }

    fn step(&mut self) {
        self.moving = !(self.band.done() && self.memo.done() && self.songs.iter().flatten().all(|m| m.rise.done() && m.light.done()));
    }

    fn draw(&self) -> Result<()> {
        let g = &self.gfx;
        let d = Drawing::begin(&g.dc, &Matrix3x2::identity());
        g.begin_content(None);
        for (i, song) in self.songs.iter().enumerate() {
            let Some(Mark { floor, bpm, rise, light, .. }) = song else { continue };
            let rise = rise.value();
            let (dy, alpha) = ((1.0 - rise) * self.px(RISE), alpha_step(rise * light.value()));
            let (floor_right, bpm_right) = self.edges[i];
            if let Some(floor) = floor {
                let row = (self.y(CENTER_Y - LINE_H / 2.0) + dy, self.px(LINE_H));
                draw_right(g, &self.floor_font, row, floor_right, floor, with_alpha(INK, alpha))?;
            }
            if let Some(bpm) = bpm {
                let l = g.layout(bpm, &self.floor_font, bpm_right, self.px(LINE_H))?;
                let y = self.y(BPM_BASELINE) + dy.round() - baseline(&l);
                let d = BPM_OUTLINE * self.scale;
                let edge = g.brush(color(0.0, 0.0, 0.0, 0.5 * alpha))?;
                unsafe {
                    l.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_TRAILING)?;
                    // 테두리까지 픽셀에 맞추면 해상도에 따라 굵기가 달라짐
                    for (x, off) in [(-d, -d), (d, -d), (-d, d), (d, d)] {
                        g.dc.DrawTextLayout(gfx::pt(x, y + off), &l, &edge, D2D1_DRAW_TEXT_OPTIONS_NO_SNAP);
                    }
                    g.dc.DrawTextLayout(gfx::pt(0.0, y), &l, &g.brush(gfx::white(alpha))?, D2D1_DRAW_TEXT_OPTIONS_NONE);
                }
            }
        }
        let shown = alpha_step(self.band.value());
        if let Some(Mark { tags, .. }) = self.songs[self.told].as_ref().filter(|_| shown > 0.0) {
            let band = rect(0.0, self.y(BAND_Y.0), g.size.0, self.y(BAND_Y.1));
            unsafe { g.dc.FillRectangle(&band, &g.brush(with_alpha(BAND, shown))?) };
            self.draw_tags(tags, shown)?;
        }
        let shown = alpha_step(self.memo.value());
        if let Some(memo) = self.songs[self.noted].as_ref().and_then(|m| m.memo.as_ref()).filter(|_| shown > 0.0) {
            let band = rect(0.0, self.y(BAND_Y.1), g.size.0, self.y(MEMO_BOTTOM));
            unsafe { g.dc.FillRectangle(&band, &g.brush(with_alpha(BAND, shown))?) };
            let side = self.px(TAG_GAP);
            let l = g.layout_centered(memo, &self.tag_font, g.size.0 - side * 2.0, self.px(TAG_H))?;
            unsafe { g.dc.DrawTextLayout(gfx::pt(side, self.y(BAND_Y.1)), &l, &g.brush(with_alpha(INK, shown))?, D2D1_DRAW_TEXT_OPTIONS_NONE) };
        }
        g.end_content();
        d.end()
    }

    fn paint(&self) -> Result<()> {
        self.draw()?;
        self.gfx.present()
    }

    /// 검은 줄의 가로세로 가운데에 한 줄로
    fn draw_tags(&self, tags: &Tags, alpha: f32) -> Result<()> {
        let g = &self.gfx;
        let (w, gap) = (self.px(TAG_W), self.px(TAG_GAP));
        let step = w + gap;
        let left = ((g.size.0 - step * tags.list.len() as f32 + gap) / 2.0).round();
        let y = self.y((BAND_Y.0 + BAND_Y.1 - BAR_Y - BAR_H) / 2.0);
        for (k, (name, level)) in tags.list.iter().enumerate() {
            let x = left + step * k as f32;
            let l = g.layout(name, &self.tag_font, step, self.px(TAG_H))?;
            unsafe {
                l.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
                g.dc.DrawTextLayout(gfx::pt(x - gfx::BEARING * self.scale, y), &l, &g.brush(with_alpha(traits::ink(INK, *level), alpha))?, D2D1_DRAW_TEXT_OPTIONS_NONE);
            }
            let bar = y + self.px(BAR_Y);
            traits::draw_bar(g, rect(x, bar, x + w, bar + self.px(BAR_H)), self.px(BAR_GAP), *level, tags.hues, alpha)?;
        }
        Ok(())
    }
}

pub struct Window {
    pub hwnd: HWND,
    monitor: Option<Monitor>,
    marks: Option<Marks>,
    /// 숨은 동안 남겨 둔 장치
    gfx: Option<Gfx>,
    /// `marks`를 맞춰 둔 게임 화면
    game: Rect,
    /// 떠 있는 동안 앞 창이 바뀌는 걸 알려 줌
    fronts: HWINEVENTHOOK,
}

/// 뒤에 있던 게임이 앞에 나오면 바로 위에 있던 층수가 밑에 깔림, 타이머를 기다리면 서너 프레임 안 보여서 바로 올림
extern "system" fn fronted(_: HWINEVENTHOOK, _: u32, _: HWND, _: i32, _: i32, _: u32, _: u32) {
    crate::with_app(|a| a.ban_pick.follow());
}

/// 감시를 지금 설정과 곡 데이터에 맞춤
pub fn sync(a: &mut App) {
    a.ban_pick.sync(a.refs.as_ref(), a.popup.jacket_dir(), a.popup.ban_pick, a.popup.played);
}

fn game() -> Option<(capture::Hwnd, Rect)> {
    let game = capture::find_game_window()?;
    Some((game, capture::frame_rect_screen(game)?))
}

impl Window {
    pub fn new(wndproc: WNDPROC) -> Result<Self> {
        let hwnd = sys::create_overlay(w!("DmPickerBanPick"), &format!("{} ban pick", crate::APP_NAME), wndproc)?;
        Ok(Self { hwnd, monitor: None, marks: None, gfx: None, game: Rect::default(), fronts: HWINEVENTHOOK::default() })
    }

    /// 켜고 끄거나 곡 데이터가 바뀐 걸 따라감 (주기 타이머에서 부름), `show`와 `keep`은 `Want`와 같음
    fn sync(&mut self, refs: Option<&Arc<RefSet>>, jackets: &Path, show: bool, keep: bool) {
        let want = refs.filter(|_| show || keep).map(|refs| Want { show, keep, refs: refs.clone(), jackets: jackets.to_owned() });
        if want.is_none() || !show {
            self.hide();
        }
        // 켜져 있는 동안엔 다음 밴픽에 다시 쓰게 남겨 둠
        if !show {
            self.gfx = None;
        }
        match (&mut self.monitor, want) {
            (Some(m), Some(want)) => m.follow(want),
            (monitor, want) => *monitor = want.map(|want| Monitor::start(self.hwnd, want)),
        }
    }

    /// 최근 플레이에 남길 밴픽은 `record`에 넘김
    pub fn receive(&mut self, songs: &[Song], library: &Library, mut record: impl FnMut(Lineup, u64, u64)) {
        while let Some((news, show, keep)) = self.monitor.as_ref().and_then(|m| Some((m.rx.try_recv().ok()?, m.want.show, m.want.keep))) {
            match news {
                // 끄기 전에 보낸 게 늦게 오기도 함
                News::Up(_) if !show => {}
                News::Lineup { .. } if !keep => {}
                News::Lineup { lineup, at, last } => record(lineup, at, last),
                News::Up(board) => self.show(board, songs, library),
                News::Turn(turn) => {
                    if let Some(marks) = &mut self.marks {
                        marks.turn(turn);
                    }
                }
                News::Down => {
                    if let Some(marks) = &mut self.marks {
                        marks.leave();
                    }
                }
            }
        }
    }

    fn show(&mut self, board: Board, songs: &[Song], library: &Library) {
        if let Some(marks) = self.marks.as_mut().filter(|m| !m.leaving) {
            marks.fill(&board, songs, library);
            return marks.turn(board.turn);
        }
        // 덜 흐려졌으면 장치부터 돌려받음
        self.hide();
        let Some((window, game)) = game() else { return };
        let marks = std::array::from_fn(|i| Mark::new(&board, i, songs, library));
        if marks.iter().all(Option::is_none) {
            return;
        }
        // 남겨 둔 장치엔 지난번 층수가 그려져 있어서 띄우기 전에 그림
        match Marks::new(self.hwnd, game, marks, &mut self.gfx).and_then(|m| m.paint().map(|()| m)) {
            Ok(mut marks) => {
                marks.turn(board.turn);
                (self.marks, self.game) = (Some(marks), game);
                self.stack(window.raw(), input::is_foreground(window));
                unsafe {
                    let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
                    SetTimer(Some(self.hwnd), TIMER_FOLLOW, 15, None);
                    self.fronts = SetWinEventHook(EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_FOREGROUND, None, Some(fronted), 0, 0, WINEVENT_OUTOFCONTEXT);
                }
            }
            Err(e) => self.fail(e),
        }
    }

    fn hide(&mut self) {
        let Some(marks) = self.marks.take() else { return };
        self.gfx = Some(marks.gfx);
        unsafe {
            let _ = KillTimer(Some(self.hwnd), TIMER_FOLLOW);
            let _ = UnhookWinEvent(self.fronts);
            let _ = ShowWindow(self.hwnd, SW_HIDE);
        }
    }

    /// 그래픽 장치를 잃음, 감시를 처음부터 다시 돌려야 같은 밴픽에서 새 장치로 또 띄움
    fn fail(&mut self, e: windows::core::Error) {
        eprintln!("ban pick: {e:?}");
        self.hide();
        self.gfx = None;
        self.monitor = None;
    }

    /// 게임이 앞이면 맨 위에, 아니면 게임 바로 위에 둬서 게임을 덮은 창은 안 가림
    fn stack(&self, game: HWND, front: bool) {
        let put = |after| unsafe {
            let _ = SetWindowPos(self.hwnd, Some(after), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
        };
        let pinned = |hwnd| unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) } as u32 & WS_EX_TOPMOST.0 != 0;
        let above = || unsafe { GetWindow(game, GW_HWNDPREV) }.ok();
        // 맨 위로 고정한 게임은 앞에 나오면 고정된 층수보다도 위로 올라가서 바로 위에 끼움
        if front && !pinned(game) {
            if !pinned(self.hwnd) {
                put(HWND_TOPMOST);
            }
        } else if above() != Some(self.hwnd) {
            // 맨 위에 고정된 채로는 고정 안 된 창 사이에 못 들어감
            put(if pinned(game) { HWND_TOPMOST } else { HWND_NOTOPMOST });
            if let Some(hwnd) = above().filter(|&hwnd| hwnd != self.hwnd) {
                put(hwnd);
            }
        }
    }

    /// 게임 창이 옮겨지면 따라가고, 다 흐려졌으면 숨김
    /// 우리 앱의 창을 끄는 동안엔 프레임이 안 돌아서 숨기는 것도 타이머에서 봄
    pub fn follow(&mut self) {
        if self.marks.as_ref().is_some_and(Marks::gone) {
            return self.hide();
        }
        let (Some(marks), Some((window, game))) = (&self.marks, game()) else { return };
        self.stack(window.raw(), input::is_foreground(window));
        if (game.x, game.y) != (self.game.x, self.game.y) {
            self.game = game;
            unsafe {
                let _ = SetWindowPos(self.hwnd, None, game.x, game.y + marks.top, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
            }
        }
    }

    pub fn animating(&self) -> bool {
        self.marks.as_ref().is_some_and(|m| m.moving)
    }

    pub fn frame(&mut self) {
        let Some(marks) = &mut self.marks else { return };
        marks.step();
        if let Err(e) = marks.paint() {
            self.fail(e);
        }
        // 창을 끄는 동안 흐려지는데 타이머만으론 화면 한두 장 늦음
        self.follow();
    }
}
