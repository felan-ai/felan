use felan_ext_ask_user::{AskUserOption, AskUserQuestion};
use felan_tui_core::{
    fuzzy::fuzzy_filter,
    utils::{truncate_to_width, wrap_text_with_ansi},
};
use felan_tui_input::{KeybindingsManager, decode_kitty_printable, matches_key};
use felan_tui_view::theme::{Theme, ThemeColor::*};

use crate::{
    SingleSelectLayout,
    layout::{COMMENT_LABEL, SingleSelectRows, block_window, render_single_select_rows},
    preferences::trim,
};

pub(crate) enum Action {
    None,
    Cancel,
    Write,
    Selected(Vec<String>, bool),
}

pub(crate) fn matches_submit(data: &[u8], keys: &KeybindingsManager) -> bool {
    keys.matches(data, "tui.select.confirm")
        || keys.matches(data, "tui.input.submit")
        || matches_key(data, "enter")
        || matches_key(data, "return")
}

fn matches_up(data: &[u8], keys: &KeybindingsManager) -> bool {
    keys.matches(data, "tui.select.up")
        || matches_key(data, "shift+tab")
        || matches_key(data, "ctrl+k")
}

fn matches_down(data: &[u8], keys: &KeybindingsManager) -> bool {
    keys.matches(data, "tui.select.down") || matches_key(data, "tab") || matches_key(data, "ctrl+j")
}

pub(crate) struct SelectState {
    selected: usize,
    checked: Vec<bool>,
    comment: bool,
    search: String,
    search_texts: Vec<(usize, String)>,
    filtered: Vec<usize>,
}

impl SelectState {
    pub fn new(question: &AskUserQuestion) -> Self {
        Self {
            selected: 0,
            checked: vec![false; question.options.len()],
            comment: false,
            search: String::new(),
            search_texts: if question.allow_multiple {
                Vec::new()
            } else {
                question
                    .options
                    .iter()
                    .enumerate()
                    .map(|(i, o)| {
                        (
                            i,
                            format!("{} {}", o.title, o.description.as_deref().unwrap_or("")),
                        )
                    })
                    .collect()
            },
            filtered: (0..question.options.len()).collect(),
        }
    }

    fn refilter(&mut self) {
        self.filtered = fuzzy_filter(&self.search_texts, &self.search, |(_, text)| text)
            .into_iter()
            .map(|(i, _)| *i)
            .collect();
        self.selected = 0;
    }

    fn is_comment(&self, question: &AskUserQuestion) -> bool {
        question.allow_comment && self.selected == self.filtered.len()
    }

    fn is_freeform(&self, question: &AskUserQuestion) -> bool {
        question.allow_freeform
            && self.selected == self.filtered.len() + usize::from(question.allow_comment)
    }

    fn count(&self, question: &AskUserQuestion) -> usize {
        self.filtered.len()
            + usize::from(question.allow_comment)
            + usize::from(question.allow_freeform)
    }

    pub fn input(
        &mut self,
        data: &str,
        question: &AskUserQuestion,
        keys: &KeybindingsManager,
        comment_toggle: Option<&str>,
    ) -> Action {
        let raw = data.as_bytes();
        let multi = question.allow_multiple;
        let count = self.count(question);
        if !multi && !self.search.is_empty() && matches_key(raw, "escape") {
            self.search.clear();
            self.refilter();
            return Action::None;
        }
        if keys.matches(raw, "tui.select.cancel") || (multi && count == 0) {
            return Action::Cancel;
        }
        if question.allow_comment && comment_toggle.is_some_and(|key| matches_key(raw, key)) {
            self.comment = !self.comment;
            return Action::None;
        }
        if count > 0 && matches_up(raw, keys) {
            self.selected = if self.selected == 0 {
                count - 1
            } else {
                self.selected - 1
            };
            return Action::None;
        }
        if count > 0 && matches_down(raw, keys) {
            self.selected = (self.selected + 1) % count;
            return Action::None;
        }
        if let [n @ b'1'..=b'9'] = raw {
            let index = usize::from(n - b'1');
            if index < self.filtered.len() {
                self.selected = index;
                if multi {
                    self.checked[index] = !self.checked[index];
                }
                return Action::None;
            }
            if multi {
                return Action::None;
            }
        }
        let space = matches_key(raw, "space");
        let submit = count > 0 && matches_submit(raw, keys);
        if (space || submit) && self.is_comment(question) {
            self.comment = !self.comment;
        } else if (submit || (multi && space)) && self.is_freeform(question) {
            return Action::Write;
        } else if multi && space {
            if let Some(check) = self.checked.get_mut(self.selected) {
                *check = !*check;
            }
        } else if submit {
            let mut selected: Vec<_> = if multi {
                self.checked
                    .iter()
                    .zip(&question.options)
                    .filter(|(check, _)| **check)
                    .map(|(_, o)| o.title.clone())
                    .collect()
            } else {
                Vec::new()
            };
            if selected.is_empty()
                && let Some(&index) = self.filtered.get(self.selected)
            {
                let title = &question.options[index].title;
                if multi || !title.is_empty() {
                    selected.push(title.clone());
                }
            }
            return if selected.is_empty() {
                Action::Cancel
            } else {
                Action::Selected(selected, self.comment)
            };
        } else if !multi {
            if keys.matches(raw, "tui.editor.deleteCharBackward") || matches_key(raw, "backspace") {
                if self.search.pop().is_some() {
                    self.refilter();
                }
            } else if let Some(c) = printable(data) {
                self.search.push(c);
                self.refilter();
            }
        }
        Action::None
    }

    pub fn render(
        &mut self,
        question: &AskUserQuestion,
        theme: &Theme,
        width: usize,
        max: usize,
        layout: SingleSelectLayout,
    ) -> Vec<String> {
        if question.allow_multiple {
            return self.render_multi(question, theme, width, max);
        }
        self.selected = self.selected.min(self.count(question).saturating_sub(1));
        if layout == SingleSelectLayout::Auto && width >= 84 {
            let available = width - 3;
            let left = ((available as f64 * 0.42).floor() as usize).clamp(32, available - 28);
            let right = available - left;
            let list = self.render_list(question, theme, left, max, true);
            let preview = self.preview(question, theme, right);
            let separator = theme.fg(Dim, " │ ");
            return (0..max.min(list.len().max(preview.len())))
                .map(|i| {
                    format!(
                        "{}{separator}{}",
                        truncate_to_width(list.get(i).map_or("", String::as_str), left, "", true),
                        truncate_to_width(
                            preview.get(i).map_or("", String::as_str),
                            right,
                            "",
                            false
                        ),
                    )
                })
                .collect();
        }
        self.render_list(question, theme, width, max, false)
    }

    fn render_list(
        &self,
        question: &AskUserQuestion,
        theme: &Theme,
        width: usize,
        max: usize,
        hide_descriptions: bool,
    ) -> Vec<String> {
        let query = if self.search.is_empty() {
            theme.fg(Dim, "type to filter")
        } else {
            theme.fg(Text, &self.search)
        };
        let mut header = vec![clip(
            &format!("{} {query}", theme.fg(Accent, "Filter:")),
            width,
        )];
        if !self.search.is_empty() && self.filtered.is_empty() {
            header.push(theme.fg(Warning, "No matching options"));
        }
        let rows = render_single_select_rows(SingleSelectRows {
            options: self.filtered.iter().map(|&i| &question.options[i]),
            selected_index: self.selected,
            width,
            allow_freeform: question.allow_freeform,
            allow_comment: question.allow_comment,
            comment_enabled: self.comment,
            max_rows: Some(max.saturating_sub(header.len()).max(1)),
            hide_descriptions,
        });
        let rows = rows.into_iter().map(|row| {
            let styled = if row.selected {
                theme.fg(Accent, &theme.bold(&row.line))
            } else if row.line.starts_with("      ") {
                theme.fg(Muted, &row.line)
            } else if trim(&row.line).starts_with('(') {
                theme.fg(Dim, &row.line)
            } else {
                theme.fg(Text, &row.line)
            };
            clip(&styled, width)
        });
        if max == 1 {
            return rows
                .take(1)
                .chain(header.into_iter().rev())
                .take(1)
                .collect();
        }
        header.into_iter().chain(rows).take(max).collect()
    }

    fn preview(&self, question: &AskUserQuestion, theme: &Theme, width: usize) -> Vec<String> {
        let comment;
        let (title, description) = if self.is_comment(question) {
            comment = format!(
                "Currently {}. Add an explanation after selecting.",
                if self.comment { "enabled" } else { "disabled" }
            );
            ("Additional context", comment.as_str())
        } else if self.is_freeform(question) {
            (
                "Custom response",
                "Open the editor to write an answer when none of the listed options fit.",
            )
        } else {
            let option = self
                .filtered
                .get(self.selected)
                .map(|&i| &question.options[i]);
            (
                option.map_or("No option selected", |o| &o.title),
                option
                    .and_then(|o| o.description.as_deref())
                    .unwrap_or("No additional details provided for this option."),
            )
        };
        let mut lines = vec![theme.fg(Accent, &theme.bold(title)), String::new()];
        lines.extend(
            wrap_text_with_ansi(description, width.max(10))
                .into_iter()
                .map(|line| theme.fg(Muted, &line)),
        );
        lines
    }

    fn render_multi(
        &self,
        question: &AskUserQuestion,
        theme: &Theme,
        width: usize,
        max: usize,
    ) -> Vec<String> {
        let count = self.count(question);
        if count == 0 {
            return vec![theme.fg(Warning, "No options")];
        }
        let check = |checked| {
            if checked {
                theme.fg(Success, "[✓]")
            } else {
                theme.fg(Dim, "[ ]")
            }
        };
        let mut blocks = Vec::with_capacity(count);
        for index in 0..count {
            let active = index == self.selected;
            let pointer = if active {
                theme.fg(Accent, "→")
            } else {
                " ".into()
            };
            let color = if active { Accent } else { Text };
            if let Some(AskUserOption { title, description }) = question.options.get(index) {
                let number = theme.fg(Dim, &format!("{}.", index + 1));
                let mut block = vec![clip(
                    &format!(
                        "{pointer} {number} {} {}",
                        check(self.checked[index]),
                        theme.fg(color, &theme.bold(title))
                    ),
                    width,
                )];
                if let Some(description) = description.as_deref().filter(|s| !s.is_empty()) {
                    block.extend(
                        wrap_text_with_ansi(description, width.saturating_sub(6).max(10))
                            .into_iter()
                            .map(|line| clip(&format!("      {}", theme.fg(Muted, &line)), width)),
                    );
                }
                blocks.push(block);
            } else if question.allow_comment && index == question.options.len() {
                blocks.push(vec![clip(
                    &format!(
                        "{pointer}   {} {}",
                        check(self.comment),
                        theme.fg(color, COMMENT_LABEL)
                    ),
                    width,
                )]);
            } else {
                blocks.push(vec![clip(
                    &format!(
                        "{pointer}   {} {}",
                        theme.fg(color, "Type something."),
                        theme.fg(Muted, "— Enter a custom response")
                    ),
                    width,
                )]);
            }
        }
        let window = block_window(&blocks, self.selected, max);
        let mut lines: Vec<_> = blocks
            .into_iter()
            .skip(window.range.start)
            .take(window.range.len())
            .flat_map(|block| block.into_iter().take(window.limit))
            .collect();
        if window.indicator {
            lines.push(theme.fg(
                Dim,
                &clip(&format!("  ({}/{count})", self.selected + 1), width),
            ));
        }
        lines
    }
}

pub(crate) fn clip(line: &str, width: usize) -> String {
    truncate_to_width(line, width, "", false)
}

fn printable(data: &str) -> Option<char> {
    decode_kitty_printable(data.as_bytes()).or_else(|| {
        let mut chars = data.chars();
        let c = chars.next()?;
        (chars.next().is_none() && !matches!(c, '\0'..='\u{1f}' | '\u{7f}'..='\u{9f}')).then_some(c)
    })
}
