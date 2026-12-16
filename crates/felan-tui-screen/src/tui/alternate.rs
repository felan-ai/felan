mod mouse;
mod search;
mod selection;

use std::{
    cell::RefCell,
    collections::HashSet,
    fmt::Write as _,
    io,
    rc::Rc,
    time::{Duration, Instant},
};

use felan_tui_core::{
    CURSOR_MARKER, Component, ComponentHandle, Container, Lines, component_handle, erase_component,
    terminal_image::{
        ImageProtocol, KittyImagePlacement, TerminalCapabilities, TerminalEnvironment,
        delete_all_kitty_images, delete_all_kitty_placements, delete_kitty_image, is_image_line,
    },
    utils::{normalize_terminal_output, slice_by_column, truncate_to_width, visible_width},
};
use felan_tui_widgets::{
    AltScreenFlashContainer, LayoutBox, LayoutComponent, LayoutFrame, LayoutNode, LayoutRect,
    ScrollFollow, ScrollView, ScrollViewHandle, ScrollViewOptions, ScrollbarHideTimer, Style,
    get_layout_node, get_scroll_view_box, get_scrollbar_geometry, render_layout_frame,
};
use indexmap::IndexMap;

use super::Tui;
use crate::{
    Terminal, TuiOptions, WheelScrollAccelerator, WheelScrollLines, composite_tui_line,
    overlay::SEGMENT_RESET,
};
use mouse::MouseState;
use search::Search;
use selection::Selection;

const ENTER: &str = "\x1b[?1049h\x1b[?7l";
const DISABLE_MOUSE: &str = "\x1b[?1006l\x1b[?1004l\x1b[?1003l\x1b[?1002l\x1b[?1000l";
const SYNC: &str = "\x1b[?2026h";
const END_SYNC: &str = "\x1b[?2026l";

type ButtonStyle = Rc<dyn Fn(&str, bool) -> String>;
type OpenUrl = Rc<dyn Fn(&str)>;
type CopySelection = Rc<dyn Fn(&str) -> Result<(), Option<String>>>;

pub struct AltScreenOptions {
    pub wheel_scroll_lines: WheelScrollLines,
    pub accelerate_wheel: Option<bool>,
    pub mouse: bool,
    pub button_motion_only: Option<bool>,
    pub capabilities: Option<TerminalCapabilities>,
    pub search_match_style: Style,
    pub search_current_match_style: Style,
    pub search_navigation_button_style: ButtonStyle,
    pub scroll_to_end_indicator: Option<Rc<dyn Fn() -> String>>,
    pub open_url: Option<OpenUrl>,
    pub on_right_click_paste: Option<Rc<dyn Fn()>>,
    pub copy_on_select: bool,
    pub copy_selection: Option<CopySelection>,
}

impl Default for AltScreenOptions {
    fn default() -> Self {
        Self {
            wheel_scroll_lines: WheelScrollLines::Fixed(1.0),
            accelerate_wheel: None,
            mouse: true,
            button_motion_only: None,
            capabilities: None,
            search_match_style: Rc::new(|text| format!("\x1b[4m{text}\x1b[24m")),
            search_current_match_style: Rc::new(|text| format!("\x1b[1;7m{text}\x1b[22;27m")),
            search_navigation_button_style: Rc::new(|text, _| text.to_owned()),
            scroll_to_end_indicator: None,
            open_url: None,
            on_right_click_paste: None,
            copy_on_select: true,
            copy_selection: None,
        }
    }
}

struct Environment(IndexMap<&'static str, String>);

impl Environment {
    fn read() -> Self {
        Self(
            [
                "TERM",
                "TERM_PROGRAM",
                "TERMINAL_EMULATOR",
                "COLORTERM",
                "PI_HYPERLINKS",
                "PI_IMAGE_PROTOCOL",
                "PI_TRUE_COLOR",
                "TMUX",
                "ZELLIJ",
                "STY",
                "ORCA_IMAGE_PROTOCOL",
                "KITTY_WINDOW_ID",
                "WEZTERM_PANE",
                "WARP_SESSION_ID",
                "WARP_TERMINAL_SESSION_UUID",
                "ALACRITTY_WINDOW_ID",
                "GHOSTTY_RESOURCES_DIR",
                "SSH_CONNECTION",
                "SSH_CLIENT",
                "SSH_TTY",
                "WT_SESSION",
                "ITERM_SESSION_ID",
            ]
            .into_iter()
            .filter_map(|name| std::env::var(name).ok().map(|value| (name, value)))
            .collect(),
        )
    }

    fn multiplexer(&self) -> bool {
        ["TMUX", "ZELLIJ", "STY"]
            .iter()
            .any(|name| self.env(name).is_some())
            || self.env("TERM").is_some_and(|term| {
                let term = term.to_ascii_lowercase();
                term.starts_with("tmux") || term.starts_with("screen")
            })
    }

    fn accelerate_wheel(&self) -> bool {
        !cfg!(target_os = "macos")
            || ["SSH_CONNECTION", "SSH_CLIENT", "SSH_TTY"]
                .iter()
                .any(|name| self.env(name).is_some())
    }
}

impl TerminalEnvironment for Environment {
    fn env(&self, name: &str) -> Option<&str> {
        self.0.get(name).map(String::as_str)
    }
    fn is_windows(&self) -> bool {
        cfg!(windows)
    }
    fn tmux_forwards_hyperlinks(&self) -> bool {
        false
    }
}

struct ScrollTimer {
    view: ScrollViewHandle,
    timer: ScrollbarHideTimer,
    deadline: Instant,
}

pub(super) struct Alternate {
    pub(super) document: Rc<RefCell<Container>>,
    pub(super) layout_root: Option<LayoutComponent>,
    implicit: ScrollViewHandle,
    layout: Option<LayoutFrame>,
    options: AltScreenOptions,
    environment: Environment,
    active: bool,
    previous: Lines,
    dimensions: (usize, usize),
    redraws: usize,
    protocol: Option<ImageProtocol>,
    saved_capabilities: Option<TerminalCapabilities>,
    uploads: IndexMap<u32, (usize, usize, u64)>,
    view_render: Rc<dyn Fn()>,
    wheel: WheelScrollAccelerator,
    epoch: Instant,
    mouse: MouseState,
    selection: Selection,
    search: Option<Search>,
    end_indicator: Option<LayoutRect>,
    flashes: AltScreenFlashContainer,
    flash_timers: Vec<(u64, Instant)>,
    scroll_timers: Vec<ScrollTimer>,
}

impl Alternate {
    fn reset_render_state(&mut self) {
        self.previous = Rc::from([]);
        self.dimensions = (0, 0);
        self.layout = None;
    }

    fn primary(&self) -> &ScrollViewHandle {
        self.layout
            .as_ref()
            .and_then(|layout| layout.primary_scroll_view.as_ref())
            .unwrap_or(&self.implicit)
    }

    pub(super) fn query_cell_size(&self) -> bool {
        self.protocol == Some(ImageProtocol::Kitty)
    }

    pub(super) fn layout_contains(
        root: &LayoutComponent,
        test: &impl Fn(&ComponentHandle) -> bool,
    ) -> bool {
        if test(&root.component()) {
            return true;
        }
        match get_layout_node(root) {
            Some(LayoutNode::Scroll { child, .. }) => Self::layout_contains(&child, test),
            Some(LayoutNode::Stack { entries, .. }) => entries
                .iter()
                .any(|entry| Self::layout_contains(&entry.component, test)),
            None => false,
        }
    }

    fn sync_scroll_timers(&mut self, now: Instant) {
        fn sync(
            node: &LayoutBox,
            timers: &mut Vec<ScrollTimer>,
            seen: &mut HashSet<usize>,
            now: Instant,
        ) {
            if let Some(view) = &node.scroll_view
                && let Some(timer) = view.borrow().scrollbar_hide_timer()
            {
                let key = Rc::as_ptr(view) as usize;
                if seen.insert(key)
                    && !timers
                        .iter()
                        .any(|entry| Rc::ptr_eq(&entry.view, view) && entry.timer == timer)
                {
                    timers.retain(|entry| !Rc::ptr_eq(&entry.view, view));
                    timers.push(ScrollTimer {
                        view: view.clone(),
                        timer,
                        deadline: now + Duration::from_millis(timer.delay_ms),
                    });
                }
            }
            for child in &node.children {
                sync(child, timers, seen, now);
            }
        }
        if let Some(layout) = &self.layout {
            let mut seen = HashSet::new();
            sync(&layout.root, &mut self.scroll_timers, &mut seen, now);
            self.scroll_timers
                .retain(|entry| seen.contains(&(Rc::as_ptr(&entry.view) as usize)));
        }
    }
}

impl Tui {
    pub fn new_alternate(
        terminal: impl Terminal + 'static,
        options: TuiOptions,
        alt_options: AltScreenOptions,
    ) -> Self {
        Self::new_alternate_at(terminal, options, alt_options, Instant::now())
    }

    /// Wheel acceleration reads event times as fractional milliseconds since `epoch`, so a caller
    /// that drives the screen with its own clock passes the start of that clock here.
    pub fn new_alternate_at(
        terminal: impl Terminal + 'static,
        options: TuiOptions,
        alt_options: AltScreenOptions,
        epoch: Instant,
    ) -> Self {
        let mut tui = Self::new(terminal, options);
        let environment = Environment::read();
        let wheel = WheelScrollAccelerator::new(
            alt_options.wheel_scroll_lines,
            alt_options
                .accelerate_wheel
                .unwrap_or_else(|| environment.accelerate_wheel()),
        );
        let document = component_handle(Container::default());
        let implicit = component_handle(ScrollView::new(
            erase_component(&document),
            ScrollViewOptions {
                follow: ScrollFollow::End,
                primary: true,
                ..Default::default()
            },
        ));
        let schedule = tui.schedule.clone();
        let host = tui.host();
        tui.alternate = Some(Alternate {
            implicit,
            document,
            layout_root: None,
            layout: None,
            options: alt_options,
            environment,
            active: false,
            previous: Rc::from([]),
            dimensions: (0, 0),
            redraws: 0,
            protocol: None,
            saved_capabilities: None,
            uploads: IndexMap::new(),
            view_render: Rc::new(move || schedule.request(super::RenderRequest::View)),
            wheel,
            epoch,
            mouse: MouseState::default(),
            selection: Selection::default(),
            search: None,
            end_indicator: None,
            flashes: AltScreenFlashContainer::new(Rc::new(move || host.request_render())),
            flash_timers: Vec::new(),
            scroll_timers: Vec::new(),
        });
        tui
    }

    pub fn is_alternate(&self) -> bool {
        self.alternate.is_some()
    }

    pub fn set_layout_root(&mut self, root: Option<LayoutComponent>) {
        if let Some(alt) = &mut self.alternate {
            if matches!((&alt.layout_root, &root), (None, None))
                || matches!((&alt.layout_root, &root), (Some(old), Some(new)) if Rc::ptr_eq(&old.component(), &new.component()))
            {
                return;
            }
            alt.layout_root = root;
            alt.layout = None;
            self.request_render();
        }
    }

    pub fn viewport_top(&self) -> Option<usize> {
        self.alternate
            .as_ref()
            .map(|alt| alt.primary().borrow().scroll_top())
    }

    pub fn is_following_output(&self) -> bool {
        self.alternate
            .as_ref()
            .is_some_and(|alt| alt.primary().borrow().is_following_end())
    }

    pub fn screen_lines(&self) -> Option<&Lines> {
        self.alternate.as_ref().map(|alt| &alt.previous)
    }

    pub fn alternate_full_redraw_count(&self) -> Option<usize> {
        self.alternate.as_ref().map(|alt| alt.redraws)
    }

    pub fn set_wheel_scroll_lines(&mut self, lines: WheelScrollLines) {
        if let Some(alt) = &mut self.alternate {
            alt.wheel.set_lines(lines);
        }
    }

    pub fn scroll_by(&mut self, lines: isize) {
        if let Some(alt) = &self.alternate {
            alt.primary().borrow_mut().scroll_by(lines);
            self.request_view_render();
        }
    }

    pub fn scroll_to_top(&mut self) {
        if let Some(alt) = &self.alternate {
            alt.primary().borrow_mut().scroll_to_start();
            self.request_view_render();
        }
    }

    pub fn scroll_to_bottom(&mut self) {
        if let Some(alt) = &self.alternate {
            alt.primary().borrow_mut().scroll_to_end();
            self.request_view_render();
        }
    }

    fn scroll_to_prompt(&mut self, direction: isize) {
        let Some(alt) = &self.alternate else { return };
        let Some(lines) = alt
            .layout
            .as_ref()
            .and_then(|frame| get_scroll_view_box(frame, alt.primary()))
            .and_then(|node| node.scroll_content_lines.as_ref())
        else {
            return;
        };
        let mut row = alt.primary().borrow().scroll_top() as isize + direction;
        while let Some(line) = lines.get(row as usize) {
            if line
                .strip_prefix("\x1b]133;A")
                .is_some_and(|rest| rest.starts_with('\x07') || rest.starts_with("\x1b\\"))
            {
                alt.primary()
                    .borrow_mut()
                    .scroll_to(row, Default::default());
                self.request_view_render();
                return;
            }
            row += direction;
        }
    }

    pub fn flash(&mut self, message: &str, duration_ms: Option<i64>) {
        self.flash_at(message, duration_ms, Instant::now());
    }

    pub fn flash_at(&mut self, message: &str, duration_ms: Option<i64>, now: Instant) {
        if let Some(alt) = &mut self.alternate {
            let timer = alt.flashes.flash(message, duration_ms);
            alt.flash_timers
                .push((timer.id, now + Duration::from_millis(timer.delay_ms)));
        }
    }

    pub fn next_viewport_deadline(&self) -> Option<Instant> {
        let alt = self.alternate.as_ref()?;
        alt.flash_timers
            .iter()
            .map(|(_, deadline)| *deadline)
            .chain(alt.scroll_timers.iter().map(|entry| entry.deadline))
            .chain(alt.selection.deadline())
            .min()
    }

    pub(super) fn update_viewport_timers(&mut self, now: Instant) {
        if let Some(alt) = &mut self.alternate {
            alt.sync_scroll_timers(now);
        }
    }

    pub fn service_viewport_timeout(&mut self, now: Instant) {
        if let Some(alt) = &mut self.alternate {
            alt.flash_timers.retain(|&(id, deadline)| {
                if now < deadline {
                    return true;
                }
                alt.flashes.expire(id);
                false
            });
            alt.scroll_timers.retain(|entry| {
                if now < entry.deadline {
                    return true;
                }
                entry
                    .view
                    .borrow_mut()
                    .expire_scrollbar(entry.timer.revision);
                false
            });
            alt.auto_scroll_selection(now);
        }
    }

    pub(super) fn reset_render_state(&mut self) {
        self.main.reset_render_state();
        if let Some(alt) = &mut self.alternate {
            alt.reset_render_state();
        }
    }

    pub(super) fn enter_alternate(&mut self) -> io::Result<()> {
        let Some(alt) = &mut self.alternate else {
            return Ok(());
        };
        alt.active = true;
        alt.flashes.dispose();
        alt.flash_timers.clear();
        alt.scroll_timers.clear();
        alt.mouse = MouseState::default();
        alt.selection = Selection::default();
        alt.uploads.clear();
        alt.reset_render_state();
        let caps = alt
            .options
            .capabilities
            .unwrap_or_else(|| self.images.borrow_mut().get_capabilities(&alt.environment));
        alt.protocol = caps.images;
        let mut actual = caps;
        if caps.images == Some(ImageProtocol::ITerm2) {
            alt.saved_capabilities = Some(caps);
            actual.images = None;
        }
        self.images.borrow_mut().set_capabilities(actual);
        let mouse = if !alt.options.mouse {
            ""
        } else if alt
            .options
            .button_motion_only
            .unwrap_or_else(|| alt.environment.multiplexer())
        {
            "\x1b[?1000h\x1b[?1002h\x1b[?1004h\x1b[?1006h"
        } else {
            "\x1b[?1000h\x1b[?1002h\x1b[?1003h\x1b[?1004h\x1b[?1006h"
        };
        if caps.images == Some(ImageProtocol::ITerm2) {
            self.invalidate();
        }
        self.terminal
            .write(&format!("{ENTER}{mouse}\x1b[2J\x1b[H\x1b[?25l"))
    }

    pub(super) fn before_alternate_stop(&mut self) -> io::Result<()> {
        let close = self.close_search();
        let Some(alt) = &mut self.alternate else {
            return close;
        };
        alt.set_scrollbar_hover(None);
        alt.stop_scrollbar_drag();
        alt.selection.stop_press();
        alt.mouse = MouseState::default();
        alt.flashes.dispose();
        alt.flash_timers.clear();
        alt.scroll_timers.clear();
        let screen = if alt.active {
            let delete = if alt.protocol == Some(ImageProtocol::Kitty) {
                delete_all_kitty_images()
            } else {
                ""
            };
            let mouse = if alt.options.mouse { DISABLE_MOUSE } else { "" };
            alt.uploads.clear();
            self.terminal
                .write(&format!("{SYNC}{delete}{mouse}\x1b[?7h{END_SYNC}"))
        } else {
            Ok(())
        };
        close.and(screen)
    }

    pub(super) fn leave_alternate(&mut self, preserve: bool) -> io::Result<()> {
        let Some(alt) = &mut self.alternate else {
            return Ok(());
        };
        if !alt.active {
            return Ok(());
        }
        alt.active = false;
        let restore = alt.saved_capabilities.take();
        let result = if preserve {
            self.terminal.write(concat!(
                "\x1b[?2026h",
                "\x1b[?1049l\x1b[?25h",
                "\x1b[?2026l"
            ))
        } else {
            let width = self.terminal.columns().max(1);
            let raw = self.render(width);
            let document = self
                .frame
                .prepare_base(raw, self.options.show_hardware_cursor);
            let mut buffer = String::from("\x1b[?2026h\x1b[?1049l\x1b[?7l");
            for (row, line) in document.iter().enumerate() {
                if row > 0 {
                    buffer.push_str("\r\n");
                }
                buffer.push_str("\r\x1b[2K");
                let line = line.replace(CURSOR_MARKER, "");
                if is_image_line(&line) {
                    buffer.push_str(&line);
                } else {
                    let line = format!("{}{SEGMENT_RESET}", normalize_terminal_output(&line));
                    if visible_width(&line) <= width {
                        buffer.push_str(&line);
                    } else {
                        buffer.push_str(&slice_by_column(&line, 0, width, true));
                    }
                }
            }
            buffer.push_str("\x1b[0m\x1b[?7h\r\n\x1b[?25h\x1b[?2026l");
            self.terminal.write(&buffer)
        };
        if let Some(caps) = restore {
            self.images.borrow_mut().set_capabilities(caps);
        }
        result
    }

    pub(super) fn draw_alternate(&mut self, reuse: bool, now: Instant) -> io::Result<()> {
        let Some(alt) = &mut self.alternate else {
            return Ok(());
        };
        if !alt.active {
            return Ok(());
        }
        let width = self.terminal.columns().max(1);
        let height = self.terminal.rows().max(1);
        let root = alt
            .layout_root
            .clone()
            .unwrap_or_else(|| alt.implicit.clone().into());
        let mut frame = render_layout_frame(
            &root,
            width,
            height,
            alt.view_render.clone(),
            &self.images,
            alt.layout
                .as_ref()
                .filter(|_| reuse)
                .map(|layout| &layout.render_cache),
        );
        if alt.refresh_search(&frame) {
            frame = render_layout_frame(
                &root,
                width,
                height,
                alt.view_render.clone(),
                &self.images,
                Some(&frame.render_cache),
            );
        }
        let base = self
            .frame
            .prepare_base(frame.lines.clone(), self.options.show_hardware_cursor);
        let base = alt.search_highlights(base, &frame);
        let base = alt.composite_end_indicator(base, &frame);
        let base = self.render_overlays(base, width, height);
        let Some(alt) = &mut self.alternate else {
            return Ok(());
        };
        let base = if base.len() > height {
            base[base.len() - height..].into()
        } else {
            base
        };
        let selected = alt.selection_highlight(base, &frame);
        let flashed = alt.composite_flashes(selected, width, height);
        let (screen, cursor) = self.frame.finish_width(flashed, height, Some(width));
        alt.write_frame(
            &mut *self.terminal,
            &self.images.borrow(),
            screen,
            cursor,
            (width, height),
            self.options.show_hardware_cursor,
        )?;
        alt.layout = Some(frame);
        alt.sync_scroll_timers(now);
        Ok(())
    }
}

impl Alternate {
    fn composite_end_indicator(&mut self, mut screen: Lines, frame: &LayoutFrame) -> Lines {
        self.end_indicator = None;
        let primary = frame.primary_scroll_view.as_ref().unwrap_or(&self.implicit);
        let scroll = primary.borrow();
        let Some(label) = self
            .options
            .scroll_to_end_indicator
            .as_ref()
            .filter(|_| scroll.follow_end() && !scroll.is_following_end())
        else {
            return screen;
        };
        drop(scroll);
        let Some(node) = get_scroll_view_box(frame, primary) else {
            return screen;
        };
        let clip = node.clip;
        if clip.height == 0 || clip.width == 0 {
            return screen;
        }
        let row = clip.y + clip.height as isize - 1;
        let Some(line) = screen.get(row as usize).filter(|line| !is_image_line(line)) else {
            return screen;
        };
        let text = truncate_to_width(&label(), clip.width, "", false);
        let column = clip.x as usize + (clip.width - visible_width(&text)) / 2;
        let right =
            get_scrollbar_geometry(node, false).map_or(clip.x as usize + clip.width, |g| g.column);
        let text = truncate_to_width(&text, right.saturating_sub(column), "", false);
        let width = visible_width(&text);
        if width != 0 {
            let composite = composite_tui_line(line, &text, column, width, frame.width);
            Rc::make_mut(&mut screen)[row as usize] = composite;
            self.end_indicator = Some(LayoutRect {
                x: column as isize,
                y: row,
                width,
                height: 1,
            });
        }
        screen
    }

    fn composite_flashes(&mut self, mut screen: Lines, width: usize, height: usize) -> Lines {
        let lines = self.flashes.render(width);
        for (row, line) in lines
            .iter()
            .skip(lines.len().saturating_sub(height))
            .enumerate()
        {
            let flash_width = visible_width(line).min(width);
            if flash_width != 0 {
                let composite =
                    composite_tui_line(&screen[row], line, width - flash_width, flash_width, width);
                Rc::make_mut(&mut screen)[row] = composite;
            }
        }
        screen
    }
}

impl Alternate {
    fn prepare_kitty_screen(
        &mut self,
        images: &felan_tui_core::terminal_image::TerminalImages,
        mut screen: Lines,
    ) -> (Lines, String) {
        let mut visible = HashSet::new();
        for row in 0..screen.len() {
            if !is_image_line(&screen[row]) {
                continue;
            }
            let Some(KittyImagePlacement {
                image_id,
                transmission_generation,
                transmission_bytes,
                estimated_decoded_bytes,
                replacement_line,
                ..
            }) = images.get_kitty_image_placement(&screen[row])
            else {
                continue;
            };
            visible.insert(image_id);
            let old = self.uploads.shift_remove(&image_id);
            self.uploads.insert(
                image_id,
                (
                    transmission_generation,
                    transmission_bytes,
                    estimated_decoded_bytes,
                ),
            );
            if old.is_some_and(|(generation, _, _)| generation == transmission_generation) {
                Rc::make_mut(&mut screen)[row] = replacement_line.into();
            }
        }
        let mut totals = (0, 0usize, 0u64);
        for (id, (_, bytes, decoded)) in &self.uploads {
            if !visible.contains(id) {
                totals.0 += 1;
                totals.1 = totals.1.saturating_add(*bytes);
                totals.2 = totals.2.saturating_add(*decoded);
            }
        }
        let mut deletion = String::new();
        self.uploads.retain(|id, (_, bytes, decoded)| {
            if visible.contains(id)
                || (totals.0 <= 16 && totals.1 <= 32 * 1024 * 1024 && totals.2 <= 64 * 1024 * 1024)
            {
                return true;
            }
            deletion.push_str(&delete_kitty_image(*id));
            totals.0 -= 1;
            totals.1 -= *bytes;
            totals.2 -= *decoded;
            false
        });
        (screen, deletion)
    }

    fn write_frame(
        &mut self,
        terminal: &mut dyn Terminal,
        images: &felan_tui_core::terminal_image::TerminalImages,
        screen: Lines,
        cursor: Option<(usize, usize)>,
        dimensions: (usize, usize),
        hardware: bool,
    ) -> io::Result<()> {
        let (width, height) = dimensions;
        let full = self.previous.is_empty() || self.dimensions != dimensions;
        let changed = |row| match (screen.get(row), self.previous.get(row)) {
            (Some(current), Some(old)) => !Rc::ptr_eq(current, old) && current != old,
            (None, None) => false,
            _ => true,
        };
        let row_changes: Vec<_> = (0..height).map(changed).collect();
        let is_image = |lines: &Lines, row| {
            lines
                .get(row)
                .is_some_and(|line: &Rc<str>| is_image_line(line))
        };
        let kitty = self.protocol == Some(ImageProtocol::Kitty);
        let image_anchors = (0..height).any(|row| {
            row_changes[row] && (is_image(&screen, row) || is_image(&self.previous, row))
        });
        let image_cells = !image_anchors
            && kitty
            && row_changes.contains(&true)
            && screen.iter().enumerate().any(|(row, line)| {
                is_image_line(line)
                    && images
                        .get_kitty_image_placement_rows(line)
                        .is_some_and(|covered| {
                            row_changes[row..row.saturating_add(covered).min(height)]
                                .contains(&true)
                        })
            });
        let image_redraw = image_anchors || image_cells;
        let had_uploads = !self.uploads.is_empty();
        let (prepared, evicted) = if (full || image_redraw) && kitty {
            self.prepare_kitty_screen(images, screen.clone())
        } else {
            (screen.clone(), String::new())
        };
        let mut buffer = String::from(SYNC);
        if full {
            self.redraws += 1;
            if kitty && had_uploads {
                buffer.push_str(delete_all_kitty_placements());
            } else {
                if kitty {
                    buffer.push_str(delete_all_kitty_images());
                }
                buffer.push_str("\x1b[2J");
            }
        } else if image_redraw {
            match self.protocol {
                Some(ImageProtocol::Kitty) => buffer.push_str(delete_all_kitty_placements()),
                Some(ImageProtocol::ITerm2) => buffer.push_str("\x1b[2J"),
                None => (),
            }
        }
        buffer.push_str(&evicted);
        let redraw_rows = || (0..height).filter(|&row| full || image_redraw || row_changes[row]);
        if (full || image_redraw) && kitty && screen.iter().any(|line| is_image_line(line)) {
            for row in redraw_rows() {
                let _ = write!(buffer, "\x1b[{};1H\x1b[2K", row + 1);
            }
            for need_image in [false, true] {
                for row in redraw_rows().filter(|&row| is_image(&prepared, row) == need_image) {
                    let line = prepared.get(row).map_or("", AsRef::as_ref);
                    let _ = write!(buffer, "\x1b[{};1H{line}", row + 1);
                }
            }
        } else {
            for row in redraw_rows() {
                let line = prepared.get(row).map_or("", AsRef::as_ref);
                let _ = write!(buffer, "\x1b[{};1H\x1b[2K{line}", row + 1);
            }
        }
        if let Some((row, col)) = cursor {
            let _ = write!(buffer, "\x1b[{};{}H", row + 1, col.min(width) + 1);
        }
        buffer.push_str(if cursor.is_some() && hardware {
            "\x1b[?25h"
        } else {
            "\x1b[?25l"
        });
        buffer.push_str(END_SYNC);
        terminal.write(&buffer)?;
        self.previous = screen;
        self.dimensions = dimensions;
        Ok(())
    }
}
