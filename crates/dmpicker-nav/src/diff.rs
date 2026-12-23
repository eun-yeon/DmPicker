//! 난이도 이동 키

use crate::keys::Key;

/// 난이도 커서를 `current`에서 `target` 칸으로 옮기는 키 (0=NM, 1=HD, 2=MX, 3=SC)
/// Left/Right는 순환하고 없는 칸은 건너뜀, 짧은 쪽으로 감 (같으면 Right)
/// 둘 중 하나라도 없는 칸이거나 범위 밖이면 `None`
pub fn diff_keys_from(available: [bool; 4], current: usize, target: usize) -> Option<Vec<Key>> {
    if current >= 4 || target >= 4 || !available[current] || !available[target] {
        return None;
    }
    let slots: Vec<usize> = (0..4).filter(|&i| available[i]).collect();
    let m = slots.len();
    let ci = slots.iter().position(|&s| s == current)?;
    let ti = slots.iter().position(|&s| s == target)?;
    let right = (ti + m - ci) % m;
    let left = (m - right) % m;
    Some(if right <= left { vec![Key::Right; right] } else { vec![Key::Left; left] })
}
