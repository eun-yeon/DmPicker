//! 읽은 곡이 정말 그 곡인지 다른 스레드에서 확인
//!
//! 빠른 읽기는 다음 키까지 4ms밖에 안 남아서 읽는 쪽은 재킷 조각만 넘기고 계속 감
//! 답은 구간이 끝나거나 목록을 다 읽은 뒤에 모아서 봄

use std::collections::HashMap;
use std::path::Path;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::time::{Duration, Instant};

use dmpicker_engine::proof::{Looks, Place, Shrink, PROVEN};
use dmpicker_engine::{Rgb, RgbView, SongId};

/// 답을 못 받은 채로 한 자리에 쌓아 두는 조각 수, 느린 PC에서 밀리지 않게
const PENDING: u32 = 3;
/// 기준 특징은 곡마다 200KB라 화면에 보이는 만큼만 둠
const KEPT: usize = 48;
/// 창 크기에 따라 게임이 화면 전체를 반 픽셀 왼쪽에 그리기도 함 (1366×768)
const SHIFT: f32 = -0.5;
/// 스레드가 죽거나 멈춰도 읽기를 붙잡지 않음, 한 번 넘기면 그 뒤론 안 기다림
const PATIENCE: Duration = Duration::from_millis(500);

/// 읽은 자리와 그 자리를 읽은 곡, 닮은 두 곡이 같은 번호로 읽혀도 자리마다 따로 확인됨
pub type Spot = (i64, SongId);

struct Job {
    spot: Spot,
    place: Place,
    crop: Rgb,
}

#[derive(Default)]
struct State {
    pending: u32,
    proven: bool,
}

/// 가로 자리 하나에 맞춘 기준 재킷들
#[derive(Default)]
struct Fit {
    shrink: Option<Shrink>,
    looks: HashMap<SongId, Looks>,
}

impl Fit {
    /// 화면에서 자른 재킷과 `id`의 유사도, 기준 재킷을 못 읽으면 None
    fn likeness(&mut self, place: Place, jackets: &Path, id: SongId, crop: &Rgb) -> Option<f32> {
        if self.shrink.as_ref().is_none_or(|s| s.place() != place) {
            self.shrink = Some(Shrink::new(place));
            self.looks.clear();
        }
        let shrink = self.shrink.as_ref().unwrap();
        if self.looks.len() >= KEPT && !self.looks.contains_key(&id) {
            self.looks.clear();
        }
        // 못 연 것은 기억 안 함, 다른 프로그램이 파일을 잠깐 잡았다 놓기도 해서 다음 장면에서 다시 엶
        if !self.looks.contains_key(&id) {
            let art = shrink.looks(original(jackets, id)?.view())?;
            self.looks.insert(id, art);
        }
        shrink.likeness(crop.view(), &self.looks[&id])
    }
}

pub struct Prover {
    jobs: Sender<Job>,
    answers: Receiver<(Spot, bool)>,
    spots: HashMap<Spot, State>,
    once: i64,
    lost: bool,
    /// 확인하지 못한 자리를 안 맞은 것으로 봄, 다른 곡으로 확정하느니 멈춤
    strict: bool,
}

/// 곡의 원본 재킷, `jackets`는 곡 번호로 된 폴더
pub fn original(jackets: &Path, id: SongId) -> Option<Rgb> {
    Rgb::decode(&std::fs::read(jackets.join(format!("{id}.webp"))).ok()?).ok()
}

impl Prover {
    pub fn new(jackets: &Path) -> Self {
        Self::start(jackets, false)
    }

    /// 엄격한 [`Prover::new`], 원본을 못 읽거나 답이 늦으면 통과시키지 않음 (기록 읽기와 곡 찾기 도착 확인)
    pub fn strict(jackets: &Path) -> Self {
        Self::start(jackets, true)
    }

    fn start(jackets: &Path, strict: bool) -> Self {
        let (jobs, todo) = channel::<Job>();
        let (tell, answers) = channel();
        let dir = jackets.to_path_buf();
        let started = std::thread::Builder::new().name("prover".into()).spawn(move || {
            let (mut straight, mut shifted) = (Fit::default(), Fit::default());
            for Job { spot, place, crop } in todo {
                let ok = match straight.likeness(place, &dir, spot.1, &crop) {
                    // 기준 재킷을 못 읽으면 견줄 게 없음, 곡 목록 읽기는 처음 읽은 결과를 그대로 씀
                    None => !strict,
                    // 제자리에서 맞으면 밀린 자리는 안 봐서 대부분의 창 크기에선 계산이 안 늘어남
                    Some(like) => like >= PROVEN || {
                        let place = Place { left: place.left + SHIFT, ..place };
                        shifted.likeness(place, &dir, spot.1, &crop).is_some_and(|like| like >= PROVEN)
                    },
                };
                if tell.send((spot, ok)).is_err() {
                    return;
                }
            }
        });
        if let Err(e) = started {
            diagnostic!("prover: {e}");
        }
        Self {
            jobs,
            answers,
            spots: HashMap::new(),
            once: i64::MIN,
            lost: false,
            strict,
        }
    }

    /// 화면에서 자른 재킷을 넘김, 이미 확인된 자리면 아무것도 안 함
    pub fn show(&mut self, spot: Spot, place: Place, crop: RgbView) {
        self.poll();
        let state = self.spots.entry(spot).or_default();
        if state.proven || state.pending >= PENDING {
            return;
        }
        // 답이 안 오는 동안엔 더 안 쌓음, 곡 목록 읽기는 처음 읽은 결과를 그대로 씀
        if !self.lost && self.jobs.send(Job { spot, place, crop: crop.to_rgb() }).is_ok() {
            state.pending += 1;
        } else if !self.strict {
            state.proven = true;
        }
    }

    pub fn lost(&self) -> bool {
        self.lost
    }

    /// 그 자리의 조각을 넘긴 적이 있는지
    pub fn asked(&self, spot: Spot) -> bool {
        self.spots.contains_key(&spot)
    }

    /// 넘긴 조각 중 하나라도 맞았는지, 모자라면 답을 기다림, 넘긴 적이 없으면 false
    pub fn proven(&mut self, spot: Spot) -> bool {
        let until = Instant::now() + PATIENCE;
        loop {
            self.poll();
            let Some(state) = self.spots.get(&spot) else { return false };
            if state.proven || state.pending == 0 {
                return state.proven;
            }
            if self.lost {
                return !self.strict;
            }
            match self.answers.recv_timeout(until.saturating_duration_since(Instant::now())) {
                Ok(answer) => self.take(answer),
                Err(_) => {
                    diagnostic!("prover: no answer for {}", spot.1);
                    self.lost = true;
                }
            }
        }
    }

    /// 장면 하나로 바로 확인, 다른 장면이나 자리의 답과 섞이지 않음
    pub fn vouch(&mut self, id: SongId, place: Place, crop: RgbView) -> bool {
        let spot = (self.once, id);
        self.once += 1;
        self.show(spot, place, crop);
        let ok = self.proven(spot);
        self.spots.remove(&spot);
        ok
    }

    fn poll(&mut self) {
        while let Ok(answer) = self.answers.try_recv() {
            self.take(answer);
        }
    }

    fn take(&mut self, (spot, ok): (Spot, bool)) {
        if let Some(state) = self.spots.get_mut(&spot) {
            state.pending = state.pending.saturating_sub(1);
            state.proven |= ok;
        }
    }
}
