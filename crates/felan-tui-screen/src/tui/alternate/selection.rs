use std::{
    io,
    rc::Rc,
    time::{Duration, Instant},
};

use base64::{Engine as _, engine::general_purpose::STANDARD};
use felan_tui_core::{
    Lines, MouseEventType,
    terminal_image::is_image_line,
    utils::{
        extract_ansi_code, get_grapheme_cell_range, get_osc8_link_at_column, get_word_segmenter,
        slice_by_column, strip_terminal_sequences, visible_width,
    },
};
use felan_tui_widgets::{
    LayoutBox, LayoutFrame, ScrollViewHandle, get_scroll_view_box, get_scroll_views_at,
};

use super::{
    Alternate, Tui,
    mouse::{MULTI_CLICK_TIME, RawMouse},
};

const AUTOSCROLL_INTERVAL: Duration = Duration::from_millis(50);

#[derive(Clone)]
struct Point {
    row: isize,
    col: usize,
    boundary: bool,
    view: Option<ScrollViewHandle>,
}

type Range = (Point, Point);

impl Point {
    fn same_view(&self, other: &Self) -> bool {
        match (&self.view, &other.view) {
            (Some(a), Some(b)) => Rc::ptr_eq(a, b),
            (None, None) => true,
            _ => false,
        }
    }

    fn coords(&self) -> (isize, usize) {
        (self.row, self.col)
    }
}

#[derive(Default)]
enum Granularity {
    #[default]
    Character,
    Word,
    Line,
}

struct Autoscroll {
    x: isize,
    y: isize,
    direction: isize,
    deadline: Instant,
}

#[derive(Default)]
pub(super) struct Selection {
    range: Option<Range>,
    granularity: Granularity,
    initial: Option<Range>,
    last_click: Option<(Range, Instant, usize)>,
    autoscroll: Option<Autoscroll>,
    pressed: bool,
    pressed_url: Option<String>,
    dragged: bool,
}

impl Selection {
    pub(super) fn deadline(&self) -> Option<Instant> {
        self.autoscroll.as_ref().map(|state| state.deadline)
    }

    pub(super) fn stop_press(&mut self) {
        self.pressed = false;
        self.autoscroll = None;
    }

    pub(super) fn clear(&mut self) {
        self.stop_press();
        self.range = None;
        self.granularity = Granularity::Character;
        self.initial = None;
        self.pressed_url = None;
        self.dragged = false;
    }

    pub(super) fn reset(&mut self) {
        self.clear();
        self.last_click = None;
    }

    pub(super) fn focus_out(&mut self) -> bool {
        let changed = self.pressed && self.bounds().is_some();
        if self.pressed {
            self.clear();
        }
        self.pressed_url = None;
        self.dragged = false;
        self.last_click = None;
        changed
    }

    fn bounds(&self) -> Option<(&Point, &Point)> {
        let (anchor, focus) = self.range.as_ref()?;
        if !anchor.same_view(focus) || anchor.coords() == focus.coords() {
            return None;
        }
        if anchor.coords() < focus.coords() {
            Some((anchor, focus))
        } else {
            Some((focus, anchor))
        }
    }

    fn click_count(&mut self, word: Option<&Range>, now: Instant) -> usize {
        let count = word
            .and_then(|(start, end)| {
                let ((old_start, old_end), time, count) = self.last_click.as_ref()?;
                (start.same_view(old_start)
                    && start.coords() == old_start.coords()
                    && end.col == old_end.col
                    && now.saturating_duration_since(*time) <= MULTI_CLICK_TIME)
                    .then_some(count % 3 + 1)
            })
            .unwrap_or(1);
        self.last_click = word.map(|range| (range.clone(), now, count));
        count
    }
}

fn bounds(rect: &LayoutBox, height: usize) -> (isize, isize) {
    (
        rect.rect.y.max(rect.clip.y).max(0),
        (rect.rect.y + rect.rect.height as isize - 1)
            .min(rect.clip.y + rect.clip.height as isize - 1)
            .min(height as isize - 1),
    )
}

impl Alternate {
    fn scroll_point(
        &self,
        view: &ScrollViewHandle,
        x: isize,
        y: isize,
        height: usize,
    ) -> Option<Point> {
        let node = get_scroll_view_box(self.layout.as_ref()?, view)?;
        let (top, bottom) = bounds(node, height);
        if bottom < top {
            return None;
        }
        let visible = y.clamp(top, bottom);
        let max_row = node
            .scroll_content_lines
            .as_ref()
            .map_or(0, |lines| lines.len().saturating_sub(1)) as isize;
        let row = (view.borrow().scroll_top() as isize + visible - node.rect.y).clamp(0, max_row);
        let col = (x - node.rect.x).clamp(0, node.rect.width.saturating_sub(1) as isize) as usize;
        Some(Point {
            row,
            col,
            boundary: false,
            view: Some(view.clone()),
        })
    }

    fn point(
        &self,
        raw: RawMouse,
        view: Option<&ScrollViewHandle>,
        width: usize,
        height: usize,
    ) -> Point {
        view.and_then(|view| self.scroll_point(view, raw.x, raw.y, height))
            .unwrap_or_else(|| Point {
                row: raw.y.clamp(0, height as isize - 1),
                col: raw.x.clamp(0, width as isize - 1) as usize,
                boundary: false,
                view: None,
            })
    }

    fn source(&self, point: &Point) -> Option<&Lines> {
        match &point.view {
            None => Some(&self.previous),
            Some(view) => get_scroll_view_box(self.layout.as_ref()?, view)?
                .scroll_content_lines
                .as_ref(),
        }
    }

    fn source_line(&self, point: &Point) -> &str {
        self.source(point)
            .and_then(|lines| lines.get(point.row as usize))
            .map_or("", AsRef::as_ref)
    }

    fn word(&self, point: &Point) -> Option<Range> {
        let line = strip_terminal_sequences(self.source_line(point));
        let mut start = 0;
        let segments: Vec<_> = get_word_segmenter(&line)
            .map(|part| {
                let end = start + visible_width(part.segment);
                let joiner = matches!(part.segment, "/" | "-" | "+" | "\\" | "~" | "_" | ".");
                let result = (start..end, part.is_word_like || joiner, joiner);
                start = end;
                result
            })
            .collect();
        let hit = segments
            .iter()
            .position(|(range, _, _)| range.contains(&point.col))?;
        let can_join = |left: usize, right: usize| {
            segments[left].1 && segments[right].1 && (segments[left].2 || segments[right].2)
        };
        let mut left = hit;
        let mut right = hit;
        while left > 0 && can_join(left - 1, left) {
            left -= 1;
        }
        while right + 1 < segments.len() && can_join(right, right + 1) {
            right += 1;
        }
        Some((
            Point {
                col: segments[left].0.start,
                ..point.clone()
            },
            Point {
                col: segments[right].0.end,
                boundary: true,
                ..point.clone()
            },
        ))
    }

    fn line_selection(&self, point: &Point) -> Range {
        (
            Point {
                col: 0,
                ..point.clone()
            },
            Point {
                col: visible_width(self.source_line(point)),
                boundary: true,
                ..point.clone()
            },
        )
    }

    fn update_selection_focus(&mut self, point: Point) {
        if let Some(initial) = &self.selection.initial {
            let range = match self.selection.granularity {
                Granularity::Character => None,
                Granularity::Word => self.word(&point),
                Granularity::Line => Some(self.line_selection(&point)),
            };
            if let Some((start, end)) = range {
                self.selection.range = if start.coords() < initial.0.coords() {
                    Some((initial.1.clone(), start))
                } else {
                    Some((initial.0.clone(), end))
                };
            }
        } else if let Some((_, focus)) = &mut self.selection.range {
            *focus = point;
        }
    }

    fn update_selection_autoscroll(&mut self, raw: RawMouse, height: usize, now: Instant) {
        let target = self
            .selection
            .range
            .as_ref()
            .and_then(|(anchor, _)| anchor.view.as_ref())
            .and_then(|view| get_scroll_view_box(self.layout.as_ref()?, view));
        let Some(node) = target.filter(|node| node.rect.height > 0 && node.clip.height > 0) else {
            self.selection.autoscroll = None;
            return;
        };
        let (top, bottom) = bounds(node, height);
        let direction = if raw.y <= top {
            -1
        } else if raw.y >= bottom {
            1
        } else {
            0
        };
        if direction == 0 {
            self.selection.autoscroll = None;
        } else {
            let deadline = self
                .selection
                .deadline()
                .unwrap_or(now + AUTOSCROLL_INTERVAL);
            self.selection.autoscroll = Some(Autoscroll {
                x: raw.x,
                y: raw.y,
                direction,
                deadline,
            });
        }
    }

    pub(super) fn auto_scroll_selection(&mut self, now: Instant) {
        let Some(state) = self
            .selection
            .autoscroll
            .as_mut()
            .filter(|state| now >= state.deadline)
        else {
            return;
        };
        let Some(view) = self
            .selection
            .range
            .as_ref()
            .and_then(|(anchor, _)| anchor.view.as_ref())
        else {
            self.selection.autoscroll = None;
            return;
        };
        if view.borrow_mut().scroll_by(state.direction) == state.direction {
            self.selection.autoscroll = None;
            return;
        }
        let (x, y) = (state.x, state.y);
        state.deadline = now + AUTOSCROLL_INTERVAL;
        if let Some(point) = self.scroll_point(view, x, y, self.dimensions.1.max(1)) {
            self.update_selection_focus(point);
        }
        (self.view_render)();
    }

    fn active_selection_text(&self) -> Option<String> {
        let (start, end) = self.selection.bounds()?;
        let lines = self.source(start)?;
        let mut result = String::new();
        for row in start.row..=end.row {
            if row != start.row {
                result.push('\n');
            }
            let line = lines.get(row as usize).map_or("", AsRef::as_ref);
            let (left, right) = selection_columns(line, row, (start, end), 0, visible_width(line));
            let text = slice_by_column(line, left, right.saturating_sub(left), true);
            result.push_str(
                strip_terminal_sequences(&text).trim_end_matches(super::search::whitespace),
            );
        }
        (!result.is_empty()).then_some(result)
    }

    pub(super) fn selection_highlight(&self, mut screen: Lines, frame: &LayoutFrame) -> Lines {
        let Some((start, end)) = self.selection.bounds() else {
            return screen;
        };
        let (start, end, top, bottom, left, right) = if let Some(view) = &start.view {
            let Some(node) = get_scroll_view_box(frame, view) else {
                return screen;
            };
            let (top, bottom) = bounds(node, screen.len());
            let left = node.rect.x.max(node.clip.x).max(0) as usize;
            let right = (frame.width as isize)
                .min(node.rect.x + node.rect.width as isize)
                .min(node.clip.x + node.clip.width as isize)
                .max(0) as usize;
            let scroll_top = view.borrow().scroll_top() as isize;
            let translate = |point: &Point| Point {
                row: node.rect.y + point.row - scroll_top,
                col: (node.rect.x + point.col as isize).max(0) as usize,
                ..point.clone()
            };
            (translate(start), translate(end), top, bottom, left, right)
        } else {
            (
                start.clone(),
                end.clone(),
                0,
                screen.len() as isize - 1,
                0,
                frame.width,
            )
        };
        for row in start.row.max(top)..=end.row.min(bottom) {
            let line = &screen[row as usize];
            if is_image_line(line) {
                continue;
            }
            let (first, last) = selection_columns(line, row, (&start, &end), left, right);
            if last <= first {
                continue;
            }
            let before = slice_by_column(line, 0, first, true);
            let selected = slice_by_column(line, first, last - first, true);
            let after = slice_by_column(line, last, visible_width(line).saturating_sub(last), true);
            let line = format!("{before}{}{after}", invert(&selected));
            Rc::make_mut(&mut screen)[row as usize] = line.into();
        }
        screen
    }
}

fn selection_columns(
    line: &str,
    row: isize,
    selection: (&Point, &Point),
    min: usize,
    max: usize,
) -> (usize, usize) {
    let (a, b) = selection;
    let width = visible_width(line);
    let start = if row == a.row {
        get_grapheme_cell_range(line, a.col).map_or(a.col.min(width), |r| r.start)
    } else {
        min
    };
    let end = if row != b.row {
        width
    } else if b.boundary {
        b.col.min(width)
    } else {
        get_grapheme_cell_range(line, b.col).map_or((b.col + 1).min(width), |r| r.end)
    };
    (min.max(start), max.min(end))
}

fn invert(mut text: &str) -> String {
    let mut result = String::from("\x1b[7m");
    while let Some(index) = text.find('\x1b') {
        result.push_str(&text[..index]);
        text = &text[index..];
        if let Some(ansi) = extract_ansi_code(text, 0) {
            result.push_str(ansi.code);
            if ansi.code.ends_with('m') {
                result.push_str("\x1b[7m");
            }
            text = &text[ansi.code.len()..];
        } else {
            result.push('\x1b');
            text = &text[1..];
        }
    }
    result.push_str(text);
    result.push_str("\x1b[27m");
    result
}

impl Tui {
    pub fn copy_on_select(&self) -> bool {
        self.alternate
            .as_ref()
            .is_some_and(|alt| alt.options.copy_on_select)
    }

    pub fn set_copy_on_select(&mut self, enabled: bool) {
        if let Some(alt) = &mut self.alternate {
            alt.options.copy_on_select = enabled;
        }
    }

    pub fn reset_text_selection(&mut self) {
        if let Some(alt) = &mut self.alternate {
            alt.selection.reset();
        }
    }

    pub fn has_active_selection(&self) -> bool {
        self.alternate
            .as_ref()
            .and_then(Alternate::active_selection_text)
            .is_some()
    }

    pub fn copy_active_selection_to_clipboard(&mut self) -> io::Result<bool> {
        self.copy_active_selection_at(Instant::now())
    }

    fn copy_active_selection_at(&mut self, now: Instant) -> io::Result<bool> {
        let Some(alt) = &self.alternate else {
            return Ok(false);
        };
        let Some(text) = alt.active_selection_text() else {
            return Ok(false);
        };
        if let Some(copy) = &alt.options.copy_selection {
            if let Err(message) = copy(&text) {
                self.flash_at(message.as_deref().unwrap_or("Copy failed"), Some(5000), now);
                return Ok(false);
            }
        } else {
            self.terminal
                .write(&format!("\x1b]52;c;{}\x07", STANDARD.encode(text)))?;
        }
        self.flash_at("Copied!", None, now);
        Ok(true)
    }

    pub(super) fn handle_selection_mouse(&mut self, raw: RawMouse, now: Instant) -> io::Result<()> {
        let button = raw.button & 3;
        if button != 0 && !(raw.release && button == 3) {
            return Ok(());
        }
        let width = self.terminal.columns().max(1);
        let height = self.terminal.rows().max(1);
        let has_overlay = self.has_overlay();
        let Some(alt) = &mut self.alternate else {
            return Ok(());
        };
        if raw.release || raw.button & 32 != 0 {
            if !alt.selection.pressed {
                return Ok(());
            }
            let Some((anchor, _)) = &alt.selection.range else {
                return Ok(());
            };
            let point = alt.point(raw, anchor.view.as_ref(), width, height);
            if raw.release {
                alt.selection.stop_press();
                alt.update_selection_focus(point.clone());
                let click = !alt.selection.dragged
                    && alt.selection.range.as_ref().is_some_and(|(anchor, _)| {
                        anchor.same_view(&point) && anchor.coords() == point.coords()
                    });
                let url = alt.selection.pressed_url.take().filter(|_| click);
                if let Some((url, open)) = url.zip(alt.options.open_url.as_ref()) {
                    alt.selection.range = None;
                    open(&url);
                    self.request_render();
                    return Ok(());
                }
                if click {
                    let mut event = raw.to_event(MouseEventType::Click, width, height);
                    event.click_count = Some(
                        alt.selection
                            .last_click
                            .as_ref()
                            .map_or(1, |(_, _, count)| *count),
                    );
                    let (_, result) = self.dispatch_viewport_mouse(event);
                    if let Some(result) = result {
                        let render = self.apply_mouse_dispatch(event, result);
                        if let Some(alt) = &mut self.alternate {
                            alt.selection.clear();
                        }
                        if render {
                            self.request_render();
                        }
                        return Ok(());
                    }
                }
                if self.copy_on_select() {
                    self.copy_active_selection_at(now)?;
                }
                self.request_render();
            } else {
                alt.selection.dragged = true;
                alt.selection.last_click = None;
                alt.selection.pressed_url = None;
                alt.update_selection_focus(point);
                alt.update_selection_autoscroll(raw, height, now);
                self.request_render();
            }
            return Ok(());
        }
        let view = alt
            .layout
            .as_ref()
            .filter(|_| !has_overlay)
            .and_then(|frame| get_scroll_views_at(frame, raw.x, raw.y).into_iter().next());
        let anchor = alt.point(raw, view, width, height);
        let word = alt.word(&anchor);
        let count = alt.selection.click_count(word.as_ref(), now);
        let range = match count {
            2 => word,
            3 => Some(alt.line_selection(&anchor)),
            _ => None,
        };
        alt.selection.pressed_url = if range.is_none() {
            let row = raw.y.clamp(0, height as isize - 1) as usize;
            let column = raw.x.clamp(0, width as isize - 1) as usize;
            alt.previous
                .get(row)
                .and_then(|line| get_osc8_link_at_column(line, column))
                .map(str::to_owned)
        } else {
            None
        };
        alt.selection.granularity = match count {
            2 => Granularity::Word,
            3 => Granularity::Line,
            _ => Granularity::Character,
        };
        alt.selection.range = Some(range.clone().unwrap_or_else(|| (anchor.clone(), anchor)));
        alt.selection.initial = range;
        alt.selection.autoscroll = None;
        alt.selection.pressed = true;
        alt.selection.dragged = false;
        self.request_render();
        Ok(())
    }
}
