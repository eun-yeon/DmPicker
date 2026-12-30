//! 곡 화면 아래에 펼쳐 둔 곡의 키워드와 고른 채보의 메모
//! 누른 자리에서 바로 침

use std::time::{Duration, Instant};

use windows::core::Result;
use windows::Win32::Graphics::Direct2D::Common::{D2D1_COLOR_F, D2D_RECT_F};
use windows::Win32::Graphics::Direct2D::D2D1_ANTIALIAS_MODE_ALIASED;

use crate::anim::{shake, Spring, SHAKE_SECS};
use crate::client::Find;
use crate::edit::Editor;
use crate::gfx::{rect, BEARING, FAINT, SUB, TEXT};
use crate::popup::{self, lay, Fonts, Paint, KEYWORD_LIMIT, KEYWORD_LONG, MEMO_LIMIT};
use crate::side::inside;

/// 왼쪽 메뉴를 접고 펴도 칩이 줄을 옮기지 않게 폭은 그대로
const WORDS_W: f32 = 580.0;
const MEMO_W: f32 = 344.0;
/// 마지막 칩에서 치는 글까지, 남은 폭이 이보다 좁으면 다음 줄에서 침
const ENTRY_GAP: f32 = 10.0;
const ENTRY_MIN: f32 = 120.0;
/// 안내 글은 캐럿 자리만큼 오른쪽에 그려짐 (`Paint::draw_input`)
const HINT_X: f32 = 2.0;
/// 칩 아래에 나오는 까닭 한 줄
const WHY_Y: f32 = 6.0;
const WHY_LINE: f32 = 16.0;
/// 작은 글이라 밝은 빨강이라야 읽힘
const COUNT_RED: D2D1_COLOR_F = D2D1_COLOR_F { r: 245.0 / 255.0, g: 133.0 / 255.0, b: 143.0 / 255.0, a: 1.0 };
const RED_FOR: Duration = Duration::from_secs(3);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Slot {
    Word,
    Memo,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Part {
    /// 키워드 칩의 ×
    Remove(usize),
    /// 글을 치는 줄
    Type(Slot),
    /// 칩의 글, 눌러도 아무 일 없음
    Chip,
}

/// 줄이 놓이는 자리: 내용의 왼쪽, 키워드 줄과 메모 줄의 위쪽
/// 위쪽은 다 더한 뒤 한 번만 반올림하게 소수까지
#[derive(Clone, Copy)]
pub(crate) struct Spot {
    pub x: f32,
    pub words: f32,
    pub memo: f32,
}

pub(crate) struct Notes {
    /// 치는 중인 줄
    pub field: Option<Slot>,
    /// 아직 안 넣은 키워드, 메모를 적고 와도 남음
    word: Find,
    memo: Find,
    /// 키워드 칩과 ×, 치는 글의 자리, 첫 칩의 왼쪽 위에서 잼
    chips: Vec<(D2D_RECT_F, D2D_RECT_F)>,
    entry: D2D_RECT_F,
    /// 보이는 키워드 줄의 높이, 배율이 바뀌어도 이어지게 DIP
    body: Spring,
    /// 치는 자리가 창 밖이면 따라 굴림
    follow: bool,
    /// 넣거나 저장하지 못한 까닭
    pub why: Option<(Slot, &'static str)>,
    /// 한 번 더 Backspace를 누르면 지울 키워드
    lit: Option<usize>,
    /// 메모가 한도를 넘어 글자 수가 흔들리기 시작한 때와 마지막으로 넘은 때, 빨강은 그 뒤로 조금 더 남음
    over: Option<(Instant, Instant)>,
}

fn find(limit: usize, text: &str) -> Find {
    let mut find = Find::default();
    find.search.edit = Editor::new(limit);
    find.search.edit.insert(text);
    find.search.edit.over = false;
    find.search.commit();
    find
}

impl Notes {
    pub fn new() -> Self {
        Self {
            field: None,
            word: find(KEYWORD_LIMIT, ""),
            memo: find(MEMO_LIMIT, ""),
            chips: Vec::new(),
            entry: D2D_RECT_F::default(),
            body: Spring::new(lay::CHIP_H, popup::SCROLL_SPRING.0, popup::SCROLL_SPRING.1),
            follow: false,
            why: None,
            lit: None,
            over: None,
        }
    }

    pub fn step(&mut self, dt: f32) {
        self.body.run(dt);
        self.over = self.over.filter(|(_, last)| last.elapsed() < RED_FOR);
    }

    pub fn moving(&self) -> bool {
        !self.body.settled() || self.over.is_some_and(|(from, _)| from.elapsed().as_secs_f32() < SHAKE_SECS)
    }

    /// 움직이던 줄을 다 움직인 모습으로
    pub fn settle(&mut self) {
        self.body.snap(self.body.target);
    }

    /// 보이는 키워드 줄의 높이
    pub fn height(&self) -> f32 {
        self.body.value
    }

    /// 그만 침, 넣지 않은 키워드와 까닭은 버리고 그런 게 있었으면 참
    pub fn stop(&mut self) -> bool {
        let left = self.field.is_some() || self.why.is_some() || !self.word.search.text().is_empty();
        self.take_word();
        self.field = None;
        left
    }

    /// 넣지 못했다는 표시를 거둠
    pub fn calm(&mut self) {
        (self.why, self.lit, self.over) = (None, None, None);
    }

    /// 지금 치는 글
    pub fn find(&self) -> &Find {
        if self.field == Some(Slot::Memo) { &self.memo } else { &self.word }
    }

    pub fn find_mut(&mut self) -> &mut Find {
        if self.field == Some(Slot::Memo) { &mut self.memo } else { &mut self.word }
    }

    /// `field`를 치기 시작함, `memo`는 적어 둔 메모
    pub fn start(&mut self, field: Slot, memo: &str) {
        self.calm();
        self.field = Some(field);
        self.follow = true;
        if field == Slot::Memo {
            self.memo = find(MEMO_LIMIT, memo);
        }
    }

    /// 친 키워드를 넣어서 줄을 비움, 이어서 칠 자리가 다음 줄로 넘어갈 수 있음
    pub fn take_word(&mut self) {
        self.calm();
        self.follow = true;
        self.word = find(KEYWORD_LIMIT, "");
    }

    /// 메모를 그만 적음, 처음과 달라진 글을 돌려줌
    pub fn stop_memo(&mut self) -> Option<String> {
        self.calm();
        self.field = None;
        let memo = std::mem::replace(&mut self.memo, find(MEMO_LIMIT, "")).search;
        memo.changed().then(|| memo.text())
    }

    /// 글이 바뀜, 한도를 넘겨 다 못 들어갔으면 까닭을 보이거나 글자 수를 흔듦
    pub fn typed(&mut self) {
        let (now, old) = (Instant::now(), self.over);
        self.follow = true;
        let over = std::mem::take(&mut self.find_mut().search.edit.over);
        self.calm();
        match self.field.filter(|_| over) {
            Some(Slot::Word) => self.why = Some((Slot::Word, KEYWORD_LONG)),
            // 키를 누르고 있으면 글자마다 또 흔들려서, 빨강이 남은 동안엔 빨강만 이어 감
            Some(Slot::Memo) => self.over = Some((old.map_or(now, |(from, _)| from), now)),
            None => {}
        }
    }

    /// 빈 줄에서 Backspace, 마지막 키워드를 밝히고 한 번 더 누르면 지울 차례를 돌려줌
    pub fn back(&mut self) -> Option<usize> {
        let last = self.chips.len().checked_sub(1)?;
        if self.lit == Some(last) {
            return self.lit.take();
        }
        self.calm();
        self.lit = Some(last);
        self.follow = true;
        None
    }

    /// Backspace 사이에 다른 키를 누르면 지울 표시를 거둠, 거뒀으면 참
    pub fn unmark(&mut self) -> bool {
        self.lit.take().is_some()
    }

    /// 칩을 다시 재기 전에 또 누르면 밀려온 옆 키워드가 지워짐
    pub fn forget_chips(&mut self) {
        self.chips.clear();
    }

    /// 넣거나 저장하지 못한 까닭을 그 줄에 보임
    pub fn tell(&mut self, slot: Slot, why: &'static str) {
        self.calm();
        self.why = Some((slot, why));
        self.follow = true;
    }

    fn told(&self, slot: Slot) -> Option<&'static str> {
        self.why.filter(|(to, _)| *to == slot).map(|(_, why)| why)
    }

    /// 그리기 전에 칩 자리와 줄의 높이를 잼, 칩 자리가 달라졌으면 참
    pub fn lay(&mut self, p: &Paint, words: &[String]) -> bool {
        let (wide, h) = (p.px(WORDS_W), p.px(lay::CHIP_H));
        let chips = popup::lay_chips(words, |word| p.measure(word, &p.f.item), (0.0, wide), 0.0, p.s);
        self.entry = chips.last().map_or(rect(0.0, 0.0, wide, h), |(chip, _)| {
            let left = chip.right + p.px(ENTRY_GAP);
            let next = chip.bottom + p.px(lay::CHIP_GAP);
            if wide - left < p.px(ENTRY_MIN) { rect(0.0, next, wide, next + h) } else { rect(left, chip.top, wide, chip.bottom) }
        });
        let told = if self.told(Slot::Word).is_some() { p.px(WHY_Y + WHY_LINE) } else { 0.0 };
        self.body.target = (self.entry.bottom + told) / p.s;
        let moved = self.chips != chips;
        self.chips = chips;
        moved
    }

    /// 다 늘어났을 때 키워드 줄의 높이
    pub fn full(&self) -> f32 {
        self.body.target
    }

    /// 새로 치기 시작했거나 글이 바뀌었으면 보여야 할 위와 아래, 키워드 줄 위쪽에서 잼
    /// 메모를 못 쓴 까닭은 키워드로 옮겨 간 뒤에 나와서 치는 줄보다 먼저
    pub fn follow(&mut self) -> Option<(f32, f32)> {
        let slot = self.why.map(|(slot, _)| slot).or(self.field).filter(|_| std::mem::take(&mut self.follow))?;
        let full = self.full();
        Some(if slot == Slot::Memo { (full + lay::INSET, full + lay::INSET + lay::CHIP_H) } else { (full - lay::CHIP_H, full) })
    }

    /// 지금 글을 치는 자리
    pub fn place(&self, at: Spot, s: f32) -> D2D_RECT_F {
        let px = |v: f32| (v * s).round();
        if self.field == Some(Slot::Memo) {
            let top = at.memo.round();
            return rect(at.x, top, at.x + px(MEMO_W), top + px(lay::CHIP_H));
        }
        let ((x, y), r) = ((at.x, at.words.round()), self.entry);
        rect(x + r.left, y + r.top, x + r.right, y + r.bottom)
    }

    pub fn hit(&self, to: (f32, f32), at: Spot, s: f32) -> Option<Part> {
        let px = |v: f32| (v * s).round();
        if inside(&rect(at.x, at.memo.round(), at.x + px(MEMO_W), at.memo.round() + px(lay::CHIP_H)), to) {
            return Some(Part::Type(Slot::Memo));
        }
        if !inside(&self.room(at, 0.0, s), to) {
            return None;
        }
        let own = (to.0 - at.x, to.1 - at.words.round());
        Some(match self.chips.iter().position(|(chip, _)| inside(chip, own)) {
            Some(i) if inside(&self.chips[i].1, own) => Part::Remove(i),
            Some(_) => Part::Chip,
            None => Part::Type(Slot::Word),
        })
    }

    /// 칩이 보이는 칸, 왼쪽은 `out`만큼 더 넓음
    fn room(&self, at: Spot, out: f32, s: f32) -> D2D_RECT_F {
        rect(at.x - (out * s).round(), at.words.round(), at.x + (WORDS_W * s).round(), (at.words + self.body.value * s).round())
    }

    /// `memo_fonts`는 적어 둔 글과 굵기가 같은 입력 글꼴, `caret`이면 캐럿이 보이는 차례, `end`는 줄의 오른쪽 끝
    pub fn draw(&self, p: &Paint, memo_fonts: &Fonts, at: Spot, end: f32, (words, memo): (&[String], &str), over: Option<Part>, caret: bool) -> Result<()> {
        let dc = &p.g.dc;
        let typing = |field| self.field == Some(field);
        // 새 줄은 메모가 내려간 만큼만 보임, 캐럿은 글보다 조금 왼쪽에 섬
        let room = self.room(at, lay::PAD, p.s);
        let drawn = unsafe {
            dc.PushAxisAlignedClip(&room, D2D1_ANTIALIAS_MODE_ALIASED);
            dc.SetTransform(&windows_numerics::Matrix3x2::translation(at.x, at.words.round()));
            let drawn = self.draw_words(p, words, if let Some(Part::Remove(i)) = over { Some(i) } else { None }, caret && typing(Slot::Word));
            dc.SetTransform(&windows_numerics::Matrix3x2::identity());
            dc.PopAxisAlignedClip();
            drawn
        };
        drawn?;
        self.draw_memo(&Paint { f: memo_fonts, ..*p }, (at.x, end), (at.memo.round(), p.px(lay::CHIP_H)), memo, caret && typing(Slot::Memo))
    }

    fn draw_words(&self, p: &Paint, words: &[String], over: Option<usize>, caret: bool) -> Result<()> {
        p.draw_chips(&self.chips, words, self.lit, over)?;
        draw_find(&self.word, p, self.entry, popup::KEYWORD_HINT, caret)?;
        let Some(why) = self.told(Slot::Word) else { return Ok(()) };
        p.text_line(why, &p.f.sub, (self.entry.bottom + p.px(WHY_Y), p.px(WHY_LINE)), &p.g.brush(SUB)?, (0.0, p.px(WORDS_W)))
    }

    fn draw_memo(&self, p: &Paint, (x, end): (f32, f32), band: (f32, f32), memo: &str, caret: bool) -> Result<()> {
        let field = rect(x, band.0, x + p.px(MEMO_W), band.0 + band.1);
        if self.field == Some(Slot::Memo) {
            draw_find(&self.memo, p, field, popup::NOTHING_YET, caret)?;
            // 넘긴 글자 수는 빨간 동안 옆으로 흔들림
            let shaken = self.over.map(|(from, _)| shake(from.elapsed().as_secs_f32()) * p.s);
            let count = popup::memo_count(&self.memo.search.text());
            let left = field.right + p.px(lay::PAD) + shaken.unwrap_or(0.0);
            return p.text_line(&count, &p.f.sub, band, &p.g.brush(if shaken.is_some() { COUNT_RED } else { SUB })?, (left, end));
        }
        let (text, font, ink) = if memo.is_empty() { (popup::NOTHING_YET, &p.f.placeholder, FAINT) } else { (memo, &p.f.item, TEXT) };
        p.text_line(text, font, band, &p.g.brush(ink)?, (x, field.right))?;
        let Some(why) = self.told(Slot::Memo) else { return Ok(()) };
        let left = (x + p.measure(text, font)).min(field.right).round() + p.px(lay::PAD);
        p.text_line(why, &p.f.sub, band, &p.g.brush(SUB)?, (left, end))
    }
}

/// 치는 글이나 안내 글이 `r`의 왼쪽에 맞음, 안내 글은 캐럿 자리만큼 밀려 있어서 되돌림
fn draw_find(find: &Find, p: &Paint, r: D2D_RECT_F, hint: &str, caret: bool) -> Result<()> {
    let left = r.left - BEARING - if find.search.text().is_empty() { p.px(HINT_X) } else { 0.0 };
    find.draw(p, r, (left, r.right - left), hint, caret)
}
