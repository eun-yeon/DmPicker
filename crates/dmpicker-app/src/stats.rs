//! 앱 창의 통계: 끝까지 친 판과 올린 기록을 0시부터 하루씩 모아 최근 14일의 판 수와 고른 날의 판정 평균, 레벨 분포, 이룬 것을 보여 줌

use std::collections::HashMap;

use dmpicker_engine::result::versus::Judge;
use dmpicker_engine::SongId;
use dmpicker_search::{Diff, Mode, Song};
use windows::core::Result;
use windows::Win32::Graphics::Direct2D::Common::{D2D1_COLOR_F, D2D_RECT_F};
use windows::Win32::Graphics::Direct2D::D2D1_ANTIALIAS_MODE_ALIASED;
use windows::Win32::Graphics::DirectWrite::IDWriteTextFormat;

use crate::anim::{Ease, Spring, Tween};
use crate::auto_record::Jobs;
use crate::gfx::{self, alpha_step, pt, rect, rounded, white, BEARING, FAINT, FILL_HOVER, SUB, TEXT};
use crate::live_text::{self, Align, LiveText, Pen, SWAP};
use crate::popup::{self, lay, Paint, PANEL_SPRING, QUICK_SECS, TIP_H};
use crate::recent_filter as filter;
use crate::side::inside;
use crate::upload::{Chart, Entry};
use crate::varchive::feat::floor_text;
use crate::varchive::Record;
use crate::{day, sys};

pub(crate) const DAYS: usize = 14;

/// 제목 줄 아래에서 막대 꼭대기까지, 글과 막대와 선 사이는 모두 16
const CHART_Y: f32 = 64.5;
const DATE_H: f32 = 24.0;
/// 날짜 칸에서 가로선까지, 글 아래 남는 것과 더하면 16
const DATE_GAP: f32 = 9.4;
/// 아래 세 묶음의 줄, 글 위아래가 16
const LINES: usize = 4;
const LINE_H: f32 = 44.0;
/// 양옆 묶음의 폭, 세로선과는 16 띄움
const RATES_W: f32 = 176.0;
const NEWS_W: f32 = 104.0;

const BAR_W: f32 = 28.0;
/// 한 판만 친 날도 빈 날과 구별됨
const SHORTEST: f32 = 6.0;
const EMPTY_BAR: f32 = 2.0;
/// 막대가 꼭대기에 닿는 판 수, 더 많이 친 날이나 레벨이 있으면 거기에 맞춤
/// 한두 판만 쳐도 꽉 차 보이지 않게 함
const FULL_DAY: usize = 10;
const FULL_LEVEL: usize = 5;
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

const NEWS: [&str; LINES] = ["신규 기록", "기록 갱신", "신규 맥콤", "신규 퍼펙트"];
/// 그날 안 친 판정과 층
const NONE: &str = "–";

/// 숫자의 밝기, `LiveText::show`에 번호로 줌
const INKS: [D2D1_COLOR_F; 3] = [TEXT, SUB, FAINT];
const BRIGHT: u8 = 0;
const SOFT: u8 = 1;
const DIM: u8 = 2;

/// 한 판의 채보와 판정, 0.01% 단위 레이트
type Play = (Chart, Judge, u16);

/// 고른 날의 판을 모은 것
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
    fn new<'a>(plays: &[Play], news: impl Iterator<Item = &'a Entry>, songs: &[Song]) -> Self {
        let songs: HashMap<SongId, &Song> = songs.iter().map(|s| (s.id, s)).collect();
        let (mut sum, mut floors) = (Self::default(), Vec::new());
        for &(Chart { song, mode, diff }, judge, rate) in plays {
            sum.modes[mode.index()] += 1;
            let (n, total) = &mut sum.rates[judge as usize];
            (*n, *total) = (*n + 1, *total + usize::from(rate));
            let Some(song) = songs.get(&song) else { continue };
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

/// 다른 날을 고르거나 판이 쌓이면 구르는 숫자
pub(crate) struct Numbers {
    total: LiveText,
    /// 왼쪽 묶음의 이름 옆 글과 값
    means: [[LiveText; 2]; LINES],
    news: [LiveText; NEWS.len()],
    stack: [LiveText; STACK.len()],
    levels: [LiveText; LEVELS],
}

impl Numbers {
    pub fn new() -> Self {
        let text = || LiveText::new(SWAP).own_widths();
        Self {
            total: text(),
            means: std::array::from_fn(|_| [text(), text()]),
            news: std::array::from_fn(|_| text()),
            stack: std::array::from_fn(|_| text()),
            levels: std::array::from_fn(|_| text()),
        }
    }

    pub fn all(&mut self) -> impl Iterator<Item = &mut LiveText> {
        let ends = self.news.iter_mut().chain(&mut self.stack).chain(&mut self.levels);
        std::iter::once(&mut self.total).chain(self.means.iter_mut().flatten()).chain(ends)
    }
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
    /// 14일 안에 센 판이 하나라도 있음
    pub any: bool,
    /// 마우스가 올라간 날의 안내, 사라지는 동안에도 그 날
    tip: (usize, Tween),
    /// 막대 높이 (px), 날마다 하나와 레벨마다 `STACK` 차례로 둘
    bars: [Spring; DAYS],
    levels: [[Spring; STACK.len()]; LEVELS],
    /// 고른 날인 정도
    lit: [Tween; DAYS],
    /// 다음 `step`에선 자라지 않고 바로 제 높이로
    pub still: bool,
}

impl Stats {
    pub fn new() -> Self {
        let bar = Spring::new(0.0, PANEL_SPRING.0, PANEL_SPRING.1);
        Self {
            made: None,
            member: None,
            day: None,
            today: 0,
            counts: [0; DAYS],
            sum: Sum::default(),
            any: false,
            tip: (0, Tween::new(0.0)),
            bars: [bar; DAYS],
            levels: [[bar; STACK.len()]; LEVELS],
            lit: [Tween::new(0.0); DAYS],
            still: true,
        }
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
        // 막대마다 다른 날이 되거나 빈 화면에서 처음 나올 땐 이어서 움직일 게 없음
        if (self.member, self.today) != (member, today) || !self.any {
            self.settle();
        }
        (self.made, self.member, self.today) = (made, member, today);
        let first = self.date(0);
        let place = |day: i32| usize::try_from(day - first).ok().filter(|&i| i < DAYS);
        let mut days: [Vec<Play>; DAYS] = Default::default();
        let scores = || jobs.scores.iter().filter(|s| Some(s.user) == member);
        for s in scores() {
            if let Some(i) = place(s.day) {
                days[i].push((s.chart, s.judge, s.rate));
            }
        }
        let mut done = Vec::new();
        for d in jobs.done(member).filter(|d| d.failed.is_none() && d.day >= first) {
            let Entry { chart, judge, rate, .. } = d.entry;
            let kept = d.played.and_then(|at| scores().find(|s| s.same(chart, at)));
            let day = kept.map(|s| s.day).or_else(|| sys::local_day(d.played?)).unwrap_or(d.day);
            let Some(i) = place(day) else { continue };
            // 콜렉션에서 올린 기록처럼 친 판으로 안 남은 건 올린 것을 한 판으로 셈
            if kept.is_none() {
                days[i].push((chart, judge, rate));
            }
            done.push((i, &d.entry));
        }
        self.any = days.iter().any(|day| !day.is_empty());
        self.counts = std::array::from_fn(|i| days[i].len());
        // 14일이 지난 날에 남아 있지 않게 함
        self.day = self.day.filter(|&d| usize::try_from(d - first).is_ok_and(|i| self.counts.get(i).is_some_and(|&n| n > 0)));
        let chosen = self.chosen();
        self.sum = Sum::new(&days[chosen], done.iter().filter(|d| d.0 == chosen).map(|d| d.1), songs);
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

    /// `area`는 그릴 때와 같은 자리
    pub fn step(&mut self, dt: f32, area: D2D_RECT_F, s: f32, over: Option<usize>) {
        // 옆 날로 옮기면 안내도 바로 따라감
        if let Some(i) = over {
            self.tip.0 = i;
        }
        filter::fade(&mut self.tip.1, over.is_some());
        let (still, chosen, seam) = (std::mem::take(&mut self.still), self.chosen(), s.round());
        let (most, tallest) = (self.counts.into_iter().fold(FULL_DAY, usize::max), base_y(area, s) - area.top - (CHART_Y * s).round());
        for (i, (bar, &n)) in self.bars.iter_mut().zip(&self.counts).enumerate() {
            bar.target = height(n, most, tallest, s);
            self.lit[i].go((i == chosen) as u8 as f32, QUICK_SECS, Ease::STANDARD);
        }
        let (most, (head, base)) = (self.sum.levels.iter().map(|n| n.iter().sum()).fold(FULL_LEVEL, usize::max), levels_span(area, s));
        for (bars, &by) in self.levels.iter_mut().zip(&self.sum.levels) {
            let parts = split(by, height(by.iter().sum(), most, base - head, s), seam);
            bars.iter_mut().zip(parts).for_each(|(bar, h)| bar.target = h);
        }
        if still {
            return self.arrive();
        }
        for bar in self.bars.iter_mut().chain(self.levels.iter_mut().flatten()) {
            bar.step(dt);
            // px로 반올림해 그려서 더 다가가도 같은 그림임
            if bar.settled_to(0.1) {
                bar.snap(bar.target);
            }
        }
    }

    pub fn moving(&self) -> bool {
        !self.tip.1.done() || self.lit.iter().any(|t| !t.done()) || self.bars.iter().chain(self.levels.iter().flatten()).any(|bar| !bar.settled())
    }

    fn arrive(&mut self) {
        self.bars.iter_mut().chain(self.levels.iter_mut().flatten()).for_each(|bar| bar.snap(bar.target));
        self.lit.iter_mut().for_each(|t| t.snap(t.target()));
    }

    /// 움직이던 막대를 멈추고 다음에 바뀌는 높이도 바로 맞춤
    pub fn settle(&mut self) {
        self.arrive();
        self.still = true;
    }

    /// 안내를 바로 지움
    pub fn rest(&mut self) {
        self.tip.1.snap(0.0);
    }

    pub fn draw(&self, p: &Paint, area: D2D_RECT_F, over: Option<usize>, (numbers, frame): (&mut Numbers, u64)) -> Result<()> {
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
        p.draw_row_end(right, end_w, bases, "", Some(played), (&text_b, &faint_b))?;
        numbers.total.show(&total, false, BRIGHT, frame);
        let pen = Pen { g, font: &f.item_bold, scale: p.s, tones: &INKS, width: right - left, align: Align::Right };
        unsafe { numbers.total.draw(&pen, pt(left, live_text::top_of(g, &f.item_bold, bases.0)?))? };
        for i in 0..DAYS {
            let (r, on) = (self.bar(area, i, p.s), self.lit[i].value());
            let ink = |rest: f32| {
                let rest = if over == Some(i) { LIT } else { rest };
                rest + (TEXT.a - rest) * on
            };
            let h = grown(&self.bars[i]);
            draw_empty(p, r, h, ink(FILL_HOVER))?;
            draw_bar(p, r, D2D_RECT_F { top: r.bottom - h, ..r }, ink(OTHER))?;
            let date = format!("{}일", day::date(self.date(i)).2);
            let place = rect(r.left - p.px(lay::PAD), r.bottom, r.right + p.px(lay::PAD), r.bottom + p.px(DATE_H));
            popup::draw_centered(g, &f.small, place, &date, white(FAINT.a + (TEXT.a - FAINT.a) * on))?;
        }
        self.draw_sums(p, area, (left, right), (numbers, frame))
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
    fn draw_sums(&self, p: &Paint, area: D2D_RECT_F, (left, right): (f32, f32), (numbers, frame): (&mut Numbers, u64)) -> Result<()> {
        let (g, f, sum) = (p.g, p.f, &self.sum);
        let (gap, line) = (p.px(lay::INSET), p.px(1.0));
        let rule = line_y(area, 0, p.s) - line;
        let (first, last) = (left + p.px(RATES_W), right - p.px(NEWS_W));
        let cuts = [first + gap, last - gap - line];
        let (sub_b, line_b) = (g.brush(SUB)?, g.brush(white(FILL_HOVER))?);
        unsafe {
            g.dc.FillRectangle(&rect(area.left, rule, area.right, rule + line), &line_b);
            cuts.iter().for_each(|&x| g.dc.FillRectangle(&rect(x, rule + line, x + line, area.bottom), &line_b));
        }
        let row = |i: usize, (l, r): (f32, f32), name: &str, live: &mut LiveText, (value, lit): (&str, bool)| -> Result<(f32, f32)> {
            let band = (line_y(area, i, p.s), p.px(LINE_H));
            if i > 0 {
                unsafe { g.dc.FillRectangle(&rect(l, band.0 - line, r, band.0), &line_b) };
            }
            p.text_line(name, &f.item, band, &sub_b, (l, r))?;
            live.show(value, false, if lit { BRIGHT } else { DIM }, frame);
            put(p, live, &f.item_bold, (l, r), band, Align::Right)?;
            Ok(band)
        };
        let rates = filter::JUDGES[1..].iter().zip(sum.rates).map(|(&(_, name), (n, rate))| {
            // 반올림하면 하나라도 100%가 아닌 날에 100%로 보일 수 있음
            (name, (n > 0).then(|| (format!("{n}판"), Record::from_rate((rate / n) as u16, false).rate_text())))
        });
        let floors = sum.floors.map(|(mean, best)| (format!("최고 {}", floor_text(best)), floor_text(mean)));
        for (i, ((name, value), [note, live])) in rates.chain([("평균 층", floors)]).zip(&mut numbers.means).enumerate() {
            let (text, value) = value.as_ref().map_or(("", (NONE, false)), |(note, value)| (note, (value, true)));
            let band = row(i, (left, first), name, live, value)?;
            note.show(text, false, DIM, frame);
            put(p, note, &f.small, (left + p.measure(name, &f.item).round() + p.px(lay::CHIP_GAP) - BEARING, first), band, Align::Left)?;
        }
        for (i, ((name, n), live)) in NEWS.into_iter().zip(sum.news).zip(&mut numbers.news).enumerate() {
            row(i, (last, right), name, live, (&n.to_string(), n > 0))?;
        }
        self.draw_levels(p, area, (cuts[0] + line + gap, cuts[1] - gap), (numbers, frame))
    }

    fn draw_levels(&self, p: &Paint, area: D2D_RECT_F, (left, right): (f32, f32), (numbers, frame): (&mut Numbers, u64)) -> Result<()> {
        let (g, f, levels) = (p.g, p.f, &self.sum.levels);
        let head = (levels_y(area, p.s), p.px(HEAD_H));
        p.text_line("레벨 분포", &f.sub, head, &g.brush(SUB)?, (left, right))?;
        let (dot, mut x) = (p.px(lay::PAD), right);
        for (i, ((name, ink), live)) in STACK.into_iter().zip(&mut numbers.stack).enumerate().rev() {
            live.show(&format!("{name} {}판", levels.iter().map(|n| n[i]).sum::<usize>()), false, DIM, frame);
            let pen = put(p, live, &f.sub, (left, x), head, Align::Right)?;
            x -= unsafe { live.reach(&pen)? }.ceil() + p.px(lay::CHIP_GAP) + dot;
            let y = head.0 + ((head.1 - dot) / 2.0).round();
            unsafe { g.dc.FillRoundedRectangle(&rounded(rect(x, y, x + dot, y + dot), p.px(2.0)), &g.brush(white(ink))?) };
            x -= p.px(lay::INSET);
        }
        let (label, gap, half) = (p.px(LEVEL_H), p.px(lay::CHIP_GAP), p.px(lay::PAD));
        let (base, w) = (levels_span(area, p.s).1, p.px(LEVEL_W));
        for (i, (live, by)) in numbers.levels.iter_mut().zip(levels).enumerate() {
            let x = left + ((right - left - w) * i as f32 / (LEVELS - 1) as f32).round();
            let [sc, pad] = self.levels[i].each_ref().map(grown);
            let h = sc + pad;
            let bar = rect(x, base - h, x + w, base);
            popup::draw_centered(g, &f.small, rect(x - half, base + gap, x + w + half, base + gap + label), &(i + 1).to_string(), FAINT)?;
            draw_empty(p, bar, h, FILL_HOVER)?;
            let seam = if sc > 0.0 && pad > 0.0 { p.px(1.0) } else { 0.0 };
            for (part, (_, ink)) in [D2D_RECT_F { top: base - sc, ..bar }, D2D_RECT_F { bottom: base - sc - seam, ..bar }].into_iter().zip(STACK) {
                draw_bar(p, bar, part, ink)?;
            }
            live.show(&by.iter().sum::<usize>().to_string(), false, SOFT, frame);
            if h > 0.0 {
                let band = (bar.top - gap - label, label);
                gfx::faded(&g.dc, h / p.px(SHORTEST), None, || put(p, live, &f.small, (x - half, x + w + half), band, Align::Center))?;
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

    /// 그날의 막대, 빈 날은 낮은 막대
    fn bar(&self, area: D2D_RECT_F, i: usize, s: f32) -> D2D_RECT_F {
        let (left, base) = (bar_left(area, i as f32, s), base_y(area, s));
        rect(left, base - grown(&self.bars[i]).max((EMPTY_BAR * s).round()), left + (BAR_W * s).round(), base)
    }
}

/// `band` 가운데에 그림
fn put<'a>(p: &Paint<'a>, live: &LiveText, font: &'a IDWriteTextFormat, (left, right): (f32, f32), band: (f32, f32), align: Align) -> Result<Pen<'a>> {
    let pen = Pen { g: p.g, font, scale: p.s, tones: &INKS, width: right - left, align };
    unsafe { live.draw(&pen, pt(left, live_text::centered_top(&pen, band)?))? };
    Ok(pen)
}

/// 꼭대기에 닿는 `most`판이 `tallest` px일 때 `n`판의 높이
fn height(n: usize, most: usize, tallest: f32, s: f32) -> f32 {
    if n == 0 { 0.0 } else { (tallest * n as f32 / most as f32).max(SHORTEST * s).round() }
}

/// 지금 높이, 줄다가 바닥을 지나치는 만큼은 버림
fn grown(bar: &Spring) -> f32 {
    bar.value.round().max(0.0)
}

/// 레벨마다 막대를 나눈 두 높이, `h`는 합친 높이
/// 두 밝기가 맞닿으면 경계가 뭉개져 보여서 위 칸은 `seam`만큼 띄움, 한쪽이 아주 적어도 한 줄은 보임
fn split([sc, pad]: [usize; STACK.len()], h: f32, seam: f32) -> [f32; STACK.len()] {
    let part = (h * sc as f32 / (sc + pad).max(1) as f32).round();
    let sc = if sc > 0 && pad > 0 { part.clamp(seam, h - seam * 2.0) } else { part };
    [sc, h - sc]
}

/// 아래 세 묶음에서 `i`번째 줄의 위쪽, 줄마다 바로 위에 가로선이 있음
/// 창 아래 끝도 윈도우가 선 하나 두께의 테두리로 덮어서 그만큼 비움
fn line_y(area: D2D_RECT_F, i: usize, s: f32) -> f32 {
    area.bottom - ((LINE_H * s).round() + s.round()) * (LINES - i) as f32
}

/// 날마다 하나인 막대의 바닥
fn base_y(area: D2D_RECT_F, s: f32) -> f32 {
    line_y(area, 0, s) - s.round() - ((DATE_H + DATE_GAP) * s).round()
}

/// 레벨 분포의 머리글, 첫 줄의 글과 한 줄에 놓임
fn levels_y(area: D2D_RECT_F, s: f32) -> f32 {
    line_y(area, 0, s) + ((LINE_H - HEAD_H) / 2.0 * s).round()
}

/// 레벨 분포의 막대 꼭대기와 바닥, 꼭대기에 닿은 막대도 위에 판 수를 쓰고 머리글과 16 떨어짐
fn levels_span(area: D2D_RECT_F, s: f32) -> (f32, f32) {
    let px = |v: f32| (v * s).round();
    let (label, gap) = (px(LEVEL_H), px(lay::CHIP_GAP));
    (levels_y(area, s) + px(HEAD_H) + label * 2.0 + gap, area.bottom - px(1.0) - px(lay::INSET) - label - gap)
}

/// 바닥에 깔린 낮은 막대에서 자란 막대 `h` px에 안 가린 만큼, `bar`의 높이는 안 봄
fn draw_empty(p: &Paint, bar: D2D_RECT_F, h: f32, ink: f32) -> Result<()> {
    let low = D2D_RECT_F { top: bar.bottom - p.px(EMPTY_BAR), ..bar };
    draw_bar(p, low, D2D_RECT_F { bottom: bar.bottom - h, ..low }, ink)
}

/// 위만 둥근 막대에서 `part`만, 아래쪽은 바닥선에서 반듯하게 잘림
fn draw_bar(p: &Paint, bar: D2D_RECT_F, part: D2D_RECT_F, ink: f32) -> Result<()> {
    if part.bottom <= part.top {
        return Ok(());
    }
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
    rect(edge(i), area.top + px(CHART_Y), edge(i + 1.0), base_y(area, s) + px(DATE_H))
}
