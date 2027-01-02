//! 팀 매치 결과에서 내 줄 판독

use super::{header, lift, part, scaled, tone, white, Record, TONES};
use crate::music_data::digits::{find_digit, max_badge};
use crate::panel::Difficulty;
use crate::{Rect, Rgb, RgbView};

/// 첫 줄의 위 끝과 줄 간격, 방 자리가 여섯이라 줄도 여섯까지
const TOP: i32 = 557;
const STEP: i32 = 120;
const ROWS: i32 = 6;

/// 내 줄에만 두르는 노란 테두리의 오른쪽 끝이 지나는 세로 띠
/// 왼쪽의 YOU 딱지는 상세정보를 열면 덮임
/// 첫 줄의 윗선 바깥도 보고, 창 높이에 따라 반올림으로 끝이 넘쳐서 위아래로 조금 더 찍음
pub fn edge_rect(frame: Rect) -> Rect {
    scaled(frame, 724, TOP - 8, 36, STEP * ROWS + 10)
}

/// 테두리를 두른 줄의 위 끝
pub(super) fn row(frame: Rect, strip: RgbView<'_>) -> Option<i32> {
    let all = edge_rect(frame);
    // 이보다 작은 창은 칸 폭이 반올림으로 0이 되거나 띠를 넘어감
    if frame.h < 480 || (strip.width, strip.height) != (all.w as usize, all.h as usize) {
        return None;
    }
    let yellow = |x: i32, y: i32| {
        let p = strip.pixel(x as usize, y as usize);
        i32::from(p[0].min(p[1])) - i32::from(p[2])
    };
    let mut hits = (0..ROWS).filter(|i| {
        let cut = |x, y, w, h| {
            let r = scaled(frame, x, TOP + i * STEP + y, w, h);
            Rect { x: r.x - all.x, y: r.y - all.y, ..r }
        };
        let mean = |r: Rect, y| (r.x..r.x + r.w).map(|x| yellow(x, y)).sum::<i32>() / r.w;
        let (inside, line, outside) = (cut(724, 8, 10, 96), cut(739, 8, 8, 96), cut(750, 8, 8, 96));
        // A팀 줄은 안쪽도 노래서 선이 안팎보다 노란지 봄
        // 가장 노란 배경에서도 51 이상, 47까지 가는 방은 제목으로 먼저 걸러짐
        let side = (line.y..line.y + line.h).filter(|&y| {
            let near = mean(inside, y).max(mean(outside, y));
            (line.x..line.x + line.w).any(|x| yellow(x, y) - near >= 44)
        });
        // 버서스에선 파란 배경 사이의 회색 선이나 이모티콘 옆으로 비친 노란 배경도 세로선으로 보임
        // 테두리는 네모라 가로선도 있는지 봄, 그런 화면은 8 이하이고 진짜는 작은 창에서 흐려져도 36 이상
        // 커서가 가릴 수 있어 위아래 중 하나면 됨
        let across = |y| {
            let peak = |y, h| {
                let r = cut(724, y, 10, h);
                (r.y..r.y + r.h).map(|y| mean(r, y)).max().unwrap_or(0)
            };
            peak(y, 5) - peak(y - 7, 6).max(peak(y + 6, 6)) >= 20
        };
        side.count() as i32 * 10 >= line.h * 9 && (across(-1) || across(108))
    });
    let i = hits.next()?;
    hits.next().is_none().then_some(TOP + i * STEP)
}

/// `mine`과 다른 사람이 있는 줄들의 위 끝, 빈자리는 흐린 배경뿐임
/// 이름표 쪽은 상세정보를 열면 덮여서 안 봄
pub(super) fn rows(frame: &Rgb, mine: i32) -> impl Iterator<Item = i32> + '_ {
    let step = (frame.height as f32 * 3.0 / 1440.0).round().max(1.0) as usize;
    let inked = move |x: i32, y: i32| {
        let v = frame.sub(scaled(frame.rect(), x, y + 22, 160, 60));
        let sharp = |y| {
            let dots = || v.row(y).chunks_exact(3).step_by(step);
            dots().zip(dots().skip(1)).filter(|(a, b)| a.iter().zip(*b).map(|(a, b)| u32::from(a.abs_diff(*b))).sum::<u32>() > 40).count()
        };
        (0..v.height).map(sharp).sum::<usize>() > v.height
    };
    // 버튼 글자, 랭크 그림, 점수 끝자리, 커서나 알림이 한 곳을 덮어도 나머지 둘로 알아봄
    (0..ROWS).map(|i| TOP + i * STEP).filter(move |&y| y == mine || [790, 1210, 2140].into_iter().filter(|&x| inked(x, y)).count() >= 2)
}

pub(super) fn pattern(frame: &Rgb, y: i32) -> Option<(u8, Difficulty)> {
    header::colored(&part(frame, 786, y + 20, 56, 71)?, &part(frame, 984, y + 43, 137, 28)?)
}

/// 게임이 글꼴 크기와 글자 간격을 화면 픽셀로 반올림해서 작은 창에선 자리가 조금씩 밀림
/// 앞 숫자가 있던 자리에서 다음 칸을 잡음
/// 커서 끝이 걸친 2는 3과, 3은 8과 0.89까지 닮고 점수 끝 두 자리는 레이트로도 못 거름
fn next(im: &Rgb, at: &mut Rect, gap: i32) -> Option<u32> {
    at.x += gap;
    let (digit, off) = find_digit(im.view(), *at, 3, 0.90, 0.12)?;
    at.x += off;
    Some(digit)
}

/// 오른쪽 끝이 x 2288에 맞춰진 흰 숫자, 오른쪽부터 빈칸이 나올 때까지 읽음
fn score(frame: &Rgb, y: i32) -> Option<u32> {
    let im = white(frame, 2014, y + 22, 278, 60)?;
    let mut at = Rect::new(243, 3, 31, 52);
    let mut score = next(&im, &mut at, 0)?;
    for j in 1..=7 {
        let left = im.sub(Rect { x: at.x - at.w, ..at });
        // 작은 창에선 옆 숫자가 칸 오른쪽 가장자리로 번짐
        if (0..left.height).all(|y| (0..left.width * 5 / 6).all(|x| left.pixel(x, y)[0] <= 110)) {
            return (score <= 1_000_000).then_some(score);
        }
        score += next(&im, &mut at, -31)? * 10u32.pow(j);
    }
    None
}

/// 점수에서 나올 레이트가 그 줄에 떠 있는지
fn rate_fits(im: &Rgb, score: u32) -> bool {
    let rate = score / 100;
    let n = rate.max(100).ilog10() + 1;
    let mut at = Rect::new(4, 3, 21, 36);
    (0..n).all(|i| {
        let gap = if i == 0 { 0 } else if i == n - 2 { 31 } else { 21 };
        next(im, &mut at, gap) == Some(rate / 10u32.pow(n - 1 - i) % 10)
    })
}

/// BREAK 첫 숫자가 0인데 랭크 옆에 딱지가 없거나, 0이 아닌데 딱지가 있으면 모름
/// 딱지는 숫자보다 늦게 뜨고, 커서가 살짝 덮은 숫자는 다른 숫자로도 읽힘
/// 채도를 낮춘 화면은 딱지 색이 안 잡혀서 숫자 0만으로 정함, 가려서 0으로 보이는 숫자는 없음
fn max_combo(frame: &Rgb, y: i32) -> Option<bool> {
    let im = part(frame, 1710, y + 28, 58, 42)?;
    let tones: [fn(&[u8]) -> u8; 2] = [|p| p[0].saturating_sub(p[1].max(p[2])), |p| p[0]];
    // 810p에서 커서가 덮은 0이 3과 0.90까지 닮음
    let (digit, _) = tones.iter().find_map(|&tone| find_digit(lift(&im, tone).view(), Rect::new(5, 3, 21, 36), 3, 0.92, 0.12))?;
    let mut badge = part(frame, 1288, y + 46, 60, 66)?;
    // 필터를 켠 화면은 딱지의 흰 글자도 점수만큼 어두움
    let peak = glow(frame)?;
    for v in &mut badge.data {
        *v = (f32::from(*v) / peak) as u8;
    }
    match (digit, max_badge(badge.view())) {
        (0, badge) => (badge != Some(false)).then_some(true),
        (_, badge) => (badge != Some(true)).then_some(false),
    }
}

pub(super) fn record(frame: &Rgb, y: i32) -> Option<Record> {
    let score = score(frame, y)?;
    let rate = part(frame, 1870, y + 28, 140, 42)?;
    if !TONES.iter().any(|&tone| rate_fits(&lift(&rate, tone), score)) {
        return None;
    }
    Some(Record { score, rate: score / 100, max_combo: score == 1_000_000 || max_combo(frame, y)? })
}

/// 줄마다 오른쪽 끝에 흰 점수가 있음
pub fn glow(frame: &Rgb) -> Option<f32> {
    let im = part(frame, 2060, TOP, 230, STEP * ROWS)?;
    Some(im.data.chunks_exact(3).map(tone).max()? as f32 / 255.0)
}

// 상세정보가 점수는 그대로 두고 이름표 왼쪽만 어둡게 덮음
pub(super) fn name_dimmed(first: &Rgb, later: &Rgb, y: i32) -> bool {
    let area = scaled(first.rect(), 380, y + 16, 160, 80);
    let sum = |frame: &Rgb| {
        let v = frame.sub(area);
        (0..v.height).flat_map(|y| v.row(y)).map(|&c| u32::from(c)).sum::<u32>()
    };
    sum(later) * 20 < sum(first) * 19
}
