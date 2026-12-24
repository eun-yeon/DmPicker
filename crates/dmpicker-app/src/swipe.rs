//! 오른쪽 버튼으로 줄을 쓸어 여러 줄을 한쪽으로 맞추기, 성과 등록 창과 최근 등록이 같이 씀

use std::collections::BTreeMap;

/// 누른 줄이 바뀐 쪽 (`on`)을 지나간 줄에 그대로 씀, 줄마다 뒤집으면 섞여 있던 줄이 엇갈림
/// 되돌아와서 벗어난 줄은 누르기 전 값으로
pub struct Swipe<K, V> {
    from: K,
    to: Option<K>,
    on: bool,
    before: BTreeMap<K, V>,
    /// 누른 높이, 포인터가 여기서 벗어나면 None
    pub down: Option<f32>,
}

impl<K: Copy + Ord, V: Clone> Swipe<K, V> {
    pub fn new(from: K, on: bool) -> Self {
        Self { from, to: None, on, before: BTreeMap::new(), down: None }
    }

    /// 포인터가 누른 자리를 벗어났는지, 줄이 아직 미끄러질 때 누르면 손만 떨려도 옆줄에 닿음
    pub fn moved(&mut self, y: f32, slop: f32) -> bool {
        self.down = self.down.filter(|down| (y - down).abs() <= slop);
        self.down.is_none()
    }

    /// 누른 줄부터 `to`까지 `set`으로 맞춤, `rows`는 보이는 차례대로, 끝이 그대로면 false
    pub fn reach<'a>(&mut self, to: K, rows: impl Iterator<Item = (K, &'a mut V)>, set: impl Fn(&mut V, bool)) -> bool
    where
        V: 'a,
    {
        if self.to == Some(to) {
            return false;
        }
        let rows: Vec<_> = rows.collect();
        let at = |key| rows.iter().position(|r| r.0 == key);
        let (Some(a), Some(b)) = (at(self.from), at(to)) else { return false };
        for (i, (key, value)) in rows.into_iter().enumerate() {
            if (a.min(b)..=a.max(b)).contains(&i) {
                self.before.entry(key).or_insert_with(|| value.clone());
                set(value, self.on);
            } else if let Some(old) = self.before.remove(&key) {
                *value = old;
            }
        }
        self.to = Some(to);
        true
    }
}
