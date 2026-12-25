//! 트레이 아이콘이나 클라이언트 창의 계정 칸을 누르면 뜨는 메뉴

use std::time::{Duration, Instant};

use windows::core::{w, Result};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::D2D1_COLOR_F;
use windows::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND};
use windows::Win32::UI::Accessibility::NotifyWinEvent;
use windows::Win32::UI::Input::KeyboardAndMouse::{VIRTUAL_KEY, VK_DOWN, VK_ESCAPE, VK_RETURN, VK_SPACE, VK_UP};
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::gfx::{self, rect, rounded, white, Gfx, DISABLED, FAINT, FILL_HOVER, FILL_OVER, SUB, TEXT};
use crate::hotkey::Hotkey;
use crate::icons::Icon;
use crate::popup::{lay, Fonts, Paint, Toggle, WM_MOUSELEAVE};
use crate::varchive::Private;
use crate::{auto_record, client, sys, tray, After, App, APP_NAME};

const ROW_H: f32 = 28.0;

#[derive(Clone, Copy)]
struct Style {
    w: f32,
    /// 줄 강조 둘레와 묶음 위아래 여백
    edge: f32,
    /// 줄과 줄 사이
    gap: f32,
    /// 글과 아이콘의 양옆 여백
    inset: f32,
    base: D2D1_COLOR_F,
    /// 바탕을 흰색으로 밝히는 정도
    fill: f32,
}

const TRAY: Style = Style { w: 224.0, edge: 6.0, gap: 0.0, inset: lay::INSET, base: gfx::CLIENT_TINT, fill: 0.0 };
/// 폭은 계정 칸과 같고 글과 아이콘도 그 칸과 세로로 맞음, 줄 높이와 사이는 창 메뉴와 같음
const SITES: Style = Style { w: 0.0, edge: 4.0, gap: 4.0, inset: client::ACCOUNT_INSET, base: gfx::CLIENT_TINT, fill: FILL_OVER };

#[derive(Clone, Copy, PartialEq, Eq)]
enum Pick {
    Open,
    AutoRecord,
    Autostart,
    ResetHotkey,
    Quit,
    Site(client::Site),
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
    style: Style,
    /// 마우스나 화살표가 있는 줄
    at: Option<usize>,
    /// 다른 데를 눌러 닫힌 때
    left: Option<Instant>,
}

impl Window {
    pub fn new(wndproc: WNDPROC) -> Result<Self> {
        let hwnd = sys::create_popup(w!("DmPickerMenu"), CS_DROPSHADOW, APP_NAME, WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOREDIRECTIONBITMAP, wndproc)?;
        // 윈도우 10은 못 둥글려서 네모난 채로 뜸
        let corner = DWMWCP_ROUND;
        let _ = unsafe { DwmSetWindowAttribute(hwnd, DWMWA_WINDOW_CORNER_PREFERENCE, (&raw const corner).cast(), size_of_val(&corner) as u32) };
        Ok(Self { hwnd, groups: Vec::new(), res: None, scale: 1.0, style: TRAY, at: None, left: None })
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
            y += self.line() + self.px(self.style.edge);
            for _ in group {
                tops.push(y);
                y += self.px(ROW_H) + self.px(self.style.gap);
            }
            y -= self.px(self.style.gap);
            y += self.px(self.style.edge);
        }
        tops
    }

    /// 묶음 사이 구분선 두께
    fn line(&self) -> f32 {
        self.scale.round().max(1.0)
    }

    fn size(&self) -> (f32, f32) {
        let groups = self.groups.len() as f32 * (self.px(self.style.edge) * 2.0 + self.line()) - self.line();
        let (rows, gaps) = (self.items().count(), self.items().count() - self.groups.len());
        (self.px(self.style.w), groups + rows as f32 * self.px(ROW_H) + gaps as f32 * self.px(self.style.gap))
    }

    fn row_at(&self, lp: LPARAM) -> Option<usize> {
        let (x, y) = sys::mouse_at(lp);
        // 줄 사이는 반씩 나눔, 지나갈 때 강조가 꺼졌다 켜지지 않게
        let half = self.px(self.style.gap) / 2.0;
        let row = self.tops().iter().position(|&top| y >= top - half && y < top + self.px(ROW_H) + half)?;
        (x >= 0.0 && x < self.px(self.style.w) && self.picks(row).is_some()).then_some(row)
    }

    /// 누른 자리 (화면 좌표)에 띄움, 작업 표시줄이 보통 아래라 위로 펼침
    fn show(&mut self, x: i32, y: i32, (style, scale): (Style, Option<f32>), groups: Vec<Vec<Item>>) {
        let monitor = sys::monitor_for_rect(&RECT { left: x, top: y, right: x + 1, bottom: y + 1 });
        let area = sys::monitor_work_area(monitor);
        let scale = scale.unwrap_or_else(|| sys::monitor_scale(monitor));
        if self.scale != scale {
            self.scale = scale;
            self.res = None;
        }
        self.style = style;
        self.groups = groups;
        self.at = None;
        let (w, h) = self.size();
        let (w, h) = (w as i32, h as i32);
        // 줄 수가 달라졌을 때만 크기를 바꿈, 장치를 매번 새로 만들면 드라이버가 핸들을 조금씩 남김
        if self.res.as_mut().is_some_and(|r| !r.gfx.fit(w as u32, h as u32)) {
            self.res = None;
        }
        let left = if x + w <= area.right { x } else { x - w };
        let top = if y - h >= area.top { y - h } else { y };
        let (left, top) = sys::keep_inside(area, (left, top), (w, h));
        unsafe {
            let _ = SetWindowPos(self.hwnd, Some(HWND_TOPMOST), left, top, w, h, SWP_NOACTIVATE);
            self.paint();
            if self.res.is_none() {
                return; // 못 그림, 빈 창이 포커스를 가져가지 않게
            }
            let was = ShowWindow(self.hwnd, SW_SHOW).as_bool();
            // 앞으로 가져와야 메뉴 밖을 눌렀을 때 닫힘
            let _ = SetForegroundWindow(self.hwnd);
            if !was {
                self.tell(EVENT_SYSTEM_MENUPOPUPSTART);
            }
        }
    }

    pub fn hide(&mut self) {
        if unsafe { ShowWindow(self.hwnd, SW_HIDE) }.as_bool() {
            self.tell(EVENT_SYSTEM_MENUPOPUPEND);
        }
    }

    /// 메뉴가 열리고 닫힌 걸 윈도우에 알림, 기본 메뉴가 아니면 직접 알려야 함
    /// 안 알리면 펼쳐 둔 숨겨진 아이콘 칸에서 마우스가 나올 때 그 칸이 닫힘
    fn tell(&self, event: u32) {
        unsafe { NotifyWinEvent(event, self.hwnd, OBJID_WINDOW.0, CHILDID_SELF as i32) };
    }

    /// 계정 칸에서 연 메뉴가 떠 있음
    pub fn sites_open(&self) -> bool {
        matches!(self.picks(0), Some(Pick::Site(_))) && unsafe { IsWindowVisible(self.hwnd) }.as_bool()
    }

    /// 이번에 누른 것 때문에 닫힘, 메뉴를 연 칸을 다시 누르면 닫히기만 해야 함
    pub fn just_left(&self) -> bool {
        self.left.is_some_and(|at| at.elapsed() < Duration::from_millis(100))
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
        let (tops, row_h, line, edge) = (self.tops(), p.px(ROW_H), self.line(), p.px(self.style.edge));
        let d = gfx::Drawing::begin(&g.dc, &windows_numerics::Matrix3x2::identity());
        let (left, right) = (p.px(self.style.inset), g.size.0 - p.px(self.style.inset));
        unsafe {
            g.dc.Clear(Some(&self.style.base));
            g.dc.FillRectangle(&rect(0.0, 0.0, g.size.0, g.size.1), &g.brush(white(self.style.fill))?);
            let mut first = 0;
            for group in &self.groups[..self.groups.len() - 1] {
                first += group.len();
                let y = tops[first] - edge - line;
                g.dc.FillRectangle(&rect(left, y, right, y + line), &g.brush(white(FILL_HOVER))?);
            }
            for (i, (item, &top)) in self.items().zip(&tops).enumerate() {
                if self.at == Some(i) {
                    let r = rect(edge, top, g.size.0 - edge, top + row_h);
                    g.dc.FillRoundedRectangle(&rounded(r, p.px(6.0)), &g.brush(white(FILL_HOVER))?);
                }
                let (font, color) = match (item.pick, item.on) {
                    (Some(_), _) => (&f.item, TEXT),
                    (None, None) => (&f.sub, FAINT),
                    (None, Some(_)) => (&f.item, DISABLED),
                };
                p.text_line(&item.text, font, (top, row_h), &g.brush(color)?, (left, right))?;
                let mark = match item.pick {
                    // 아이콘 오른쪽 빈칸 2를 빼야 계정 칸의 화살표와 끝이 맞음
                    Some(Pick::Site(_)) => Some((Icon::External, SUB, right + p.px(2.0))),
                    _ => (item.on == Some(true)).then_some((Icon::Check, TEXT, right)),
                };
                if let Some((icon, ink, right)) = mark {
                    let size = p.px(16.0);
                    g.fill_icon(icon, right - size / 2.0, top + row_h / 2.0, size, &g.brush(ink)?)?;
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
    let mut info: Vec<_> = auto_record::summary(a).map(note).into_iter().collect();
    if auto.is_some() {
        info.insert(0, note(a.popup.member_label().to_owned()));
    }
    let mut settings = vec![
        Item { text: Toggle::AutoRecord.text().0.into(), pick: auto.map(|_| Pick::AutoRecord), on: Some(auto == Some(true)) },
        Item { on: Some(tray::autostart_on()), ..item(tray::AUTOSTART, Pick::Autostart) },
    ];
    // 다른 프로그램이 단축키를 가져가면 빠져나올 길
    if a.popup.hotkey != Hotkey::DEFAULT {
        settings.push(item(&format!("단축키를 {}로 되돌리기", Hotkey::DEFAULT.label()), Pick::ResetHotkey));
    }
    a.menu.show(x, y, (TRAY, None), vec![vec![item("클라이언트 열기", Pick::Open)], info, settings, vec![item("종료", Pick::Quit)]]);
    a.client.covered();
}

/// 폭이 `w`인 계정 칸에서 여는 메뉴, 왼쪽 아래가 `x`, `y`
/// 좁은 화면에선 클라이언트 창이 모니터 배율보다 작아져서 그 창의 배율을 씀
pub(crate) fn open_sites(a: &mut App, x: i32, y: i32, w: f32) {
    let sites = client::Site::ALL.map(|site| Item { text: site.name().to_owned(), pick: Some(Pick::Site(site)), on: None });
    a.menu.show(x, y, (Style { w, ..SITES }, Some(a.client.scale)), vec![sites.into()]);
}

pub(crate) fn message(a: &mut App, msg: u32, wp: WPARAM, lp: LPARAM) -> (Option<LRESULT>, Option<After>) {
    let w = &mut a.menu;
    let mut chosen = None;
    let mut after = None;
    match msg {
        WM_ACTIVATE if (wp.0 & 0xFFFF) as u32 == WA_INACTIVE => {
            // 트레이에서 연 메뉴는 계정 칸을 처음 누른 것까지 막으면 안 됨
            w.left = matches!(w.picks(0), Some(Pick::Site(_))).then(Instant::now);
            w.hide();
            // 메뉴를 띄우는 동안 온 알림은 못 받아서 창이 아직 앞에 있는 줄 앎
            a.client.menu_closed(lp.0 == a.client.hwnd.0 as isize);
        }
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
            _ => return (None, None),
        },
        _ => return (None, None),
    }
    if let Some(pick) = chosen.and_then(|i| w.picks(i)) {
        w.hide();
        match pick {
            Pick::Open => client::open(a),
            Pick::AutoRecord => {
                crate::flip(a, Toggle::AutoRecord);
                client::sync(a);
            }
            Pick::Autostart => tray::toggle_autostart(),
            Pick::ResetHotkey => crate::reset_hotkey(a),
            Pick::Quit => crate::quit(a),
            Pick::Site(site) => after = Some(After::Open(site.url(a.popup.records.member_name().map_or("", Private::real), a.popup.mode_choice))),
        }
    }
    // 닫히는 길이 여럿이라 한곳에서 봄
    a.client.set_picking(a.menu.sites_open());
    (Some(LRESULT(0)), after)
}
