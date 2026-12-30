//! 떠 있는 동안 내용이 바뀌는 글줄
//! 숫자만 달라지면 제자리에서 세로로만 굴리고, 자리수가 달라지면 남는 칸이 옆으로만 열리고 닫힘
//! 글이 달라지면 옛 줄이 번지며 빠지고 새 줄이 들어옴
//! 숫자가 구르는 동안만 줄 위아래 가장자리를 흐리고, 멈춘 글은 여느 글과 똑같이 그려짐

use std::cell::{Cell, RefCell};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::time::{Duration, Instant};

use windows::core::{Interface, Result, HSTRING};
use windows::UI::Composition::{AnimationIterationBehavior, CompositionMappingMode, CompositionPropertySet, ContainerVisual, ScalarKeyFrameAnimation, SpriteVisual};
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows_numerics::{Matrix3x2, Vector2};

use crate::anim::Ease;
use crate::beam;
use crate::gfx::{self, pt, rect, white, Gfx, TEXT};
use crate::scene::Scene;

/// 숫자가 구르는 시간과 칸이 열리고 닫히는 시간 (초), 곡선은 둘 다 `Ease::OUT`
/// 느리게 출발하면 연달아 바뀔 때 못 따라가서 늘 두 숫자 사이에 걸쳐 보임
pub const ROLL_SECS: f32 = 0.5;
const OPEN_SECS: f32 = 0.3;
/// 줄이 빠지고 들어오는 곡선, 느리게 출발해 느리게 멈춤
pub(crate) const SWAP_EASE: Ease = Ease(0.42, 0.0, 0.58, 1.0);
/// 빛 띠가 글을 한 번 훑는 시간 (초)
pub const LIT_SECS: f32 = 2.0;
/// 구르는 거리를 끊는 단위 (px), 이보다 작은 차이는 안 보여서 느려진 뒤엔 같은 프레임을 다시 안 그림
const ROLL_STEP: f32 = 0.125;
/// 굴림 창 (글자 크기 배수): 줄 위 끝에서 창 위 끝과 아래 끝까지
/// 멈춘 글자는 흐린 가장자리에 안 닿게 글자보다 크게 잡음, 창을 켜고 끌 때 달라지는 게 없음
const WINDOW: (f32, f32) = (-0.09, 1.41);
/// 창 위아래에서 흐려지는 폭과 숫자 한 칸 거리 (글자 크기 배수)
const FADE: f32 = 0.25;
const PITCH: f32 = 1.25;
/// 빛 띠가 안 닿은 글의 가장 밝은 밝기, 띠 가운데는 가장 밝은 글 색 (`TEXT`)
const LIT_BASE: f32 = 0.60;
/// 빛 띠 그라데이션의 폭 (글 폭 배수)과 밝은 자리, 한 번 훑는 동안 글 폭의 `BAND - 1`배만큼 움직임
const BAND: f32 = 4.0;
const BAND_AT: [f32; 3] = [0.4, 0.5, 0.6];
/// 조각을 잴 때 쓰는 넉넉한 폭 (px), 줄바꿈 없는 한 줄이라 닿을 일 없음
const WIDE: f32 = 8192.0;
const DIGITS: [&str; 10] = ["0", "1", "2", "3", "4", "5", "6", "7", "8", "9"];

/// 줄 바꾸기: 한쪽이 움직이는 시간 (초), 위아래 거리와 번짐 (DIP), 새 줄이 출발하기까지 (초)
/// 제목과 아랫줄이 같이 바뀌는 자리는 두 줄이 같은 값을 써야 한 덩어리로 움직임
#[derive(Clone, Copy, Debug)]
pub struct Swap {
    pub secs: f32,
    pub rise: f32,
    pub blur: f32,
    pub wait: f32,
}

/// 옛 줄이 다 빠진 뒤 새 줄이 들어옴
pub const SWAP: Swap = Swap { secs: 0.15, rise: 4.0, blur: 2.0, wait: 0.15 };
/// 진행 상황을 알리는 자리: 더 멀리 움직이고 새 줄이 먼저 출발해 겹쳐 바뀜
pub const SWAP_LIT: Swap = Swap { secs: 0.15, rise: 8.0, blur: 2.0, wait: 0.05 };

/// 줄이 지금 보이는 모양: 아래로 비켜난 거리와 번짐 (DIP), 불투명도
#[derive(Clone, Copy, Debug, PartialEq)]
struct Look {
    rise: f32,
    blur: f32,
    alpha: f32,
}

impl Look {
    const SHOWN: Look = Look { rise: 0.0, blur: 0.0, alpha: 1.0 };

    fn mix(self, to: Look, k: f32) -> Look {
        let at = |a: f32, b: f32| a + (b - a) * k;
        Look { rise: at(self.rise, to.rise), blur: at(self.blur, to.blur), alpha: at(self.alpha, to.alpha) }
    }
}

/// 빠르게 출발해 느려지며 멈추는 값, 도중에 바꾸면 그 자리에서 다시 출발함
#[derive(Clone, Copy)]
struct Glide {
    value: f32,
    from: f32,
    to: f32,
    /// 지난 시간과 걸리는 시간 (초)
    at: f32,
    secs: f32,
}

impl Glide {
    fn new(v: f32, secs: f32) -> Self {
        Glide { value: v, from: v, to: v, at: secs, secs }
    }

    fn go(&mut self, to: f32) {
        if to != self.to {
            *self = Glide { from: self.value, to, at: 0.0, ..*self };
        }
    }

    fn step(&mut self, dt: f32) {
        self.at = (self.at + dt).min(self.secs);
        self.value = if self.moving() { self.from + (self.to - self.from) * Ease::OUT.apply(self.at / self.secs) } else { self.to };
    }

    fn moving(&self) -> bool {
        self.at < self.secs
    }
}

/// 숫자 한 칸
struct Digit {
    /// 바퀴 자리 (칸), 정수면 그 숫자가 가운데고 커질수록 숫자가 위로 지나감
    wheel: Glide,
    /// 불투명도 (0..1), 자리수가 늘고 줄 때
    shown: Glide,
    digit: u8,
    /// 자리수가 줄어 빠지는 칸
    leaving: bool,
    /// 맨 앞자리라 9와 1 사이의 0을 건너뜀, 99가 100이 될 때 00으로 읽히지 않게
    skip_zero: bool,
}

impl Digit {
    fn new(digit: u8, shown: f32) -> Self {
        Digit { wheel: Glide::new(digit as f32, ROLL_SECS), shown: Glide::new(shown, OPEN_SECS), digit, leaving: false, skip_zero: false }
    }

    /// 창에 걸친 두 숫자와 넘어간 정도: (위 숫자, 아래 숫자, 0..1)
    /// 0이면 위 숫자가 제자리, 1에 가까울수록 아래 숫자가 올라와 있음
    fn faces(&self) -> (u8, u8, f32) {
        let base = self.wheel.value.floor();
        let face = |v: f32| if self.skip_zero { (v - 1.0).rem_euclid(9.0) as u8 + 1 } else { v.rem_euclid(10.0) as u8 };
        (face(base), face(base + 1.0), self.wheel.value - base)
    }

    /// 위아래 두 숫자가 줄에서 비켜난 거리 (px, 칸 거리 `pitch`), 아래 숫자가 안 걸쳤으면 None
    /// 정수 px로 끊으면 느려지는 끝에서 한 픽셀씩 뚝뚝 움직임
    fn places(&self, pitch: f32) -> (f32, Option<f32>) {
        let turn = self.faces().2;
        let px = |cells: f32| (cells * pitch / ROLL_STEP).round() * ROLL_STEP;
        (px(-turn), (turn > 0.001).then(|| px(1.0 - turn)))
    }

    fn moving(&self) -> bool {
        self.wheel.moving() || self.shown.moving()
    }

    /// `digit`으로 구름, 수가 늘면 (`up`) 위로 줄면 아래로, `lead`는 맨 앞자리
    fn roll(&mut self, digit: u8, up: bool, lead: bool) {
        if digit != self.digit {
            let skip = lead && digit != 0 && self.digit != 0;
            let (over, under, turn) = self.faces();
            // 걸쳐 보이는 두 숫자가 달라지는 바퀴로는 구르는 도중에 안 갈아탐, 0으로 갈 땐 0이 있는 바퀴라야 함
            let same = (turn == 0.0 || under == over + 1) && !(skip && over == 0);
            if self.skip_zero != skip && (same || digit == 0) {
                self.wheel = Glide::new(over as f32 + turn, ROLL_SECS);
                self.skip_zero = skip;
            }
            let around = if self.skip_zero { 9.0 } else { 10.0 };
            let at = self.wheel.to.round();
            let ahead = (digit as f32 - at).rem_euclid(around);
            self.wheel.go(at + if up || ahead == 0.0 { ahead } else { ahead - around });
            self.digit = digit;
        }
    }

    fn step(&mut self, dt: f32) {
        self.wheel.step(dt);
        self.shown.step(dt);
        // 멈추면 한 바퀴 안으로 되돌림, 오래 떠 있어도 값이 커지지 않음
        if !self.wheel.moving() {
            self.wheel = Glide::new(self.digit as f32, ROLL_SECS);
        }
    }
}

/// 이어진 숫자 묶음, 칸은 제자리에 서 있고 열린 폭 밖은 잘려서 옆 글을 안 덮음
struct Number {
    digits: Vec<Digit>,
    /// 열린 폭 (칸)
    open: Glide,
    /// 오른쪽 끝에 붙어 서 있음, 아니면 왼쪽 끝
    right: bool,
}

impl Number {
    fn new(run: &str) -> Self {
        let digits: Vec<Digit> = run.bytes().map(|b| Digit::new(b - b'0', 1.0)).collect();
        Number { open: Glide::new(digits.len() as f32, OPEN_SECS), digits, right: false }
    }

    /// 새 값으로, 서 있는 쪽 끝 자리부터 짝지음
    /// 10에서 9로 줄면 왼쪽 칸은 1에서 9로 구르고 오른쪽 칸은 닫힘, 옆으로 가면서 구르는 칸이 없음
    fn set(&mut self, now: &[u8], right: bool) {
        let was: Vec<u8> = self.digits.iter().filter(|d| !d.leaving).map(|d| d.digit).collect();
        if was == now {
            return;
        }
        // 자리수가 다르면 긴 쪽이 큼, 같으면 앞자리부터 비교 (앞의 0은 뺌)
        let trim = |v: &[u8]| v.iter().position(|&d| d != 0).map_or(Vec::new(), |i| v[i..].to_vec());
        let (a, b) = (trim(&was), trim(now));
        let up = (b.len(), &b) >= (a.len(), &a);
        let mut now = now.to_vec();
        if self.right != right {
            // 서 있는 끝이 바뀌면 빠지던 칸은 반대쪽에 남아서 버림
            self.digits.retain(|d| !d.leaving);
            self.right = right;
        }
        if right {
            self.digits.reverse();
            now.reverse();
        }
        let lead = if right { now.len() - 1 } else { 0 };
        for (i, &digit) in now.iter().enumerate() {
            let Some(d) = self.digits.get_mut(i) else {
                self.digits.push(Digit::new(digit, 0.0));
                self.digits[i].shown.go(1.0);
                continue;
            };
            d.leaving = false;
            d.shown.go(1.0);
            d.roll(digit, up, i == lead);
        }
        for d in self.digits.iter_mut().skip(now.len()) {
            d.leaving = true;
            d.shown.go(0.0);
        }
        if right {
            self.digits.reverse();
        }
        self.open.go(now.len() as f32);
    }

    fn moving(&self) -> bool {
        self.open.moving() || self.digits.iter().any(Digit::moving)
    }

    /// `i`번째 칸의 왼쪽 끝 (칸, 묶음 왼쪽 기준)
    fn place(&self, i: usize) -> f32 {
        i as f32 + if self.right { self.open.value - self.digits.len() as f32 } else { 0.0 }
    }

    /// 숫자마다 폭이 다를 때 칸마다 양 끝 (px, 묶음 왼쪽 기준)과 묶음의 폭, `wide`는 숫자의 폭
    /// 구르는 칸의 폭은 두 숫자 사이를 넘어간 만큼 따라감
    fn own_places(&self, wide: impl Fn(u8) -> f32) -> (Vec<(f32, f32)>, f32) {
        let count = self.digits.len();
        let widths: Vec<_> = self.digits.iter().map(|d| {
            let (over, under, turn) = d.faces();
            wide(over) + (wide(under) - wide(over)) * turn
        }).collect();
        // 서 있는 끝에서 먼 칸부터 닫힘
        let open = |i: usize| (self.open.value - if self.right { count - 1 - i } else { i } as f32).clamp(0.0, 1.0);
        let total: f32 = widths.iter().enumerate().map(|(i, w)| w * open(i)).sum();
        let mut x = if self.right { total - widths.iter().sum::<f32>() } else { 0.0 };
        let places = widths.iter().map(|w| {
            x += w;
            (x - w, x)
        }).collect();
        (places, total)
    }

    fn step(&mut self, dt: f32) {
        self.digits.iter_mut().for_each(|d| d.step(dt));
        self.open.step(dt);
        if !self.open.moving() {
            self.digits.retain(|d| !d.leaving);
        }
    }
}

/// 줄을 이루는 조각, 숫자는 자리마다 따로
enum Part {
    Text(String),
    Number(Number),
}

enum Phase {
    /// 옛 줄이 빠지길 기다림, 남은 시간 (초)
    Wait(f32),
    /// 들어오는 중, 지난 시간 (초)
    Enter(f32),
    /// 빈 자리에 번짐만 걷히는 중
    Appear(f32),
    Shown,
    /// 빠지는 중, 지난 시간 (초)
    Exit(f32),
}

struct Line {
    text: String,
    parts: Vec<Part>,
    /// 숫자를 뺀 글과 꾸밈, 같으면 같은 줄로 보고 숫자만 굴림
    key: String,
    lit: bool,
    tone: u8,
    phase: Phase,
    look: Look,
    /// 빠지기 시작할 때 모양
    from: Look,
}

impl Line {
    fn new(text: &str, lit: bool, tone: u8) -> Self {
        Line { text: text.to_owned(), parts: split(text), key: key(text, lit, tone), lit, tone, phase: Phase::Shown, look: Look::SHOWN, from: Look::SHOWN }
    }

    fn numbers(&self) -> impl Iterator<Item = &Number> {
        self.parts.iter().filter_map(|p| match p {
            Part::Number(n) => Some(n),
            Part::Text(_) => None,
        })
    }
}

/// 숫자가 이어진 곳마다 끊어 글과 숫자 조각으로
fn split(text: &str) -> Vec<Part> {
    let mut parts = Vec::new();
    let mut rest = text;
    while !rest.is_empty() {
        let digits = rest.starts_with(|c: char| c.is_ascii_digit());
        let end = rest.find(|c: char| c.is_ascii_digit() != digits).unwrap_or(rest.len());
        let (run, tail) = rest.split_at(end);
        parts.push(if digits { Part::Number(Number::new(run)) } else { Part::Text(run.to_owned()) });
        rest = tail;
    }
    parts
}

fn key(text: &str, lit: bool, tone: u8) -> String {
    let mut k = String::with_capacity(text.len() + 4);
    let mut in_number = false;
    for c in text.chars() {
        if !c.is_ascii_digit() {
            k.push(c);
        } else if !in_number {
            k.push('\u{1}');
        }
        in_number = c.is_ascii_digit();
    }
    k.push_str(&format!("\u{2}{}{tone}", lit as u8));
    k
}

/// 바뀌는 글줄 하나, 마지막 줄이 지금 내용이고 그 앞은 빠지는 중
pub struct LiveText {
    lines: Vec<Line>,
    swap: Swap,
    /// 내용을 받은 프레임과 마지막으로 그린 프레임 번호 (`show`), 바로 앞 프레임에 안 그렸으면 움직이지 않고 바로 바뀜
    frame: u64,
    drawn: Cell<u64>,
    /// 마지막으로 그린 글꼴·폭, 번진 줄을 창에 그리기 전에 미리 만들 때 씀
    pen: RefCell<Option<PenSpec>>,
    /// 번지는 줄마다 미리 그려 둔 그림 (줄 왼쪽 위가 원점)
    soft: RefCell<Vec<Option<ID2D1Image>>>,
    /// 빛 띠가 지나가기 시작한 때, 띠가 있는 글끼리 바뀌면 이어짐
    lit_at: Instant,
    /// 빛 띠는 합성기가 비춤 (`Shine`), 앱은 흰 글만 그리고 띠 때문에 다시 그리지 않음
    shone: bool,
    /// 마지막으로 그린 모습 (`face`)
    face: Cell<u64>,
    /// 숫자 폭을 하나로 맞추지 않음 (`own_widths`)
    own: bool,
    /// 줄이 안 바뀔 때 마지막으로 차지한 폭 (DIP, `room`)
    room: Cell<f32>,
}

impl LiveText {
    pub fn new(swap: Swap) -> Self {
        LiveText { own: false, room: Cell::new(0.0), lines: Vec::new(), swap, frame: 0, drawn: Cell::new(0), pen: RefCell::new(None), soft: RefCell::new(Vec::new()), lit_at: Instant::now(), shone: false, face: Cell::new(0) }
    }

    /// 숫자도 글꼴의 본래 폭으로 그림, 멈춰 있으면 보통 글과 픽셀까지 같음
    /// 폭이 다른 숫자로 바뀌면 숫자는 제자리에서 구르고 옆 글이 그만큼 이어서 비켜남
    pub fn own_widths(self) -> Self {
        LiveText { own: true, ..self }
    }

    /// `frame`번째 프레임에 그렸음
    pub fn drawn_at(&self, frame: u64) -> bool {
        self.drawn.get() == frame && !self.lines.is_empty()
    }

    /// 보이던 빈 자리와 창을 열면서 처음 그리는 자리를 구별함
    pub fn empty(&mut self, frame: u64) {
        self.lines.clear();
        self.drawn.set(frame);
    }

    /// 같이 나타나는 아이콘에 쓸 번짐과 불투명도
    pub fn appearing(&self) -> Option<(f32, f32)> {
        let line = self.lines.last()?;
        matches!(line.phase, Phase::Appear(_)).then_some((line.look.blur, line.look.alpha))
    }

    /// 그리는 자리가 `frame`번째 프레임의 내용을 넘김, 바로 앞 프레임에도 그렸으면 움직이고 아니면 바로 바꿈
    /// 안 보이던 시트를 다시 열 때 그사이 바뀐 내용이 뒤늦게 구르지 않음
    pub fn show(&mut self, text: &str, lit: bool, tone: u8, frame: u64) {
        let last = self.drawn.get();
        if last + 1 != frame || (last == 0 && self.lines.is_empty()) {
            self.put(text, lit, tone, frame);
            return;
        }
        if self.lines.is_empty() {
            self.light(lit);
            let mut line = Line::new(text, lit, tone);
            line.look = Look { rise: 0.0, blur: self.swap.blur, alpha: 0.0 };
            line.phase = Phase::Appear(0.0);
            self.lines.push(line);
        } else {
            self.set(text, lit, tone);
        }
        self.frame = frame;
    }

    /// 다음 `show`는 안 보이던 글처럼 움직이지 않고 바뀜
    pub fn still(&mut self) {
        self.drawn.set(0);
    }

    /// 움직이지 않고 바꿈, 안 보이던 사이 멈춰 있던 움직임도 끝냄
    pub fn put(&mut self, text: &str, lit: bool, tone: u8, frame: u64) {
        if !self.same(text, lit, tone) || self.changing() {
            self.snap(text, lit, tone);
        }
        self.frame = frame;
    }

    fn same(&self, text: &str, lit: bool, tone: u8) -> bool {
        self.lines.last().is_some_and(|l| l.text == text && l.lit == lit && l.tone == tone)
    }

    /// 띠가 없던 글에 새로 생길 때만 처음부터 지나감
    fn light(&mut self, lit: bool) {
        if lit && !self.lines.iter().any(|l| l.lit) {
            self.lit_at = Instant::now();
        }
    }

    /// 빛 띠를 합성기가 비추는지, 그린 화면이 바뀌면 쓰는 쪽이 다시 정함
    pub fn set_shone(&mut self, on: bool) {
        self.shone = on;
    }

    /// 빛 띠를 `at` (0..1) 자리에 둠
    pub fn set_band(&mut self, at: f32) {
        self.lit_at = Instant::now().checked_sub(Duration::from_secs_f32(at * LIT_SECS)).unwrap_or(self.lit_at);
    }

    /// 그린 화면을 버릴 때, 옛 배율의 글꼴·폭으로 번진 줄을 만들지 않게 같이 버림
    pub fn unbind(&mut self) {
        self.shone = false;
        self.pen.take();
        self.soft.take();
    }

    /// `frame`번째 프레임에 그렸고 움직임이 남음, 안 보이는 줄은 빛 띠가 있어도 다시 그리지 않음
    pub fn moving(&self, frame: u64) -> bool {
        self.drawn_at(frame) && self.animating()
    }

    /// 움직임 없이 바로 이 내용으로
    pub fn snap(&mut self, text: &str, lit: bool, tone: u8) {
        self.light(lit);
        self.lines.clear();
        self.lines.push(Line::new(text, lit, tone));
    }

    /// 내용을 바꿈, 숫자만 다르면 그 자리만 굴리고 글이나 꾸밈이 다르면 줄을 바꿈
    pub fn set(&mut self, text: &str, lit: bool, tone: u8) {
        self.change(text, lit, tone, true);
    }

    /// 숫자만 다른 곡 이름도 줄째 바뀌어야 함
    pub fn replace(&mut self, text: &str) {
        self.change(text, false, 0, false);
    }

    fn change(&mut self, text: &str, lit: bool, tone: u8, roll: bool) {
        if self.same(text, lit, tone) {
            return;
        }
        self.light(lit);
        let Some(last) = self.lines.last_mut() else { return self.snap(text, lit, tone) };
        if !roll || last.key != key(text, lit, tone) {
            let mut wait = self.swap.wait;
            if last.look.alpha > 0.0 {
                last.from = last.look;
                last.phase = Phase::Exit(0.0);
            } else {
                // 아직 안 보인 줄은 빠지는 모습 없이 버리고 남은 기다림만 이어받음
                // 새로 기다리면 옛 줄이 빠진 뒤 빈자리로 남음
                wait = if let Phase::Wait(left) = last.phase { left } else { 0.0 };
                self.lines.pop();
            }
            let mut line = Line::new(text, lit, tone);
            line.look = Look { rise: self.swap.rise, blur: self.swap.blur, alpha: 0.0 };
            // 빠질 줄이 없으면 기다리지 않음
            line.phase = if self.lines.is_empty() { Phase::Enter(0.0) } else { Phase::Wait(wait) };
            self.lines.push(line);
        } else {
            last.text = text.to_owned();
            let right = self.pen.borrow().as_ref().is_some_and(|p| matches!(p.align, Align::Right));
            let mut runs = text.split(|c: char| !c.is_ascii_digit()).filter(|r| !r.is_empty());
            for part in &mut last.parts {
                let Part::Number(number) = part else { continue };
                let Some(run) = runs.next() else { break };
                let now: Vec<u8> = run.bytes().map(|b| b - b'0').collect();
                number.set(&now, right);
            }
        }
    }

    /// `dt`초만큼 나아감
    pub fn step(&mut self, dt: f32) {
        let swap = self.swap;
        let gone = Look { rise: -swap.rise, blur: swap.blur, alpha: 0.0 };
        let at = |t: f32| SWAP_EASE.apply((t / swap.secs).clamp(0.0, 1.0));
        self.lines.retain_mut(|line| {
            // 기다림이 이번 걸음 안에 끝나면 남은 시간만큼은 들어오는 데 씀
            if let Phase::Wait(left) = line.phase {
                line.phase = if left > dt { Phase::Wait(left - dt) } else { Phase::Enter(-left) };
            }
            let rise = if matches!(line.phase, Phase::Appear(_)) { 0.0 } else { swap.rise };
            match &mut line.phase {
                Phase::Enter(t) | Phase::Appear(t) => {
                    *t += dt;
                    line.look = Look { rise, blur: swap.blur, alpha: 0.0 }.mix(Look::SHOWN, at(*t));
                    if *t >= swap.secs {
                        line.look = Look::SHOWN;
                        line.phase = Phase::Shown;
                    }
                }
                Phase::Exit(t) => {
                    *t += dt;
                    line.look = line.from.mix(gone, at(*t));
                    if *t >= swap.secs {
                        return false;
                    }
                }
                Phase::Wait(_) | Phase::Shown => {}
            }
            for part in &mut line.parts {
                if let Part::Number(number) = part {
                    number.step(dt);
                }
            }
            true
        });
    }

    /// 구르는 숫자가 있음, 그동안만 위아래 가장자리를 흐림
    fn rolling(&self) -> bool {
        self.lines.iter().any(|l| l.numbers().any(Number::moving))
    }

    /// 줄이 바뀌거나 숫자가 구르는 중
    pub fn changing(&self) -> bool {
        self.rolling() || self.lines.iter().any(|l| !matches!(l.phase, Phase::Shown))
    }

    /// 프레임마다 나아가야 함: 바뀌는 중이거나 앱이 그리는 빛 띠가 지나감
    pub fn animating(&self) -> bool {
        self.changing() || self.band().is_some()
    }

    /// 앱이 그릴 빛 띠 자리 (0 왼쪽 밖 .. 1 오른쪽 밖), 띠가 없거나 합성기가 비추면 None
    fn band(&self) -> Option<f32> {
        (!self.shone && self.lines.iter().any(|l| l.lit)).then(|| (self.lit_at.elapsed().as_secs_f32() / LIT_SECS).fract())
    }

    /// 마지막으로 그린 모습과 다름, 느리게 구르는 숫자는 앞 프레임과 똑같은 그림이 이어지기도 함 (`ROLL_STEP`)
    pub fn stale(&self) -> bool {
        self.face() != self.face.get()
    }

    /// 화면에 보이는 모습을 한 값으로
    fn face(&self) -> u64 {
        let mut h = DefaultHasher::new();
        let pitch = self.pen.borrow().as_ref().map_or(0.0, |p| PITCH * unsafe { p.font.GetFontSize() });
        (self.shone, self.band().filter(|&t| band_seen(t)).map(f32::to_bits)).hash(&mut h);
        for l in &self.lines {
            (&l.text, l.lit, l.tone).hash(&mut h);
            [l.look.rise, l.look.blur, l.look.alpha].map(f32::to_bits).hash(&mut h);
            for n in l.numbers() {
                (n.open.value.to_bits(), n.moving()).hash(&mut h);
                for d in &n.digits {
                    let (over, under) = d.places(pitch);
                    (d.faces().0, over.to_bits(), under.map(f32::to_bits), d.shown.value.to_bits()).hash(&mut h);
                }
            }
        }
        h.finish()
    }
}

#[derive(Clone, Copy)]
pub enum Align {
    Left,
    Center,
    Right,
}

/// `Pen`에서 글꼴·크기·색·폭만 떼어 둔 것
struct PenSpec {
    font: IDWriteTextFormat,
    scale: f32,
    tones: Vec<D2D1_COLOR_F>,
    width: f32,
    align: Align,
}

/// 글줄을 그릴 때 드는 것
pub struct Pen<'a> {
    pub g: &'a Gfx,
    pub font: &'a IDWriteTextFormat,
    /// 화면 배율
    pub scale: f32,
    /// 글 색, 줄의 색 번호로 고름
    pub tones: &'a [D2D1_COLOR_F],
    /// 줄 자리 폭 (px), 넘는 줄은 굴리지 않고 말줄임
    pub width: f32,
    pub align: Align,
}

impl Pen<'_> {
    /// 글자 크기 (px)
    fn size(&self) -> f32 {
        unsafe { self.font.GetFontSize() }
    }
}

/// 한 줄의 높이 (px), 자리 가운데에 놓을 때 씀
pub unsafe fn line_height(g: &Gfx, font: &IDWriteTextFormat) -> Result<f32> {
    let mut m = DWRITE_TEXT_METRICS::default();
    g.layout("0", font, WIDE, WIDE)?.GetMetrics(&mut m)?;
    Ok(m.height)
}

/// 글자 기준선이 `base`에 오는 줄 자리의 위쪽 (px)
/// 번지는 줄은 그림째로 놓여서 정수 자리가 아니면 또렷한 글보다 반 픽셀까지 어긋남
pub unsafe fn top_of(g: &Gfx, font: &IDWriteTextFormat, base: f32) -> Result<f32> {
    Ok(base.round() - crate::popup::baseline(&g.layout("0", font, WIDE, WIDE)?).round())
}

/// 번진 글과 또렷한 글이 같은 기준선에 놓이게 띠 가운데에서 맞춤
pub unsafe fn centered_top(pen: &Pen, (top, h): (f32, f32)) -> Result<f32> {
    let (g, font) = (pen.g, pen.font);
    let base = top + (h - line_height(g, font)?) / 2.0 + crate::popup::baseline(&g.layout("0", font, pen.width, h)?);
    top_of(g, font, base)
}

/// 숫자가 다 구른 뒤 한 줄의 폭 (px)
pub unsafe fn width(g: &Gfx, font: &IDWriteTextFormat, text: &str) -> Result<f32> {
    advance(&g.layout_tabular(text, font, WIDE, WIDE)?)
}

unsafe fn advance(l: &IDWriteTextLayout) -> Result<f32> {
    let mut m = DWRITE_TEXT_METRICS::default();
    l.GetMetrics(&mut m)?;
    Ok(m.widthIncludingTrailingWhitespace)
}

/// 줄의 가로 배치 (px): 조각마다 폭, 숫자 한 칸 폭, 글 왼쪽 끝 (자리 왼쪽 기준)과 폭
struct Span {
    widths: Vec<f32>,
    cell: f32,
    x: f32,
    width: f32,
    /// 자리 폭 안에 듦, 넘치면 굴리지 않고 말줄임
    fits: bool,
}

/// 본래 폭이면 멈춘 글은 통째로 그려도 자리가 같음, 나눠 그리면 글자마다 자리가 따로 반올림됨
fn whole(line: &Line, own: bool) -> bool {
    own && !line.numbers().any(Number::moving)
}

unsafe fn measure(pen: &Pen, line: &Line, own: bool) -> Result<Span> {
    let box_h = pen.size() * 2.0;
    let cell = advance(&pen.g.layout_tabular("0", pen.font, WIDE, box_h)?)?;
    let mut widths = Vec::with_capacity(line.parts.len());
    if whole(line, own) {
        widths.push(advance(&pen.g.layout(&line.text, pen.font, WIDE, box_h)?)?);
    } else {
        for part in &line.parts {
            widths.push(match part {
                Part::Text(s) => advance(&pen.g.layout(s, pen.font, WIDE, box_h)?)?,
                Part::Number(n) if own => n.own_places(digit_widths(pen)?).1,
                Part::Number(n) => cell * n.open.value,
            });
        }
    }
    let total: f32 = widths.iter().sum();
    let fits = total <= pen.width;
    let x = match pen.align {
        Align::Center if fits => (pen.width - total) / 2.0,
        Align::Right if fits => pen.width - total,
        _ => 0.0,
    };
    Ok(Span { widths, cell, x, width: if fits { total } else { pen.width }, fits })
}

/// 숫자마다 글꼴의 본래 폭 (px)
unsafe fn digit_widths(pen: &Pen) -> Result<impl Fn(u8) -> f32> {
    let mut widths = [0.0; 10];
    for (width, digit) in widths.iter_mut().zip(DIGITS) {
        *width = advance(&pen.g.layout(digit, pen.font, WIDE, pen.size() * 2.0)?)?;
    }
    Ok(move |digit: u8| widths[digit as usize])
}

/// 그릴 글, 자리, 불투명도, 잘리지 않는 가로 범위 (px, None이면 안 자름)
type Glyphs = (IDWriteTextLayout, Vector2, f32, Option<(f32, f32)>);

/// 줄 하나를 `at` (자리 왼쪽 위)에 그림, 불투명도와 번짐은 부르는 쪽이 씌움
/// 빛 띠가 있는 줄은 `band`가 있으면 그 자리의 띠를 씌우고, 없으면 흰 글로 그려 합성기가 비춤
unsafe fn draw_line(pen: &Pen, line: &Line, at: Vector2, band: Option<f32>, own: bool) -> Result<()> {
    let (g, dc) = (pen.g, &pen.g.dc);
    let tone = pen.tones.get(line.tone as usize).copied().unwrap_or(TEXT);
    let (box_h, pitch) = (pen.size() * 2.0, PITCH * pen.size());
    let y = at.Y + line.look.rise * pen.scale;
    let span = measure(pen, line, own)?;
    let x0 = at.X + span.x;
    let lit = band.filter(|_| line.lit);
    // 흰 글은 가림막으로 비추고, 색이 있는 글 (판정)은 가림막으론 색이 안 나와서 띠 붓으로 바로 칠함
    let tinted = tone.r != tone.g || tone.g != tone.b;
    let brush: ID2D1Brush = match lit {
        Some(t) if tinted => band_brush(g, (x0, span.width), tone, t)?,
        _ => g.brush(if line.lit { white(1.0) } else { tone })?.cast()?,
    };
    // 실패할 수 있는 준비는 그리기 전에 끝냄, 도중에 나가면 같이 쓰는 붓이 흐린 채로 남음
    let mut runs: Vec<Glyphs> = Vec::new();
    let mut rolls: Vec<Glyphs> = Vec::new();
    let whole = whole(line, own);
    if span.fits && whole {
        runs.push((g.layout(&line.text, pen.font, WIDE, box_h)?, pt(x0, y), 1.0, None));
    }
    if !span.fits {
        let l = if own { g.layout(&line.text, pen.font, pen.width, box_h)? } else { g.layout_tabular(&line.text, pen.font, pen.width, box_h)? };
        l.SetTextAlignment(match pen.align {
            Align::Left => DWRITE_TEXT_ALIGNMENT_LEADING,
            Align::Center => DWRITE_TEXT_ALIGNMENT_CENTER,
            Align::Right => DWRITE_TEXT_ALIGNMENT_TRAILING,
        })?;
        runs.push((l, pt(x0, y), 1.0, None));
    }
    let mut x = x0;
    for (part, w) in line.parts.iter().zip(&span.widths).filter(|_| span.fits && !whole) {
        match part {
            Part::Text(s) => runs.push((g.layout(s, pen.font, WIDE, box_h)?, pt(x, y), 1.0, None)),
            Part::Number(n) => {
                let clip = n.open.moving().then_some((x, x + w));
                let wide = if own { Some(digit_widths(pen)?) } else { None };
                let places = wide.as_ref().map(|wide| n.own_places(wide).0);
                for (i, d) in n.digits.iter().enumerate() {
                    // 반쯤 잘린 숫자가 또렷하면 다른 글자로 보여서 폭보다 먼저 흐려지고 늦게 나타남
                    let shown = d.shown.value * d.shown.value;
                    let ((over, under, _), (over_y, under_y)) = (d.faces(), d.places(pitch));
                    for (digit, dy) in [(over, Some(over_y)), (under, under_y)] {
                        let Some(dy) = dy else { continue };
                        let dx = x + match (&places, &wide) {
                            // 칸의 폭이 바뀌어도 숫자는 세로로만 움직이게 서 있는 쪽 끝에 붙임
                            (Some(places), Some(wide)) => if n.right { places[i].1 - wide(digit) } else { places[i].0 },
                            _ => span.cell * n.place(i),
                        };
                        let l = if own { g.layout(DIGITS[digit as usize], pen.font, WIDE, box_h)? } else { g.layout_tabular(DIGITS[digit as usize], pen.font, WIDE, box_h)? };
                        if dy == 0.0 {
                            runs.push((l, pt(dx, y), shown, clip));
                            continue;
                        }
                        // 글자는 1/4 px 자리에만 그려져서 그대로 옮기면 멈출 때 반 픽셀이 툭 튐
                        // 위아래 정수 px 자리에 가까운 만큼 나눠 그리면 픽셀보다 작게도 이어서 움직임
                        let part = dy - dy.floor();
                        rolls.push((l.clone(), pt(dx, y + dy.floor()), shown * (1.0 - part), clip));
                        if part > 0.0 {
                            rolls.push((l, pt(dx, y + dy.floor() + 1.0), shown * part, clip));
                        }
                    }
                }
            }
        }
        x += w;
    }
    // 빛 띠와 구르는 숫자의 위아래 흐림, 붓은 PopLayer까지 살아 있어야 함
    let (top, bottom) = (y + WINDOW.0 * pen.size(), y + WINDOW.1 * pen.size());
    let area = rect(x0 - span.cell, top, x0 + span.width + span.cell, bottom);
    let mut veils: Vec<(D2D_RECT_F, ID2D1Brush)> = Vec::new();
    if let Some(t) = lit.filter(|_| !tinted) {
        // 글을 그라데이션 붓으로 바로 칠하면 획이 12 % 굵어져서 흰 글에 씌움
        veils.push((rect(area.left, y - pen.size(), area.right, y + box_h), band_brush(g, (x0, span.width), lit_base(tone), t)?));
    }
    if !rolls.is_empty() || span.fits && line.numbers().any(Number::moving) {
        let edge = FADE / (WINDOW.1 - WINDOW.0);
        let stops = [(0.0, 0.0), (edge, 1.0), (1.0 - edge, 1.0), (1.0, 0.0)].map(|(position, a)| D2D1_GRADIENT_STOP { position, color: white(a) });
        veils.push((area, dc.gradient(&stops, pt(x0, top), pt(x0, bottom))?.cast()?));
    }
    for (bounds, veil) in &veils {
        dc.PushLayer(&gfx::fade_layer(*bounds, veil), None);
    }
    let put = |glyphs: &[Glyphs], options: D2D1_DRAW_TEXT_OPTIONS| {
        for (layout, at, alpha, clip) in glyphs {
            brush.SetOpacity(*alpha);
            if let Some((left, right)) = clip {
                dc.PushAxisAlignedClip(&rect(*left, y - pen.size(), *right, y + box_h), D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
            }
            dc.DrawTextLayout(*at, layout, &brush, options);
            if clip.is_some() {
                dc.PopAxisAlignedClip();
            }
        }
    };
    put(&runs, D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT);
    // 덮어 그리면 나눠 그린 두 장이 겹친 획이 어두워져서 더함, 위 레이어가 비어 있어서 바탕과는 안 섞임
    dc.SetPrimitiveBlend(D2D1_PRIMITIVE_BLEND_ADD);
    put(&rolls, D2D1_DRAW_TEXT_OPTIONS_NONE);
    dc.SetPrimitiveBlend(D2D1_PRIMITIVE_BLEND_SOURCE_OVER);
    brush.SetOpacity(1.0);
    for _ in &veils {
        dc.PopLayer();
    }
    Ok(())
}

/// 흰 글의 띠 밖 색, 글 색과 `LIT_BASE` 중 어두운 쪽
fn lit_base(tone: D2D1_COLOR_F) -> D2D1_COLOR_F {
    gfx::with_alpha(tone, LIT_BASE.min(tone.a) / tone.a)
}

/// 글 폭을 1로 본 띠 자리 (왼쪽 끝, 가운데, 오른쪽 끝)
fn band_at(t: f32) -> [f32; 3] {
    BAND_AT.map(|at| at * BAND - (BAND - 1.0) * (1.0 - t))
}

/// 띠가 글 위에 있음, 아니면 다시 그려도 같은 그림
pub fn band_seen(t: f32) -> bool {
    let [lo, _, hi] = band_at(t);
    hi > 0.0 && lo < 1.0
}

/// 앱이 그리는 빛 띠의 붓: `x`부터 폭 `w`인 글을 비춤, 띠 밖은 `color`, 띠 가운데는 가장 밝은 글 색
/// `t`는 `LiveText::band`와 같음
pub fn band_brush(g: &Gfx, (x, w): (f32, f32), color: D2D1_COLOR_F, t: f32) -> Result<ID2D1Brush> {
    let [lo, mid, hi] = band_at(t);
    let at = |p: f32| {
        let up = ((p - lo) / (mid - lo)).min((hi - p) / (hi - mid)).clamp(0.0, 1.0);
        let mix = |a: f32, b: f32| a + (b - a) * up;
        D2D1_COLOR_F { r: mix(color.r, TEXT.r), g: mix(color.g, TEXT.g), b: mix(color.b, TEXT.b), a: mix(color.a, TEXT.a) }
    };
    let stops: Vec<_> = [0.0, lo, mid, hi, 1.0].into_iter().filter(|p| (0.0..=1.0).contains(p)).map(|position| D2D1_GRADIENT_STOP { position, color: at(position) }).collect();
    g.dc.gradient(&stops, pt(x, 0.0), pt(x + w, 0.0))?.cast()
}

/// 빛 띠를 비출 글 자리 (px)와 띠가 지나가기 시작한 때
pub struct Lit {
    x: f32,
    width: f32,
    since: Instant,
}

impl LiveText {
    /// 번지는 줄을 미리 그려 둠, 창에 그리기 시작하기 전에 부름 (그리는 중엔 타깃을 못 바꿈)
    /// 위치와 상관없이 줄 왼쪽 위를 원점으로 그려서 그릴 자리를 몰라도 됨, 글꼴·폭은 지난번 그린 것
    pub unsafe fn prepare(&self, g: &Gfx) -> Result<()> {
        let mut soft = self.soft.borrow_mut();
        soft.clear();
        let pen = self.pen.borrow();
        let Some(spec) = pen.as_ref().filter(|_| self.lines.iter().any(|l| l.look.blur > 0.0 && l.look.alpha > 0.0)) else { return Ok(()) };
        let pen = Pen { g, font: &spec.font, scale: spec.scale, tones: &spec.tones, width: spec.width, align: spec.align };
        // 기록하느라 바꾼 타깃을 끝나면 되돌림
        let _home = gfx::Retarget(&g.dc, g.dc.GetTarget()?);
        for line in &self.lines {
            soft.push(if line.look.blur <= 0.0 || line.look.alpha <= 0.0 {
                None
            } else {
                Some(crate::popup::soften(g, line.look.blur * spec.scale, || draw_line(&pen, line, pt(0.0, 0.0), self.band(), self.own))?)
            });
        }
        Ok(())
    }

    /// `at`은 줄 자리 왼쪽 위, 미리 그려 둔 번진 줄이 없으면 번짐 없이 흐려지기만 함
    /// 합성기가 빛 띠를 비추는 줄은 빼고 그림, 그 줄은 글 모양 칸에 따로 (`draw_shone`)
    pub unsafe fn draw(&self, pen: &Pen, at: Vector2) -> Result<()> {
        self.drawn.set(self.frame);
        *self.pen.borrow_mut() = Some(PenSpec { font: pen.font.clone(), scale: pen.scale, tones: pen.tones.to_vec(), width: pen.width, align: pen.align });
        self.face.set(self.face());
        self.draw_where(pen, at, |l| !(self.shone && l.lit))
    }

    /// 지금 차지하는 폭 (px), 바로 뒤에 붙는 글이 숫자가 구르거나 줄이 바뀌는 만큼 이어서 비켜남
    pub unsafe fn room(&self, pen: &Pen) -> Result<f32> {
        let Some((line, gone)) = self.lines.split_last() else { return Ok(0.0) };
        let (was, now) = (self.room.get() * pen.scale, measure(pen, line, self.own)?.width);
        if !matches!(line.phase, Phase::Wait(_) | Phase::Enter(_)) {
            self.room.set(now / pen.scale);
            return Ok(now);
        }
        // 넓어질 땐 새 글이 뜨기 전에 비켜나고 좁아질 땐 옛 글이 다 빠진 뒤에 따라붙어서 안 겹침
        let part = if now > was { 1.0 - gone.last().map_or(0.0, |l| l.look.alpha) } else { line.look.alpha };
        Ok(was + (now - was) * part)
    }

    /// 합성기가 빛 띠를 비추는 줄을 흰 글로 그리고 그 자리를 돌려줌, 없으면 None
    /// 띠가 있는 글끼리 바뀌는 동안엔 두 줄 자리를 보이는 만큼 섞어서 띠가 튀지 않음
    pub unsafe fn paint_shine(&self, pen: &Pen, at: Vector2, xf: &Matrix3x2, alpha: f32) -> Result<Option<Lit>> {
        if !self.shone || !self.lines.iter().any(|l| l.lit) {
            return Ok(None);
        }
        Ok(pen.g.paint_shine(xf, || gfx::faded(&pen.g.dc, alpha, None, || self.draw_shone(pen, at)))?.flatten())
    }

    unsafe fn draw_shone(&self, pen: &Pen, at: Vector2) -> Result<Option<Lit>> {
        self.draw_where(pen, at, |l| l.lit)?;
        let (mut x, mut width, mut sum) = (0.0, 0.0, 0.0);
        for l in self.lines.iter().filter(|l| l.lit) {
            // 막 생긴 줄 하나뿐이면 아직 안 보여도 그 자리
            let (span, a) = (measure(pen, l, self.own)?, l.look.alpha.max(1e-3));
            (x, width, sum) = (x + span.x * a, width + span.width * a, sum + a);
        }
        Ok((sum > 0.0).then(|| Lit { x: at.X + x / sum, width: width / sum, since: self.lit_at }))
    }

    unsafe fn draw_where(&self, pen: &Pen, at: Vector2, pick: impl Fn(&Line) -> bool) -> Result<()> {
        for (i, line) in self.lines.iter().enumerate().filter(|(_, l)| pick(l)) {
            self.draw_at(i, line, pen, at)?;
        }
        Ok(())
    }

    unsafe fn draw_at(&self, i: usize, line: &Line, pen: &Pen, at: Vector2) -> Result<()> {
        let (band, dc) = (self.band(), &pen.g.dc);
        if line.look.alpha <= 0.0 {
            return Ok(());
        }
        if line.look == Look::SHOWN {
            return draw_line(pen, line, at, band, self.own);
        }
        dc.PushLayer(&gfx::layer(line.look.alpha, None), None);
        let soft = self.soft.borrow();
        let drawn = match soft.get(i).and_then(Option::as_ref) {
            Some(image) => {
                let mut xf = Matrix3x2::identity();
                dc.GetTransform(&mut xf);
                dc.SetTransform(&(Matrix3x2::translation(at.X, at.Y) * xf));
                dc.DrawImage(image, None, None, D2D1_INTERPOLATION_MODE_LINEAR, D2D1_COMPOSITE_MODE_SOURCE_OVER);
                dc.SetTransform(&xf);
                Ok(())
            }
            None => draw_line(pen, line, at, band, self.own),
        };
        dc.PopLayer();
        drawn
    }
}

/// 합성기가 움직이는 빛 띠: 앱이 글 모양 칸 (`Gfx::paint_shine`)에 그린 흰 글로만 그라데이션이 비침
/// 글이 그대로면 앱은 아무것도 안 그려도 띠가 화면 주사율로 지나감
pub struct Shine {
    over: ContainerVisual,
    visual: SpriteVisual,
    /// 글 자리 `x`, 폭 `w`, 띠가 지나간 정도 `t` (0..1)
    props: CompositionPropertySet,
    stops: Vec<windows::UI::Composition::CompositionColorGradientStop>,
    pass: ScalarKeyFrameAnimation,
    /// 띠가 지나가기 시작한 때와 다른 빛을 따라가는지, 멈췄으면 None
    since: Cell<Option<(Instant, bool)>>,
}

impl Drop for Shine {
    fn drop(&mut self) {
        let _ = self.over.Children().and_then(|c| c.Remove(&self.visual));
    }
}

impl Shine {
    /// `size`는 빛을 비출 윗부분의 크기 (px), 글 색은 `TEXT`
    pub fn new(scene: &Scene, size: (f32, f32)) -> Result<Self> {
        let c = &scene.compositor;
        let props = c.CreatePropertySet()?;
        for name in ["x", "w", "t"] {
            props.InsertScalar(&HSTRING::from(name), 0.0)?;
        }
        let light = c.CreateLinearGradientBrush()?;
        light.SetMappingMode(CompositionMappingMode::Absolute)?;
        let mut stops = Vec::new();
        for at in BAND_AT {
            let stop = c.CreateColorGradientStopWithOffsetAndColor(at, beam::rgb([255.0; 3], TEXT.a))?;
            light.ColorStops()?.Append(&stop)?;
            stops.push(stop);
        }
        for (name, end) in [("StartPoint", 0.0), ("EndPoint", BAND)] {
            let e = c.CreateExpressionAnimationWithExpression(&HSTRING::from(format!("Vector2(p.x + p.w * ({end} - {} * (1 - p.t)), 0)", BAND - 1.0)))?;
            e.SetReferenceParameter(&HSTRING::from("p"), &props)?;
            light.StartAnimation(&HSTRING::from(name), &e)?;
        }
        let brush = c.CreateMaskBrush()?;
        brush.SetSource(&light)?;
        brush.SetMask(&scene.cell(1)?)?;
        let visual = c.CreateSpriteVisual()?;
        visual.SetSize(Vector2 { X: size.0, Y: size.1 })?;
        visual.SetBrush(&brush)?;
        visual.SetIsVisible(false)?;
        let pass = c.CreateScalarKeyFrameAnimation()?;
        let linear = c.CreateLinearEasingFunction()?;
        for at in [0.0, 1.0] {
            pass.InsertKeyFrameWithEasingFunction(at, at, &linear)?;
        }
        pass.SetDuration(beam::ts(LIT_SECS))?;
        pass.SetIterationBehavior(AnimationIterationBehavior::Forever)?;
        scene.over.Children()?.InsertAtBottom(&visual)?;
        let shine = Shine { over: scene.over.clone(), visual, props, stops, pass, since: Cell::new(None) };
        shine.tone(None)?;
        Ok(shine)
    }

    /// 방금 그린 글 자리 (`draw_shone`)를 따라감, `xf`는 그 글을 창에 놓은 변환
    /// 띠가 새로 생겼으면 처음부터 지나가고 None이면 숨김, 숨긴 동안엔 글 모양 칸을 안 지워도 됨
    /// `lead`가 있으면 띠가 그 도는 빛에 박자를 맞춤
    pub fn follow(&self, lit: Option<Lit>, xf: &Matrix3x2, lead: Option<&beam::Beam>) -> Result<()> {
        let Some(Lit { x, width, since }) = lit else { return self.stop() };
        self.props.InsertScalar(&HSTRING::from("x"), x * xf.M11 + xf.M31)?;
        self.props.InsertScalar(&HSTRING::from("w"), width * xf.M11)?;
        let since = (since, lead.is_some());
        if self.since.get() != Some(since) {
            let t = HSTRING::from("t");
            match lead {
                Some(beam) => {
                    self.props.StartAnimation(&t, &beam.beat()?)?;
                }
                None => self.props.StartAnimation(&t, &self.pass)?,
            }
            self.visual.SetIsVisible(true)?;
            self.since.set(Some(since));
        }
        Ok(())
    }

    /// 띠 밖의 글 색, None이면 진행 중인 글처럼 흐린 흰색
    pub fn tone(&self, color: Option<D2D1_COLOR_F>) -> Result<()> {
        let c = color.unwrap_or(lit_base(TEXT));
        for stop in self.stops.iter().step_by(2) {
            stop.SetColor(beam::rgb([c.r, c.g, c.b].map(|v| v * 255.0), c.a))?;
        }
        Ok(())
    }

    pub fn stop(&self) -> Result<()> {
        if self.since.get().is_some() {
            self.visual.SetIsVisible(false)?;
            self.since.set(None);
            self.props.StopAnimation(&HSTRING::from("t"))?;
        }
        Ok(())
    }
}
