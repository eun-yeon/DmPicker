//! 곡 화면에서 난이도 줄을 우클릭하면 그 줄 아래에 뜨는 판
//! 윗줄은 곡의 키워드, 아랫줄은 그 채보의 메모, 둘 다 앱 창 검색바처럼 바로 침

use std::time::{Duration, Instant};

use windows::core::Result;
use windows::Win32::Graphics::Direct2D::Common::{D2D1_COLOR_F, D2D_RECT_F};
use windows::Win32::Graphics::Direct2D::D2D1_ANTIALIAS_MODE_ALIASED;

use crate::anim::{shake, Spring, Tween, SHAKE_SECS};
use crate::client::{Find, CELL_ICON, FIELD_H};
use crate::edit::Editor;
use crate::gfx::{rect, white, BEARING, FAINT, FILL_HOVER, SUB, TEXT};
use crate::icons::Icon;
use crate::popup::{self, lay, Fonts, Paint, KEYWORD_LIMIT, KEYWORD_LONG, MEMO_LIMIT};
use crate::recent_filter::fade;
use crate::side::inside;

/// 양옆 여백을 뺀 폭, 메모를 다 채워도 글자 수 앞에 한눈에 보임
pub(crate) const INNER_W: f32 = 416.0;
/// 윗줄과 아랫줄의 글, 아이콘이 칩과 같은 세로선에서 시작함
const TEXT_X: f32 = lay::INSET + CELL_ICON + 8.0;
const MEMO_W: f32 = 344.0;
const CHIPS_Y: f32 = FIELD_H + lay::INSET;
/// 난이도 줄과 판 사이, 8이면 HD에 띄웠을 때 뒤의 특성 막대가 판 밑으로 2만 삐져나옴
const DROP: f32 = 12.0;
/// 칩 아래부터 판 끝까지
const FOOT_H: f32 = lay::INSET + FIELD_H;
/// 칩 아래에 나오는 까닭 한 줄
const WHY_Y: f32 = 12.0;
const WHY_LINE: f32 = 16.0;
const WHY_H: f32 = WHY_Y + WHY_LINE - 3.0;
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
    /// 판의 빈 자리, 사라지는 판도 뒤의 줄을 막음
    Body,
}

pub(crate) struct Notes {
    pub open: bool,
    fade: Tween,
    /// 딸린 난이도 줄, 연 채로 다른 줄에 띄우면 고른 줄 바탕과 같이 옮겨 감
    line: Spring,
    /// 치는 중인 줄
    pub field: Option<Slot>,
    /// 아직 안 넣은 키워드, 메모를 적고 와도 남음
    word: Find,
    memo: Find,
    /// 키워드 칩과 ×의 자리, 판 왼쪽 위에서 잼
    chips: Vec<(D2D_RECT_F, D2D_RECT_F)>,
    /// 칩과 까닭의 높이, 배율이 바뀌어도 이어지게 DIP
    body: Spring,
    /// 넣거나 저장하지 못한 까닭
    pub why: Option<&'static str>,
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
            open: false,
            fade: Tween::new(0.0),
            line: popup::SEL_SPRING,
            field: None,
            word: find(KEYWORD_LIMIT, ""),
            memo: find(MEMO_LIMIT, ""),
            chips: Vec::new(),
            body: Spring::new(0.0, popup::PANEL_SPRING.0, popup::PANEL_SPRING.1),
            why: None,
            lit: None,
            over: None,
        }
    }

    pub fn step(&mut self, dt: f32) {
        self.body.step(dt);
        self.line.step(dt);
        self.over = self.over.filter(|(_, last)| last.elapsed() < RED_FOR);
    }

    pub fn moving(&self) -> bool {
        !self.fade.done() || self.shown() && !(self.body.settled() && self.line.settled_to(1e-3)) || self.over.is_some_and(|(from, _)| from.elapsed().as_secs_f32() < SHAKE_SECS)
    }

    /// 움직이던 판을 다 움직인 모습으로
    pub fn settle(&mut self) {
        self.fade.snap(self.fade.target());
        self.body.snap(self.body.target);
        self.line.snap(self.line.target);
    }

    fn shown(&self) -> bool {
        self.open || !self.fade.done()
    }

    /// `line`번째 난이도 줄 아래에 띄우고 키워드부터 침
    pub fn show(&mut self, line: f32) {
        if self.shown() {
            self.line.target = line;
        } else {
            self.line.snap(line);
        }
        if !self.open {
            self.word = find(KEYWORD_LIMIT, "");
        }
        self.open = true;
        fade(&mut self.fade, true);
        self.start(Slot::Word, "");
    }

    pub fn hide(&mut self) {
        self.calm();
        (self.open, self.field) = (false, None);
        fade(&mut self.fade, false);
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
        if field == Slot::Memo {
            self.memo = find(MEMO_LIMIT, memo);
        }
    }

    /// 친 키워드를 넣어서 줄을 비움
    pub fn take_word(&mut self) {
        self.calm();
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
        let over = std::mem::take(&mut self.find_mut().search.edit.over);
        self.calm();
        match self.field.filter(|_| over) {
            Some(Slot::Word) => self.why = Some(KEYWORD_LONG),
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

    /// 그리기 전에 칩과 판의 높이를 잼, 칩 자리가 달라졌으면 참
    pub fn lay(&mut self, p: &Paint, words: &[String]) -> bool {
        let (left, top) = (p.px(lay::INSET), p.px(CHIPS_Y));
        let chips = popup::lay_chips(words, |word| p.measure(word, &p.f.item), (left, left + p.px(INNER_W)), top, p.s);
        // 키워드가 없어도 없다는 글이 한 줄을 차지함
        let bottom = chips.last().map_or(top + p.px(lay::CHIP_H), |(chip, _)| chip.bottom);
        self.body.target = (bottom - top + if self.why.is_some() { p.px(WHY_H) } else { 0.0 }) / p.s;
        if !self.shown() {
            self.body.snap(self.body.target);
        }
        let moved = self.chips != chips;
        self.chips = chips;
        moved
    }

    /// 조금이라도 보이는 판의 자리와 불투명도, `line`은 몇 번째 난이도 줄의 자리, `bottom`은 판이 내려갈 수 있는 끝
    pub fn panel(&self, line: impl Fn(f32) -> D2D_RECT_F, bottom: f32, s: f32) -> Option<(D2D_RECT_F, f32)> {
        self.shown().then(|| {
            let px = |v: f32| (v * s).round();
            let (line, h) = (line(self.line.value), px(CHIPS_Y) + px(self.body.value) + px(FOOT_H));
            let top = (line.bottom + px(DROP)).min(bottom - h);
            (rect(line.left, top, line.left + px(INNER_W) + px(lay::INSET) * 2.0, top + h), self.fade.value())
        })
    }

    /// 판 `r`에서 지금 글을 치는 자리
    pub fn place(&self, r: D2D_RECT_F, s: f32) -> D2D_RECT_F {
        let px = |v: f32| (v * s).round();
        let (left, h) = (r.left + px(TEXT_X), px(FIELD_H));
        if self.field == Some(Slot::Memo) {
            rect(left, r.bottom - h, left + px(MEMO_W), r.bottom)
        } else {
            rect(left, r.top, r.right - px(lay::INSET), r.top + h)
        }
    }

    pub fn hit(&self, at: (f32, f32), r: D2D_RECT_F, s: f32) -> Part {
        let h = (FIELD_H * s).round();
        let own = (at.0 - r.left, at.1 - r.top);
        if !self.open {
            Part::Body
        } else if own.1 < h {
            Part::Type(Slot::Word)
        } else if at.1 >= r.bottom - h {
            Part::Type(Slot::Memo)
        } else {
            self.chips.iter().position(|(_, close)| inside(close, own)).map_or(Part::Body, Part::Remove)
        }
    }

    /// 판 왼쪽 위가 (0, 0)이고 크기가 `size`, `memo_fonts`는 적어 둔 글과 굵기가 같은 입력 글꼴, `caret`이면 캐럿이 보이는 차례
    pub fn draw(&self, p: &Paint, memo_fonts: &Fonts, (w, h): (f32, f32), (words, memo): (&[String], &str), over: Option<Part>, caret: bool) -> Result<()> {
        let g = p.g;
        let (left, x, line_h) = (p.px(lay::INSET), p.px(TEXT_X), p.px(FIELD_H));
        let (right, foot, typing) = (w - left, h - line_h, |field| self.field == Some(field));
        let icon = |icon: Icon, top: f32| g.fill_icon(icon, left + p.px(CELL_ICON) / 2.0, top + line_h / 2.0, p.px(CELL_ICON), &g.brush(SUB)?);
        icon(Icon::Keyword, 0.0)?;
        self.word.draw(p, rect(0.0, 0.0, w, line_h), (x, right - x), popup::KEYWORD_HINT, caret && typing(Slot::Word))?;
        icon(Icon::Memo, foot)?;
        self.draw_memo(&Paint { f: memo_fonts, ..*p }, (x, right), (foot, line_h), memo, caret && typing(Slot::Memo))?;
        let edge = p.px(1.0);
        for top in [line_h - edge, foot] {
            unsafe { g.dc.FillRectangle(&rect(edge, top, w - edge, top + edge), &g.brush(white(FILL_HOVER))?) };
        }
        // 줄이 늘 때 새 칩은 판이 늘어난 만큼만 보임
        unsafe { g.dc.PushAxisAlignedClip(&rect(0.0, line_h, w, foot), D2D1_ANTIALIAS_MODE_ALIASED) };
        let drawn = self.draw_chips(p, words, if let Some(Part::Remove(i)) = over { Some(i) } else { None }, (left, right));
        unsafe { g.dc.PopAxisAlignedClip() };
        drawn
    }

    fn draw_chips(&self, p: &Paint, words: &[String], over: Option<usize>, span: (f32, f32)) -> Result<()> {
        let g = p.g;
        if words.is_empty() {
            p.text_line(popup::NOTHING_YET, &p.f.placeholder, (p.px(CHIPS_Y), p.px(lay::CHIP_H)), &g.brush(FAINT)?, span)?;
        }
        p.draw_chips(&self.chips, words, self.lit, over)?;
        let Some(why) = self.why else { return Ok(()) };
        let bottom = self.chips.last().map_or(p.px(CHIPS_Y) + p.px(lay::CHIP_H), |(chip, _)| chip.bottom);
        p.text_line(why, &p.f.sub, (bottom + p.px(WHY_Y), p.px(WHY_LINE)), &g.brush(SUB)?, span)
    }

    fn draw_memo(&self, p: &Paint, (x, right): (f32, f32), (top, h): (f32, f32), memo: &str, caret: bool) -> Result<()> {
        let g = p.g;
        let typing = self.field == Some(Slot::Memo);
        // 넘긴 글자 수는 빨간 동안 옆으로 흔들림
        let shaken = self.over.map(|(from, _)| shake(from.elapsed().as_secs_f32()));
        let typed = typing.then(|| self.memo.search.text());
        let count = popup::memo_count(typed.as_deref().unwrap_or(memo));
        popup::draw_right(g, &p.f.sub, (top, h), right + BEARING + shaken.unwrap_or(0.0) * p.s, &count, if shaken.is_some() { COUNT_RED } else { SUB })?;
        let end = x + p.px(MEMO_W);
        if !typing && !memo.is_empty() {
            return p.text_line(memo, &p.f.item, (top, h), &g.brush(TEXT)?, (x + BEARING, end));
        }
        self.memo.draw(p, rect(0.0, top, end, top + h), (x, end - x), popup::MEMO_HINT, caret)
    }
}
