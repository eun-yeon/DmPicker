//! 트레이 아이콘이나 클라이언트 창의 계정 칸을 누르면 뜨는 메뉴

use std::time::{Duration, Instant};

use windows::core::{w, Result};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::D2D1_COLOR_F;
use windows::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND};
use windows::Win32::Graphics::Gdi::ScreenToClient;
use windows::Win32::UI::Accessibility::NotifyWinEvent;
use windows::Win32::UI::Input::KeyboardAndMouse::{VIRTUAL_KEY, VK_DOWN, VK_ESCAPE, VK_RETURN, VK_SPACE, VK_UP};
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::gfx::{self, rect, rounded, white, Gfx, BEARING, DISABLED, FAINT, FILL_HOVER, FILL_OVER, SUB, TEXT};
use crate::hotkey::Hotkey;
use crate::icons::Icon;
use crate::live_text::{self, Align, LiveText, Pen, SWAP};
use crate::popup::{baseline, lay, Fonts, Paint, Toggle, WM_MOUSELEAVE};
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
    Resend,
    AutoRecord,
    Autostart,
    ResetHotkey,
    Quit,
    Site(client::Site),
}

#[derive(PartialEq)]
struct Item {
    text: String,
    /// 고를 수 없는 안내 줄이면 None
    pick: Option<Pick>,
    /// 켜고 끄는 줄, V-Archive를 연결하지 않아 못 켜면 고를 수 없는 채로 보임
    on: Option<bool>,
    /// 열어 둔 사이 글이 바뀌는 줄, 진행 중이면 참이고 빛 띠가 지나감
    live: Option<bool>,
}

impl Item {
    fn new(text: &str, pick: Option<Pick>) -> Self {
        Self { text: text.to_owned(), pick, on: None, live: None }
    }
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
    /// 글이 바뀌는 줄, 안내일 때와 고를 수 있을 때 글꼴이 달라서 따로 둠
    live: [LiveText; 2],
    /// 그린 프레임 번호 (`LiveText::show`)와 마지막으로 움직인 때
    frame: u64,
    last: Instant,
}

impl Window {
    pub fn new(wndproc: WNDPROC) -> Result<Self> {
        let hwnd = sys::create_popup(w!("DmPickerMenu"), CS_DROPSHADOW, APP_NAME, WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOREDIRECTIONBITMAP, wndproc)?;
        // 윈도우 10은 못 둥글려서 네모난 채로 뜸
        let corner = DWMWCP_ROUND;
        let _ = unsafe { DwmSetWindowAttribute(hwnd, DWMWA_WINDOW_CORNER_PREFERENCE, (&raw const corner).cast(), size_of_val(&corner) as u32) };
        Ok(Self { hwnd, groups: Vec::new(), res: None, scale: 1.0, style: TRAY, at: None, left: None, live: [(); 2].map(|_| LiveText::new(SWAP).own_widths()), frame: 0, last: Instant::now() })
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

    fn row_at(&self, (x, y): (f32, f32)) -> Option<usize> {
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
        self.live.iter_mut().for_each(LiveText::still);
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
            if let Some(r) = &self.res {
                r.gfx.retune(self.hwnd);
            }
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

    /// `mouse`는 화면 좌표
    fn update(&mut self, groups: Vec<Vec<Item>>, mut mouse: POINT) {
        let could: Vec<_> = self.items().map(|item| item.pick.is_some()).collect();
        if groups.iter().flatten().count() == could.len() {
            if self.groups == groups {
                return;
            }
            self.groups = groups;
        } else {
            // 줄이 늘거나 줄면 누르려던 줄이 밀려서 안내 줄만 바꾸고 나머지는 다음에 열 때 바뀜
            let note = groups.into_iter().flatten().find(|item| item.live.is_some());
            match self.groups.iter_mut().flatten().find(|item| item.live.is_some()).zip(note) {
                Some((old, new)) if *old != new => *old = new,
                _ => return,
            }
        }
        let _ = unsafe { ScreenToClient(self.hwnd, &mut mouse) };
        // 막 고를 수 있게 된 줄에 마우스가 이미 있으면 움직이지 않아도 강조됨
        // 다른 줄까지 고르면 화살표로 고르던 줄 대신 마우스 밑의 줄이 Enter에 눌림
        self.at = self.at.filter(|&i| self.picks(i).is_some()).or_else(|| self.row_at((mouse.x as f32, mouse.y as f32)).filter(|&i| !could[i]));
        self.paint();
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

    fn tray_open(&self) -> bool {
        matches!(self.picks(0), Some(Pick::Open)) && unsafe { IsWindowVisible(self.hwnd) }.as_bool()
    }

    pub fn animating(&self) -> bool {
        self.live.iter().any(|l| l.moving(self.frame)) && unsafe { IsWindowVisible(self.hwnd) }.as_bool()
    }

    /// 움직이는 동안 프레임마다 부름
    pub fn tick(&mut self) {
        let dt = Some(self.last.elapsed().as_secs_f32()).filter(|&dt| dt < 0.1).unwrap_or(1.0 / gfx::TOAST_MAX_FPS as f32);
        self.last = Instant::now();
        self.live.iter_mut().for_each(|l| l.step(dt));
        self.paint();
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
        // 장치를 못 만들어도 번호는 올라가야 움직임이 끝난 걸로 보고 되풀이하지 않음
        self.frame += 1;
        if self.res.is_none() {
            let (w, h) = self.size();
            let gfx = Gfx::new(self.hwnd, w as u32, h as u32, gfx::TOAST_MAX_FPS, None)?;
            let fonts = Fonts::new(&gfx, self.scale)?;
            self.res = Some(Res { gfx, fonts });
            self.live.iter_mut().for_each(LiveText::unbind);
        }
        let Some(Res { gfx: g, fonts: f }) = &self.res else { return Ok(()) };
        let p = Paint { g, f, s: self.scale };
        let (tops, row_h, line, edge) = (self.tops(), p.px(ROW_H), self.line(), p.px(self.style.edge));
        // 전환 중에 닫은 글이 남아 있어도 계정 메뉴에선 준비하지 않음
        for live in self.live.iter().filter(|_| self.items().any(|item| item.live.is_some())) {
            unsafe { live.prepare(g)? };
        }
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
            for (i, (item, &top)) in self.groups.iter().flatten().zip(&tops).enumerate() {
                if self.at == Some(i) {
                    let r = rect(edge, top, g.size.0 - edge, top + row_h);
                    g.dc.FillRoundedRectangle(&rounded(r, p.px(6.0)), &g.brush(white(FILL_HOVER))?);
                }
                if let Some(lit) = item.live {
                    let picks = item.pick.is_some();
                    for (live, (font, tone, on)) in self.live.iter_mut().zip([(&f.sub, FAINT, !picks), (&f.item, TEXT, picks)]) {
                        live.show(if on { &item.text } else { "" }, on && lit, 0, self.frame);
                        let pen = Pen { g, font, scale: p.s, tones: &[tone], width: right - left, align: Align::Left };
                        let base = top + (row_h - live_text::line_height(g, font)?) / 2.0 + baseline(&g.layout("0", font, right - left, row_h)?);
                        live.draw(&pen, gfx::pt(left - BEARING, live_text::top_of(g, font, base)?))?;
                    }
                    continue;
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

/// 닉네임, 그 아래 못 보낸 기록이나 안내
fn info(a: &App) -> Vec<Item> {
    let name = auto_record::switch(a).map(|_| Item::new(a.popup.member_label(), None));
    let (count, sending) = auto_record::unsent(a);
    let note = match count {
        0 => auto_record::summary(a).map(|text| Item::new(&text, None)),
        n if sending => Some(Item::new(&format!("못 보낸 기록 {n}개 보내는 중"), None)),
        n => Some(Item::new(&format!("못 보낸 기록 {n}개 다시 보내기"), Some(Pick::Resend))),
    };
    name.into_iter().chain(note.map(|note| Item { live: Some(count > 0 && sending), ..note })).collect()
}

fn tray_groups(a: &App) -> Vec<Vec<Item>> {
    let item = |text: &str, pick| Item::new(text, Some(pick));
    let auto = auto_record::switch(a);
    let mut settings = vec![
        Item { on: Some(auto == Some(true)), ..Item::new(Toggle::AutoRecord.text().0, auto.map(|_| Pick::AutoRecord)) },
        Item { on: Some(tray::autostart_on()), ..item(tray::AUTOSTART, Pick::Autostart) },
    ];
    // 다른 프로그램이 단축키를 가져가면 빠져나올 길
    if a.popup.hotkey != Hotkey::DEFAULT {
        settings.push(item(&format!("단축키를 {}로 되돌리기", Hotkey::DEFAULT.label()), Pick::ResetHotkey));
    }
    vec![vec![item("클라이언트 열기", Pick::Open)], info(a), settings, vec![item("종료", Pick::Quit)]]
}

pub(crate) fn open(a: &mut App, x: i32, y: i32) {
    let groups = tray_groups(a);
    a.menu.show(x, y, (TRAY, None), groups);
    a.client.covered();
}

/// 열어 둔 사이 다 보냈거나 연결이 바뀌었으면 안내 줄도 따라 바뀜 (주기 타이머에서 부름)
pub(crate) fn refresh(a: &mut App) {
    if a.menu.tray_open() {
        let groups = tray_groups(a);
        let mut mouse = POINT::default();
        let _ = unsafe { GetCursorPos(&mut mouse) };
        a.menu.update(groups, mouse);
    }
}

/// 폭이 `w`인 계정 칸에서 여는 메뉴, 왼쪽 아래가 `x`, `y`
/// 좁은 화면에선 클라이언트 창이 모니터 배율보다 작아져서 그 창의 배율을 씀
pub(crate) fn open_sites(a: &mut App, x: i32, y: i32, w: f32) {
    let sites = client::Site::ALL.map(|site| Item::new(site.name(), Some(Pick::Site(site))));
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
            let at = w.row_at(sys::mouse_at(lp));
            w.select(at);
            sys::track_leave(w.hwnd);
        }
        WM_MOUSELEAVE => w.select(None),
        WM_LBUTTONUP | WM_RBUTTONUP => chosen = w.row_at(sys::mouse_at(lp)),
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
            Pick::Resend => auto_record::resend(a),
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
