use std::{
    collections::HashSet,
    io,
    rc::Rc,
    time::{Duration, Instant},
};

use felan_tui_core::{
    MouseButton, MouseDispatch, MouseEvent, MouseEventType, MouseTarget, dispatch_mouse_event,
    retarget_mouse_event,
};
use felan_tui_input::{get_keybindings, is_key_release};
use felan_tui_widgets::{
    Overscroll, ScrollViewHandle, ScrollbarGeometry, get_layout_boxes_at, get_scroll_view_box,
    get_scroll_views_at, get_scrollbar_geometry,
};

use super::{Alternate, Tui};
use crate::OverlayMouseHit;

pub(super) const MULTI_CLICK_TIME: Duration = Duration::from_millis(500);

#[derive(Default)]
pub(super) struct MouseState {
    capture: Option<MouseTarget>,
    press: Option<MouseTarget>,
    press_point: Option<(isize, isize)>,
    moved: bool,
    last_click: Option<(MouseTarget, (isize, isize), Instant, usize)>,
    drag: Option<(ScrollViewHandle, isize)>,
    hover: Option<ScrollViewHandle>,
}

impl MouseState {
    fn cancel_gesture(&mut self) {
        self.capture = None;
        self.press = None;
        self.press_point = None;
        self.moved = false;
    }

    fn click_count(&mut self, target: &MouseTarget, point: (isize, isize), now: Instant) -> usize {
        let count = self
            .last_click
            .as_ref()
            .filter(|(old, previous, at, _)| {
                Rc::ptr_eq(&old.component, &target.component)
                    && *previous == point
                    && now.saturating_duration_since(*at) <= MULTI_CLICK_TIME
            })
            .map_or(1, |(_, _, _, count)| count % 3 + 1);
        self.last_click = Some((target.clone(), point, now, count));
        count
    }
}

#[derive(Clone, Copy)]
pub(super) struct RawMouse {
    pub button: u32,
    pub x: isize,
    pub y: isize,
    pub release: bool,
    legacy: bool,
}

impl RawMouse {
    fn parse(data: &str) -> Option<Self> {
        if let Some(fields) = data.strip_prefix("\x1b[<") {
            let release = fields.ends_with('m');
            let mut fields = fields.strip_suffix(['M', 'm'])?.split(';');
            let number = |field: &str| {
                (!field.is_empty() && field.bytes().all(|b| b.is_ascii_digit()))
                    .then_some(field.parse::<u32>().ok())
                    .flatten()
            };
            let button = number(fields.next()?)?;
            let x = number(fields.next()?)? as isize - 1;
            let y = number(fields.next()?)? as isize - 1;
            return fields.next().is_none().then_some(Self {
                button,
                x,
                y,
                release,
                legacy: false,
            });
        }
        let mut chars = data.strip_prefix("\x1b[M")?.chars();
        let button = (chars.next()? as u32).checked_sub(32)?;
        let x = chars.next()? as isize - 33;
        let y = chars.next()? as isize - 33;
        chars.next().is_none().then_some(Self {
            button,
            x,
            y,
            release: false,
            legacy: true,
        })
    }

    fn wheel(self) -> Option<isize> {
        if self.button & 64 == 0 {
            return None;
        }
        match self.button & 3 {
            0 => Some(-1),
            1 => Some(1),
            _ => None,
        }
    }

    pub(super) fn left_press(self) -> bool {
        !self.release && self.button & 35 == 0
    }

    pub(super) fn to_event(self, kind: MouseEventType, width: usize, height: usize) -> MouseEvent {
        let button = if kind == MouseEventType::Wheel {
            MouseButton::None
        } else {
            match self.button & 3 {
                0 => MouseButton::Left,
                1 => MouseButton::Middle,
                2 => MouseButton::Right,
                _ => MouseButton::None,
            }
        };
        MouseEvent {
            kind,
            button,
            x: self.x,
            y: self.y,
            screen_x: self.x,
            screen_y: self.y,
            width,
            height,
            shift: self.button & 4 != 0,
            alt: self.button & 8 != 0,
            ctrl: self.button & 16 != 0,
            wheel_delta: None,
            click_count: None,
        }
    }
}

impl Tui {
    pub(in crate::tui) fn handle_viewport_input(
        &mut self,
        data: &str,
        now: Instant,
    ) -> io::Result<bool> {
        let Some(alt) = &mut self.alternate else {
            return Ok(false);
        };
        if data == "\x1b[O" {
            let selection_changed = alt.selection.focus_out();
            alt.set_scrollbar_hover(None);
            alt.stop_scrollbar_drag();
            alt.mouse.cancel_gesture();
            alt.mouse.last_click = None;
            self.search_hover(None);
            if selection_changed {
                self.request_render();
            }
            return Ok(true);
        }
        if data == "\x1b[I" {
            return Ok(true);
        }
        if let Some(raw) = RawMouse::parse(data) {
            if let Some(direction) = raw.wheel() {
                self.viewport_wheel(raw, direction, now);
            } else if !raw.legacy {
                self.viewport_mouse(raw, now)?;
            }
            return Ok(true);
        }
        let bindings = get_keybindings();
        let bindings = bindings
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let bytes = data.as_bytes();
        let release = is_key_release(bytes);
        if bindings.matches(bytes, "tui.altScreen.search") {
            if !release {
                self.toggle_search()?;
            }
            return Ok(true);
        }
        if self.is_search_focused() {
            for (id, direction) in [
                ("tui.altScreen.searchNext", 1),
                ("tui.altScreen.searchPrevious", -1),
                ("tui.altScreen.searchClose", 0),
            ] {
                if bindings.matches(bytes, id) {
                    if !release {
                        if direction == 0 {
                            self.close_search()?;
                        } else {
                            self.navigate_search(direction);
                        }
                    }
                    return Ok(true);
                }
            }
        }
        if self.is_overlay_focused() && !self.is_search_focused()
            || self
                .focused_component()
                .is_some_and(|component| component.borrow().captures_viewport_input())
        {
            return Ok(false);
        }
        let height = self
            .alternate
            .as_ref()
            .map_or(1, |alt| alt.primary().borrow().viewport_height());
        let page = height.saturating_sub(4).max(1) as isize;
        let half = (height / 2).max(1) as isize;
        for (id, lines) in [
            ("tui.altScreen.pageUp", -page),
            ("tui.altScreen.pageDown", page),
            ("tui.altScreen.halfPageUp", -half),
            ("tui.altScreen.halfPageDown", half),
            ("tui.altScreen.lineUp", -1),
            ("tui.altScreen.lineDown", 1),
        ] {
            if bindings.matches(bytes, id) {
                if !release {
                    self.scroll_by(lines);
                }
                return Ok(true);
            }
        }
        for (id, command) in [
            ("tui.altScreen.previousPrompt", -1),
            ("tui.altScreen.nextPrompt", 1),
            ("tui.altScreen.top", -2),
            ("tui.altScreen.bottom", 2),
        ] {
            if bindings.matches(bytes, id) {
                if !release {
                    match command {
                        -2 => self.scroll_to_top(),
                        2 => self.scroll_to_bottom(),
                        direction => self.scroll_to_prompt(direction),
                    }
                }
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn viewport_wheel(&mut self, raw: RawMouse, direction: isize, now: Instant) {
        let Some(alt) = &mut self.alternate else {
            return;
        };
        let delta = direction
            * alt
                .wheel
                .next(
                    direction,
                    now.saturating_duration_since(alt.epoch).as_secs_f64() * 1000.0,
                )
                .saturating_mul(if raw.button & 8 != 0 { 5 } else { 1 });
        let mut event = raw.to_event(
            MouseEventType::Wheel,
            self.terminal.columns().max(1),
            self.terminal.rows().max(1),
        );
        event.wheel_delta = Some(delta);
        let (_, result) = self.dispatch_viewport_mouse(event);
        if let Some(result) = result {
            if self.apply_mouse_dispatch(event, result) {
                self.request_render();
            }
            return;
        }
        let overlay = self.has_overlay();
        if let Some(alt) = &mut self.alternate {
            alt.route_wheel(raw, delta);
            alt.update_scrollbar_hover(raw, overlay);
        }
        self.request_view_render();
    }

    pub(super) fn dispatch_viewport_mouse(
        &mut self,
        event: MouseEvent,
    ) -> (bool, Option<MouseDispatch>) {
        match self.dispatch_mouse_to_overlay(event) {
            OverlayMouseHit::Hit(result) => (true, result),
            OverlayMouseHit::Miss => (
                false,
                self.alternate
                    .as_ref()
                    .and_then(|alt| alt.dispatch_layout(event)),
            ),
        }
    }

    pub(super) fn apply_mouse_dispatch(
        &mut self,
        event: MouseEvent,
        result: MouseDispatch,
    ) -> bool {
        let focus = self.resolve_mouse_focus_target(
            result
                .focus_target
                .unwrap_or_else(|| result.target.component.clone()),
        );
        let focus_changed = result.result.focus
            && self
                .focused_component()
                .is_none_or(|old| !Rc::ptr_eq(old, &focus));
        if result.result.focus {
            self.set_focus(Some(focus));
        }
        if result.result.capture
            && let Some(alt) = &mut self.alternate
        {
            alt.mouse.capture = Some(result.target);
        }
        result.result.render.unwrap_or(
            focus_changed
                || matches!(
                    event.kind,
                    MouseEventType::Press
                        | MouseEventType::Click
                        | MouseEventType::Drag
                        | MouseEventType::Wheel
                ),
        )
    }

    fn viewport_mouse(&mut self, raw: RawMouse, now: Instant) -> io::Result<()> {
        let Some(alt) = &mut self.alternate else {
            return Ok(());
        };
        let kind = if raw.release {
            MouseEventType::Release
        } else if raw.button & 32 == 0 {
            MouseEventType::Press
        } else if raw.button & 3 == 3 {
            MouseEventType::Move
        } else {
            MouseEventType::Drag
        };
        let event = raw.to_event(
            kind,
            self.terminal.columns().max(1),
            self.terminal.rows().max(1),
        );
        let point = (raw.x, raw.y);
        if let Some(target) = alt
            .mouse
            .capture
            .as_ref()
            .or(alt.mouse.press.as_ref())
            .cloned()
        {
            if alt.mouse.press_point.is_some_and(|old| old != point) {
                alt.mouse.moved = true;
                alt.mouse.last_click = None;
            }
            let click = raw.release && !alt.mouse.moved && alt.mouse.press_point == Some(point);
            let result =
                dispatch_mouse_event(&target.component, retarget_mouse_event(event, &target));
            let mut render = result.is_some_and(|result| self.apply_mouse_dispatch(event, result));
            if let Some(alt) = &mut self.alternate
                && click
            {
                let mut event = MouseEvent {
                    kind: MouseEventType::Click,
                    ..event
                };
                event.click_count = Some(alt.mouse.click_count(&target, point, now));
                let result =
                    dispatch_mouse_event(&target.component, retarget_mouse_event(event, &target));
                render |= result.is_some_and(|result| self.apply_mouse_dispatch(event, result));
            }
            if raw.release
                && let Some(alt) = &mut self.alternate
            {
                alt.mouse.cancel_gesture();
            }
            if render {
                self.request_render();
            }
            return Ok(());
        }
        if let Some(direction) = self.search_hover(Some(point))
            && raw.left_press()
        {
            self.navigate_search(direction);
            return Ok(());
        }
        let (hit_overlay, result) = match self.dispatch_mouse_to_overlay(event) {
            OverlayMouseHit::Hit(result) => (true, result),
            OverlayMouseHit::Miss => (false, None),
        };
        let any_overlay = self.has_overlay();
        if let Some(alt) = &mut self.alternate {
            if hit_overlay {
                alt.set_scrollbar_hover(None);
            } else {
                if raw.left_press()
                    && alt
                        .end_indicator
                        .is_some_and(|rect| rect.contains(raw.x, raw.y))
                {
                    self.scroll_to_bottom();
                    return Ok(());
                }
                let handled = alt.handle_scrollbar(raw, any_overlay);
                if alt.mouse.drag.is_none() {
                    alt.update_scrollbar_hover(raw, any_overlay);
                }
                if handled {
                    return Ok(());
                }
            }
        }
        let result = result.or_else(|| {
            (!hit_overlay)
                .then(|| self.alternate.as_ref()?.dispatch_layout(event))
                .flatten()
        });
        if let Some(result) = result {
            let target = result.target.clone();
            let render = self.apply_mouse_dispatch(event, result);
            if kind == MouseEventType::Press
                && let Some(alt) = &mut self.alternate
            {
                alt.selection.clear();
                alt.mouse.press = Some(target);
                alt.mouse.press_point = Some(point);
                alt.mouse.moved = false;
            }
            if render {
                self.request_render();
            }
            return Ok(());
        }
        if let Some(alt) = &self.alternate
            && cfg!(windows)
            && !raw.release
            && raw.button == 2
            && !alt.environment.0.get("TERM_PROGRAM").is_some_and(|name| {
                name.eq_ignore_ascii_case("vscode") || name.eq_ignore_ascii_case("tabby")
            })
            && let Some(paste) = &alt.options.on_right_click_paste
        {
            paste();
            return Ok(());
        }
        self.handle_selection_mouse(raw, now)
    }
}

impl Alternate {
    fn dispatch_layout(&self, event: MouseEvent) -> Option<MouseDispatch> {
        let frame = self.layout.as_ref()?;
        let mut visited = HashSet::new();
        for node in get_layout_boxes_at(frame, event.screen_x, event.screen_y) {
            // Structural boxes would render their children again to find a target.
            if node.lines.is_none() || !visited.insert(Rc::as_ptr(&node.component).cast::<()>()) {
                continue;
            }
            let event = MouseEvent {
                x: event.screen_x - node.rect.x,
                y: event.screen_y - node.rect.y,
                width: node.rect.width,
                height: node.rect.height,
                ..event
            };
            if let Some(result) = dispatch_mouse_event(&node.component, event) {
                return Some(result);
            }
        }
        None
    }

    fn route_wheel(&self, raw: RawMouse, mut remaining: isize) {
        let primary = self.primary();
        let mut visited_primary = false;
        if let Some(layout) = &self.layout {
            for view in get_scroll_views_at(layout, raw.x, raw.y) {
                visited_primary |= Rc::ptr_eq(view, primary);
                let mut view = view.borrow_mut();
                remaining = view.scroll_by(remaining);
                if remaining == 0 || view.overscroll() == Overscroll::Contain {
                    break;
                }
            }
        }
        if remaining != 0 && !visited_primary {
            primary.borrow_mut().scroll_by(remaining);
        }
    }

    fn scrollbar_at(
        &self,
        raw: RawMouse,
        hidden: bool,
        any_overlay: bool,
    ) -> Option<(ScrollViewHandle, ScrollbarGeometry)> {
        if any_overlay {
            return None;
        }
        let layout = self.layout.as_ref()?;
        for view in get_scroll_views_at(layout, raw.x, raw.y) {
            if let Some(geometry) = get_scroll_view_box(layout, view)
                .and_then(|node| get_scrollbar_geometry(node, hidden))
                && raw.x == geometry.column as isize
                && (geometry.track_top..geometry.track_top + geometry.track_height as isize)
                    .contains(&raw.y)
            {
                return Some((view.clone(), geometry));
            }
        }
        None
    }

    pub(super) fn set_scrollbar_hover(&mut self, next: Option<ScrollViewHandle>) {
        if matches!((&self.mouse.hover, &next), (Some(old), Some(new)) if Rc::ptr_eq(old, new)) {
            return;
        }
        if let Some(old) = self.mouse.hover.take() {
            old.borrow_mut().set_scrollbar_active(false);
        }
        if let Some(view) = &next {
            view.borrow_mut().set_scrollbar_active(true);
        }
        self.mouse.hover = next;
    }

    fn update_scrollbar_hover(&mut self, raw: RawMouse, any_overlay: bool) {
        self.set_scrollbar_hover(
            self.scrollbar_at(raw, true, any_overlay)
                .map(|(view, _)| view),
        );
    }

    fn move_scrollbar(
        view: &ScrollViewHandle,
        g: ScrollbarGeometry,
        pointer_y: isize,
        grab: isize,
    ) {
        let max = g.track_height.saturating_sub(g.thumb_height) as isize;
        let offset = (pointer_y - g.track_top - grab).clamp(0, max);
        let top = if max == 0 {
            0
        } else {
            (offset as f64 / max as f64 * g.max_scroll_top as f64).round() as isize
        };
        view.borrow_mut().scroll_to(top, Default::default());
    }

    fn handle_scrollbar(&mut self, raw: RawMouse, any_overlay: bool) -> bool {
        if let Some((view, grab)) = &self.mouse.drag {
            if raw.release {
                self.stop_scrollbar_drag();
            } else if let Some(geometry) = self
                .layout
                .as_ref()
                .and_then(|frame| get_scroll_view_box(frame, view))
                .and_then(|node| get_scrollbar_geometry(node, false))
            {
                Self::move_scrollbar(view, geometry, raw.y, *grab);
            }
            return true;
        }
        if !raw.left_press() {
            return false;
        }
        let Some((view, geometry)) = self.scrollbar_at(raw, false, any_overlay) else {
            return false;
        };
        self.selection.reset();
        self.set_scrollbar_hover(Some(view.clone()));
        let on_thumb = (geometry.thumb_top..geometry.thumb_top + geometry.thumb_height as isize)
            .contains(&raw.y);
        let grab = if on_thumb {
            raw.y - geometry.thumb_top
        } else {
            (geometry.thumb_height / 2) as isize
        };
        if !on_thumb {
            Self::move_scrollbar(&view, geometry, raw.y, grab);
        }
        self.mouse.drag = Some((view, grab));
        true
    }

    pub(super) fn stop_scrollbar_drag(&mut self) {
        self.mouse.drag = None;
    }
}
