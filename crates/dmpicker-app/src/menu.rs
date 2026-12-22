//! 트레이 아이콘을 누르면 뜨는 메뉴

use windows::core::{w, Result};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND};
use windows::Win32::UI::Input::KeyboardAndMouse::{VIRTUAL_KEY, VK_DOWN, VK_ESCAPE, VK_RETURN, VK_SPACE, VK_UP};
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::gfx::{self, rect, rounded, white, Gfx, DISABLED, FAINT, FILL_HOVER, TEXT, TINT};
use crate::hotkey::Hotkey;
use crate::icons::Icon;
use crate::popup::{lay, Fonts, Paint, Toggle, WM_MOUSELEAVE};
use crate::{auto_record, client, sys, tray, App, APP_NAME};

const W: f32 = 224.0;
const ROW_H: f32 = 28.0;
/// 줄 강조 둘레와 묶음 위아래 여백
const EDGE: f32 = 6.0;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Pick {
    Open,
    AutoRecord,
    Autostart,
    ResetHotkey,
    Quit,
}

struct Item {
    text: String,
    /// 고를 수 없는 안내 줄이면 None
    pick: Option<Pick>,
    /// 켜고 끄는 줄, V-Archive를 연결하지 않아 못 켜면 고를 수 없는 채로 보임
    on: Option<bool>,
}

struct Res {
    gfx: Gfx,
    fonts: Fonts,
}

pub(crate) struct Window {
    pub hwnd: HWND,
    groups: Vec<Vec<Item>>,
    res: Option<Res>,
    scale: f32,
    /// 마우스나 화살표가 있는 줄
    at: Option<usize>,
}

impl Window {
    pub fn new(wndproc: WNDPROC) -> Result<Self> {
        let hwnd = sys::create_popup(w!("DmPickerMenu"), CS_DROPSHADOW, APP_NAME, WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOREDIRECTIONBITMAP, wndproc)?;
        // 윈도우 10은 못 둥글려서 네모난 채로 뜸
        let corner = DWMWCP_ROUND;
        let _ = unsafe { DwmSetWindowAttribute(hwnd, DWMWA_WINDOW_CORNER_PREFERENCE, (&raw const corner).cast(), size_of_val(&corner) as u32) };
        Ok(Self { hwnd, groups: Vec::new(), res: None, scale: 1.0, at: None })
    }

    fn px(&self, v: f32) -> f32 {
        (v * self.scale).round()
    }

    fn items(&self) -> impl Iterator<Item = &Item> {
        self.groups.iter().flatten()
    }

    fn picks(&self, i: usize) -> Option<Pick> {
        self.items().nth(i)?.pick
    }

    /// 줄마다 위쪽 y
    fn tops(&self) -> Vec<f32> {
        let mut y = -self.line();
        let mut tops = Vec::new();
        for group in &self.groups {
            y += self.line() + self.px(EDGE);
            for _ in group {
                tops.push(y);
                y += self.px(ROW_H);
            }
            y += self.px(EDGE);
        }
        tops
    }

    /// 묶음 사이 구분선 두께
    fn line(&self) -> f32 {
        self.scale.round().max(1.0)
    }

    fn size(&self) -> (f32, f32) {
        let groups = self.groups.len() as f32 * (self.px(EDGE) * 2.0 + self.line()) - self.line();
        (self.px(W), groups + self.items().count() as f32 * self.px(ROW_H))
    }

    fn row_at(&self, lp: LPARAM) -> Option<usize> {
        let (x, y) = (lp.0 as i16 as f32, (lp.0 >> 16) as i16 as f32);
        let row = self.tops().iter().position(|&top| y >= top && y < top + self.px(ROW_H))?;
        (x >= 0.0 && x < self.px(W) && self.picks(row).is_some()).then_some(row)
    }

    /// 누른 자리 (화면 좌표)에 띄움, 작업 표시줄이 보통 아래라 위로 펼침
    fn show(&mut self, x: i32, y: i32, groups: Vec<Vec<Item>>) {
        let monitor = sys::monitor_for_rect(&RECT { left: x, top: y, right: x + 1, bottom: y + 1 });
        let area = sys::monitor_work_area(monitor);
        let scale = sys::monitor_scale(monitor);
        if self.scale != scale {
            self.scale = scale;
            self.res = None;
        }
        self.groups = groups;
        self.at = None;
        let (w, h) = self.size();
        let (w, h) = (w as i32, h as i32);
        // 줄 수가 달라졌을 때만 크기를 바꿈, 장치를 매번 새로 만들면 드라이버가 핸들을 조금씩 남김
        if self.res.as_mut().is_some_and(|r| r.gfx.size != (w as f32, h as f32) && r.gfx.resize(w as u32, h as u32).is_err()) {
            self.res = None;
        }
        let left = if x + w <= area.right { x } else { x - w };
        let top = if y - h >= area.top { y - h } else { y };
        let (left, top) = (left.clamp(area.left, (area.right - w).max(area.left)), top.clamp(area.top, (area.bottom - h).max(area.top)));
        unsafe {
            let _ = SetWindowPos(self.hwnd, Some(HWND_TOPMOST), left, top, w, h, SWP_NOACTIVATE);
            self.paint();
            if self.res.is_none() {
                return; // 못 그림, 빈 창이 포커스를 가져가지 않게
            }
            let _ = ShowWindow(self.hwnd, SW_SHOW);
            // 앞으로 가져와야 메뉴 밖을 눌렀을 때 닫힘
            let _ = SetForegroundWindow(self.hwnd);
        }
    }

    fn hide(&mut self) {
        let _ = unsafe { ShowWindow(self.hwnd, SW_HIDE) };
    }

    fn select(&mut self, at: Option<usize>) {
        if self.at != at {
            self.at = at;
            self.paint();
        }
    }

    /// 화살표로 다음 고를 수 있는 줄, 끝에서 처음으로 돌아감
    fn step(&mut self, forward: bool) {
        let rows: Vec<usize> = (0..self.items().count()).filter(|&i| self.picks(i).is_some()).collect();
        let now = self.at.and_then(|at| rows.iter().position(|&i| i == at));
        let next = match (now, forward) {
            (None, true) => 0,
            (None, false) => rows.len() - 1,
            (Some(i), true) => (i + 1) % rows.len(),
            (Some(i), false) => (i + rows.len() - 1) % rows.len(),
        };
        self.select(rows.get(next).copied());
    }

    fn paint(&mut self) {
        if let Err(e) = self.draw() {
            eprintln!("menu: {e:?}");
            self.res = None;
        }
    }

    fn draw(&mut self) -> Result<()> {
        if self.res.is_none() {
            let (w, h) = self.size();
            let gfx = Gfx::new(self.hwnd, w as u32, h as u32, gfx::TOAST_MAX_FPS, None)?;
            let fonts = Fonts::new(&gfx, self.scale)?;
            self.res = Some(Res { gfx, fonts });
        }
        let Some(Res { gfx: g, fonts: f }) = &self.res else { return Ok(()) };
        let p = Paint { g, f, s: self.scale };
        let (tops, row_h, line) = (self.tops(), p.px(ROW_H), self.line());
        let d = gfx::Drawing::begin(&g.dc, &windows_numerics::Matrix3x2::identity());
        let (left, right) = (p.px(lay::INSET), g.size.0 - p.px(lay::INSET));
        unsafe {
            g.dc.Clear(Some(&TINT));
            let mut first = 0;
            for group in &self.groups[..self.groups.len() - 1] {
                first += group.len();
                let y = tops[first] - p.px(EDGE) - line;
                g.dc.FillRectangle(&rect(left, y, right, y + line), &g.brush(white(FILL_HOVER))?);
            }
            for (i, (item, &top)) in self.items().zip(&tops).enumerate() {
                if self.at == Some(i) {
                    let r = rect(p.px(EDGE), top, g.size.0 - p.px(EDGE), top + row_h);
                    g.dc.FillRoundedRectangle(&rounded(r, p.px(6.0)), &g.brush(white(FILL_HOVER))?);
                }
                let (font, color) = match (item.pick, item.on) {
                    (Some(_), _) => (&f.item, TEXT),
                    (None, None) => (&f.sub, FAINT),
                    (None, Some(_)) => (&f.item, DISABLED),
                };
                p.text_line(&item.text, font, (top, row_h), &g.brush(color)?, (left, right))?;
                if item.on == Some(true) {
                    let size = p.px(16.0);
                    g.fill_icon(Icon::Check, right - size / 2.0, top + row_h / 2.0, size, &g.brush(TEXT)?)?;
                }
            }
        }
        d.end()?;
        g.present()
    }
}

pub(crate) fn open(a: &mut App, x: i32, y: i32) {
    let item = |text: &str, pick| Item { text: text.to_owned(), pick: Some(pick), on: None };
    let note = |text: String| Item { text, pick: None, on: None };
    let auto = auto_record::switch(a);
    let mut info = vec![note(auto_record::summary(a))];
    if auto.is_some() {
        info.insert(0, note(a.popup.records.nickname.clone()));
    }
    let mut settings = vec![
        Item { text: Toggle::AutoRecord.text().0.into(), pick: auto.map(|_| Pick::AutoRecord), on: Some(auto == Some(true)) },
        Item { on: Some(tray::autostart_on()), ..item(tray::AUTOSTART, Pick::Autostart) },
    ];
    // 다른 프로그램이 단축키를 가져가면 빠져나올 길
    if a.popup.hotkey != Hotkey::DEFAULT {
        settings.push(item(&format!("단축키를 {}로 되돌리기", Hotkey::DEFAULT.label()), Pick::ResetHotkey));
    }
    a.menu.show(x, y, vec![vec![item("클라이언트 열기", Pick::Open)], info, settings, vec![item("종료", Pick::Quit)]]);
}

pub(crate) fn message(a: &mut App, msg: u32, wp: WPARAM, lp: LPARAM) -> Option<LRESULT> {
    let w = &mut a.menu;
    let mut chosen = None;
    match msg {
        WM_ACTIVATE if (wp.0 & 0xFFFF) as u32 == WA_INACTIVE => w.hide(),
        WM_CLOSE => w.hide(),
        WM_MOUSEMOVE => {
            let at = w.row_at(lp);
            w.select(at);
            sys::track_leave(w.hwnd);
        }
        WM_MOUSELEAVE => w.select(None),
        WM_LBUTTONUP | WM_RBUTTONUP => chosen = w.row_at(lp),
        WM_KEYDOWN => match VIRTUAL_KEY(wp.0 as u16) {
            VK_ESCAPE => w.hide(),
            VK_UP => w.step(false),
            VK_DOWN => w.step(true),
            VK_RETURN | VK_SPACE => chosen = w.at,
            _ => return None,
        },
        _ => return None,
    }
    if let Some(pick) = chosen.and_then(|i| w.picks(i)) {
        w.hide();
        match pick {
            Pick::Open => client::open(a),
            Pick::AutoRecord => {
                crate::flip(a, Toggle::AutoRecord);
                client::sync(a);
            }
            Pick::Autostart => tray::set_autostart(!tray::autostart_on()),
            Pick::ResetHotkey => crate::reset_hotkey(a),
            Pick::Quit => crate::quit(a),
        }
    }
    Some(LRESULT(0))
}
