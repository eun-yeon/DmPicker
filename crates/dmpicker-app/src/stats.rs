//! 앱 창의 통계: 끝까지 친 판을 0시부터 하루씩 모아 최근 14일의 판 수와 고른 날의 판정 평균, 레벨 분포, 이룬 것을 보여 줌

use std::collections::HashMap;

use dmpicker_engine::SongId;
use dmpicker_search::{Diff, Mode, Song};
use windows::core::Result;
use windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F;
use windows::Win32::Graphics::Direct2D::D2D1_ANTIALIAS_MODE_ALIASED;

use crate::anim::Tween;
use crate::auto_record::Jobs;
use crate::gfx::{self, alpha_step, rect, rounded, white, BEARING, FAINT, FILL_HOVER, SUB, TEXT};
use crate::popup::{self, lay, Paint, TIP_H};
use crate::recent_filter as filter;
use crate::scores::Score;
use crate::side::inside;
use crate::upload::Entry;
use crate::varchive::feat::floor_text;
use crate::varchive::Record;
use crate::{day, sys};

pub(crate) const DAYS: usize = 14;

/// 아래 자리는 모두 제목 줄 아래에서 잼, 글과 막대와 선 사이는 16
const CHART_Y: f32 = 64.5;
/// 배율이 1.5면 가로선이 2 px이라 반 올려야 선 위아래 틈이 같음
const BASE_Y: f32 = 329.5;
const DATE_H: f32 = 24.0;
/// 가로선 아래쪽, 날짜 글과 아랫줄 글에서 16씩
const RULE_Y: f32 = 364.0;
/// 아래 세 묶음의 첫 줄, 넷째 줄의 글 아래가 창 끝에서 16
const ROWS_Y: f32 = 362.0;
/// 레벨 분포의 머리글, 첫 줄의 글과 한 줄에 놓임
const LEVELS_Y: f32 = ROWS_Y + (lay::ROW_H - HEAD_H) / 2.0;
/// 양옆 묶음의 폭, 세로선과는 16 띄움
const RATES_W: f32 = 176.0;
const NEWS_W: f32 = 104.0;

const BAR_W: f32 = 28.0;
/// 한 판만 친 날도 빈 날과 구별됨
const SHORTEST: f32 = 6.0;
const EMPTY_BAR: f32 = 2.0;
const BAR_R: f32 = 4.0;

/// 막대 밝기, 고른 날은 글자색
const OTHER: f32 = 0.2;
const LIT: f32 = 0.32;

/// 레벨 분포의 막대, 머리글과 맨 아래 숫자까지
const LEVELS: usize = 15;
const LEVEL_W: f32 = 12.0;
const HEAD_H: f32 = 16.0;
/// 숫자 한 줄, 글 위아래에 2씩 남아서 6을 띄우면 막대와 8 떨어짐
const LEVEL_H: f32 = 12.0;
/// 아래부터 쌓는 난이도, 막대가 가늘어서 밝기 차이를 크게 둠
const STACK: [(&str, f32); 2] = [("SC", 0.55), ("패드", OTHER)];

const NEWS: [&str; 4] = ["신규 기록", "기록 갱신", "신규 맥콤", "신규 퍼펙트"];
/// 그날 안 친 판정과 층
const NONE: &str = "–";

/// 고른 날에 친 판을 모은 것
#[derive(Default)]
struct Sum {
    /// 버튼마다 판 수
    modes: [usize; Mode::ALL.len()],
    /// 판정마다 판 수와 레이트의 합
    rates: [(usize, usize); 3],
    /// 평균 층과 가장 높은 층, 0.1층 단위, 층이 없는 채보는 뺌
    floors: Option<(u16, u16)>,
    /// 레벨마다 `STACK` 차례로 판 수
    levels: [[usize; STACK.len()]; LEVELS],
    /// `NEWS` 차례
    news: [usize; NEWS.len()],
}

impl Sum {
    fn new<'a>(plays: &[&Score], news: impl Iterator<Item = &'a Entry>, songs: &[Song]) -> Self {
        let songs: HashMap<SongId, &Song> = songs.iter().map(|s| (s.id, s)).collect();
        let (mut sum, mut floors) = (Self::default(), Vec::new());
        for play in plays {
            let (mode, diff) = (play.chart.mode, play.chart.diff);
            sum.modes[mode.index()] += 1;
            let (n, rate) = &mut sum.rates[play.judge as usize];
            (*n, *rate) = (*n + 1, *rate + usize::from(play.rate));
            let Some(song) = songs.get(&play.chart.song) else { continue };
            floors.extend(song.floor(mode, diff).map(|f| (f * 10.0).round() as u16));
            // 레벨이 확실하지 않은 채보는 0으로 옴
            if let Some(by) = song.level(mode, diff).and_then(|level| sum.levels.get_mut(usize::from(level).wrapping_sub(1))) {
                by[usize::from(diff != Diff::SC)] += 1;
            }
        }
        sum.floors = floors.iter().max().map(|&best| (mean_floor(&floors), best));
        for e in news {
            // 이미 퍼펙트면 갱신될 게 없어서 등록된 퍼펙트는 다 새것, 맥콤이기도 하지만 퍼펙트로만 셈
            let perfect = e.rate == 10_000;
            // 전 기록이 있는데 값을 모르면 새 맥콤인지도 모름
            let combo = e.max_combo && e.previous.as_ref().map_or(!e.replaces, |old| !old.max_combo);
            let kinds = [!e.replaces, e.replaces, combo && !perfect, perfect];
            kinds.into_iter().zip(&mut sum.news).for_each(|(is, n)| *n += usize::from(is));
        }
        sum
    }
}

/// 서열표 층은 소수 자리가 .1 .2 .3뿐이라 그냥 평균 내면 없는 층이 나옴, 있는 층끼리 차례를 매겨서 냄
fn mean_floor(floors: &[u16]) -> u16 {
    let (n, sum) = (floors.len(), floors.iter().map(|&f| usize::from(f / 10 * 3 + f % 10)).sum::<usize>());
    // 두 층의 한가운데면 위층
    let at = (sum * 2 + n) / (n * 2) - 1;
    (at / 3 * 10 + at % 3 + 1) as u16
}

pub(crate) struct Stats {
    /// 만들 때의 등록 내역 (`Jobs::serial`)과 친 판 수, 다시 만들어야 하면 없음
    made: Option<(usize, usize)>,
    member: Option<u64>,
    /// 고른 날, 없으면 오늘
    day: Option<i32>,
    today: i32,
    /// 옛날부터 오늘까지 판 수
    counts: [usize; DAYS],
    sum: Sum,
    /// 14일 안에 친 판이 하나라도 있음
    pub any: bool,
    /// 마우스가 올라간 날의 안내, 사라지는 동안에도 그 날
    tip: (usize, Tween),
}

impl Stats {
    pub fn new() -> Self {
        Self { made: None, member: None, day: None, today: 0, counts: [0; DAYS], sum: Sum::default(), any: false, tip: (0, Tween::new(0.0)) }
    }

    /// 곡 데이터가 바뀜
    pub fn forget(&mut self) {
        self.made = None;
    }

    /// 보는 동안 친 판과 등록 내역을 따라감, 다시 만들었으면 참
    pub fn follow(&mut self, jobs: &Jobs, member: Option<u64>, today: i32, songs: &[Song]) -> bool {
        let made = Some((jobs.serial, jobs.scores.len()));
        if (self.made, self.member, self.today) == (made, member, today) {
            return false;
        }
        if self.member != member {
            self.day = None;
        }
        (self.made, self.member, self.today) = (made, member, today);
        let first = self.date(0);
        let mut days: [Vec<&Score>; DAYS] = Default::default();
        let mut oldest = None;
        for play in jobs.scores.iter().filter(|s| Some(s.user) == member) {
            if let Some(day) = usize::try_from(play.day - first).ok().and_then(|i| days.get_mut(i)) {
                day.push(play);
                oldest = Some(play.at);
            }
        }
        self.any = oldest.is_some();
        self.counts = std::array::from_fn(|i| days[i].len());
        // 14일이 지난 날에 남아 있지 않게 함
        self.day = self.day.filter(|&d| usize::try_from(d - first).is_ok_and(|i| self.counts.get(i).is_some_and(|&n| n > 0)));
        let (chosen, day) = (self.chosen(), Some(self.date(self.chosen())));
        // 점수를 남기기 전에 올린 기록까지 세면 친 판보다 많아짐
        let news = jobs.done(member).filter(|d| d.failed.is_none() && d.played.is_some_and(|at| Some(at) >= oldest && sys::local_day(at) == day));
        self.sum = Sum::new(&days[chosen], news.map(|d| &d.entry), songs);
        true
    }

    /// 고른 날의 막대
    fn chosen(&self) -> usize {
        let back = self.day.map_or(0, |d| self.today - d);
        DAYS - 1 - back as usize
    }

    fn date(&self, i: usize) -> i32 {
        self.today - (DAYS - 1 - i) as i32
    }

    /// 다시 만드는 건 다음 `follow`에서
    pub fn choose(&mut self, i: usize) {
        if self.chosen() != i {
            self.day = Some(self.date(i)).filter(|&d| d != self.today);
            self.made = None;
        }
    }

    /// 누를 수 있는 날, 빈 날은 오늘만
    pub fn at(&self, at: (f32, f32), area: D2D_RECT_F, s: f32) -> Option<usize> {
        (0..DAYS).find(|&i| self.any && (self.counts[i] > 0 || i == DAYS - 1) && inside(&column(area, i, s), at))
    }

    pub fn step(&mut self, over: Option<usize>) {
        // 옆 날로 옮기면 안내도 바로 따라감
        if let Some(i) = over {
            self.tip.0 = i;
        }
        filter::fade(&mut self.tip.1, over.is_some());
    }

    pub fn moving(&self) -> bool {
        !self.tip.1.done()
    }

    pub fn rest(&mut self) {
        self.tip.1.snap(0.0);
    }

    pub fn draw(&self, p: &Paint, area: D2D_RECT_F, over: Option<usize>) -> Result<()> {
        if !self.any {
            return Ok(());
        }
        let (g, f, chosen) = (p.g, p.f, self.chosen());
        let (left, right) = (area.left + p.px(lay::INSET), area.right - p.px(lay::INSET));
        let (total, played) = (format!("{}판", self.counts[chosen]), "플레이");
        let end_w = p.measure(&total, &f.item_bold).max(p.measure(played, &f.sub)).ceil();
        // 재킷이 없는 줄이라 글을 왼쪽 끝까지 당김
        let slot = popup::jacket_slot(p.s, 0.0, 0.0).rect.right + p.px(lay::JACKET_GAP);
        let (text_b, sub_b, faint_b) = (g.brush(TEXT)?, g.brush(SUB)?, g.brush(FAINT)?);
        let bases = p.draw_row_text(left - BEARING - slot, area.top + p.px(lay::PAD), right - end_w - p.px(lay::PAD), (&day::full(self.date(chosen)), 0.0), &self.modes(), None, (&text_b, &sub_b))?;
        p.draw_row_end(right, end_w, bases, &total, Some(played), (&text_b, &faint_b))?;
        for i in 0..DAYS {
            let (r, on) = (self.bar(area, i, p.s), i == chosen);
            let fill = if on { TEXT.a } else if over == Some(i) { LIT } else if self.counts[i] > 0 { OTHER } else { FILL_HOVER };
            draw_bar(p, r, r, fill)?;
            let date = format!("{}일", day::date(self.date(i)).2);
            popup::draw_centered(g, &f.small, rect(r.left - p.px(lay::PAD), r.bottom, r.right + p.px(lay::PAD), r.bottom + p.px(DATE_H)), &date, if on { TEXT } else { FAINT })?;
        }
        self.draw_sums(p, area, (left, right))
    }

    /// 많이 친 버튼부터
    fn modes(&self) -> String {
        let mut modes: Vec<_> = Mode::ALL.into_iter().zip(self.sum.modes).filter(|m| m.1 > 0).collect();
        modes.sort_by_key(|m| std::cmp::Reverse(m.1));
        match modes[..] {
            [] => "플레이한 판 없음".into(),
            [(mode, _)] => mode.label().into(),
            _ => modes.iter().map(|(mode, n)| format!("{} {n}판", mode.label())).collect::<Vec<_>>().join(", "),
        }
    }

    /// 막대 아래 세 묶음: 판정 평균과 층, 레벨 분포, 이룬 것
    fn draw_sums(&self, p: &Paint, area: D2D_RECT_F, (left, right): (f32, f32)) -> Result<()> {
        let (g, f, sum) = (p.g, p.f, &self.sum);
        let (gap, line) = (p.px(lay::INSET), p.px(1.0));
        let rule = area.top + p.px(RULE_Y) - line;
        let (first, last) = (left + p.px(RATES_W), right - p.px(NEWS_W));
        let cuts = [first + gap, last - gap - line];
        let (sub_b, faint_b, line_b) = (g.brush(SUB)?, g.brush(FAINT)?, g.brush(white(FILL_HOVER))?);
        unsafe {
            g.dc.FillRectangle(&rect(area.left, rule, area.right, rule + line), &line_b);
            cuts.iter().for_each(|&x| g.dc.FillRectangle(&rect(x, rule + line, x + line, area.bottom), &line_b));
        }
        let row = |i: usize, (l, r): (f32, f32), name: &str, note: &str, (value, lit): (&str, bool)| -> Result<()> {
            let band = (area.top + p.px(ROWS_Y + lay::ROW_H * i as f32), p.px(lay::ROW_H));
            p.text_line(name, &f.item, band, &sub_b, (l, r))?;
            p.text_line(note, &f.small, band, &faint_b, (l + p.measure(name, &f.item).round() + p.px(lay::CHIP_GAP), r))?;
            popup::draw_right(g, &f.item_bold, band, r, value, if lit { TEXT } else { FAINT })
        };
        let rates = filter::JUDGES[1..].iter().zip(sum.rates).map(|(&(_, name), (n, rate))| {
            // 반올림하면 하나라도 100%가 아닌 날에 100%로 보일 수 있음
            (name, (n > 0).then(|| (format!("{n}판"), Record::from_rate((rate / n) as u16, false).rate_text())))
        });
        let floors = sum.floors.map(|(mean, best)| (format!("최고 {}", floor_text(best)), floor_text(mean)));
        for (i, (name, value)) in rates.chain([("평균 층", floors)]).enumerate() {
            let (note, value) = value.as_ref().map_or(("", (NONE, false)), |(note, value)| (note, (value, true)));
            row(i, (left, first), name, note, value)?;
        }
        for (i, (name, n)) in NEWS.into_iter().zip(sum.news).enumerate() {
            row(i, (last, right), name, "", (&n.to_string(), n > 0))?;
        }
        self.draw_levels(p, rect(cuts[0] + line + gap, area.top + p.px(LEVELS_Y), cuts[1] - gap, area.bottom - gap))
    }

    fn draw_levels(&self, p: &Paint, area: D2D_RECT_F) -> Result<()> {
        let (g, f, levels) = (p.g, p.f, &self.sum.levels);
        let head = (area.top, p.px(HEAD_H));
        p.text_line("레벨 분포", &f.sub, head, &g.brush(SUB)?, (area.left, area.right))?;
        let (dot, mut x) = (p.px(lay::PAD), area.right);
        for (i, (name, ink)) in STACK.into_iter().enumerate().rev() {
            let text = format!("{name} {}판", levels.iter().map(|n| n[i]).sum::<usize>());
            popup::draw_right(g, &f.sub, head, x, &text, FAINT)?;
            x -= p.measure(&text, &f.sub).ceil() + p.px(lay::CHIP_GAP) + dot;
            let y = head.0 + ((head.1 - dot) / 2.0).round();
            unsafe { g.dc.FillRoundedRectangle(&rounded(rect(x, y, x + dot, y + dot), p.px(2.0)), &g.brush(white(ink))?) };
            x -= p.px(lay::INSET);
        }
        let (label, gap, half) = (p.px(LEVEL_H), p.px(lay::CHIP_GAP), p.px(lay::PAD));
        let (base, w) = (area.bottom - label - gap, p.px(LEVEL_W));
        // 가장 높은 막대도 위에 판 수를 쓰고 머리글과 16 떨어짐
        let tallest = base - gap - label * 2.0 - head.0 - head.1;
        let most = levels.iter().map(|n| n.iter().sum()).max().unwrap_or(0);
        for (i, &[sc, pad]) in levels.iter().enumerate() {
            let left = area.left + ((area.right - area.left - w) * i as f32 / (LEVELS - 1) as f32).round();
            let h = height(sc + pad, most, tallest, p.s);
            let bar = rect(left, base - h, left + w, base);
            let wide = |top: f32| rect(bar.left - half, top, bar.right + half, top + label);
            popup::draw_centered(g, &f.small, wide(base + gap), &(i + 1).to_string(), FAINT)?;
            if sc + pad == 0 {
                draw_bar(p, bar, bar, FILL_HOVER)?;
                continue;
            }
            popup::draw_centered(g, &f.small, wide(bar.top - gap - label), &(sc + pad).to_string(), SUB)?;
            let mut split = base - (h * sc as f32 / (sc + pad) as f32).round();
            let mut seam = 0.0;
            if sc > 0 && pad > 0 {
                // 두 밝기가 맞닿으면 경계가 뭉개져 보여서 띄움, 한쪽이 아주 적어도 한 줄은 보임
                seam = p.px(1.0);
                split = split.clamp(bar.top + seam * 2.0, base - seam);
            }
            for (part, (_, ink)) in [D2D_RECT_F { top: split, ..bar }, D2D_RECT_F { bottom: split - seam, ..bar }].into_iter().zip(STACK) {
                draw_bar(p, bar, part, ink)?;
            }
        }
        Ok(())
    }

    /// 막대 위에 뜨는 날짜와 판 수
    pub fn draw_tip(&self, p: &Paint, area: D2D_RECT_F) -> Result<()> {
        let (i, shown) = (self.tip.0, alpha_step(self.tip.1.value()));
        if shown == 0.0 {
            return Ok(());
        }
        let (date, count, font) = (day::full(self.date(i)), format!("{}판", self.counts[i]), &p.f.sub);
        let (pad, gap, date_w) = (p.px(lay::PAD), p.px(lay::CHIP_GAP), p.measure(&date, font).ceil());
        let w = date_w + gap + p.measure(&count, font).ceil() + pad * 2.0;
        let bar = self.bar(area, i, p.s);
        let (min, max) = (area.left + p.px(lay::INSET), area.right - p.px(lay::INSET) - w);
        let left = ((bar.left + bar.right - w) / 2.0).round().clamp(min, max);
        // 높은 막대에선 위에 띄우면 날짜 줄을 덮어서 막대 끝에 걸침
        let top = (bar.top - gap - p.px(TIP_H)).max(area.top + p.px(CHART_Y));
        let r = rect(left, top, left + w, top + p.px(TIP_H));
        gfx::faded(&p.g.dc, shown, None, || {
            p.draw_over(r, lay::BUTTON_R)?;
            let band = (r.top, r.bottom - r.top);
            p.text_line(&date, font, band, &p.g.brush(TEXT)?, (r.left + pad, r.right))?;
            p.text_line(&count, font, band, &p.g.brush(SUB)?, (r.left + pad + date_w + gap, r.right))
        })
    }

    fn bar(&self, area: D2D_RECT_F, i: usize, s: f32) -> D2D_RECT_F {
        let most = self.counts.into_iter().max().unwrap_or(0);
        let (left, base) = (bar_left(area, i as f32, s), (BASE_Y * s).round());
        let h = height(self.counts[i], most, base - (CHART_Y * s).round(), s);
        rect(left, area.top + base - h, left + (BAR_W * s).round(), area.top + base)
    }
}

/// 가장 많은 `most`판이 `tallest` px일 때 `n`판의 높이
fn height(n: usize, most: usize, tallest: f32, s: f32) -> f32 {
    if n == 0 { (EMPTY_BAR * s).round() } else { (tallest * n as f32 / most as f32).max(SHORTEST * s).round() }
}

/// 위만 둥근 막대에서 `part`만, 아래쪽은 바닥선에서 반듯하게 잘림
fn draw_bar(p: &Paint, bar: D2D_RECT_F, part: D2D_RECT_F, ink: f32) -> Result<()> {
    let (g, radius) = (p.g, p.px(BAR_R).min((bar.bottom - bar.top) / 2.0));
    unsafe {
        g.dc.PushAxisAlignedClip(&part, D2D1_ANTIALIAS_MODE_ALIASED);
        g.dc.FillRoundedRectangle(&rounded(D2D_RECT_F { bottom: bar.bottom + radius, ..bar }, radius), &g.brush(white(ink))?);
        g.dc.PopAxisAlignedClip();
    }
    Ok(())
}

/// 첫 막대의 왼쪽과 끝 막대의 오른쪽이 글의 양 끝에 맞음
fn bar_left(area: D2D_RECT_F, i: f32, s: f32) -> f32 {
    let (inset, w) = ((lay::INSET * s).round(), (BAR_W * s).round());
    area.left + inset + ((area.right - area.left - inset * 2.0 - w) * i / (DAYS - 1) as f32).round()
}

/// 하루의 자리, 옆 막대와의 한가운데까지고 막대 위 빈 데와 아래 날짜도 들어감
fn column(area: D2D_RECT_F, i: usize, s: f32) -> D2D_RECT_F {
    let (px, i) = (|v: f32| (v * s).round(), i as f32);
    let edge = |i: f32| ((bar_left(area, i - 1.0, s) + px(BAR_W) + bar_left(area, i, s)) / 2.0).round();
    rect(edge(i), area.top + px(CHART_Y), edge(i + 1.0), area.top + px(BASE_Y + DATE_H))
}
