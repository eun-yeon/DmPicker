//! 패턴 특성: 밴픽 화면과 곡 화면이 같이 쓰는 차례와 색과 세 칸 막대

use std::cmp::Reverse;

use dmpicker_search::Diff;
use windows::core::Result;
use windows::Win32::Graphics::Direct2D::Common::{D2D1_COLOR_F, D2D_RECT_F};
use windows::Win32::Graphics::Direct2D::D2D1_ANTIALIAS_MODE_ALIASED;
use windows_numerics::Matrix3x2;

use crate::gfx::{color, rect, white, with_alpha, Gfx, FAINT, SUB};

/// 게임의 별과 같은 색
const HUES: [D2D1_COLOR_F; 3] = [color(0.937, 0.725, 0.067, 1.0), color(0.914, 0.369, 0.051, 1.0), color(0.898, 0.027, 0.3176, 1.0)];
const SC_HUES: [D2D1_COLOR_F; 3] = [color(0.843, 0.020, 0.455, 1.0), color(0.749, 0.031, 0.855, 1.0), color(0.235, 0.400, 0.945, 1.0)];
/// 빈 칸, 더 어두우면 막대가 끊겨 듬성듬성해 보임
const SLOT: f32 = 0.26;

pub fn hues(diff: Diff) -> [D2D1_COLOR_F; 3] {
    if diff == Diff::SC { SC_HUES } else { HUES }
}

/// 이름과 센 정도를 센 차례로, 특성이 없는 채보면 빈 막대에 붙일 글 하나
pub fn strongest(tags: Option<&[(String, u8)]>) -> Vec<(&str, u8)> {
    let mut list: Vec<_> = tags.unwrap_or_default().iter().map(|(name, level)| (name.as_str(), *level)).collect();
    list.sort_by_key(|t| Reverse(t.1));
    if list.is_empty() {
        list.push(("특성 없음", 0));
    }
    list
}

/// 빈 막대에 붙는 글은 특성 이름 (`name`)보다 한 단계 흐리게
pub fn ink(name: D2D1_COLOR_F, level: u8) -> D2D1_COLOR_F {
    if level > 0 { name } else { with_alpha(name, FAINT.a / SUB.a) }
}

/// 게임의 RATE 꼬리표처럼 사이가 비스듬한 세 칸, 양 끝은 바깥으로 늘려 곧게 잘리게 함
pub fn draw_bar(g: &Gfx, bar: D2D_RECT_F, gap: f32, level: u8, hues: [D2D1_COLOR_F; 3], alpha: f32) -> Result<()> {
    let dc = &g.dc;
    let (w, h) = (bar.right - bar.left, bar.bottom - bar.top);
    let step = (w - 2.0 * gap) / 3.0 - h / 6.0 + gap;
    unsafe {
        dc.PushAxisAlignedClip(&bar, D2D1_ANTIALIAS_MODE_ALIASED);
        dc.SetTransform(&Matrix3x2 { M11: 1.0, M12: 0.0, M21: 0.5, M22: 1.0, M31: bar.left, M32: bar.top });
        for (k, hue) in hues.into_iter().enumerate() {
            let left = step * k as f32;
            let r = rect(if k == 0 { -h } else { left }, 0.0, if k == 2 { w + h } else { left + step - gap }, h);
            dc.FillRectangle(&r, &g.brush(if k < level as usize { with_alpha(hue, alpha) } else { white(SLOT * alpha) })?);
        }
        dc.SetTransform(&Matrix3x2::identity());
        dc.PopAxisAlignedClip();
    }
    Ok(())
}
