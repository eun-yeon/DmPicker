//! 줄 목록 그리기와 즐겨찾기·프리셋 줄을 끌어서 옮기기

use super::*;

/// 목록 끝을 지나 더 끌려가는 거리, 판 안쪽 여백 8을 다 쓰면 테두리에 닿아 보임
const PULL: f32 = 6.0;

/// 누른 줄, 떼기 전엔 고를지 끌지 모름
pub(super) struct Grab {
    row: Row,
    /// 누른 높이와 줄 위쪽에서 잰 자리
    y: f32,
    inside: f32,
}

/// 들어 올린 줄, 놓은 뒤에도 줄들이 자리를 잡을 때까지 남음
pub(super) struct Reorder {
    /// 처음 자리, 그만두면 돌아감
    from: usize,
    at: usize,
    /// 잡은 곳 (줄 위쪽에서)과 포인터 세로 자리, 놓으면 None
    hold: Option<(f32, f32)>,
    /// 들 때 있던 자리까지 남은 거리, 문턱만큼 끌렸거나 목록이 미끄러지던 중이어도 튀지 않고 따라붙음
    late: Spring,
    /// 줄마다 제자리에서 비켜난 거리
    shift: Vec<Spring>,
    /// 지난 걸음에 옮긴 줄이 보이던 높이
    top: f32,
}

impl Reorder {
    pub fn moving(&self) -> bool {
        !self.late.settled() || self.shift.iter().any(|s| !s.settled())
    }

    fn let_go(&mut self) {
        self.hold = None;
        self.late.snap(0.0);
        self.shift[self.at].target = 0.0;
    }
}

/// 끝을 `past`만큼 지났을 때 따라가는 거리, 갈수록 덜 따라가고 `limit`은 못 넘음
fn rubber(past: f32, limit: f32) -> f32 {
    limit * past.signum() * (1.0 - 1.0 / (past.abs() / limit * 0.55 + 1.0))
}

fn slide<T>(list: &mut [T], from: usize, to: usize) {
    if from < to {
        list[from..=to].rotate_left(1);
    } else {
        list[to..=from].rotate_right(1);
    }
}

impl Popup {
    /// 끌어서 옮길 수 있는 줄, 찾는 동안엔 일부만 보여서 안 됨
    pub(super) fn reorderable(&self, i: usize) -> bool {
        let row = self.history.get(i);
        self.view == View::History
            && self.history_query.trim().is_empty()
            && match self.history_tab {
                HistoryTab::Recent => false,
                HistoryTab::Favorites => matches!(row, Some(Row::Song(_))),
                HistoryTab::Presets => matches!(row, Some(Row::Preset(_))),
            }
    }

    pub(super) fn holding_row(&self) -> bool {
        self.reorder.as_ref().is_some_and(|r| r.hold.is_some())
    }

    /// 줄들이 `i`번째 칸으로 가는 동안 높이 `y`에 보이는 줄, 위에 그리는 옮긴 줄부터
    /// 빈틈은 어느 줄도 아님, 아직 안 온 줄을 잡으면 멀리서부터 끌려옴
    pub(super) fn drawn_row(&self, i: usize, y: f32) -> Option<usize> {
        let Some(r) = self.reorder.as_ref().filter(|_| self.sheet_now() == Sheet::History) else { return Some(i) };
        let y = y - self.panel_top() - self.list_top(Sheet::History);
        let under = |i: &usize| (self.row_top(*i)..self.row_top(*i) + self.px(lay::ROW_H)).contains(&y);
        std::iter::once(r.at).chain(0..r.shift.len()).find(under)
    }

    pub(super) fn grab_at(&self, i: usize, y: f32) -> Grab {
        Grab { row: self.history[i], y, inside: y - self.panel_top() - self.list_top(Sheet::History) - self.row_top(i) }
    }

    pub(super) fn press_row(&mut self, i: usize, y: f32) {
        self.selected = i;
        self.retarget_selection(false);
        self.row_down = Some(self.grab_at(i, y));
        unsafe { SetCapture(self.hwnd) };
    }

    pub(super) fn lift_row(&mut self, y: f32) {
        let at = self.row_down.as_ref().and_then(|g| self.history.iter().position(|r| *r == g.row));
        let Some(at) = at.filter(|&i| self.reorderable(i)) else { return };
        let Some(grab) = self.row_down.take() else { return };
        let top = self.row_top(at);
        // 앞서 놓은 줄들이 아직 가는 중이면 이어받음
        let shift = match self.reorder.take() {
            Some(r) => r.shift,
            None => vec![Spring::new(0.0, PANEL_SPRING.0, PANEL_SPRING.1); self.history.len()],
        };
        let late = Spring::new(0.0, PANEL_SPRING.0, PANEL_SPRING.1);
        self.reorder = Some(Reorder { from: at, at, hold: Some((grab.inside, y)), late, shift, top });
        self.hover = Hit::Inside;
        let late = top + self.scroll_s.value - self.held_top().unwrap_or_default();
        if let Some(r) = &mut self.reorder {
            r.late.value = late;
        }
        self.follow_pointer();
    }

    /// 줄을 누르고 있었으면 참
    pub(super) fn drag_row(&mut self, y: f32) -> bool {
        if self.row_down.as_ref().is_some_and(|g| (y - g.y).abs() > self.px(DRAG_START)) {
            self.lift_row(y);
        } else if let Some((_, pointer)) = self.reorder.as_mut().and_then(|r| r.hold.as_mut()) {
            *pointer = y;
            self.follow_pointer();
        }
        self.row_down.is_some() || self.holding_row()
    }

    /// 옮길 수 있는 줄의 첫 자리와 끝 자리
    fn reach(&self) -> (f32, f32) {
        let first = self.history.iter().position(|row| matches!(row, Row::Song(_) | Row::Preset(_))).unwrap_or(0);
        let row_h = self.px(lay::ROW_H);
        (first as f32 * row_h, self.history.len().saturating_sub(1).max(first) as f32 * row_h)
    }

    /// 잡은 줄이 갈 높이, 포인터 아래면서 보이는 목록 안이고 옮길 수 있는 끝에서만 조금 넘어감
    fn held_top(&self) -> Option<f32> {
        let r = self.reorder.as_ref()?;
        let (inside, y) = r.hold.filter(|_| self.reorderable(r.at))?;
        let (row_h, (first, last)) = (self.px(lay::ROW_H), self.reach());
        let bottom = self.visible_rows().saturating_sub(1) as f32 * row_h;
        let seen = y - inside - self.panel_top() - self.list_top(Sheet::History);
        let top = (seen.clamp(0.0, bottom) + self.scroll_s.value).clamp(first, last);
        let past = seen + self.scroll_s.value - top;
        // 더 굴릴 줄이 있으면 안 늘어남, 굴려서 끝에 닿는 순간 튀지 않게 한 줄 앞부터 조금씩
        let near = 1.0 - ((if past > 0.0 { last } else { first }) - top).abs() / row_h;
        Some(top + rubber(past, self.px(PULL)) * near.max(0.0))
    }

    /// 옮긴 줄이 목록 끝을 지난 거리
    /// 먼 자리에서 돌아올 땐 스프링이 수십 px 지나치기도 해서 당길 수 있는 만큼만
    fn past_end(&self) -> f32 {
        let Some(r) = self.reorder.as_ref().filter(|_| self.sheet == Sheet::History) else { return 0.0 };
        let (at, (first, last)) = (r.at as f32 * self.px(lay::ROW_H) + r.shift[r.at].value, self.reach());
        (at - at.clamp(first, last)).clamp(-self.px(PULL), self.px(PULL))
    }

    fn follow_pointer(&mut self) {
        let Some(top) = self.held_top() else { return };
        let row_h = self.px(lay::ROW_H);
        if let Some(r) = &mut self.reorder {
            // 포인터가 보이는 줄 쪽으로 돌아오면 그만큼 좁혀야 목록 밖으로 안 밀려남
            let (shown, late) = (r.at as f32 * row_h + r.shift[r.at].value, r.late.value);
            r.late.value = (shown - top).clamp(late.min(0.0), late.max(0.0));
        }
        let to = (top / row_h).round() as usize;
        self.move_row(to);
        if let Some(r) = &mut self.reorder {
            r.shift[to].snap(top + r.late.value - to as f32 * row_h);
        }
    }

    /// 줄마다 보이던 자리에서 새 칸으로 미끄러짐
    fn move_row(&mut self, to: usize) {
        let row_h = self.px(lay::ROW_H);
        self.selected = to;
        let Some(r) = self.reorder.as_mut().filter(|r| r.at != to) else { return };
        let at = std::mem::replace(&mut r.at, to);
        slide(&mut self.history, at, to);
        slide(&mut r.shift, at, to);
        r.shift[to].value += (at as f32 - to as f32) * row_h;
        let (passed, by) = if at < to { (at..to, row_h) } else { (to + 1..at + 1, -row_h) };
        for s in &mut r.shift[passed] {
            s.value += by;
        }
    }

    /// 누르기만 하고 그만두면 스크롤에 밀려 안 보이는 줄이 골라져 있을 수 있음
    fn drop_press(&mut self) {
        self.select_near(self.selected);
        self.retarget_selection(false);
    }

    /// 누르던 버튼을 뗌: 끌던 줄은 그 칸에 놓고, 안 끌었으면 목록 위에서 뗄 때만 누른 줄을 고름
    pub(super) fn release_row(&mut self, x: f32, y: f32) -> Action {
        self.drag_row(y);
        let pressed = self.row_down.take();
        let action = match (pressed, self.hit(x, y)) {
            (Some(g), Hit::Row(_)) => self.history.iter().position(|r| *r == g.row).map_or(Action::None, |i| self.choose(i)),
            (Some(_), _) => {
                self.drop_press();
                Action::None
            }
            (None, _) => self.drop_row(),
        };
        self.last_mouse = Some((x as i32, y as i32));
        self.hover = self.hit(x, y);
        unsafe { let _ = ReleaseCapture(); }
        action
    }

    /// 놓은 순서를 저장, 즐겨찾기 파일을 못 쓰면 처음 자리로 돌아감
    fn drop_row(&mut self) -> Action {
        let Some(r) = self.reorder.as_mut().filter(|r| r.hold.is_some()) else { return Action::None };
        r.let_go();
        let (from, at) = (r.from, r.at);
        let mut action = Action::None;
        if from != at && self.history_tab == HistoryTab::Presets {
            let first = self.history.len() - self.presets.len();
            slide(&mut self.presets, from - first, at - first);
            self.history = self.preset_rows();
            action = Action::Choice;
        } else if from != at {
            let ids: Vec<u32> = self.history.iter().filter_map(|r| r.song()).map(|i| self.catalog.songs[i].id).collect();
            if self.library.arrange_favorites(&ids).is_err() {
                self.move_row(from);
            }
        }
        self.fit_scroll();
        action
    }

    /// 옮기던 줄은 처음 자리로, 그만둘 게 있었으면 참
    pub(super) fn cancel_row(&mut self) -> bool {
        let pressed = self.row_down.take().is_some();
        if pressed {
            self.drop_press();
        }
        let held = self.reorder.as_mut().filter(|r| r.hold.is_some()).map(|r| {
            r.let_go();
            r.from
        });
        if let Some(from) = held {
            self.move_row(from);
            self.fit_scroll();
        }
        let any = pressed || held.is_some();
        if any {
            unsafe { let _ = ReleaseCapture(); }
        }
        any
    }

    /// 목록을 다시 채운 뒤에 부름, `before`는 채우기 전 줄이고 달라졌으면 그만두고 참
    pub(super) fn keep_reorder(&mut self, mut before: Vec<Row>) -> bool {
        let held = self.reorder.as_ref().filter(|r| r.hold.is_some() && before.len() == self.history.len()).map(|r| (r.from, r.at));
        if let Some((from, at)) = held {
            slide(&mut before, at, from);
        }
        let changed = before != self.history;
        if changed {
            self.end_reorder();
        } else if let Some((from, at)) = held {
            slide(&mut self.history, from, at);
        }
        changed
    }

    fn end_reorder(&mut self) {
        if self.reorder.take().is_some_and(|r| r.hold.is_some()) {
            unsafe { let _ = ReleaseCapture(); }
        }
    }

    /// 스크롤이 움직이면 잡은 줄도 포인터 아래에 남게 다시 맞춤
    pub(super) fn step_reorder(&mut self, dt: f32) {
        // 결과가 없으면 보기가 바뀐 뒤에도 히스토리를 그리며 사라짐
        if self.sheet != Sheet::History {
            self.end_reorder();
        }
        if let Some(r) = &mut self.reorder {
            r.late.run(dt);
            r.shift.iter_mut().for_each(|s| s.run(dt));
        }
        self.follow_pointer();
        let Some(at) = self.reorder.as_ref().map(|r| r.at) else { return };
        let top = self.row_top(at);
        let Some(r) = &mut self.reorder else { return };
        let by = top - std::mem::replace(&mut r.top, top);
        // 목록이 미끄러지는 중에 끝내면 강조가 줄과 따로 움직임
        let done = r.hold.is_none() && !r.moving() && self.scroll_s.settled();
        // 강조는 줄이 간 만큼 같이 가고 떨어져 있던 거리는 제 스프링으로 좁힘
        if self.selected == at {
            self.sel_y.value += by;
            self.sel_y.target = self.list_top(Sheet::History) + top;
        }
        if done {
            self.reorder = None;
            self.retarget_selection(false);
        }
    }

    /// 그릴 시트의 `i`번째 줄 위쪽, 보이는 목록 위에서
    pub(super) fn row_top(&self, i: usize) -> f32 {
        let shift = self.reorder.as_ref().filter(|_| self.sheet == Sheet::History).and_then(|r| r.shift.get(i));
        self.px(lay::ROW_H) * i as f32 - self.scroll_s.value + shift.map_or(0.0, |s| s.value)
    }

    /// 줄을 그릴 높이, 글은 정수 px에만 그려져서 줄을 통째로 맞춰야 재킷과 글이 따로 안 떨림
    pub(super) fn drawn_top(&self, i: usize) -> f32 {
        (self.panel_top() + self.list_top(self.sheet) + self.row_top(i)).round()
    }

    /// 선택 강조와 줄 목록, `draw(k, y)`는 위쪽이 `y`인 `shown[k]`번째 줄
    /// 들어 올린 줄은 강조까지 맨 위에 그림, 비쳐서 글이 겹치지 않게 다른 줄은 그 자리를 비우고 그림
    pub(super) fn draw_rows(&self, panel: D2D_RECT_F, height: f32, shown: &[usize], draw: impl Fn(usize, f32) -> Result<()>) -> Result<()> {
        let g = self.gfx.as_ref().unwrap();
        let dc = &g.dc;
        let (top, row_h) = (self.panel_top() + self.list_top(self.sheet), self.px(lay::ROW_H));
        let lifted = self.reorder.as_ref().filter(|_| self.sheet == Sheet::History).map(|r| (r.at, self.drawn_top(r.at)));
        let selected = lifted.filter(|&(at, _)| at == self.selected);
        // 한 줄 높이, 모서리가 패널과 동심 (반지름 = PANEL_R - PAD)
        // 고를 수 없는 줄엔 없음, 막대로 그런 줄만 있는 자리를 지나는 동안에도
        let highlight = || -> Result<()> {
            let selectable = self.rows_of(self.sheet).get(self.selected).is_none_or(|r| r.selectable());
            if selectable && !(self.scroll_s.held() && self.selection_away()) {
                // 들어 올린 줄과는 정수 px만큼만 떨어져야 같이 움직임
                let y = match selected {
                    Some((at, y)) => y + (self.sel_y.value - self.list_top(self.sheet) - self.row_top(at)).round(),
                    None => self.panel_top() + self.sel_y.value,
                };
                let inset = self.px(lay::PAD);
                let hl = rrect(panel.left + inset, y, panel.right - inset, y + row_h, self.px(lay::PANEL_R - lay::PAD));
                unsafe { dc.FillRoundedRectangle(&hl, &g.brush(white(FILL_SELECTED))?) };
            }
            Ok(())
        };
        if selected.is_none() {
            highlight()?;
        }
        let clip = |from: f32, to: f32| unsafe { dc.PushAxisAlignedClip(&rect(panel.left, from, panel.right, to), D2D1_ANTIALIAS_MODE_ALIASED) };
        clip(top, top + height);
        let result = (|| -> Result<()> {
            for (k, &i) in shown.iter().enumerate() {
                let y = self.drawn_top(i);
                match lifted {
                    Some((at, _)) if at == i => {}
                    Some((_, gap)) if (y - gap).abs() < row_h => {
                        let (from, to) = if y < gap { (y, gap) } else { (gap + row_h, y + row_h) };
                        clip(from, to);
                        let drawn = draw(k, y);
                        unsafe { dc.PopAxisAlignedClip() };
                        drawn?;
                    }
                    _ => draw(k, y)?,
                }
            }
            Ok(())
        })();
        unsafe { dc.PopAxisAlignedClip() };
        result?;
        let Some((at, y)) = lifted else { return Ok(()) };
        let Some(i) = shown.iter().position(|&i| i == at) else { return Ok(()) };
        // 끝을 지나 끌려간 만큼만 목록 밖까지 보임
        let past = self.past_end();
        clip(top + past.min(0.0).floor(), top + height + past.max(0.0).ceil());
        let drawn = (|| {
            if selected.is_some() {
                highlight()?;
            }
            draw(i, y)
        })();
        unsafe { dc.PopAxisAlignedClip() };
        drawn
    }
}
