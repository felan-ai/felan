use std::{cell::RefCell, collections::BTreeMap, io, ops::Range, rc::Rc};

use felan_tui_core::{
    Component, Focusable, Lines, component_handle, erase_component, lines,
    terminal_image::is_image_line,
    utils::{
        extract_ansi_code, get_grapheme_segmenter, slice_by_column, strip_terminal_sequences,
        truncate_to_width, visible_width,
    },
};
use felan_tui_editor::{Input, InputOptions};
use felan_tui_input::get_keybindings;
use felan_tui_widgets::{
    LayoutFrame, ScrollViewScrollToOptions, Style, get_scroll_view_box, get_scrollbar_geometry,
};
use regex::RegexBuilder;

use super::{Alternate, ButtonStyle, Tui};
use crate::{OverlayAnchor, OverlayHandle, OverlayMargin, OverlayOptions, SizeValue};

#[derive(Clone, Copy, PartialEq, Eq)]
struct Segment {
    row: usize,
    start: usize,
    end: usize,
}

struct Span {
    cells: Segment,
    text: Range<usize>,
    linear: bool,
}

#[derive(Default)]
struct SearchIndex {
    source: Option<Lines>,
    text: String,
    spans: Vec<Span>,
    query: String,
    matches: Vec<Vec<Segment>>,
}

pub(super) fn whitespace(c: char) -> bool {
    matches!(c, '\t'..='\r' | ' ' | '\u{a0}' | '\u{1680}' | '\u{2000}'..='\u{200a}' | '\u{2028}' | '\u{2029}' | '\u{202f}' | '\u{205f}' | '\u{3000}' | '\u{feff}')
}

impl SearchIndex {
    fn add_span(&mut self, text: &str, cells: Segment, linear: bool, separator: &mut bool) {
        if *separator && !self.text.is_empty() {
            self.text.push(' ');
        }
        *separator = false;
        let start = self.text.len();
        self.text.push_str(text);
        self.spans.push(Span {
            cells,
            text: start..self.text.len(),
            linear,
        });
    }

    fn rebuild(&mut self, source: &Lines) {
        self.text.clear();
        self.spans.clear();
        let mut separator = false;
        for (row, line) in source.iter().enumerate() {
            let line = strip_terminal_sequences(line);
            let mut start = 0;
            if line.bytes().all(|b| (b' '..=b'~').contains(&b)) {
                for part in line.split(' ') {
                    if !part.is_empty() {
                        self.add_span(
                            part,
                            Segment {
                                row,
                                start,
                                end: start + part.len(),
                            },
                            true,
                            &mut separator,
                        );
                    }
                    separator = true;
                    start += part.len() + 1;
                }
            } else {
                for part in get_grapheme_segmenter(&line) {
                    let end = start + visible_width(part);
                    if part.chars().all(whitespace) {
                        separator = true;
                    } else {
                        self.add_span(part, Segment { row, start, end }, false, &mut separator);
                    }
                    start = end;
                }
            }
            separator = true;
        }
        self.source = Some(source.clone());
    }

    fn search(&mut self, lines: &Lines, query: &str) -> bool {
        let source_changed = self
            .source
            .as_ref()
            .is_none_or(|old| !Rc::ptr_eq(old, lines) && old != lines);
        let query = query
            .split(whitespace)
            .filter(|word| !word.is_empty())
            .collect::<Vec<_>>()
            .join(" ");
        if !source_changed && query == self.query {
            return false;
        }
        if source_changed {
            self.rebuild(lines);
        }
        self.query = query;
        self.matches.clear();
        if self.query.is_empty() {
            return true;
        }
        let Ok(expression) = RegexBuilder::new(&regex::escape(&self.query))
            .case_insensitive(true)
            .build()
        else {
            return true;
        };
        let mut spans = self.spans.iter().peekable();
        for found in expression.find_iter(&self.text) {
            while spans
                .peek()
                .is_some_and(|span| span.text.end <= found.start())
            {
                spans.next();
            }
            let mut segments: Vec<Segment> = Vec::new();
            for span in spans
                .clone()
                .take_while(|span| span.text.start < found.end())
            {
                let mut cell = span.cells;
                if span.linear {
                    cell.end = cell.start + found.end().min(span.text.end) - span.text.start;
                    cell.start += found.start().saturating_sub(span.text.start);
                }
                if let Some(previous) = segments
                    .last_mut()
                    .filter(|previous| previous.row == cell.row && cell.start <= previous.end)
                {
                    previous.end = previous.end.max(cell.end);
                } else {
                    segments.push(cell);
                }
            }
            if !segments.is_empty() {
                self.matches.push(segments);
            }
        }
        true
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Query,
    Previous,
    Next,
    Retain,
}

pub(super) struct Search {
    component: Rc<RefCell<SearchComponent>>,
    overlay: OverlayHandle,
    index: SearchIndex,
    query: String,
    selected: Option<usize>,
    key: Option<(usize, usize, usize, usize)>,
    anchor_row: usize,
    mode: Mode,
}

struct SearchComponent {
    input: Input,
    style: ButtonStyle,
    result: Option<usize>,
    count: usize,
    previous: Range<usize>,
    next: Range<usize>,
    hovered: Option<isize>,
}

impl SearchComponent {
    fn new(style: ButtonStyle) -> Self {
        Self {
            input: Input::new(InputOptions {
                prompt: " ".into(),
                placeholder: "Find in transcript".into(),
                placeholder_style: Rc::new(|text| format!("\x1b[2m{text}\x1b[22m")),
            }),
            style,
            result: None,
            count: 0,
            previous: 0..0,
            next: 0..0,
            hovered: None,
        }
    }

    fn direction_at(&self, row: isize, column: usize) -> Option<isize> {
        if row != 2 {
            None
        } else if self.previous.contains(&column) {
            Some(-1)
        } else if self.next.contains(&column) {
            Some(1)
        } else {
            None
        }
    }
}

impl Component for SearchComponent {
    fn handles_input(&self) -> bool {
        true
    }
    fn handle_input(&mut self, data: &str) {
        self.input.handle_input(data);
    }
    fn invalidate(&mut self) {
        self.input.invalidate();
    }
    fn focusable(&mut self) -> Option<&mut dyn Focusable> {
        self.input.focusable()
    }

    fn render(&mut self, width: usize) -> Lines {
        let width = width.max(1);
        let inner = width.saturating_sub(2);
        let binding = |name| {
            get_keybindings()
                .read()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .get_keys(name)
                .first()
                .map_or_else(
                    || "Unbound".to_owned(),
                    |key| {
                        key.split('+')
                            .map(|part| {
                                if cfg!(target_os = "macos") && part.eq_ignore_ascii_case("alt") {
                                    return "Option".to_owned();
                                }
                                let mut chars = part.chars();
                                chars
                                    .next()
                                    .into_iter()
                                    .flat_map(char::to_uppercase)
                                    .chain(chars)
                                    .collect::<String>()
                            })
                            .collect::<Vec<_>>()
                            .join("+")
                    },
                )
        };
        let result = if self.input.value().is_empty() {
            String::new()
        } else if self.count == 0 {
            "No matches".into()
        } else {
            format!("{}/{}", self.result.map_or(0, |i| i + 1), self.count)
        };
        let result = truncate_to_width(&result, inner.saturating_sub(3), "", false);
        let result_text = if result.is_empty() {
            String::new()
        } else {
            format!("\x1b[2m {result} \x1b[22m")
        };
        let input_width = inner.saturating_sub(visible_width(&result_text));
        let input = self.input.render(input_width.max(1));
        let input = truncate_to_width(
            input.first().map_or("", AsRef::as_ref),
            input_width,
            "",
            false,
        );
        let input_padding = " ".repeat(input_width.saturating_sub(visible_width(&input)));
        let previous_full = format!("↑ {}", binding("tui.altScreen.searchPrevious"));
        let next_full = format!("↓ {}", binding("tui.altScreen.searchNext"));
        let full = visible_width(&previous_full) + visible_width(" · ") + visible_width(&next_full);
        let available = inner.saturating_sub(3);
        let (previous, next, separator, controls) = if full <= available {
            (previous_full.as_str(), next_full.as_str(), " · ", full)
        } else {
            ("↑", "↓", " ", 3)
        };
        let show = controls <= available;
        let (buttons, left, right) = if show {
            let rendered = format!(
                "{}{}{}",
                (self.style)(previous, self.hovered == Some(-1)),
                separator,
                (self.style)(next, self.hovered == Some(1))
            );
            let right = usize::from(!rendered.is_empty() && inner > controls + 2);
            let left = inner.saturating_sub(controls + 2 + right);
            let start = left + 2;
            self.previous = start..start + visible_width(previous);
            let start = self.previous.end + visible_width(separator);
            self.next = start..start + visible_width(next);
            (
                if rendered.is_empty() {
                    rendered
                } else {
                    format!(" {rendered} ")
                },
                left,
                right,
            )
        } else {
            self.previous = 0..0;
            self.next = 0..0;
            (String::new(), inner, 0)
        };
        if width == 1 {
            return lines(["┌", "│", "└"]);
        }
        lines([
            format!("┌{}┐", "─".repeat(inner)),
            format!("│{input}{input_padding}{result_text}│"),
            format!("└{}{buttons}{}┘", "─".repeat(left), "─".repeat(right)),
        ])
    }
}

impl Tui {
    pub(super) fn toggle_search(&mut self) -> io::Result<()> {
        let Some(alt) = &self.alternate else {
            return Ok(());
        };
        if alt.search.is_some() {
            return self.close_search();
        }
        let component = component_handle(SearchComponent::new(
            alt.options.search_navigation_button_style.clone(),
        ));
        let anchor_row = alt.primary().borrow().scroll_top();
        let overlay = self.show_overlay(
            erase_component(&component),
            OverlayOptions {
                anchor: OverlayAnchor::TopRight,
                width: Some(SizeValue::Percent(40.0)),
                min_width: Some(32),
                margin: OverlayMargin::all(1),
                ..Default::default()
            },
        )?;
        if let Some(alt) = &mut self.alternate {
            alt.search = Some(Search {
                component,
                overlay,
                index: SearchIndex::default(),
                query: String::new(),
                selected: None,
                key: None,
                anchor_row,
                mode: Mode::Query,
            });
        }
        Ok(())
    }

    pub(in crate::tui) fn close_search(&mut self) -> io::Result<()> {
        if let Some(search) = self.alternate.as_mut().and_then(|alt| alt.search.take()) {
            search.overlay.hide(self)?;
        }
        Ok(())
    }

    pub(in crate::tui) fn is_search_focused(&self) -> bool {
        self.alternate
            .as_ref()
            .and_then(|alt| alt.search.as_ref())
            .is_some_and(|search| search.overlay.is_focused(self))
    }

    pub(in crate::tui) fn update_search_query(&mut self) {
        let Some(alt) = &mut self.alternate else {
            return;
        };
        let top = alt.primary().borrow().scroll_top();
        let Some(search) = &mut alt.search else {
            return;
        };
        let mut component = search.component.borrow_mut();
        let query = component.input.value();
        if query == search.query {
            return;
        }
        search.anchor_row = search
            .selected
            .and_then(|index| search.index.matches.get(index))
            .and_then(|segments| segments.first())
            .map_or(top, |segment| segment.row);
        search.query = query.to_owned();
        search.mode = Mode::Query;
        component.result = None;
        component.count = 0;
        drop(component);
        self.request_render();
    }

    pub(super) fn navigate_search(&mut self, direction: isize) {
        if let Some(search) = self
            .alternate
            .as_mut()
            .and_then(|alt| alt.search.as_mut())
            .filter(|search| !search.query.is_empty())
        {
            search.mode = if direction < 0 {
                Mode::Previous
            } else {
                Mode::Next
            };
            self.request_render();
        }
    }

    pub(super) fn search_hover(&self, pointer: Option<(isize, isize)>) -> Option<isize> {
        let search = self.alternate.as_ref()?.search.as_ref()?;
        let direction = pointer.and_then(|(x, y)| {
            let bounds = search.overlay.bounds(self)?;
            let row = y - bounds.row as isize;
            let col = x - bounds.col as isize;
            (row >= 0 && row < bounds.height as isize && col >= 0 && col < bounds.width as isize)
                .then(|| search.component.borrow().direction_at(row, col as usize))
                .flatten()
        });
        let mut component = search.component.borrow_mut();
        if component.hovered != direction {
            component.hovered = direction;
            self.request_render();
        }
        direction
    }
}

fn key(segments: &[Segment]) -> Option<(usize, usize, usize, usize)> {
    Some((
        segments.first()?.row,
        segments.first()?.start,
        segments.last()?.row,
        segments.last()?.end,
    ))
}

impl Alternate {
    pub(super) fn refresh_search(&mut self, frame: &LayoutFrame) -> bool {
        let Some(search) = &mut self.search else {
            return false;
        };
        let scroll = frame.primary_scroll_view.as_ref().unwrap_or(&self.implicit);
        let Some(source) = get_scroll_view_box(frame, scroll)
            .and_then(|node| node.scroll_content_lines.as_ref())
            .filter(|_| !search.query.trim_matches(whitespace).is_empty())
        else {
            search.selected = None;
            search.key = None;
            search.mode = Mode::Retain;
            let mut component = search.component.borrow_mut();
            component.result = None;
            component.count = 0;
            return false;
        };
        let changed = search.index.search(source, &search.query);
        let reveal = search.mode != Mode::Retain;
        if !changed && !reveal {
            return false;
        }
        let matches = &search.index.matches;
        let len = matches.len();
        let exact = if changed {
            search
                .key
                .and_then(|selected| matches.iter().position(|m| key(m) == Some(selected)))
        } else {
            search.selected
        };
        let index = if len == 0 {
            None
        } else {
            let base = exact.or_else(|| search.selected.map(|i| i.min(len - 1)));
            Some(match search.mode {
                Mode::Query => {
                    let i = matches.partition_point(|m| m[0].row < search.anchor_row);
                    if i == len { 0 } else { i }
                }
                Mode::Previous => base.map_or(len - 1, |i| (i + len - 1) % len),
                Mode::Next => base.map_or(0, |i| (i + 1) % len),
                Mode::Retain => base.unwrap_or(0),
            })
        };
        search.selected = index;
        search.key = index.and_then(|i| key(&matches[i]));
        search.mode = Mode::Retain;
        let mut component = search.component.borrow_mut();
        component.result = index;
        component.count = len;
        let Some((first, _, last, _)) = search.key.filter(|_| reveal) else {
            return false;
        };
        let mut view = scroll.borrow_mut();
        let height = view.viewport_height();
        if height == 0 {
            return false;
        }
        let before = view.scroll_top();
        let target = if first < before || last >= before + height {
            first as isize - (height / 3) as isize
        } else {
            before as isize
        };
        view.scroll_to(
            target,
            ScrollViewScrollToOptions {
                disable_follow: true,
            },
        );
        view.scroll_top() != before
    }

    pub(super) fn search_highlights(&self, mut screen: Lines, frame: &LayoutFrame) -> Lines {
        let Some(search) = &self.search else {
            return screen;
        };
        let Some(selected) = search.selected else {
            return screen;
        };
        let view = frame.primary_scroll_view.as_ref().unwrap_or(&self.implicit);
        let Some(node) = get_scroll_view_box(frame, view) else {
            return screen;
        };
        let min_row = node.rect.y.max(node.clip.y).max(0);
        let max_row = (screen.len() as isize)
            .min(node.rect.y + node.rect.height as isize)
            .min(node.clip.y + node.clip.height as isize);
        let min_col = node.rect.x.max(node.clip.x).max(0);
        let max_col = (frame.width as isize)
            .min(node.rect.x + node.rect.width as isize)
            .min(node.clip.x + node.clip.width as isize)
            .min(
                get_scrollbar_geometry(node, false)
                    .map_or(isize::MAX, |geometry| geometry.column as isize),
            );
        let top = view.borrow().scroll_top() as isize;
        let min_content = top + min_row - node.rect.y;
        let max_content = top + max_row - node.rect.y - 1;
        let mut ranges = BTreeMap::<usize, Vec<(usize, usize, bool)>>::new();
        let matches = &search.index.matches;
        let first = matches.partition_point(|m| (m[m.len() - 1].row as isize) < min_content);
        for (index, segments) in matches
            .iter()
            .enumerate()
            .skip(first)
            .take_while(|(_, m)| m[0].row as isize <= max_content)
        {
            for segment in segments {
                let row = node.rect.y + segment.row as isize - top;
                let start = min_col.max(node.rect.x + segment.start as isize);
                let end = max_col.min(node.rect.x + segment.end as isize);
                if (min_row..max_row).contains(&row) && end > start {
                    ranges.entry(row as usize).or_default().push((
                        start as usize,
                        end as usize,
                        index == selected,
                    ));
                }
            }
        }
        for (row, mut ranges) in ranges {
            let mut line = screen[row].clone();
            if is_image_line(&line) {
                continue;
            }
            let width = visible_width(&line);
            ranges.sort_by_key(|r| std::cmp::Reverse(r.0));
            for (start, end, current) in ranges {
                let (start, end) = (start.min(width), end.min(width));
                if end <= start {
                    continue;
                }
                let before = slice_by_column(&line, 0, start, true);
                let highlight = slice_by_column(&line, start, end - start, true);
                let after = slice_by_column(&line, end, width - end, true);
                let style = if current {
                    &self.options.search_current_match_style
                } else {
                    &self.options.search_match_style
                };
                line = format!("{before}{}{after}", style_plain(&highlight, style)).into();
            }
            Rc::make_mut(&mut screen)[row] = line;
        }
        screen
    }
}

fn style_plain(mut text: &str, style: &Style) -> String {
    let mut result = String::new();
    while let Some(index) = text.find('\x1b') {
        if index != 0 {
            result.push_str(&style(&text[..index]));
        }
        text = &text[index..];
        if let Some(ansi) = extract_ansi_code(text, 0) {
            result.push_str(ansi.code);
            text = &text[ansi.code.len()..];
        } else {
            result.push_str(&style("\x1b"));
            text = &text[1..];
        }
    }
    if !text.is_empty() {
        result.push_str(&style(text));
    }
    result
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;

    #[test]
    fn searches_match_original() {
        let (mut cases, mut count) = (0, 0);
        for row in include_str!("../../../cases/search.jsonl").lines() {
            cases += 1;
            let case: Value = felan_json::parse(row).unwrap();
            let lines = lines(
                case["lines"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|line| line.as_str().unwrap()),
            );
            let mut index = SearchIndex::default();
            for (query, expected) in case["queries"]
                .as_array()
                .unwrap()
                .iter()
                .zip(case["expected"].as_array().unwrap())
            {
                count += 1;
                let changed = index.search(&lines, query.as_str().unwrap());
                let matches: Vec<_> = index.matches.iter().map(|segments| {
                    let segments: Vec<_> = segments.iter().map(|segment| json!({"row": segment.row, "startCol": segment.start, "endCol": segment.end})).collect();
                    json!({"segments": segments})
                }).collect();
                assert_eq!(
                    &json!({"matches": matches, "changed": changed}),
                    expected,
                    "{} query {query}",
                    case["name"]
                );
            }
        }
        println!("{cases} search cases, {count} matching queries");
    }
}
