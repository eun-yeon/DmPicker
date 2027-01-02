//! 저장할 결과 화면에서 닉네임 가리기
//! 이름표와 라운드 판의 이름 칸을 통째로 흐려서 글자 없이 바탕색만 남김, 긴 이름은 게임이 작게 그려서 글자 자리를 안 찾음
//! 자리는 1440p 기준이고 게임 UI 배치 값(1080p)의 4/3배라 소수점이 있음

use super::{my_column, power_rect, scaled, team, versus};
use crate::state::DESIGN_W;
use crate::{Rect, Rgb, REF_H};

/// 닉네임이 나오는 화면
#[derive(Clone, Copy, Debug)]
pub enum Scene {
    Freestyle,
    Match,
    Team,
    /// `x`는 판의 왼쪽 자리, `right`는 내가 오른쪽 칸인지
    Round { x: i32, right: bool },
    Board { right: bool },
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Who {
    pub mine: bool,
    pub others: bool,
}

/// 왼쪽 위 자리
#[derive(Clone, Copy, Debug)]
enum Spot {
    Plate(f32, f32),
    /// 점수표 이름표 아래의 한 줄 소개
    Bio(f32, f32),
    /// 라운드 판의 이름 칸
    Name { x: i32, right: bool },
}

const PLATE: (f32, f32) = (1000.0 / 3.0, 80.0);
/// 팀 매치 상세정보 창의 오른쪽 끝, 뒤가 10 %만 비치는 검은 판
const DETAILS: f32 = 560.0;
/// 그 판 밑에서는 흰색도 이보다 안 밝음
const DIM: u32 = 27;
/// 창에 적힌 글로 보는 밝기, 그래픽카드 필터가 어두운 곳을 밝히면 비치는 이름도 50까지 오름
const WORDS: u8 = 60;

/// 가릴 이름이 없거나 내 자리를 못 찾으면 None
pub fn hidden(mut im: Rgb, scene: Scene, who: Who) -> Option<Rgb> {
    let mut spots = spots(&im, scene)?;
    spots.retain(|&(mine, _)| if mine { who.mine } else { who.others });
    if spots.is_empty() {
        return None;
    }
    let details = matches!(scene, Scene::Team) && team::row(im.rect(), im.sub(team::edge_rect(im.rect()))).is_some_and(|y| details_open(&im, y));
    for (_, spot) in spots {
        match spot {
            Spot::Plate(x, y) => clear_plate(&mut im, x, y, details),
            // 바탕이 흰 판
            Spot::Bio(x, y) => paint(&mut im, [x + 10.0, y + 8.0, 402.0, 32.0], |_, _, _| [255.0; 3]),
            Spot::Name { x, right } => clear_name(&mut im, x, right),
        }
    }
    Some(im)
}

/// 이름이 있는 자리와 내 것인지
fn spots(im: &Rgb, scene: Scene) -> Option<Vec<(bool, Spot)>> {
    use Spot::*;
    Some(match scene {
        Scene::Freestyle => vec![(true, Plate(2144.3, 40.0))],
        Scene::Match => match my_column(im.rect(), im.sub(power_rect(im.rect())))? {
            x @ (416 | 1723) => vec![(x == 416, Plate(501.3, 240.0)), (x != 416, Plate(1808.0, 240.0))],
            // 셋부터는 나만 크고 나머지는 세 칸씩 두 줄, 혼자일 땐 나머지 칸이 비어 있음
            x => {
                let (mine, left) = if x == 283 { (368.0, 1154.7) } else { (1941.3, 168.0) };
                let mut spots = vec![(true, Plate(mine, 240.0))];
                spots.extend(taken(im, left).into_iter().map(|(x, y)| (false, Plate(x, y))));
                spots
            }
        },
        Scene::Team => {
            let mine = team::row(im.rect(), im.sub(team::edge_rect(im.rect())))?;
            team::rows(im, mine).map(|y| (y == mine, Plate(376.0, y as f32 + 16.3))).collect()
        }
        Scene::Round { x, right } => {
            let mut spots = vec![(!right, Name { x, right: false }), (right, Name { x, right: true })];
            // 기어가 가운데면 오른쪽에 상대 화면이 작게 보임
            if x == 108 {
                spots.push((false, Plate(2034.6, 381.6)));
            }
            spots
        }
        Scene::Board { right } => {
            let y = if versus::between(im) { 1053.3 } else { 1160.0 };
            [(!right, 354.7), (right, 1954.7)].into_iter().flat_map(|(mine, x)| [(mine, Plate(x, y)), (mine, Bio(x - 85.7, y + 101.7))]).collect()
        }
    })
}

/// 프리 매치에서 나 말고 사람이 있는 칸의 이름표 자리, `left`는 첫 칸
fn taken(im: &Rgb, left: f32) -> Vec<(f32, f32)> {
    let at = |row: usize, i: usize| (left + i as f32 * 493.33, 161.3 + row as f32 * 589.33);
    let full = [0, 1].map(|row| {
        let cells: Vec<_> = (0..3).filter(|&i| card(im, at(row, i))).collect();
        cells.first().copied().zip(cells.last().copied())
    });
    // 윗줄이 다 차야 아랫줄로 가고, 한 줄 안에서는 빈칸 없이 참
    let upper = if full[1].is_some() { Some((0, 2)) } else { full[0] };
    [upper, full[1]].into_iter().enumerate().flat_map(|(row, span)| span.into_iter().flat_map(move |(a, b)| (a..=b).map(move |i| at(row, i)))).collect()
}

/// 맨 아래 버튼 띠나 이름표의 끝이 가로로 또렷한지, 빈칸은 흐린 배경이라 가로선이 없음
/// 작은 창에선 알림 두 개만 쌓여도 버튼 띠가 덮여서 이름표도 봄
fn card(im: &Rgb, (x, y): (f32, f32)) -> bool {
    let (x, y) = (x as i32, y as i32);
    let line = |r: Rect| (r.y..r.y + r.h).any(|y| {
        let clear = (r.x..r.x + r.w).filter(|&x| {
            let [up, down] = [y - 1, y + 1].map(|y| im.pixel(x as usize, y as usize));
            up.iter().zip(down).map(|(&a, b)| u32::from(a.abs_diff(b))).sum::<u32>() > 40
        });
        clear.count() as i32 * 5 > r.w * 3
    });
    [(x - 79, y + 468, 410, 24), (x, y - 6, 333, 12), (x, y + 66, 333, 20)].into_iter().any(|(x, y, w, h)| line(scaled(im.rect(), x, y, w, h)))
}

/// `mine`은 내 줄의 위 끝, 창에 덮이면 줄 위쪽의 배경이 어둡고 내 줄의 노란 테두리도 안 보임
/// 배경만 보면 원래 어두운 곡에서 창이 열린 줄 알고 이름을 남김
fn details_open(im: &Rgb, mine: i32) -> bool {
    let dark = {
        let v = im.sub(scaled(im.rect(), 540, 480, 12, 60));
        (0..v.height).flat_map(|y| v.row(y)).map(|&v| u32::from(v)).sum::<u32>() <= (v.width * v.height * 3) as u32 * DIM
    };
    // 커서 하나로는 절반을 못 덮는 길이
    // 어두운 곳을 밝히는 필터를 켜면 창에 비친 테두리도 노래서 밝기도 봄
    let r = scaled(im.rect(), 240, mine - 6, 300, 14);
    let yellow = |x: i32| (r.y..r.y + r.h).any(|y| {
        let [r, g, b] = im.pixel(x as usize, y as usize);
        r.min(g) > WORDS && u32::from(r.min(g).saturating_sub(b)) > DIM
    });
    dark && (r.x..r.x + r.w).filter(|&x| yellow(x)).count() as i32 * 2 < r.w
}

/// 칸마다 색 하나인 그림
struct Tones {
    w: usize,
    h: usize,
    data: Vec<[f32; 3]>,
}

impl Tones {
    /// 0~1 자리의 색, 둘레 네 칸을 섞음
    fn at(&self, u: f32, v: f32) -> [f32; 3] {
        let near = |v: f32, n: usize| {
            let at = (v * n as f32 - 0.5).clamp(0.0, n as f32 - 1.0);
            (at as usize, (at as usize + 1).min(n - 1), at.fract())
        };
        let ((x0, x1, a), (y0, y1, b)) = (near(u, self.w), near(v, self.h));
        let mix = |p: [f32; 3], q: [f32; 3], t: f32| std::array::from_fn(|c| p[c] + (q[c] - p[c]) * t);
        let row = |y: usize| mix(self.data[y * self.w + x0], self.data[y * self.w + x1], a);
        mix(row(y0), row(y1), b)
    }
}

/// 창 크기에 맞춘 왼쪽 위와 배율, 정수로 반올림하면 작은 창에서 한 줄씩 어긋남
fn fit(frame: Rect, x: f32, y: f32) -> (f32, f32, f32) {
    let s = frame.h as f32 / REF_H;
    ((frame.w as f32 - DESIGN_W * s) / 2.0 + x * s, y * s, s)
}

/// 게임처럼 가운데가 안에 든 픽셀만
fn span(at: f32, len: f32, end: usize) -> std::ops::Range<usize> {
    let edge = |v: f32| ((v - 0.5).ceil().max(0.0) as usize).min(end);
    edge(at)..edge(at + len)
}

/// `ink`는 칸 안의 1440p 자리와 원래 색을 받음
fn paint(im: &mut Rgb, [x, y, w, h]: [f32; 4], ink: impl Fn(f32, f32, [f32; 3]) -> [f32; 3]) {
    let (left, top, s) = fit(im.rect(), x, y);
    for y in span(top, h * s, im.height) {
        for x in span(left, w * s, im.width) {
            let p = &mut im.data[(y * im.width + x) * 3..][..3];
            let new = ink((x as f32 + 0.5 - left) / s, (y as f32 + 0.5 - top) / s, [p[0], p[1], p[2]].map(f32::from));
            p.iter_mut().zip(new).for_each(|(p, v)| *p = v.round() as u8);
        }
    }
}

fn clear_plate(im: &mut Rgb, x: f32, y: f32, details: bool) {
    let area = [x, y, PLATE.0, PLATE.1];
    let under = |px: f32| details && x + px < DETAILS;
    // 이름은 위에서 29까지, 72부터는 흰 경험치 막대라 그 사이의 색만 씀
    let tones = backdrop(im, area, |px, py| (3.0..330.0).contains(&px) && (32.0..70.0).contains(&py) && !under(px - 3.0));
    paint(im, area, |px, py, old| {
        let new = tones.at(px / PLATE.0, py / PLATE.1);
        match under(px) {
            false => new,
            // 창에 적힌 글은 두고 그 뒤로 비치는 이름만 지움
            true if old.iter().all(|&v| v <= f32::from(WORDS)) => new.map(|v| v * 0.1),
            true => old,
        }
    });
}

/// 양끝 띠와 가운데 사선은 남김
fn clear_name(im: &mut Rgb, x: i32, right: bool) {
    let area = [x as f32, 933.0, 584.0, 80.0];
    let cut = |y: f32| 317.0 - y * 50.0 / 78.0;
    let tones = backdrop(im, area, |x, y| {
        let gap = if right { x - cut(y) } else { cut(y) - x };
        // 글자가 안 지나가는 위아래 줄만, 거기까지 읽으면 이름이 색에 섞임
        gap > 8.0 && (4.0..580.0).contains(&x) && ((3.0..19.0).contains(&y) || (60.0..75.0).contains(&y))
    });
    paint(im, area, |x, y, old| {
        // 띠와 위아래는 1픽셀, 비스듬한 사선은 4픽셀에 걸쳐 섞음
        let (strip, line) = if right { (582.2 - x, x - cut(y) - 2.0) } else { (x - 0.8, cut(y) - 1.0 - x) };
        let k = strip.min(line / 4.0).min(y - 0.5).min(79.5 - y).clamp(0.0, 1.0);
        if k == 0.0 {
            return old;
        }
        let new = tones.at(x / area[2], y / area[3]);
        // 다 덮는 픽셀은 원래 색을 아예 안 씀, 계산 오차로도 이름이 안 섞임
        if k == 1.0 { new } else { std::array::from_fn(|c| old[c] + (new[c] - old[c]) * k) }
    });
}

/// `read`가 참인 픽셀의 색만 칸 전체로 넓게 번진 그림
fn backdrop(im: &Rgb, [x, y, width, height]: [f32; 4], read: impl Fn(f32, f32) -> bool) -> Tones {
    const CELL: f32 = 8.0;
    let (w, h) = ((width / CELL).ceil() as usize, (height / CELL).ceil() as usize);
    let (left, top, s) = fit(im.rect(), x, y);
    // 색의 합과 픽셀 수
    let mut cells = vec![[0.0; 4]; w * h];
    for y in span(top, height * s, im.height) {
        for x in span(left, width * s, im.width) {
            let (px, py) = ((x as f32 + 0.5 - left) / s, (y as f32 + 0.5 - top) / s);
            if read(px, py) {
                let [r, g, b] = im.pixel(x, y).map(f32::from);
                let cell = &mut cells[(py / CELL) as usize * w + (px / CELL) as usize];
                cell.iter_mut().zip([r, g, b, 1.0]).for_each(|(sum, v)| *sum += v);
            }
        }
    }
    // 한 번만 번지면 안 읽은 가운데 줄에 위아래 색의 경계가 섬
    for _ in 0..2 {
        cells = blur(&blur(&cells, w, h), h, w);
        cells.iter_mut().for_each(|p| *p = p.map(|v| v / p[3]));
    }
    let data = cells.iter().map(|&[r, g, b, _]| {
        // 흐려지며 탁해진 색을 조금 살리고 옅은 흰색을 얹음
        let gray = r * 0.3 + g * 0.59 + b * 0.11;
        [r, g, b].map(|v| ((gray + (v - gray) * 1.4) * 0.95 + 255.0 * 0.05).clamp(0.0, 255.0))
    });
    Tones { w, h, data: data.collect() }
}

/// 가로로 번지고 가로세로를 바꿔 돌려줌, 두 번 부르면 제자리
fn blur(cells: &[[f32; 4]], w: usize, h: usize) -> Vec<[f32; 4]> {
    // 번지는 폭 30픽셀
    let near: Vec<f32> = (0..w).map(|d| (-(d as f32 * 8.0 / 30.0).powi(2) / 2.0).exp()).collect();
    let mut out = vec![[0.0; 4]; w * h];
    for (y, row) in cells.chunks_exact(w).enumerate() {
        for x in 0..w {
            let to = &mut out[x * h + y];
            for (i, p) in row.iter().enumerate() {
                to.iter_mut().zip(p).for_each(|(sum, v)| *sum += v * near[x.abs_diff(i)]);
            }
        }
    }
    out
}
