//! 고른 곡이 정말 그 곡인지 기준 재킷 하나와 다시 대조
//!
//! 곡 데이터에 없는 곡은 가장 닮은 곡으로 읽힘, 2위와는 차이가 커서 [`crate::read::SURE_MARGIN`]으로 못 거름
//! 게임은 재킷을 줄일 때 사이 픽셀을 건너뜀, 부드럽게 줄인 기준과 견주면 720p에선 같은 곡도 0.6대까지 떨어짐
//! 기준 재킷도 게임처럼 줄여서 견주면 같은 곡은 0.82 이상, 닮은 다른 곡은 0.79 이하

use std::sync::LazyLock;

use crate::features::{dot, BAND_CELLS, CORNER_CELLS, FEAT_SIZE, INSET};
use crate::img::{apply_horizontal, apply_plane, apply_rgb, apply_vertical, Op1d, RgbView};
use crate::Rect;

/// 같은 곡으로 치는 최저 유사도
pub const PROVEN: f32 = 0.80;

/// 커서만큼 빼고 견줄 때 같은 곡으로 치는 최저 유사도
/// 볼 데가 줄어서 그림이 거의 같은 두 곡은 덮인 자리에 따라 0.95 가까이 올라감
pub const COVERED: f32 = 0.96;

const N: usize = 32;
/// 캐릭터 커서의 폭과 높이, 줄인 뒤의 칸 단위
const CURSOR: (usize, usize) = (16, 20);
/// 게임 원본 재킷의 한 변으로 본 크기, 실제 화면과 가장 잘 맞은 값
const SOURCE: usize = 120;
const ART: usize = 128;
/// 재킷 한 변 70px 기준 블러
const BLUR: f32 = 1.0;
/// 화면에 깔린 음영을 빼는 넓은 블러, 줄인 뒤의 칸 단위
const WIDE: f32 = 10.0 * N as f32 / 70.0;
/// 가로 자리는 배치로 정해져서 조금만, 세로는 줄마다 달라서 위아래 반 픽셀까지 봄
/// 세로를 1px까지 넓히면 720p에서 닮은 곡이 0.86까지 올라감
const XS: [f32; 2] = [-0.125, 0.125];
const YS: usize = 8;

/// 즐겨찾기와 CP+ 표시가 붙는 칸은 뺌
static KEPT: LazyLock<Vec<usize>> = LazyLock::new(|| {
    let cell = FEAT_SIZE as f32 / N as f32;
    (0..N * N)
        .filter(|i| {
            let (x, y) = ((i % N) as f32 * cell, (i / N) as f32 * cell);
            x + y >= CORNER_CELLS as f32 && !(x < BAND_CELLS.0 as f32 && y >= BAND_CELLS.1 as f32)
        })
        .collect()
});

/// 화면에서 잘라 낸 재킷이 놓인 자리
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Place {
    /// 잘라 낸 그림의 한 변
    pub width: usize,
    /// 반올림 전 재킷 한 변
    pub size: f32,
    /// 잘라 낸 그림의 왼쪽 끝에서 잰 재킷 왼쪽 끝
    pub left: f32,
}

/// 한 곡의 기준 재킷을 자리마다 줄여 둔 특징
pub struct Looks(Vec<Vec<f32>>);

/// 자리 하나에 맞춘 축소 계수
pub struct Shrink {
    place: Place,
    crop: Op1d,
    xs: Vec<Op1d>,
    ys: Vec<Op1d>,
    wide: Op1d,
}

fn inset(width: usize) -> usize {
    (width as f32 * INSET) as usize
}

impl Shrink {
    pub fn new(place: Place) -> Self {
        let inner = place.width - 2 * inset(place.width);
        let crop = Op1d::blur_resize(inner, N, BLUR * inner as f32 / 70.0);
        let source = Op1d::blur_resize(ART, SOURCE, 0.0);
        let drawn = |left: f32| {
            let taps: Vec<_> = (0..inner).map(|i| tap(&source, &place, left, i + inset(place.width))).collect();
            join(&crop, &taps)
        };
        let xs = XS.iter().map(|dx| drawn(place.left + dx)).collect();
        let ys = (0..YS).map(|k| drawn(k as f32 / YS as f32 - 0.5)).collect();
        Self { place, crop, xs, ys, wide: Op1d::blur_resize(N, N, WIDE) }
    }

    pub fn place(&self) -> Place {
        self.place
    }

    /// 128px 기준 재킷의 특징, 축소와 블러를 한 번에 해서 화면 크기와 시간이 거의 무관함
    pub fn looks(&self, art: RgbView) -> Option<Looks> {
        let mut all = Vec::with_capacity(self.xs.len() * self.ys.len());
        for drawn in self.drawn(art)?.chunks_exact(YS) {
            // 반 픽셀 안쪽에선 넓은 블러가 거의 그대로라 가운데 자리 것을 같이 씀
            let wide = self.wide(&drawn[YS / 2]);
            all.extend(drawn.iter().map(|px| feature(px, &wide)));
        }
        Some(Looks(all))
    }

    /// 기준 재킷을 자리마다 줄인 그림, 가로 자리 하나에 세로 자리 `YS`개씩
    fn drawn(&self, art: RgbView) -> Option<Vec<Vec<f32>>> {
        if art.width != ART || art.height != ART {
            return None;
        }
        let across = self.xs.iter().map(|x| apply_horizontal(art, x));
        Some(across.flat_map(|a| self.ys.iter().map(move |y| apply_vertical(&a, N * 3, y))).collect())
    }

    /// 화면 재킷을 줄인 그림, 자리가 다르게 잘렸으면 None
    fn seen(&self, crop: RgbView) -> Option<Vec<f32>> {
        if crop.width != self.place.width || crop.height != self.place.width {
            return None;
        }
        let m = inset(crop.width) as i32;
        let side = crop.width as i32 - 2 * m;
        Some(apply_rgb(crop.sub(Rect::new(m, m, side, side)), &self.crop, &self.crop))
    }

    /// 화면 재킷과 기준 재킷의 유사도, 자리가 다르게 잘린 그림이면 None
    pub fn likeness(&self, crop: RgbView, looks: &Looks) -> Option<f32> {
        let px = self.seen(crop)?;
        let seen = feature(&px, &self.wide(&px));
        looks.0.iter().map(|look| dot(&seen, look)).max_by(f32::total_cmp)
    }

    /// 커서가 재킷을 덮었을 때의 유사도, 기준과 가장 다른 커서만 한 자리를 빼고 견줌
    /// `art`는 [`Shrink::looks`]와 같은 기준 재킷
    pub fn covered_likeness(&self, crop: RgbView, art: RgbView) -> Option<f32> {
        let (seen, drawn) = (self.seen(crop)?, self.drawn(art)?);
        let mut open = vec![1.0; N * N];
        // 처음엔 커서 색까지 섞여 평균이 틀어져 있어서, 한 번 빼고 난 뒤에 자리를 다시 찾음
        for _ in 0..2 {
            let (_, ours, theirs) = self.closest(&seen, &drawn, &open)?;
            let hole = farthest(&ours, &theirs);
            open = (0..N * N).map(|i| f32::from(!inside(hole, i))).collect();
        }
        Some(self.closest(&seen, &drawn, &open)?.0)
    }

    /// 열린 칸만 봤을 때 가장 닮은 자리의 유사도와 두 특징
    fn closest(&self, seen: &[f32], drawn: &[Vec<f32>], open: &[f32]) -> Option<(f32, Vec<f32>, Vec<f32>)> {
        let weight = apply_plane(open, N, N, &self.wide, &self.wide);
        let ours = self.open_feature(seen, open, &weight);
        let looks = drawn.iter().map(|px| self.open_feature(px, open, &weight));
        let (like, theirs) = looks.map(|look| (open_dot(&ours, &look, open), look)).max_by(|a, b| a.0.total_cmp(&b.0))?;
        Some((like, ours, theirs))
    }

    /// 열린 칸만으로 평균을 낸 [`feature`], 뺄 자리를 다시 찾을 땐 가린 칸도 견줘서 같은 잣대로 채워 둠
    fn open_feature(&self, px: &[f32], open: &[f32], weight: &[f32]) -> Vec<f32> {
        let mut all = vec![0.0; N * N * 4];
        for c in 0..3 {
            let plane: Vec<f32> = open.iter().enumerate().map(|(i, on)| px[i * 3 + c] * on).collect();
            for (i, wide) in apply_plane(&plane, N, N, &self.wide, &self.wide).into_iter().enumerate() {
                all[c * N * N + i] = px[i * 3 + c] - wide / weight[i].max(1e-3);
            }
        }
        for i in 0..N * N {
            all[3 * N * N + i] = 0.299 * all[i] + 0.587 * all[N * N + i] + 0.114 * all[2 * N * N + i];
        }
        let cells: Vec<usize> = KEPT.iter().copied().filter(|&i| open[i] > 0.0).collect();
        let n = cells.len() as f32;
        for plane in all.chunks_exact_mut(N * N) {
            let mean = cells.iter().map(|&i| plane[i]).sum::<f32>() / n;
            plane.iter_mut().for_each(|v| *v -= mean);
            let deviation = (cells.iter().map(|&i| plane[i] * plane[i]).sum::<f32>() / n).sqrt() + 4.0;
            plane.iter_mut().for_each(|v| *v /= deviation);
        }
        let (color, luma) = all.split_at_mut(3 * N * N);
        for part in [color, luma] {
            let length = (2.0 * part.chunks_exact(N * N).map(|p| cells.iter().map(|&i| p[i] * p[i]).sum::<f32>()).sum::<f32>()).sqrt() + 1e-6;
            part.iter_mut().for_each(|v| *v /= length);
        }
        all
    }

    fn wide(&self, px: &[f32]) -> Vec<f32> {
        let mut out = vec![0.0; px.len()];
        for c in 0..3 {
            let plane: Vec<f32> = px.iter().skip(c).step_by(3).copied().collect();
            let blurred = apply_plane(&plane, N, N, &self.wide, &self.wide);
            out.iter_mut().skip(c).step_by(3).zip(blurred).for_each(|(o, v)| *o = v);
        }
        out
    }
}

fn inside((x, y): (usize, usize), i: usize) -> bool {
    (x..x + CURSOR.0).contains(&(i % N)) && (y..y + CURSOR.1).contains(&(i / N))
}

fn open_dot(a: &[f32], b: &[f32], open: &[f32]) -> f32 {
    KEPT.iter().filter(|&&i| open[i] > 0.0).map(|&i| (0..4).map(|c| a[c * N * N + i] * b[c * N * N + i]).sum::<f32>()).sum()
}

/// 두 그림이 가장 다른, 커서만 한 자리의 왼쪽 위 칸
fn farthest(a: &[f32], b: &[f32]) -> (usize, usize) {
    let mut far = [0.0f32; N * N];
    for &i in KEPT.iter() {
        far[i] = (0..4).map(|c| (a[c * N * N + i] - b[c * N * N + i]).powi(2)).sum();
    }
    let sum = |at| (0..N * N).filter(|&i| inside(at, i)).map(|i| far[i]).sum::<f32>();
    let spots = (0..=N - CURSOR.1).flat_map(|y| (0..=N - CURSOR.0).map(move |x| (x, y)));
    spots.map(|at| (sum(at), at)).max_by(|a, b| a.0.total_cmp(&b.0)).unwrap().1
}

/// 화면 픽셀 `i`에 찍히는 기준 재킷 픽셀들의 비중
fn tap(source: &Op1d, place: &Place, left: f32, i: usize) -> Vec<f32> {
    let at = (i as f32 + 0.5 - left) * SOURCE as f32 / place.size - 0.5;
    let low = at.floor();
    let mut row = vec![0.0; ART];
    for (k, part) in [(low, 1.0 - (at - low)), (low + 1.0, at - low)] {
        let (start, weights) = &source.rows[k.clamp(0.0, SOURCE as f32 - 1.0) as usize];
        for (j, w) in weights.iter().enumerate() {
            row[start + j] += part * w;
        }
    }
    row
}

/// 화면에 찍은 뒤 특징 크기로 줄이는 두 계산을 하나로
fn join(op: &Op1d, taps: &[Vec<f32>]) -> Op1d {
    let rows = op
        .rows
        .iter()
        .map(|(start, weights)| {
            let mut row = vec![0.0f32; ART];
            for (w, tap) in weights.iter().zip(&taps[*start..]) {
                row.iter_mut().zip(tap).for_each(|(r, t)| *r += w * t);
            }
            let first = row.iter().position(|v| *v != 0.0).unwrap_or(0);
            let last = row.iter().rposition(|v| *v != 0.0).unwrap_or(0);
            (first, row[first..=last].to_vec())
        })
        .collect();
    Op1d { in_len: ART, rows }
}

/// 색 세 채널과 밝기를 반씩, 저장된 재킷은 가는 선의 색이 번져 있어서 색만으로는 같은 곡도 떨어짐
fn feature(px: &[f32], wide: &[f32]) -> Vec<f32> {
    let n = KEPT.len();
    let mut all = vec![0.0; n * 4];
    for (k, &i) in KEPT.iter().enumerate() {
        let [r, g, b] = [0, 1, 2].map(|c| px[i * 3 + c] - wide[i * 3 + c]);
        (all[k], all[n + k], all[2 * n + k]) = (r, g, b);
        all[3 * n + k] = 0.299 * r + 0.587 * g + 0.114 * b;
    }
    all.chunks_exact_mut(n).for_each(standardize);
    let (color, luma) = all.split_at_mut(3 * n);
    for part in [color, luma] {
        let length = (2.0 * dot(part, part)).sqrt() + 1e-6;
        part.iter_mut().for_each(|v| *v /= length);
    }
    all
}

fn standardize(plane: &mut [f32]) {
    let n = plane.len() as f32;
    let mean = plane.iter().sum::<f32>() / n;
    plane.iter_mut().for_each(|v| *v -= mean);
    let deviation = (dot(plane, plane) / n).sqrt() + 4.0;
    plane.iter_mut().for_each(|v| *v /= deviation);
}
