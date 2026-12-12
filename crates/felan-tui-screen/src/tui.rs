mod alternate;

pub use alternate::AltScreenOptions;
use alternate::Alternate;

use std::{
    cell::Cell,
    io,
    rc::Rc,
    time::{Duration, Instant},
};

use felan_tui_core::{
    Component, ComponentHandle, Container, Lines, MouseDispatch, MouseEvent, MouseResponse,
    TuiHost, TuiHostHandle, dispatch_mouse_event,
    terminal_colors::{TerminalColorScheme, TerminalColors, parse_terminal_color_scheme_report},
    terminal_image::{CellDimensions, TerminalImagesHandle},
};
use felan_tui_input::{is_key_release, matches_key};
use indexmap::IndexMap;
use tokio::sync::{Notify, oneshot};

use crate::{
    MainScreen, MainScreenOptions, OverlayBounds, OverlayOptions, Terminal,
    color_query::{ColorQueries, LateColorReply},
    frame::{FrameCache, resolve_overlay_cursors},
    overlay::{OverlayDraw, composite_overlays, composite_overlays_into},
};

#[derive(Clone, Copy, Debug, Default)]
pub struct TuiOptions {
    pub show_hardware_cursor: bool,
    pub clear_on_shrink: bool,
    pub termux: bool,
    pub images_supported: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
enum RenderRequest {
    #[default]
    None,
    View,
    Content,
    Immediate,
}

#[derive(Default)]
pub(crate) struct RenderSchedule {
    pending: Cell<RenderRequest>,
    rows: Cell<usize>,
    pub(crate) wake: Notify,
}

impl RenderSchedule {
    fn request(&self, request: RenderRequest) {
        let pending = self.pending.get();
        if request > pending {
            self.pending.set(request);
            self.wake.notify_one();
        }
    }
}

impl TuiHost for RenderSchedule {
    fn request_render(&self) {
        self.request(RenderRequest::Content);
    }

    fn terminal_rows(&self) -> usize {
        self.rows.get()
    }
}

#[derive(Clone)]
pub struct OverlayHandle(Rc<()>);

impl OverlayHandle {
    fn same(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }

    pub fn hide(&self, tui: &mut Tui) -> io::Result<()> {
        if let Some(index) = tui.overlay_index(self) {
            tui.remove_overlay(index)?;
        }
        Ok(())
    }

    pub fn set_hidden(&self, tui: &mut Tui, hidden: bool) {
        tui.set_overlay_hidden(self, hidden);
    }

    pub fn is_hidden(&self, tui: &Tui) -> bool {
        tui.entry(self).is_some_and(|entry| entry.hidden)
    }

    pub fn focus(&self, tui: &mut Tui) {
        tui.focus_overlay(self);
    }

    pub fn unfocus(&self, tui: &mut Tui, options: OverlayUnfocus) {
        tui.unfocus_overlay(self, options);
    }

    pub fn is_focused(&self, tui: &Tui) -> bool {
        tui.entry(self)
            .is_some_and(|entry| is_component(&tui.focused, &entry.component))
    }

    pub fn bounds(&self, tui: &Tui) -> Option<OverlayBounds> {
        let entry = tui.entry(self)?;
        tui.overlay_visible(entry).then_some(entry.bounds).flatten()
    }
}

#[derive(Default, Clone)]
pub enum OverlayUnfocus {
    #[default]
    Previous,
    Target(Option<ComponentHandle>),
}

struct OverlayEntry {
    id: OverlayHandle,
    component: ComponentHandle,
    options: OverlayOptions,
    pre_focus: Option<ComponentHandle>,
    hidden: bool,
    order: usize,
    bounds: Option<OverlayBounds>,
}

#[derive(Clone, Default)]
enum FocusRestore {
    #[default]
    Inactive,
    Eligible(OverlayHandle),
    Blocked {
        overlay: OverlayHandle,
        by: ComponentHandle,
        resume: OverlayUnfocus,
    },
}

impl FocusRestore {
    fn overlay(&self) -> Option<&OverlayHandle> {
        match self {
            Self::Inactive => None,
            Self::Eligible(overlay) | Self::Blocked { overlay, .. } => Some(overlay),
        }
    }
}

#[derive(Default)]
pub enum InputAction {
    #[default]
    Keep,
    Replace(String),
    Consume,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ListenerId(usize);

type InputListener = Box<dyn FnMut(&str) -> InputAction>;
type SchemeListener = Box<dyn FnMut(TerminalColorScheme)>;
type ContainsComponent = Box<dyn Fn(&ComponentHandle, &ComponentHandle) -> bool>;

#[derive(Default)]
struct OverlayFrame {
    draws: Vec<OverlayDraw>,
    pixels: Option<(Lines, usize, usize, Lines)>,
}

pub struct Tui {
    terminal: Box<dyn Terminal>,
    main: MainScreen,
    alternate: Option<Alternate>,
    options: TuiOptions,
    root: Container,
    images: TerminalImagesHandle,
    frame: FrameCache,
    overlays: Vec<OverlayEntry>,
    overlay_frame: OverlayFrame,
    focus_order: usize,
    focused: Option<ComponentHandle>,
    restore: FocusRestore,
    contains_component: Option<ContainsComponent>,
    input_listeners: IndexMap<ListenerId, InputListener>,
    scheme_listeners: IndexMap<ListenerId, SchemeListener>,
    next_listener: usize,
    color_notifications: bool,
    color_queries: ColorQueries,
    on_debug: Option<Box<dyn FnMut()>>,
    on_suspend: Option<Box<dyn FnMut()>>,
    stopped: bool,
    owns_terminal: bool,
    last_render_at: Option<Instant>,
    schedule: Rc<RenderSchedule>,
}

impl Tui {
    pub fn new(terminal: impl Terminal + 'static, options: TuiOptions) -> Self {
        let schedule = Rc::new(RenderSchedule::default());
        schedule.rows.set(terminal.rows());
        Self {
            terminal: Box::new(terminal),
            main: MainScreen::default(),
            alternate: None,
            options,
            root: Container::default(),
            images: Rc::new(Default::default()),
            frame: FrameCache::default(),
            overlays: Vec::new(),
            overlay_frame: OverlayFrame::default(),
            focus_order: 0,
            focused: None,
            restore: FocusRestore::Inactive,
            contains_component: None,
            input_listeners: IndexMap::new(),
            scheme_listeners: IndexMap::new(),
            next_listener: 0,
            color_notifications: false,
            color_queries: ColorQueries::default(),
            on_debug: None,
            on_suspend: None,
            stopped: false,
            owns_terminal: false,
            last_render_at: None,
            schedule,
        }
    }

    pub fn host(&self) -> TuiHostHandle {
        self.schedule.clone()
    }

    pub fn terminal_images(&self) -> TerminalImagesHandle {
        self.images.clone()
    }

    pub fn terminal(&self) -> &dyn Terminal {
        &*self.terminal
    }

    pub fn terminal_mut(&mut self) -> &mut dyn Terminal {
        self.schedule.wake.notify_one();
        &mut *self.terminal
    }

    pub fn main_screen(&self) -> &MainScreen {
        &self.main
    }

    pub fn main_screen_mut(&mut self) -> &mut MainScreen {
        &mut self.main
    }

    pub fn children(&self) -> &[ComponentHandle] {
        &self.root.children
    }

    pub fn add_child(&mut self, component: ComponentHandle) {
        if let Some(alt) = &self.alternate {
            alt.document.borrow_mut().add_child(component.clone());
        }
        self.root.add_child(component);
    }

    pub fn remove_child(&mut self, component: &ComponentHandle) {
        if let Some(alt) = &self.alternate {
            alt.document.borrow_mut().remove_child(component);
        }
        self.root.remove_child(component);
    }

    pub fn clear(&mut self) {
        if let Some(alt) = &self.alternate {
            alt.document.borrow_mut().clear();
        }
        self.root.clear();
    }

    pub fn invalidate(&mut self) {
        match self
            .alternate
            .as_mut()
            .and_then(|alt| alt.layout_root.as_ref())
        {
            Some(root) => root.component().borrow_mut().invalidate(),
            None => self.root.invalidate(),
        }
        for entry in &self.overlays {
            entry.component.borrow_mut().invalidate();
        }
        self.overlay_frame.pixels = None;
    }

    pub fn show_hardware_cursor(&self) -> bool {
        self.options.show_hardware_cursor
    }

    pub fn set_show_hardware_cursor(&mut self, enabled: bool) -> io::Result<()> {
        if self.options.show_hardware_cursor != enabled {
            self.options.show_hardware_cursor = enabled;
            self.main.invalidate_prepared_rows();
            if !enabled {
                self.hide_terminal_cursor()?;
            }
            self.request_render();
        }
        Ok(())
    }

    pub fn set_clear_on_shrink(&mut self, enabled: bool) {
        self.options.clear_on_shrink = enabled;
    }

    pub fn clear_on_shrink(&self) -> bool {
        self.options.clear_on_shrink
    }

    pub fn start(&mut self) -> io::Result<()> {
        self.stopped = false;
        self.owns_terminal = true;
        self.enter_alternate()?;
        self.terminal.start()?;
        self.schedule.rows.set(self.terminal.rows());
        self.terminal.hide_cursor()?;
        if self.color_notifications {
            self.terminal.write("\x1b[?2031h")?;
        }
        if self
            .alternate
            .as_ref()
            .map_or(self.options.images_supported, |alt| alt.query_cell_size())
        {
            self.terminal.write("\x1b[16t")?;
        }
        self.request_render();
        Ok(())
    }

    pub fn stop(&mut self, preserve_screen: bool) -> io::Result<()> {
        self.stopped = true;
        self.schedule.pending.set(RenderRequest::None);
        let color = if self.color_notifications {
            self.terminal.write("\x1b[?2031l")
        } else {
            Ok(())
        };
        let screen = if self.alternate.is_some() {
            self.before_alternate_stop()
        } else {
            self.main
                .before_terminal_stop(&mut *self.terminal, preserve_screen)
        };
        let cursor = self.terminal.show_cursor();
        let terminal = self.terminal.stop();
        let leave = self.leave_alternate(preserve_screen);
        self.owns_terminal = false;
        self.schedule.wake.notify_one();
        color.and(screen).and(cursor).and(terminal).and(leave)
    }

    pub fn resize(&mut self) -> io::Result<()> {
        self.terminal.resize()?;
        self.schedule.rows.set(self.terminal.rows());
        self.request_render();
        Ok(())
    }

    pub fn is_running(&self) -> bool {
        self.owns_terminal
    }

    pub fn request_render(&self) {
        self.schedule.request(RenderRequest::Content);
    }

    pub fn request_view_render(&self) {
        self.schedule.request(RenderRequest::View);
    }

    pub fn request_immediate_render(&self) {
        self.schedule.request(RenderRequest::Immediate);
    }

    pub fn request_forced_render(&mut self) {
        self.reset_render_state();
        self.request_immediate_render();
    }

    pub fn render_requested(&self) -> bool {
        !self.stopped && self.schedule.pending.get() != RenderRequest::None
    }

    pub(crate) fn render_deadline(&self, spacing: Duration) -> Option<Instant> {
        if self.render_requested() && self.schedule.pending.get() != RenderRequest::Immediate {
            return self.last_render_at.map(|at| at + spacing);
        }
        None
    }

    pub fn flush_render(&mut self) -> io::Result<bool> {
        self.flush_render_at(Instant::now())
    }

    pub fn flush_render_at(&mut self, now: Instant) -> io::Result<bool> {
        if !self.render_requested() {
            return Ok(false);
        }
        self.render_now_at(false, now, true)?;
        Ok(true)
    }

    pub fn render_now(&mut self, force: bool) -> io::Result<()> {
        self.render_now_at(force, Instant::now(), false)
    }

    fn render_now_at(&mut self, force: bool, now: Instant, allow_reuse: bool) -> io::Result<()> {
        if force {
            self.reset_render_state();
        }
        let request = self.schedule.pending.take();
        if !self.stopped {
            self.last_render_at = Some(now);
            if self.alternate.is_some() {
                self.draw_alternate(allow_reuse && !force && request == RenderRequest::View, now)?;
            } else {
                self.draw()?;
            }
        }
        Ok(())
    }

    fn draw(&mut self) -> io::Result<()> {
        let (columns, rows) = (self.terminal.columns(), self.terminal.rows());
        self.schedule.rows.set(rows);
        let raw = self.root.render(columns);
        let options = MainScreenOptions {
            show_hardware_cursor: self.options.show_hardware_cursor,
            clear_on_shrink: self.options.clear_on_shrink,
            has_overlay_entries: self.has_overlay_entries(),
            termux: self.options.termux,
        };
        let draws = self.collect_overlay_draws(columns, rows);
        let (frame, cursor) =
            self.main
                .prepare_frame(raw, rows, options.show_hardware_cursor, |lines| {
                    if options.has_overlay_entries {
                        composite_overlays_into(lines, &draws, columns, rows, &self.images.borrow())
                    } else {
                        None
                    }
                });
        self.overlay_frame.draws = draws;
        let result = self
            .main
            .render_frame(&mut *self.terminal, frame, cursor, options);
        if result
            .as_ref()
            .is_err_and(|error| error.kind() == io::ErrorKind::InvalidData)
        {
            let _ = self.stop(false);
        }
        result
    }

    pub(crate) fn render_schedule(&self) -> Rc<RenderSchedule> {
        self.schedule.clone()
    }

    fn hide_terminal_cursor(&mut self) -> io::Result<()> {
        if !self.stopped {
            self.terminal.hide_cursor()?;
        }
        Ok(())
    }

    pub fn set_debug_handler(&mut self, handler: Option<Box<dyn FnMut()>>) {
        self.on_debug = handler;
    }

    pub fn set_suspend_signal_handler(&mut self, handler: Option<Box<dyn FnMut()>>) {
        self.on_suspend = handler;
        self.schedule.wake.notify_one();
    }

    pub fn dispatch_suspend_signal(&mut self) {
        if self.owns_terminal
            && let Some(suspend) = &mut self.on_suspend
        {
            suspend();
        }
    }

    fn listener_id(&mut self) -> ListenerId {
        self.next_listener += 1;
        ListenerId(self.next_listener)
    }

    pub fn add_input_listener(
        &mut self,
        listener: impl FnMut(&str) -> InputAction + 'static,
    ) -> ListenerId {
        let id = self.listener_id();
        self.input_listeners.insert(id, Box::new(listener));
        id
    }

    pub fn remove_input_listener(&mut self, listener: ListenerId) {
        self.input_listeners.shift_remove(&listener);
    }

    pub fn on_terminal_color_scheme_change(
        &mut self,
        listener: impl FnMut(TerminalColorScheme) + 'static,
    ) -> ListenerId {
        let id = self.listener_id();
        self.scheme_listeners.insert(id, Box::new(listener));
        id
    }

    pub fn remove_terminal_color_scheme_listener(&mut self, listener: ListenerId) {
        self.scheme_listeners.shift_remove(&listener);
    }

    pub fn set_terminal_color_scheme_notifications(&mut self, enabled: bool) -> io::Result<()> {
        if self.color_notifications != enabled {
            self.color_notifications = enabled;
            if !self.stopped {
                self.terminal.write(if enabled {
                    "\x1b[?2031h"
                } else {
                    "\x1b[?2031l"
                })?;
            }
        }
        Ok(())
    }

    pub fn query_terminal_colors(
        &mut self,
        timeout: Duration,
        on_late_reply: Option<LateColorReply>,
    ) -> io::Result<oneshot::Receiver<TerminalColors>> {
        let receiver = self
            .color_queries
            .start(&mut *self.terminal, timeout, on_late_reply)?;
        self.schedule.wake.notify_one();
        Ok(receiver)
    }

    pub fn next_color_query_deadline(&self) -> Option<Instant> {
        self.color_queries.next_deadline()
    }

    pub fn expire_color_queries(&mut self, now: Instant) {
        self.color_queries.expire(now);
    }

    pub fn feed_input(&mut self, bytes: &[u8]) -> io::Result<()> {
        for event in self.terminal.feed_input(bytes)? {
            self.handle_terminal_input_at(&event, Instant::now())?;
        }
        Ok(())
    }

    pub fn end_input(&mut self) -> io::Result<()> {
        for event in self.terminal.end_input()? {
            self.handle_terminal_input_at(&event, Instant::now())?;
        }
        Ok(())
    }

    pub fn service_terminal_timeout(&mut self, now: Instant) -> io::Result<()> {
        for event in self.terminal.service_timeout(now)? {
            self.handle_terminal_input_at(&event, Instant::now())?;
        }
        Ok(())
    }

    pub fn handle_terminal_input(&mut self, data: &str) {
        let _ = self.handle_terminal_input_at(data, Instant::now());
    }

    pub fn handle_terminal_input_at(&mut self, data: &str, now: Instant) -> io::Result<()> {
        if self.color_queries.consume(data) {
            return Ok(());
        }
        if let Some(scheme) = parse_terminal_color_scheme_report(data) {
            for listener in self.scheme_listeners.values_mut() {
                listener(scheme);
            }
            return Ok(());
        }
        if self.handle_viewport_input(data, now)? {
            self.update_viewport_timers(now);
            return Ok(());
        }
        let mut current = std::borrow::Cow::Borrowed(data);
        if !self.input_listeners.is_empty() {
            for listener in self.input_listeners.values_mut() {
                match listener(&current) {
                    InputAction::Keep => (),
                    InputAction::Replace(next) => current = std::borrow::Cow::Owned(next),
                    InputAction::Consume => return Ok(()),
                }
            }
            if current.is_empty() {
                return Ok(());
            }
        }
        if self.consume_cell_size_response(&current) {
            return Ok(());
        }
        if matches_key(current.as_bytes(), "shift+ctrl+d")
            && let Some(debug) = &mut self.on_debug
        {
            debug();
            return Ok(());
        }
        self.restore_keyboard_focus();
        if let Some(component) = &self.focused {
            let mut component = component.borrow_mut();
            if component.handles_input()
                && (component.wants_key_release() || !is_key_release(current.as_bytes()))
            {
                component.handle_input(&current);
                self.request_immediate_render();
            }
        }
        if self.is_search_focused() {
            self.update_search_query();
        }
        Ok(())
    }

    fn consume_cell_size_response(&mut self, data: &str) -> bool {
        let Some((height, width)) = data
            .strip_prefix("\x1b[6;")
            .and_then(|data| data.strip_suffix('t'))
            .and_then(|data| data.split_once(';'))
        else {
            return false;
        };
        let digits = |part: &str| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit());
        if !digits(height) || !digits(width) {
            return false;
        }
        if let (Ok(height_px), Ok(width_px)) = (height.parse::<u32>(), width.parse::<u32>())
            && height_px > 0
            && width_px > 0
        {
            self.images
                .borrow_mut()
                .set_cell_dimensions(CellDimensions {
                    width_px,
                    height_px,
                });
            self.invalidate();
            self.request_render();
        }
        true
    }
}

pub enum OverlayMouseHit {
    Miss,
    Hit(Option<MouseDispatch>),
}

impl Tui {
    pub fn focused_component(&self) -> Option<&ComponentHandle> {
        self.focused.as_ref()
    }

    pub fn set_focus(&mut self, component: Option<ComponentHandle>) {
        self.set_focus_internal(component, false);
    }

    fn set_focus_internal(&mut self, mut next: Option<ComponentHandle>, preserve: bool) {
        let previous = self.focused.clone();
        let previous_overlay = self
            .overlays
            .iter()
            .find(|entry| is_component(&previous, &entry.component) && self.overlay_visible(entry));
        let next_is_overlay = self
            .overlays
            .iter()
            .any(|entry| is_component(&next, &entry.component));
        let restore = self.visible_restore();
        if let Some(target) = next.as_ref().filter(|_| !next_is_overlay) {
            if let FocusRestore::Blocked {
                overlay,
                by,
                resume,
            } = &restore
                && is_component(&previous, by)
            {
                if matches!(resume, OverlayUnfocus::Target(_)) || !self.is_component_mounted(by) {
                    next = self.resolve_resume(overlay, resume);
                } else {
                    self.restore = FocusRestore::Blocked {
                        overlay: overlay.clone(),
                        by: target.clone(),
                        resume: resume.clone(),
                    };
                }
            } else if let Some(entry) = previous_overlay
                && restore.overlay().is_some_and(|id| id.same(&entry.id))
                && !self.is_focus_ancestor(entry, target)
            {
                self.restore = FocusRestore::Blocked {
                    overlay: entry.id.clone(),
                    by: target.clone(),
                    resume: OverlayUnfocus::Previous,
                };
            }
        } else if next.is_none() {
            if let FocusRestore::Blocked {
                overlay,
                by,
                resume,
            } = &restore
                && is_component(&previous, by)
            {
                next = self.resolve_resume(overlay, resume);
            } else if !preserve {
                self.restore = FocusRestore::Inactive;
            }
        }
        if let Some(component) = &previous
            && let Some(focusable) = component.borrow_mut().focusable()
        {
            focusable.set_focused(false);
        }
        self.focused = next;
        if let Some(component) = &self.focused
            && let Some(focusable) = component.borrow_mut().focusable()
        {
            focusable.set_focused(true);
        }
        if let Some(entry) = self.overlays.iter().find(|entry| {
            is_component(&self.focused, &entry.component) && self.overlay_visible(entry)
        }) {
            self.restore = FocusRestore::Eligible(entry.id.clone());
        }
    }

    fn restore_keyboard_focus(&mut self) {
        if let Some(entry) = self
            .overlays
            .iter()
            .find(|entry| is_component(&self.focused, &entry.component))
            && !self.overlay_visible(entry)
        {
            if let Some(top) = self.top_overlay() {
                self.set_focus(Some(top.component.clone()));
            } else {
                self.set_focus_internal(entry.pre_focus.clone(), true);
            }
        }
        if self
            .overlays
            .iter()
            .any(|entry| is_component(&self.focused, &entry.component))
        {
            return;
        }
        match self.visible_restore() {
            FocusRestore::Eligible(id) => {
                let target = self.entry(&id).map(|entry| entry.component.clone());
                self.set_focus(target);
            }
            FocusRestore::Blocked {
                overlay,
                by,
                resume,
            } if !is_component(&self.focused, &by) => {
                let target = self.resolve_resume(&overlay, &resume);
                self.set_focus(target);
            }
            _ => (),
        }
    }

    fn resolve_resume(
        &mut self,
        overlay: &OverlayHandle,
        resume: &OverlayUnfocus,
    ) -> Option<ComponentHandle> {
        match resume {
            OverlayUnfocus::Previous => self.entry(overlay).map(|entry| entry.component.clone()),
            OverlayUnfocus::Target(target) => {
                self.restore = FocusRestore::Inactive;
                target.clone()
            }
        }
    }

    fn visible_restore(&self) -> FocusRestore {
        if self
            .restore
            .overlay()
            .and_then(|id| self.entry(id))
            .is_some_and(|entry| self.overlay_visible(entry))
        {
            self.restore.clone()
        } else {
            FocusRestore::Inactive
        }
    }

    fn clear_restore_for(&mut self, overlay: &OverlayHandle) {
        if self.restore.overlay().is_some_and(|id| id.same(overlay)) {
            self.restore = FocusRestore::Inactive;
        }
    }

    fn is_focus_ancestor(&self, entry: &OverlayEntry, component: &ComponentHandle) -> bool {
        let mut current = entry.pre_focus.as_ref();
        for _ in 0..=self.overlays.len() {
            let Some(ancestor) = current else {
                return false;
            };
            if Rc::ptr_eq(ancestor, component) {
                return true;
            }
            current = self
                .overlays
                .iter()
                .find(|entry| Rc::ptr_eq(&entry.component, ancestor))
                .and_then(|entry| entry.pre_focus.as_ref());
        }
        false
    }

    pub fn set_component_containment(
        &mut self,
        contains: impl Fn(&ComponentHandle, &ComponentHandle) -> bool + 'static,
    ) {
        self.contains_component = Some(Box::new(contains));
    }

    fn contains_component(&self, root: &ComponentHandle, target: &ComponentHandle) -> bool {
        Rc::ptr_eq(root, target)
            || self
                .contains_component
                .as_ref()
                .is_some_and(|contains| contains(root, target))
    }

    fn is_component_mounted(&self, component: &ComponentHandle) -> bool {
        if let Some(root) = self
            .alternate
            .as_ref()
            .and_then(|alt| alt.layout_root.as_ref())
        {
            return Alternate::layout_contains(root, &|child| {
                self.contains_component(child, component)
            });
        }
        self.children()
            .iter()
            .any(|child| self.contains_component(child, component))
    }

    pub fn show_overlay(
        &mut self,
        component: ComponentHandle,
        options: OverlayOptions,
    ) -> io::Result<OverlayHandle> {
        let id = OverlayHandle(Rc::new(()));
        self.focus_order += 1;
        let entry = OverlayEntry {
            id: id.clone(),
            component: component.clone(),
            options,
            pre_focus: self.focused.clone(),
            hidden: false,
            order: self.focus_order,
            bounds: None,
        };
        let captures = !entry.options.non_capturing && self.overlay_visible(&entry);
        self.overlays.push(entry);
        if captures {
            self.set_focus(Some(component));
        }
        self.hide_terminal_cursor()?;
        self.request_render();
        Ok(id)
    }

    pub fn hide_overlay(&mut self) -> io::Result<()> {
        if let Some(index) = self.overlays.len().checked_sub(1) {
            self.remove_overlay(index)?;
        }
        Ok(())
    }

    fn remove_overlay(&mut self, index: usize) -> io::Result<()> {
        let removed = self.overlays.remove(index);
        self.clear_restore_for(&removed.id);
        for overlay in &mut self.overlays {
            if is_component(&overlay.pre_focus, &removed.component) {
                overlay.pre_focus.clone_from(&removed.pre_focus);
            }
        }
        if is_component(&self.focused, &removed.component) {
            let next = self
                .top_overlay()
                .map(|entry| entry.component.clone())
                .or(removed.pre_focus);
            self.set_focus(next);
        }
        if self.overlays.is_empty() {
            self.hide_terminal_cursor()?;
        }
        self.request_render();
        Ok(())
    }

    fn set_overlay_hidden(&mut self, id: &OverlayHandle, hidden: bool) {
        let Some(index) = self.overlay_index(id) else {
            return;
        };
        let entry = &mut self.overlays[index];
        if entry.hidden == hidden {
            return;
        }
        entry.hidden = hidden;
        if hidden {
            self.clear_restore_for(id);
            let entry = &self.overlays[index];
            if is_component(&self.focused, &entry.component) {
                let next = self
                    .top_overlay()
                    .map(|entry| entry.component.clone())
                    .or_else(|| entry.pre_focus.clone());
                self.set_focus(next);
            }
        } else if !entry.options.non_capturing {
            self.focus_overlay(id);
        }
        self.request_render();
    }

    fn focus_overlay(&mut self, id: &OverlayHandle) {
        let Some(index) = self.overlay_index(id) else {
            return;
        };
        if !self.overlay_visible(&self.overlays[index]) {
            return;
        }
        self.focus_order += 1;
        self.overlays[index].order = self.focus_order;
        let target = self.overlays[index].component.clone();
        self.set_focus(Some(target));
        self.request_render();
    }

    fn unfocus_overlay(&mut self, id: &OverlayHandle, options: OverlayUnfocus) {
        let Some(entry) = self.entry(id) else {
            return;
        };
        let focused = is_component(&self.focused, &entry.component);
        let pre_focus = entry.pre_focus.clone();
        let pending = self
            .restore
            .overlay()
            .is_some_and(|overlay| overlay.same(id));
        if !focused && !pending {
            return;
        }
        if let FocusRestore::Blocked {
            overlay,
            by,
            resume,
        } = &mut self.restore
            && overlay.same(id)
            && is_component(&self.focused, by)
        {
            if matches!(options, OverlayUnfocus::Target(_)) {
                *resume = options;
            } else {
                self.restore = FocusRestore::Inactive;
            }
            self.request_render();
            return;
        }
        let update_focus = focused || !matches!(options, OverlayUnfocus::Previous);
        let next = match options {
            OverlayUnfocus::Previous => self
                .top_overlay()
                .filter(|entry| !entry.id.same(id))
                .map(|entry| entry.component.clone())
                .or(pre_focus),
            OverlayUnfocus::Target(target) => target,
        };
        self.clear_restore_for(id);
        if update_focus {
            self.set_focus(next);
        }
        self.request_render();
    }

    fn overlay_index(&self, id: &OverlayHandle) -> Option<usize> {
        self.overlays.iter().position(|entry| entry.id.same(id))
    }

    fn entry(&self, id: &OverlayHandle) -> Option<&OverlayEntry> {
        self.overlay_index(id).map(|index| &self.overlays[index])
    }

    fn overlay_visible(&self, entry: &OverlayEntry) -> bool {
        !entry.hidden
            && entry
                .options
                .visible
                .as_ref()
                .is_none_or(|visible| visible(self.terminal.columns(), self.terminal.rows()))
    }

    fn top_overlay(&self) -> Option<&OverlayEntry> {
        self.overlays
            .iter()
            .filter(|entry| !entry.options.non_capturing && self.overlay_visible(entry))
            .max_by_key(|entry| entry.order)
    }

    pub fn has_overlay_entries(&self) -> bool {
        !self.overlays.is_empty()
    }

    pub fn has_overlay(&self) -> bool {
        self.overlays
            .iter()
            .any(|entry| self.overlay_visible(entry))
    }

    pub fn is_overlay_focused(&self) -> bool {
        self.overlays.iter().any(|entry| {
            is_component(&self.focused, &entry.component) && self.overlay_visible(entry)
        })
    }

    fn collect_overlay_draws(&mut self, columns: usize, rows: usize) -> Vec<OverlayDraw> {
        let mut entries: Vec<_> = self
            .overlays
            .iter_mut()
            .filter_map(|entry| {
                entry.bounds = None;
                let visible = !entry.hidden
                    && entry
                        .options
                        .visible
                        .as_ref()
                        .is_none_or(|visible| visible(columns, rows));
                visible.then_some(entry)
            })
            .collect();
        entries.sort_unstable_by_key(|entry| entry.order);
        entries
            .into_iter()
            .map(|entry| {
                let (initial, _) = entry.options.layout(0, columns, rows);
                let raw = entry.component.borrow_mut().render(initial.width);
                let lines = resolve_overlay_cursors(raw, self.options.show_hardware_cursor);
                let (bounds, _) = entry.options.layout(lines.len(), columns, rows);
                entry.bounds = Some(bounds);
                OverlayDraw {
                    component: entry.component.clone(),
                    bounds,
                    lines,
                }
            })
            .collect()
    }

    fn render_overlays(&mut self, base: Lines, columns: usize, rows: usize) -> Lines {
        if self.overlays.is_empty() {
            self.overlay_frame = OverlayFrame::default();
            return base;
        }
        let draws = self.collect_overlay_draws(columns, rows);
        if !self.options.images_supported
            && !self
                .alternate
                .as_ref()
                .is_some_and(Alternate::query_cell_size)
            && let Some((old_base, width, height, output)) = &self.overlay_frame.pixels
            && *width == columns
            && *height == rows
            && Rc::ptr_eq(old_base, &base)
            && self.overlay_frame.draws.len() == draws.len()
            && self
                .overlay_frame
                .draws
                .iter()
                .zip(&draws)
                .all(|(old, new)| old.same_pixels(new))
        {
            self.overlay_frame.draws = draws;
            return output.clone();
        }
        let images = self.images.borrow();
        let output = composite_overlays(&base, &draws, columns, rows, &images);
        self.overlay_frame.draws = draws;
        self.overlay_frame.pixels = Some((base, columns, rows, output.clone()));
        output
    }

    pub fn resolve_mouse_focus_target(&self, component: ComponentHandle) -> ComponentHandle {
        self.overlays
            .iter()
            .rev()
            .find(|entry| {
                self.overlay_visible(entry) && self.contains_component(&entry.component, &component)
            })
            .map_or(component, |entry| entry.component.clone())
    }

    pub fn dispatch_mouse_to_overlay(&mut self, mut event: MouseEvent) -> OverlayMouseHit {
        let (Ok(x), Ok(y)) = (
            usize::try_from(event.screen_x),
            usize::try_from(event.screen_y),
        ) else {
            return OverlayMouseHit::Miss;
        };
        for draw in self.overlay_frame.draws.iter().rev() {
            let OverlayBounds {
                row,
                col,
                width,
                height,
            } = draw.bounds;
            if x < col || x - col >= width || y < row || y - row >= height {
                continue;
            }
            event.x = (x - col) as isize;
            event.y = (y - row) as isize;
            event.width = width;
            event.height = height;
            let dispatch = dispatch_mouse_event(&draw.component, event).map(|mut dispatch| {
                if dispatch.result.focus {
                    dispatch.focus_target = Some(draw.component.clone());
                }
                dispatch
            });
            return OverlayMouseHit::Hit(dispatch);
        }
        OverlayMouseHit::Miss
    }
}

fn is_component(candidate: &Option<ComponentHandle>, component: &ComponentHandle) -> bool {
    candidate
        .as_ref()
        .is_some_and(|candidate| Rc::ptr_eq(candidate, component))
}

impl TuiHost for Tui {
    fn request_render(&self) {
        Tui::request_render(self);
    }

    fn terminal_rows(&self) -> usize {
        self.terminal.rows()
    }
}

impl Component for Tui {
    fn render(&mut self, width: usize) -> Lines {
        match self
            .alternate
            .as_ref()
            .and_then(|alt| alt.layout_root.as_ref())
        {
            Some(root) => root.component().borrow_mut().render(width),
            None => self.root.render(width),
        }
    }

    fn invalidate(&mut self) {
        Tui::invalidate(self);
    }

    fn handle_mouse(&mut self, event: MouseEvent) -> Option<MouseResponse> {
        self.root.handle_mouse(event)
    }
}

impl Drop for Tui {
    fn drop(&mut self) {
        if self.owns_terminal {
            let _ = self.stop(false);
        }
    }
}
