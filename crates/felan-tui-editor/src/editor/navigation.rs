use felan_tui_core::word_navigation::{
    WordNavigationOptions, WordSegment, find_word_backward, find_word_forward,
};

use super::Editor;
use crate::{
    layout::{VisualLine, find_visual, first, last, marker_id, segments, word_segments},
    text::{Action, byte, units},
};

impl Editor {
    pub(super) fn line_boundary(&mut self, backward: bool) {
        self.action = Action::None;
        self.set_col(if backward {
            0
        } else {
            self.current_line().len()
        });
    }

    pub(super) fn word_col(&self, backward: bool) -> usize {
        fn segmenter<F: for<'a> Fn(&'a str) -> Vec<WordSegment<'a>>>(f: F) -> F {
            f
        }
        let segmenter = segmenter(|text| word_segments(text, &self.pastes));
        let options = WordNavigationOptions {
            segment: (!self.pastes.is_empty()).then_some(&segmenter as _),
            is_atomic_segment: Some(&|s| marker_id(s).is_some()),
        };
        let col = self.cursor().col;
        let line = self.current_line();
        byte(
            line,
            if backward {
                find_word_backward(line, col, options)
            } else {
                find_word_forward(line, col, options)
            },
        )
    }

    pub(super) fn move_word(&mut self, backward: bool) {
        self.action = Action::None;
        let col = self.state.col;
        if backward && col == 0 {
            if self.state.line > 0 {
                self.state.line -= 1;
                self.set_col(self.current_line().len());
            }
        } else if !backward && col == self.current_line().len() {
            if self.state.line + 1 < self.state.lines.len() {
                self.state.line += 1;
                self.set_col(0);
            }
        } else {
            self.set_col(self.word_col(backward));
        }
    }

    pub(super) fn move_horizontal(&mut self, backward: bool) {
        self.action = Action::None;
        let col = self.state.col;
        if backward {
            if col > 0 {
                self.set_col(col - last(self.before_cursor(), &self.pastes).len());
            } else if self.state.line > 0 {
                self.state.line -= 1;
                self.set_col(self.current_line().len());
            }
        } else if col < self.current_line().len() {
            self.set_col(col + first(&self.current_line()[col..], &self.pastes).len());
        } else if self.state.line + 1 < self.state.lines.len() {
            self.state.line += 1;
            self.set_col(0);
        } else {
            let visual = self.visual();
            let current = visual[self.cursor_visual(&visual)];
            self.preferred_col = Some(units(&self.current_line()[current.start..col]));
        }
        self.update_autocomplete();
    }

    pub(super) fn move_up_down(&mut self, backward: bool) {
        let visual = self.visual();
        let current = self.cursor_visual(&visual);
        if backward && current == 0 {
            if self.state.col == 0 || self.history_index.is_some() {
                self.navigate_history(true);
            } else {
                self.line_boundary(true);
            }
        } else if !backward && current + 1 == visual.len() {
            if self.history_index.is_some() {
                self.navigate_history(false);
            } else {
                self.line_boundary(false);
            }
        } else {
            self.action = Action::None;
            let target = if backward { current - 1 } else { current + 1 };
            self.move_visual(&visual, current, target);
            self.update_autocomplete();
        }
    }

    pub(super) fn page_scroll(&mut self, backward: bool) {
        self.action = Action::None;
        let visual = self.visual();
        let current = self.cursor_visual(&visual);
        let page = self.page_size();
        let target = if backward {
            current.saturating_sub(page)
        } else {
            (current + page).min(visual.len() - 1)
        };
        self.move_visual(&visual, current, target);
    }

    fn move_visual(&mut self, visual: &[VisualLine], current: usize, mut target: usize) {
        let source = visual[current];
        let current_line = self.state.lines[source.line].clone();
        let current_col = if let Some(snapped) = self.snapped_from {
            let clamped = byte(&current_line, snapped);
            let chunk = visual[find_visual(visual, source.line, clamped)];
            snapped.saturating_sub(units(&current_line[..chunk.start.min(current_line.len())]))
        } else {
            units(&current_line[source.start.min(self.state.col)..self.state.col])
        };
        let source_max = units(&current_line[source.start..source.end])
            .saturating_sub(usize::from(!source.last));
        loop {
            let dest = visual[target];
            let line = &self.state.lines[dest.line];
            let max = units(&line[dest.start..dest.end]).saturating_sub(usize::from(!dest.last));
            let moved = match self.preferred_col.filter(|_| current_col >= source_max) {
                None if max < current_col => {
                    self.preferred_col = Some(current_col);
                    max
                }
                None => {
                    self.preferred_col = None;
                    current_col
                }
                Some(preferred) if max < current_col || max < preferred => max,
                Some(preferred) => {
                    self.preferred_col = None;
                    preferred
                }
            };
            let col = units(&line[..dest.start]) + moved;
            let target_byte = byte(line, col);
            self.state.line = dest.line;
            self.state.col = target_byte;
            if let Some((pos, g)) = segments(line, &self.pastes)
                .into_iter()
                .find(|&(pos, g)| pos <= target_byte && target_byte < pos + g.len() && units(g) > 1)
            {
                if pos < dest.start && target > current {
                    let mut next = target + 1;
                    while next < visual.len()
                        && visual[next].line == dest.line
                        && visual[next].start < pos + g.len()
                    {
                        next += 1;
                    }
                    if next < visual.len() {
                        target = next;
                        continue;
                    }
                }
                self.snapped_from = Some(col);
                self.state.col = pos;
            } else {
                self.snapped_from = None;
            }
            break;
        }
    }

    pub(super) fn jump_to(&mut self, needle: &str, backward: bool) {
        self.action = Action::None;
        let line = self.state.line;
        let offset = self.state.col;
        let result = if backward {
            (0..=line).rev().find_map(|i| {
                let text = &self.state.lines[i];
                let end = if i == line && offset > 0 {
                    offset - 1
                } else if i == line {
                    0
                } else {
                    text.len()
                };
                let end =
                    text.floor_char_boundary(end.saturating_add(needle.len()).min(text.len()));
                text[..end].rfind(needle).map(|pos| (i, pos))
            })
        } else {
            (line..self.state.lines.len()).find_map(|i| {
                let text = &self.state.lines[i];
                let start = if i == line { offset + 1 } else { 0 };
                let start = text.ceil_char_boundary(start.min(text.len()));
                text[start..].find(needle).map(|pos| (i, start + pos))
            })
        };
        if let Some((i, pos)) = result {
            self.state.line = i;
            self.set_col(pos);
        }
    }
}
