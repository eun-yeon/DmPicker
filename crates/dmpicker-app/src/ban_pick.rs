//! 밴픽 화면의 곡마다 별 옆에 붙이는 서열표 층수와, 안내 줄 아래에 뜨는 고르는 곡의 패턴 특성

use std::cmp::Reverse;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Receiver;
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use dmpicker_engine::result::{ban, Pattern};
use dmpicker_engine::{capture, input, Rect, RefSet, REF_H};
use dmpicker_search::{Diff, PatternTags, Song};
use windows::core::{w, Result};
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Direct2D::Common::{D2D1_COLOR_F, D2D_RECT_F};
use windows::Win32::Graphics::Direct2D::{D2D1_ANTIALIAS_MODE_ALIASED, D2D1_DRAW_TEXT_OPTIONS_NONE};
use windows::Win32::Graphics::DirectWrite::{IDWriteTextFormat, DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_PARAGRAPH_ALIGNMENT_CENTER};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_LBUTTON};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows_numerics::Matrix3x2;

use crate::anim::{Ease, Tween};
use crate::auto_record::{chart, View};
use crate::gfx::{self, alpha_step, color, rect, white, with_alpha, Drawing, Gfx};
use crate::popup::{draw_right, QUICK_EASE, QUICK_SECS};
use crate::recent_filter::fade;
use crate::sys;

pub const READY: u32 = WM_APP + 13;

const TIMER_FOLLOW: usize = 1;

const IDLE: Duration = Duration::from_millis(500);
/// 곡을 읽는 중이거나 층수가 떠 있을 때
const LIVE: Duration = Duration::from_millis(100);
/// 새로 나온 곡이나 커서가 가린 곡은 못 읽음, 이만큼 본 뒤엔 읽은 곡만 띄우고 나머지는 이만큼에 한 번만 다시 봄
const TRIES: usize = 5;

enum News {
    Up(Board),
    Turn(Turn),
    Down,
}

#[derive(Clone, Copy, Default, PartialEq)]
struct Turn {
    bans: [bool; 5],
    /// 노란 테두리가 있는 곡, 구경할 땐 없음
    picked: Option<usize>,
}

struct Board {
    songs: [Option<Pattern>; 5],
    turn: Turn,
}

#[derive(Default)]
struct Watch {
    area: Option<Rect>,
    /// 제외한 곡은 재킷을 X가 덮어서 다시 못 읽음, 다른 창에 다녀와도 제외됐는지와 함께 남겨 둠
    songs: [Option<Pattern>; 5],
    turn: Turn,
    tries: usize,
    up: bool,
}

impl Watch {
    fn look(&mut self, refs: &RefSet) -> Option<News> {
        // 제목 줄을 누르고 움직이기 전엔 아직 잡은 걸로 안 나와서, 새로 띄우는 건 단추를 뗀 뒤에 함
        let pressed = unsafe { GetAsyncKeyState(VK_LBUTTON.0.into()) } < 0;
        let front = |&game: &capture::Hwnd| input::is_foreground(game);
        if !self.up && pressed {
            return None;
        }
        // 창을 잡고 있는 동안엔 다른 창에 있을 때처럼 내려 둠
        let view = || capture::find_game_window().filter(front).filter(|&game| !input::is_held(game)).and_then(View::open);
        let now = view();
        let area = now.as_ref().map(|v| v.area);
        let last = std::mem::replace(&mut self.area, area);
        let resized = area.zip(last).is_some_and(|(a, b)| (a.w, a.h) != (b.w, b.h));
        let found = now.filter(|_| !resized).and_then(|v| {
            let bans = v.part(ban::probe_rect).and_then(|f| ban::bans(v.area, f.view()))?;
            Some((bans, v.part(ban::edge_rect).and_then(|f| ban::picked(v.area, f.view()))))
        });
        let Some((bans, picked)) = found else {
            // 다른 창에 있거나 막 돌아온 게 아니면 밴픽이 끝난 것, 찍는 사이에 넘어가기도 해서 다시 봄
            let (songs, bans) = if last.is_some() && last == area && view().is_some() { Default::default() } else { (self.songs, self.turn.bans) };
            let up = self.up;
            *self = Self { area, songs, turn: Turn { bans, picked: None }, ..Self::default() };
            return up.then_some(News::Down);
        };
        let before = self.turn;
        self.turn = Turn {
            bans: std::array::from_fn(|i| bans[i].unwrap_or(before.bans[i])),
            // 옮겨 가는 순간엔 어느 곡에도 안 보일 수 있어서 보던 곡을 그대로 둠
            picked: picked.or(before.picked),
        };
        if !self.up || self.missing() {
            if self.tries >= TRIES && !(self.tries + 1).is_multiple_of(TRIES) {
                // 통째로 찍을 때마다 게임이 한 프레임 늦음
                self.tries += 1;
            } else if let Some(frame) = view().and_then(View::whole) {
                let old = self.songs;
                let read: [_; 5] = std::array::from_fn(|i| old[i].filter(|_| self.tries > 0).or_else(|| ban::song(&frame, refs, i)));
                // 하나라도 다른 곡이면 다녀온 사이 다음 밴픽으로 넘어간 것
                let same = read.iter().zip(old).all(|(new, old)| new.zip(old).is_none_or(|(new, old)| new == old));
                if same {
                    self.songs = std::array::from_fn(|i| read[i].or(old[i]));
                } else {
                    (self.songs, self.turn.bans) = (read, bans.map(|banned| banned == Some(true)));
                }
                self.tries += 1;
                let ready = !self.missing() || self.tries >= TRIES;
                // 커서가 가렸던 곡은 나중에 읽히는 대로 채움
                if ready && (!self.up || self.songs != old) {
                    self.up = true;
                    return Some(News::Up(Board { songs: self.songs, turn: self.turn }));
                }
            }
        }
        (self.up && self.turn != before).then_some(News::Turn(self.turn))
    }

    /// 제외한 곡은 못 읽어도 됨
    fn missing(&self) -> bool {
        self.songs.iter().zip(self.turn.bans).any(|(song, banned)| song.is_none() && !banned)
    }
}

struct Monitor {
    refs: Arc<RefSet>,
    stop: Arc<AtomicBool>,
    rx: Receiver<News>,
}

impl Monitor {
    fn start(hwnd: HWND, refs: Arc<RefSet>) -> Self {
        let (send, rx) = sys::channel(hwnd.0 as isize, READY);
        let stop = Arc::new(AtomicBool::new(false));
        let (shared, flag) = (refs.clone(), stop.clone());
        thread::spawn(move || {
            let mut watch = Watch::default();
            while !flag.load(Ordering::Acquire) {
                if let Some(news) = watch.look(&shared) {
                    send(news);
                }
                thread::sleep(if watch.up || watch.tries > 0 { LIVE } else { IDLE });
            }
        });
        Self { refs, stop, rx }
    }
}

impl Drop for Monitor {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
    }
}

const INK: D2D1_COLOR_F = color(0.835, 0.835, 0.827, 1.0);
/// 게임의 별과 같은 색
const HUES: [D2D1_COLOR_F; 3] = [color(0.937, 0.725, 0.067, 1.0), color(0.914, 0.369, 0.051, 1.0), color(0.898, 0.027, 0.3176, 1.0)];
const SC_HUES: [D2D1_COLOR_F; 3] = [color(0.843, 0.020, 0.455, 1.0), color(0.749, 0.031, 0.855, 1.0), color(0.235, 0.400, 0.945, 1.0)];
/// 곡이 놓인 게임의 검은 판과 같은 짙기
/// 게임이 직접 그리는 커서가 뒤로 들어가서, 다 덮으면 마우스를 놓침
const BAND: D2D1_COLOR_F = color(0.0, 0.0, 0.0, 0.787);
/// 빈 칸, 더 어두우면 막대가 끊겨 듬성듬성해 보임
const SLOT: f32 = 0.26;
/// 제외한 곡을 게임이 어둡게 하는 만큼
const BANNED: f32 = 0.5;

// 아래는 모두 1440p에서의 크기
/// 숫자는 별의 몸통, `층`은 별의 뾰족한 끝까지와 높이가 같아지는 크기
const FONT: f32 = 24.0;
const LINE_H: f32 = 30.0;
/// 별 둘째 줄의 가운데
const CENTER_Y: f32 = 883.0;
/// 곡이 올라오며 나타나는 거리
const RISE: f32 = 20.0;
/// 게임이 SELECT와 OK 안내를 띄우는 줄 바로 아래에 같은 높이로
/// 게임 줄의 끝이 픽셀에 걸치면 사이로 배경이 비쳐서 1만큼 겹침
const BAND_Y: (f32, f32) = (1104.0, 1211.0);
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
    /// 센 차례
    list: PatternTags,
    hues: [D2D1_COLOR_F; 3],
}

/// 곡 하나에 붙이는 것
struct Mark {
    floor: Option<String>,
    tags: Option<Tags>,
    rise: Tween,
    light: Tween,
}

impl Mark {
    /// 아직 못 읽었거나 층수도 특성도 없는 곡은 None
    fn new(board: &Board, i: usize, songs: &[Song]) -> Option<Self> {
        let c = chart(board.songs[i]?)?;
        let song = songs.iter().find(|s| s.id == c.song)?;
        let floor = song.floor(c.mode, c.diff).map(|f| format!("{f:.1}층"));
        let tags = song.pattern_tags(c.mode, c.diff).map(|tags| {
            let mut list = tags.to_vec();
            list.sort_by_key(|t| Reverse(t.1));
            Tags { list, hues: if c.diff == Diff::SC { SC_HUES } else { HUES } }
        });
        (floor.is_some() || tags.is_some()).then(|| Self { floor, tags, rise: Tween::new(0.0), light: Tween::new(if board.turn.bans[i] { BANNED } else { 1.0 }) })
    }
}

struct Marks {
    gfx: Gfx,
    floor_font: IDWriteTextFormat,
    tag_font: IDWriteTextFormat,
    scale: f32,
    /// 게임 화면에서 창이 시작하는 자리
    top: i32,
    /// 재킷마다 오른쪽 끝
    edges: [f32; 5],
    songs: [Option<Mark>; 5],
    /// 특성이 뜬 정도와 어느 곡의 특성인지
    band: Tween,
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
        let top = px(CENTER_Y - LINE_H / 2.0) as i32;
        let (w, h) = (game.w, px(BAND_Y.1) as i32 - top);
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
        let edges = std::array::from_fn(|i| ban::jacket_rect(Rect::new(0, 0, w, game.h), i).right() as f32);
        // 장치를 만드는 동안 앞부분이 지나가지 않게 다 준비된 뒤 움직임
        let mut marks = Self { gfx, floor_font, tag_font, scale, top, edges, songs, band: Tween::new(0.0), told: 0, moving: true, leaving: false };
        marks.rise();
        Ok(marks)
    }

    /// 뒤늦게 읽은 곡을 채움, 떠 있던 곡은 하던 움직임을 이어 감
    fn fill(&mut self, board: &Board, songs: &[Song]) {
        for (i, song) in self.songs.iter_mut().enumerate().filter(|(_, s)| s.is_none()) {
            *song = Mark::new(board, i, songs);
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

    /// 제외한 곡의 층수를 어둡게 하고, 고르는 곡의 특성을 띄움
    fn turn(&mut self, turn: Turn) {
        for (song, banned) in self.songs.iter_mut().zip(turn.bans) {
            if let Some(mark) = song {
                mark.light.go(if banned { BANNED } else { 1.0 }, QUICK_SECS, QUICK_EASE);
            }
        }
        let told = turn.picked.filter(|&i| self.songs[i].as_ref().is_some_and(|m| m.tags.is_some()));
        self.told = told.unwrap_or(self.told);
        fade(&mut self.band, told.is_some());
        self.moving = true;
    }

    /// 올라오던 중이었어도 그 자리에서 흐려짐
    fn leave(&mut self) {
        for mark in self.songs.iter_mut().flatten() {
            mark.rise.snap(mark.rise.value());
            fade(&mut mark.light, false);
        }
        fade(&mut self.band, false);
        (self.moving, self.leaving) = (true, true);
    }

    fn gone(&self) -> bool {
        self.leaving && self.songs.iter().flatten().all(|m| m.light.done())
    }

    fn step(&mut self) {
        self.moving = !(self.band.done() && self.songs.iter().flatten().all(|m| m.rise.done() && m.light.done()));
    }

    fn draw(&self) -> Result<()> {
        let g = &self.gfx;
        let d = Drawing::begin(&g.dc, &Matrix3x2::identity());
        g.begin_content(None);
        for (i, song) in self.songs.iter().enumerate() {
            let Some(Mark { floor: Some(floor), rise, light, .. }) = song else { continue };
            let rise = rise.value();
            // 창이 층수 줄에서 시작함
            let row = ((1.0 - rise) * self.px(RISE), self.px(LINE_H));
            draw_right(g, &self.floor_font, row, self.edges[i], floor, with_alpha(INK, alpha_step(rise * light.value())))?;
        }
        let shown = alpha_step(self.band.value());
        if let Some(tags) = self.songs[self.told].as_ref().and_then(|m| m.tags.as_ref()).filter(|_| shown > 0.0) {
            self.fill_rect(rect(0.0, self.y(BAND_Y.0), g.size.0, self.y(BAND_Y.1)), with_alpha(BAND, shown))?;
            self.draw_tags(tags, shown)?;
        }
        g.end_content();
        d.end()
    }

    fn paint(&self) -> Result<()> {
        self.draw()?;
        self.gfx.present()
    }

    fn fill_rect(&self, r: D2D_RECT_F, ink: D2D1_COLOR_F) -> Result<()> {
        unsafe { self.gfx.dc.FillRectangle(&r, &self.gfx.brush(ink)?) };
        Ok(())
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
                g.dc.DrawTextLayout(gfx::pt(x - gfx::BEARING * self.scale, y), &l, &g.brush(with_alpha(INK, alpha))?, D2D1_DRAW_TEXT_OPTIONS_NONE);
            }
            self.draw_bar((x, y + self.px(BAR_Y), w), *level, tags.hues, alpha)?;
        }
        Ok(())
    }

    /// 게임의 RATE 꼬리표처럼 사이가 비스듬한 세 칸, 양 끝은 바깥으로 늘려 곧게 잘리게 함
    fn draw_bar(&self, (x, y, w): (f32, f32, f32), level: u8, hues: [D2D1_COLOR_F; 3], alpha: f32) -> Result<()> {
        let dc = &self.gfx.dc;
        let (h, gap) = (self.px(BAR_H), self.px(BAR_GAP));
        let step = (w - 2.0 * gap) / 3.0 - h / 6.0 + gap;
        unsafe {
            dc.PushAxisAlignedClip(&rect(x, y, x + w, y + h), D2D1_ANTIALIAS_MODE_ALIASED);
            dc.SetTransform(&Matrix3x2 { M11: 1.0, M12: 0.0, M21: 0.5, M22: 1.0, M31: x, M32: y });
        }
        for (k, hue) in hues.into_iter().enumerate() {
            let left = step * k as f32;
            let r = rect(if k == 0 { -h } else { left }, 0.0, if k == 2 { w + h } else { left + step - gap }, h);
            self.fill_rect(r, if k < level as usize { with_alpha(hue, alpha) } else { white(SLOT * alpha) })?;
        }
        unsafe {
            dc.SetTransform(&Matrix3x2::identity());
            dc.PopAxisAlignedClip();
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
}

fn game() -> Option<Rect> {
    capture::find_game_window().and_then(capture::frame_rect_screen)
}

impl Window {
    pub fn new(wndproc: WNDPROC) -> Result<Self> {
        let hwnd = sys::create_overlay(w!("DmPickerBanPick"), &format!("{} ban pick", crate::APP_NAME), wndproc)?;
        Ok(Self { hwnd, monitor: None, marks: None, gfx: None, game: Rect::default() })
    }

    /// 켜고 끄거나 곡 데이터가 바뀐 걸 따라감 (주기 타이머에서 부름)
    pub fn sync(&mut self, refs: Option<&Arc<RefSet>>) {
        if self.monitor.as_ref().map(|m| Arc::as_ptr(&m.refs)) != refs.map(Arc::as_ptr) {
            self.hide();
            self.monitor = refs.map(|refs| Monitor::start(self.hwnd, refs.clone()));
        }
    }

    pub fn receive(&mut self, songs: &[Song]) {
        while let Some(news) = self.monitor.as_ref().and_then(|m| m.rx.try_recv().ok()) {
            match news {
                News::Up(board) => self.show(board, songs),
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

    fn show(&mut self, board: Board, songs: &[Song]) {
        if let Some(marks) = self.marks.as_mut().filter(|m| !m.leaving) {
            marks.fill(&board, songs);
            return marks.turn(board.turn);
        }
        // 덜 흐려졌으면 장치부터 돌려받음
        self.hide();
        let Some(game) = game() else { return };
        let marks = std::array::from_fn(|i| Mark::new(&board, i, songs));
        if marks.iter().all(Option::is_none) {
            return;
        }
        // 남겨 둔 장치엔 지난번 층수가 그려져 있어서 띄우기 전에 그림
        match Marks::new(self.hwnd, game, marks, &mut self.gfx).and_then(|m| m.paint().map(|()| m)) {
            Ok(mut marks) => {
                marks.turn(board.turn);
                (self.marks, self.game) = (Some(marks), game);
                unsafe {
                    let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
                    SetTimer(Some(self.hwnd), TIMER_FOLLOW, 15, None);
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

    /// 게임 창이 옮겨지면 따라가고, 다 흐려졌으면 숨김
    /// 우리 앱의 창을 끄는 동안엔 프레임이 안 돌아서 숨기는 것도 타이머에서 봄
    pub fn follow(&mut self) {
        if self.marks.as_ref().is_some_and(Marks::gone) {
            return self.hide();
        }
        let (Some(marks), Some(game)) = (&self.marks, game()) else { return };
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
