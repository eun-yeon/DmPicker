//! V-Archive 연결 시트: 조회 토큰 (내 기록을 봄)과 계정 파일 (기록을 올림), 성과 등록 창의 톱니로 여닫음
//! 바꾼 건 바로 적용돼서 완료 버튼이 없음

use windows::core::Result;
use windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F;
use windows::Win32::Graphics::Direct2D::D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT;
use windows::Win32::UI::Input::KeyboardAndMouse::*;

use crate::gfx::{self, BEARING, FAINT, TEXT};
use crate::live_text::{Align, LiveText, Pen};
use crate::popup::{self, lay, Paint, Popup};
use crate::sys;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Button {
    /// 복사해 둔 조회 토큰으로 연결하거나 바꿈
    Paste,
    DropToken,
    /// 계정 파일을 고르거나 바꿈
    File,
    DropFile,
}

/// 조회 토큰은 모두 이 글로 시작함
pub const TOKEN_HEAD: &str = "varc_";
/// 잘못 붙여넣었다는 설명이 보이는 시간
pub const REJECTED: std::time::Duration = std::time::Duration::from_secs(3);
pub const NO_TOKEN: &str = "복사한 조회 토큰이 없어요";
pub(crate) const UNLINK: &str = "연결 해제";
pub(crate) const PASTE: &str = "붙여넣기";
const LABELS: [&str; 2] = ["조회 토큰", "계정 파일"];
/// 줄마다 (연결 해제, 연결) 버튼
const BUTTONS: [(Button, Button); 2] = [(Button::DropToken, Button::Paste), (Button::DropFile, Button::File)];
/// 성과 등록 창의 연결 시트 높이, 위아래 여백은 양옆과 같은 16이고 묶음 사이는 필터 시트와 같은 54
pub const HEIGHT: f32 = lay::INSET + lay::LINE_H + 2.0 + lay::BUTTON_H + lay::INSET;

/// 묶음 사이가 `step`일 때 묶음 제목의 위쪽 (시트 위 기준 DIP)
fn rows(step: f32) -> [f32; 2] {
    [lay::INSET, lay::INSET + step]
}

/// 시트에 보일 글과 연결 여부, 조회 토큰과 계정 파일 차례
#[derive(Clone, Default, PartialEq, Eq, Debug)]
pub struct Look {
    pub notes: [String; 2],
    pub linked: [bool; 2],
    /// 조회 토큰을 확인하는 중
    pub busy: bool,
}

impl Look {
    pub fn new(popup: &Popup) -> Self {
        let rejected = popup.link_rejected.map(|(button, _)| button);
        let token = match rejected {
            Some(Button::Paste) => NO_TOKEN.into(),
            _ => popup.records.link_note(popup.account_no, popup.broadcast).into(),
        };
        let file = match &popup.account_path {
            _ if rejected == Some(Button::File) => "account.txt 파일이 아니에요".into(),
            None => "account.txt 등록".into(),
            Some(_) if popup.account_no.is_none() => "파일을 읽을 수 없음".into(),
            Some(path) => {
                // 사람이 바꾼 파일 이름엔 닉네임이 들어 있을 수 있음
                let name = if popup.broadcast { "account.txt".into() } else { path.file_name().unwrap_or_default().to_string_lossy() };
                match sys::local_label(popup.music_uploaded_at).filter(|_| popup.music_uploaded_at > 0) {
                    Some(when) => format!("{name} · 마지막 등록 {when}"),
                    None => name.into_owned(),
                }
            }
        };
        Self { notes: [token, file], linked: [popup.records.connected(), popup.account_path.is_some()], busy: rejected != Some(Button::Paste) && popup.records.checking() }
    }

    /// 줄 `i`의 버튼, 왼쪽부터
    fn row(&self, i: usize) -> Vec<Button> {
        let (drop, set) = BUTTONS[i];
        if self.linked[i] { vec![drop, set] } else { vec![set] }
    }

    fn label(&self, button: Button) -> &'static str {
        match button {
            Button::DropToken | Button::DropFile => UNLINK,
            Button::Paste if !self.linked[0] => PASTE,
            Button::File if !self.linked[1] => "파일 선택",
            Button::Paste | Button::File => "변경",
        }
    }

    /// 버튼과 자리, `sheet`는 다 편 시트 자리와 묶음 사이 (DIP)
    /// 하나뿐인 버튼과 연결 해제는 설정의 내 곡 목록 줄과 같은 88, 두 글자인 변경은 52
    pub fn buttons(&self, (sheet, step): (&D2D_RECT_F, f32), s: f32) -> Vec<(Button, D2D_RECT_F)> {
        let px = |v: f32| (v * s).round();
        let right = sheet.right - px(lay::INSET);
        let mut out = Vec::new();
        for (i, top) in rows(step).into_iter().enumerate() {
            let top = sheet.top + px(top + 2.0);
            let bottom = top + px(lay::BUTTON_H);
            let mut right = right;
            for button in self.row(i).into_iter().rev() {
                let change = self.linked[i] && button == BUTTONS[i].1;
                let left = right - if change { px(52.0) } else { px(lay::BUTTON_W) };
                out.push((button, D2D_RECT_F { left, top, right, bottom }));
                right = left - px(8.0);
            }
        }
        out
    }

    pub fn hit(&self, sheet: (&D2D_RECT_F, f32), s: f32, (x, y): (f32, f32)) -> Option<Button> {
        self.buttons(sheet, s).into_iter().find(|(_, r)| x >= r.left && x < r.right && y >= r.top && y < r.bottom).map(|b| b.0)
    }

    /// 시트가 열린 동안의 키, 시트가 쓰는 키면 Some(누른 버튼)
    /// 포커스는 화살표를 쓴 뒤에만 있고 필터 시트처럼 위아래는 줄, 좌우는 줄 안에서 옮김
    pub fn key(&self, focus: &mut Option<Button>, vk: VIRTUAL_KEY, (ctrl, repeat): (bool, bool)) -> Option<Option<Button>> {
        let at = (0..2).find_map(|i| Some((i, self.row(i).iter().position(|b| Some(*b) == *focus)?)));
        let pressed = match vk {
            VK_UP | VK_DOWN | VK_LEFT | VK_RIGHT => {
                let (i, k) = at.unwrap_or((0, usize::MAX));
                let next = match vk {
                    _ if at.is_none() => 0,
                    VK_UP => 0,
                    VK_DOWN => 1,
                    _ => i,
                };
                let row = self.row(next);
                let k = match vk {
                    VK_LEFT if at.is_some() => k.saturating_sub(1),
                    VK_RIGHT if at.is_some() => k + 1,
                    // 줄을 옮기면 오른쪽 끝 버튼, 연결 해제에서 시작하지 않음
                    _ if next != i || at.is_none() => row.len() - 1,
                    _ => k,
                };
                *focus = Some(row[k.min(row.len() - 1)]);
                return Some(None);
            }
            // 바에 넘기면 토큰이 글자로 보임
            VIRTUAL_KEY(0x56) if ctrl => Some(Button::Paste),
            VK_RETURN | VK_SPACE => at.and(*focus),
            _ => return None,
        };
        Some(pressed.filter(|_| !repeat))
    }

    /// `live`는 설명 글줄과 그리는 창의 프레임 번호, 확인하는 동안 빛 띠가 지나감
    pub fn draw(&self, p: &Paint, (sheet, step): (&D2D_RECT_F, f32), (live, frame): (&mut [LiveText; 2], u64), lit: impl Fn(Button) -> bool) -> Result<()> {
        let g = p.g;
        let buttons = self.buttons((sheet, step), p.s);
        let x = sheet.left + p.px(lay::INSET) - BEARING;
        for (i, (top, note)) in rows(step).into_iter().zip(live).enumerate() {
            let first = self.row(i)[0];
            let right = buttons.iter().find(|b| b.0 == first).map_or(sheet.right, |b| b.1.left) - p.px(12.0);
            let width = (right - x).max(0.0);
            let l = g.layout(LABELS[i], &p.f.item_bold, width, p.px(20.0))?;
            note.show(&self.notes[i], self.busy && i == 0, 0, frame);
            let pen = Pen { g, font: &p.f.sub, scale: p.s, tones: &[FAINT], width, align: Align::Left };
            unsafe {
                g.dc.DrawTextLayout(gfx::pt(x, sheet.top + p.px(top)), &l, &g.brush(TEXT)?, D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT);
                note.draw(&pen, gfx::pt(x, sheet.top + p.px(top + 20.0)))?;
            }
        }
        for (button, r) in buttons {
            popup::draw_button(g, &p.f.item, r, self.label(button), lit(button), p.s)?;
        }
        Ok(())
    }
}

/// 복사한 글에서 조회 토큰, 앞뒤 공백은 빼고 다른 글이 섞였으면 None
pub fn token(text: &str) -> Option<&str> {
    let text = text.trim();
    let rest = text.strip_prefix(TOKEN_HEAD)?;
    (!rest.is_empty() && rest.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')).then_some(text)
}
