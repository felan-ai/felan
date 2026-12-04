use std::{cell::RefCell, rc::Rc, sync::Arc, time::Duration};

use felan_ext_ask_user::{AskUserQuestion, AskUserRequest, MAX_ASK_USER_QUESTIONS};
use felan_tui_core::{
    Component, Focusable, Lines, MouseEvent, MouseResponse, TuiHostHandle, lines,
    terminal_image::TerminalImagesHandle,
    utils::{truncate_to_width, wrap_text_with_ansi},
};
use felan_tui_editor::{Editor, EditorComponent, EditorTheme};
use felan_tui_input::{SharedKeybindings, matches_key};
use felan_tui_view::theme::{Theme, ThemeColor::*, client_select_list_theme};
use felan_tui_widgets::Text;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{
    AskUserConfig, DisplayMode, ShortcutOverride, SingleSelectLayout, normalize_ask_user_shortcut,
    preferences::{timer_duration, trim},
    select::{Action, SelectState, matches_submit},
};

const CONTEXT_TOGGLE: &str = "ctrl+e";
const BOX_LEFT: &str = "│ ";
const BOX_RIGHT: &str = " │";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Response {
    Freeform {
        text: String,
    },
    Selection {
        selections: Vec<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        comment: Option<String>,
    },
}

impl Response {
    pub(crate) fn selection(selections: Vec<String>, comment: Option<&str>) -> Option<Self> {
        let selections: Vec<_> = selections
            .into_iter()
            .filter_map(|s| {
                let trimmed = trim(&s);
                if trimmed.is_empty() {
                    None
                } else if trimmed.len() == s.len() {
                    Some(s)
                } else {
                    Some(trimmed.into())
                }
            })
            .collect();
        (!selections.is_empty()).then(|| Self::Selection {
            selections,
            comment: comment
                .map(trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned),
        })
    }

    pub(crate) fn freeform(text: &str) -> Option<Self> {
        let text = trim(text);
        (!text.is_empty()).then(|| Self::Freeform { text: text.into() })
    }

    pub(crate) fn formatted(&self) -> String {
        match self {
            Self::Freeform { text } => text.clone(),
            Self::Selection {
                selections,
                comment,
            } => {
                let mut result = selections.join(", ");
                if let Some(comment) = comment.as_deref().filter(|s| !s.is_empty()) {
                    result.push_str(" — ");
                    result.push_str(comment);
                }
                result
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QuestionAnswer {
    pub question_id: String,
    pub response: Option<Response>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CancellationReason {
    User,
    Timeout,
    Abort,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "lowercase")]
pub enum AskUserOutcome {
    Answered { answers: Vec<QuestionAnswer> },
    Cancelled { reason: CancellationReason },
}

#[derive(Clone, Debug)]
pub struct AskUserOptions {
    pub display_mode: DisplayMode,
    pub single_select_layout: SingleSelectLayout,
    pub overlay_toggle_key: Option<String>,
    pub comment_toggle_key: Option<String>,
    pub timeout: Option<Duration>,
}

impl AskUserOptions {
    pub fn resolve(request: &AskUserRequest, config: &AskUserConfig) -> Self {
        let shortcut = |name, configured: &str, fallback: &str| {
            let value = request.hints.get(name).and_then(|v| {
                if v.is_null() {
                    Some(None)
                } else {
                    v.as_str().map(Some)
                }
            });
            [value, Some(Some(configured)), Some(Some(fallback))]
                .into_iter()
                .find_map(|value| match normalize_ask_user_shortcut(value) {
                    ShortcutOverride::Inherit => None,
                    ShortcutOverride::Disabled => Some(None),
                    ShortcutOverride::Key(key) => Some(Some(key)),
                })
                .flatten()
        };
        let display_mode = match request.hints.get("displayMode").and_then(Value::as_str) {
            Some("overlay") => DisplayMode::Overlay,
            Some("inline") => DisplayMode::Inline,
            _ => config.display_mode,
        };
        let single_select_layout = match request
            .hints
            .get("singleSelectLayout")
            .and_then(Value::as_str)
        {
            Some("auto") => SingleSelectLayout::Auto,
            Some("list") => SingleSelectLayout::List,
            _ => config.single_select_layout,
        };
        let timeout = request
            .hints
            .get("timeout")
            .and_then(Value::as_f64)
            .map(timer_duration);
        Self {
            display_mode,
            single_select_layout,
            timeout,
            overlay_toggle_key: shortcut("overlayToggleKey", &config.overlay_toggle_key, "alt+o"),
            comment_toggle_key: shortcut("commentToggleKey", &config.comment_toggle_key, "ctrl+g"),
        }
    }
}

#[derive(Clone)]
pub struct FormEnvironment {
    pub tui: TuiHostHandle,
    pub theme: Rc<Theme>,
    pub keys: SharedKeybindings,
    pub version: Rc<str>,
    pub terminal_images: TerminalImagesHandle,
}

type Progress = Box<dyn FnMut(&[QuestionAnswer])>;
type Finish = Box<dyn FnOnce(AskUserOutcome)>;

pub struct AskUserForm {
    questions: Arc<[AskUserQuestion]>,
    answers: Vec<QuestionAnswer>,
    index: usize,
    prompt: Option<Prompt>,
    focused: bool,
    env: FormEnvironment,
    options: AskUserOptions,
    progress: Progress,
    finish: Option<Finish>,
    cached: Option<(usize, Option<usize>, Lines)>,
}

impl AskUserForm {
    pub fn new(
        questions: impl Into<Arc<[AskUserQuestion]>>,
        options: AskUserOptions,
        env: FormEnvironment,
        progress: impl FnMut(&[QuestionAnswer]) + 'static,
        finish: impl FnOnce(AskUserOutcome) + 'static,
    ) -> Result<Self, &'static str> {
        let questions = questions.into();
        check_questions(&questions)?;
        let prompt = (questions.len() == 1).then(|| Prompt::new(&questions[0], &env, false));
        if prompt.is_some() {
            env.tui.request_render();
        }
        Ok(Self {
            answers: questions
                .iter()
                .map(|question| QuestionAnswer {
                    question_id: question.id.clone(),
                    response: None,
                })
                .collect(),
            questions,
            index: 0,
            prompt,
            focused: false,
            env,
            options,
            progress: Box::new(progress),
            finish: Some(Box::new(finish)),
            cached: None,
        })
    }

    pub fn cancel(&mut self, reason: CancellationReason) {
        self.finish(AskUserOutcome::Cancelled { reason });
    }

    fn finish(&mut self, outcome: AskUserOutcome) {
        if let Some(finish) = self.finish.take() {
            finish(outcome);
        }
    }

    fn goto(&mut self, index: usize) {
        self.index = index;
        self.prompt = None;
        self.cached = None;
        self.env.tui.request_render();
    }

    fn navigation(&self) -> String {
        let theme = &self.env.theme;
        let mut parts = vec![theme.fg(Dim, "←")];
        let answered = self.answers.iter().any(|a| a.response.is_some());
        let tabs = self
            .questions
            .iter()
            .zip(&self.answers)
            .map(|(q, a)| (q.header.as_str(), a.response.is_some()))
            .chain([("Submit", answered)]);
        parts.extend(tabs.enumerate().map(|(i, (name, answered))| {
            let label = format!("{} {name}", if answered { '✓' } else { '□' });
            if i == self.index {
                theme.fg(Accent, &format!("[{label}]"))
            } else {
                theme.fg(if answered { Success } else { Muted }, &label)
            }
        }));
        parts.push(theme.fg(Dim, "→"));
        parts.join(" ")
    }

    fn review(&self, frame: &Frame<'_>) -> Vec<String> {
        let theme = frame.theme;
        let mut body = vec![
            theme.fg(Accent, &theme.bold("Review answers")),
            String::new(),
        ];
        for (q, answer) in self.questions.iter().zip(&self.answers) {
            body.push(format!(
                "{} {}",
                theme.fg(Muted, &format!("{}:", q.header)),
                theme.fg(Text, &q.question)
            ));
            body.push(format!(
                "  {}",
                answer
                    .response
                    .as_ref()
                    .map_or_else(|| theme.fg(Muted, "Skipped"), Response::formatted)
            ));
        }
        body.extend([
            String::new(),
            theme.fg(
                Dim,
                "Enter submit • unanswered questions are skipped • Tab/←→ navigate • Esc cancel",
            ),
        ]);
        frame.body(body.iter().map(String::as_str))
    }
}

pub(crate) fn check_questions(questions: &[AskUserQuestion]) -> Result<(), &'static str> {
    match questions.len() {
        0 => Err("ask_user requires at least one question"),
        1..=MAX_ASK_USER_QUESTIONS => Ok(()),
        _ => Err("ask_user supports at most 4 questions per call"),
    }
}

impl Component for AskUserForm {
    fn render(&mut self, width: usize) -> Lines {
        let max_height = (self.options.display_mode == DisplayMode::Overlay)
            .then(|| overlay_max_height(self.env.tui.terminal_rows()));
        if let Some((cached_width, height, output)) = &self.cached
            && (*cached_width, *height) == (width, max_height)
        {
            return output.clone();
        }
        let frame = Frame::new(width, self.options.display_mode, &self.env);
        let mut body = if let Some(question) = self.questions.get(self.index) {
            let prompt = self.prompt.get_or_insert_with(|| {
                self.env.tui.request_render();
                Prompt::new(question, &self.env, self.focused)
            });
            prompt.render(question, &self.env, &self.options, &frame, max_height)
        } else {
            self.review(&frame)
        };
        if self.questions.len() > 1 && body.len() >= 2 {
            let navigation = frame.line(&self.navigation());
            if let Some(max) = max_height.filter(|&max| body.len() + 2 > max) {
                if max <= 2 {
                    body = if max == 1 {
                        vec![std::mem::take(&mut body[0])]
                    } else {
                        vec![std::mem::take(&mut body[0]), frame.bottom()]
                    };
                } else {
                    let bottom = body.pop().expect("a framed prompt has a bottom");
                    let content = (max - 2).saturating_sub(usize::from(max > 3));
                    let start = body.len().saturating_sub(content).max(1);
                    body.drain(1..start);
                    if max > 3 {
                        body.insert(1, navigation);
                    }
                    body.push(bottom);
                }
            } else {
                body.splice(1..1, [navigation, frame.line("")]);
            }
        }
        let output = lines(body);
        self.cached = Some((width, max_height, output.clone()));
        output
    }

    fn invalidate(&mut self) {
        self.cached = None;
        if let Some(prompt) = &mut self.prompt {
            prompt.invalidate();
        }
    }

    fn handle_input(&mut self, data: &str) {
        if self.finish.is_none() {
            return;
        }
        self.cached = None;
        let reviewing = self.index == self.questions.len();
        let text_mode = self.prompt.as_ref().is_some_and(|p| p.mode != Mode::Select);
        let raw = data.as_bytes();
        if self.questions.len() > 1 && !text_mode {
            let count = self.questions.len() + 1;
            if matches_key(raw, "tab") || matches_key(raw, "right") {
                self.goto((self.index + 1) % count);
                return;
            }
            if matches_key(raw, "shift+tab") || matches_key(raw, "left") {
                self.goto((self.index + count - 1) % count);
                return;
            }
        }
        if reviewing {
            let (submit, cancel) = {
                let keys = self
                    .env
                    .keys
                    .read()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                (
                    matches_submit(raw, &keys),
                    keys.matches(raw, "tui.select.cancel"),
                )
            };
            if submit && self.answers.iter().any(|a| a.response.is_some()) {
                self.finish(AskUserOutcome::Answered {
                    answers: self.answers.clone(),
                });
            } else if submit || cancel {
                self.cancel(CancellationReason::User);
            }
            return;
        }
        let question = &self.questions[self.index];
        let prompt = self
            .prompt
            .get_or_insert_with(|| Prompt::new(question, &self.env, self.focused));
        match prompt.input(data, question, &self.env, &self.options) {
            PromptAction::Wait => (),
            PromptAction::Done(None) => self.cancel(CancellationReason::User),
            PromptAction::Done(Some(response)) => {
                self.answers[self.index].response = Some(response);
                if self.questions.len() == 1 {
                    self.finish(AskUserOutcome::Answered {
                        answers: self.answers.clone(),
                    });
                } else {
                    (self.progress)(&self.answers);
                    self.goto(self.index + 1);
                }
            }
        }
    }

    fn handle_mouse(&mut self, event: MouseEvent) -> Option<MouseResponse> {
        if self.questions.len() != 1 || self.finish.is_none() {
            return None;
        }
        let response = self.prompt.as_mut()?.mouse(event, &self.questions[0]);
        if response.is_some() {
            self.cached = None;
        }
        response
    }

    fn handles_input(&self) -> bool {
        true
    }
    fn focusable(&mut self) -> Option<&mut dyn Focusable> {
        Some(self)
    }
}

impl Focusable for AskUserForm {
    fn focused(&self) -> bool {
        self.focused
    }
    fn set_focused(&mut self, focused: bool) {
        self.focused = focused;
        self.cached = None;
        if let Some(prompt) = &mut self.prompt {
            prompt.focused = focused;
            if prompt.mode != Mode::Select
                && let Some(editor) = &mut prompt.editor
            {
                editor.set_focused(focused);
            }
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Select,
    Freeform,
    Comment,
}
enum PromptAction {
    Wait,
    Done(Option<Response>),
}

struct Prompt {
    mode: Mode,
    select: SelectState,
    editor: Option<Editor>,
    submitted: Rc<RefCell<Option<String>>>,
    pending: Vec<String>,
    freeform_draft: String,
    title: Text,
    question: Text,
    context: Text,
    context_expanded: bool,
    context_collapsible: bool,
    context_size: Option<(usize, Option<usize>, usize, usize)>,
    rendered_context: Option<(bool, bool, usize)>,
    help: Text,
    text_mode_title: Text,
    pending_text: Text,
    focused: bool,
}

impl Prompt {
    fn new(question: &AskUserQuestion, env: &FormEnvironment, focused: bool) -> Self {
        Self {
            mode: Mode::Select,
            select: SelectState::new(question),
            editor: None,
            submitted: Rc::default(),
            pending: Vec::new(),
            freeform_draft: String::new(),
            title: text(""),
            question: text(env.theme.fg(
                felan_tui_view::theme::ThemeColor::Text,
                &env.theme.bold(&question.question),
            )),
            context: text(""),
            context_expanded: false,
            context_collapsible: false,
            context_size: None,
            rendered_context: None,
            help: text(""),
            text_mode_title: text(""),
            pending_text: text(""),
            focused,
        }
    }

    fn invalidate(&mut self) {
        self.title.invalidate();
        self.question.invalidate();
        self.context.invalidate();
        self.help.invalidate();
        self.text_mode_title.invalidate();
        self.pending_text.invalidate();
        if let Some(editor) = &mut self.editor {
            editor.invalidate();
        }
    }

    fn editor(&mut self, env: &FormEnvironment) -> &mut Editor {
        self.editor.get_or_insert_with(|| {
            let accent = env.theme.clone();
            let theme = env.theme.clone();
            let mut editor = Editor::new(
                env.tui.clone(),
                EditorTheme {
                    border_color: Rc::new(move |text| accent.fg(Accent, text)),
                    select_list: client_select_list_theme(move || theme.clone()),
                },
                Default::default(),
            );
            let output = self.submitted.clone();
            editor.set_on_submit(Some(Box::new(move |text| {
                *output.borrow_mut() = Some(text.into());
            })));
            editor.set_focused(self.focused);
            editor
        })
    }

    fn change_mode(&mut self, mode: Mode, env: &FormEnvironment) {
        if self.mode == Mode::Freeform
            && let Some(editor) = &self.editor
        {
            self.freeform_draft = editor.text();
        }
        self.mode = mode;
        match mode {
            Mode::Select => self.pending.clear(),
            Mode::Freeform => {
                let draft = std::mem::take(&mut self.freeform_draft);
                self.editor(env).set_text(&draft);
            }
            Mode::Comment => {
                self.editor(env).set_text("");
                self.pending_text.set_text(self.pending.join(", "));
            }
        }
        self.invalidate();
        env.tui.request_render();
    }

    fn input(
        &mut self,
        data: &str,
        question: &AskUserQuestion,
        env: &FormEnvironment,
        options: &AskUserOptions,
    ) -> PromptAction {
        let raw = data.as_bytes();
        if self.context_collapsible && matches_key(raw, CONTEXT_TOGGLE) {
            self.context_expanded = !self.context_expanded;
            self.invalidate();
        } else if self.mode != Mode::Select {
            if matches_key(raw, "escape") {
                self.change_mode(Mode::Select, env);
                return PromptAction::Wait;
            }
            if env
                .keys
                .read()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .matches(raw, "tui.select.cancel")
            {
                return PromptAction::Done(None);
            }
            self.editor(env).handle_input(data);
            let submitted = self.submitted.borrow_mut().take();
            env.tui.request_render();
            if let Some(text) = submitted {
                return PromptAction::Done(if self.mode == Mode::Freeform {
                    Response::freeform(&text)
                } else {
                    Response::selection(self.pending.clone(), Some(&text))
                });
            }
            return PromptAction::Wait;
        } else {
            let action = self.select.input(
                data,
                question,
                &env.keys
                    .read()
                    .unwrap_or_else(std::sync::PoisonError::into_inner),
                options.comment_toggle_key.as_deref(),
            );
            let outcome = match action {
                Action::None => PromptAction::Wait,
                Action::Cancel => PromptAction::Done(None),
                Action::Write => {
                    self.change_mode(Mode::Freeform, env);
                    PromptAction::Wait
                }
                Action::Selected(selections, true) if question.allow_comment => {
                    self.pending = selections;
                    self.change_mode(Mode::Comment, env);
                    PromptAction::Wait
                }
                Action::Selected(selections, _) => {
                    PromptAction::Done(Response::selection(selections, None))
                }
            };
            env.tui.request_render();
            return outcome;
        }
        env.tui.request_render();
        PromptAction::Wait
    }

    fn mouse(
        &mut self,
        mut event: MouseEvent,
        question: &AskUserQuestion,
    ) -> Option<MouseResponse> {
        if self.mode == Mode::Select || event.y < 0 || event.y as usize >= event.height {
            return None;
        }
        let width = event.width;
        let editor = self.editor.as_mut()?;
        let height = editor.render(width).len();
        let mut start = 5
            + self.title.render(width).len()
            + self.question.render(width).len()
            + self.text_mode_title.render(width).len();
        if question.context.as_ref().is_some_and(|s| !s.is_empty()) {
            start += 1 + self.context.render(width).len();
        }
        if self.mode == Mode::Comment {
            start += self.pending_text.render(width).len();
        }
        let start = start as isize;
        if !(start..start + height as isize).contains(&event.y) {
            return None;
        }
        event.y -= start;
        event.height = height;
        editor.handle_mouse(event)
    }

    fn update_text(
        &mut self,
        q: &AskUserQuestion,
        env: &FormEnvironment,
        options: &AskUserOptions,
    ) {
        let theme = &env.theme;
        let literal = |key: &str, label: &str| {
            format!(
                "{}{}",
                theme.fg(Dim, key),
                theme.fg(Muted, &format!(" {label}"))
            )
        };
        let keys = env
            .keys
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let binding = |name, label| literal(&keys.get_keys(name).join("/"), label);
        let context = self.context_collapsible.then(|| {
            literal(
                CONTEXT_TOGGLE,
                if self.context_expanded {
                    "collapse context"
                } else {
                    "expand context"
                },
            )
        });
        let overlay = (options.display_mode == DisplayMode::Overlay)
            .then_some(options.overlay_toggle_key.as_deref())
            .flatten()
            .map(|key| literal(key, "hide"));
        self.title.set_text(theme.fg(
            Accent,
            &theme.bold(if self.mode == Mode::Comment {
                "Optional comment"
            } else {
                "Question"
            }),
        ));
        let hints = if self.mode == Mode::Select {
            let comment = q
                .allow_comment
                .then_some(options.comment_toggle_key.as_deref())
                .flatten()
                .map(|key| literal(key, "toggle context"));
            vec![
                Some(if q.allow_multiple {
                    literal("space", "toggle")
                } else {
                    literal("type", "filter")
                }),
                Some(literal("↑↓", "navigate")),
                comment,
                context,
                overlay,
                Some(binding(
                    "tui.select.confirm",
                    if q.allow_multiple { "submit" } else { "select" },
                )),
                Some(binding("tui.select.cancel", "cancel")),
            ]
        } else {
            self.text_mode_title.set_text(theme.fg(
                Accent,
                &theme.bold(if self.mode == Mode::Comment {
                    "Selected:"
                } else {
                    "Custom response"
                }),
            ));
            vec![
                Some(binding(
                    "tui.input.submit",
                    if self.mode == Mode::Comment {
                        "submit/skip"
                    } else {
                        "submit"
                    },
                )),
                Some(literal("esc", "back")),
                context,
                overlay,
            ]
        };
        self.help.set_text(theme.fg(
            Dim,
            &hints.into_iter().flatten().collect::<Vec<_>>().join(" • "),
        ));
    }

    fn render(
        &mut self,
        question: &AskUserQuestion,
        env: &FormEnvironment,
        options: &AskUserOptions,
        frame: &Frame<'_>,
        max_height: Option<usize>,
    ) -> Vec<String> {
        let width = frame.inner;
        let content_width = width.saturating_sub(2).max(10);
        let theme = &env.theme;
        let (_, _, question_rows, context_rows) = if let Some(size) = self
            .context_size
            .filter(|size| (size.0, size.1) == (width, max_height))
        {
            size
        } else {
            let question_rows = wrap_text_with_ansi(&question.question, content_width).len();
            let context_rows = question
                .context
                .as_deref()
                .filter(|s| !s.is_empty())
                .map_or(0, |s| wrap_text_with_ansi(s, content_width).len());
            let size = (width, max_height, question_rows, context_rows);
            self.context_size = Some(size);
            size
        };
        if let Some(context) = question.context.as_deref().filter(|s| !s.is_empty()) {
            let collapsible = context_rows > 3
                || max_height.is_some_and(|max| 12 + question_rows + context_rows > max);
            if self.context_collapsible != collapsible {
                self.context_collapsible = collapsible;
                if !collapsible {
                    self.context_expanded = false;
                }
            }
            let state = (collapsible, self.context_expanded, context_rows);
            if self.rendered_context != Some(state) {
                self.update_context_text(context, state, theme);
                self.rendered_context = Some(state);
            }
        }
        self.update_text(question, env, options);
        let question_lines = self.question.render(width);
        let context_lines = question
            .context
            .as_ref()
            .filter(|s| !s.is_empty())
            .map(|_| self.context.render(width));
        let mode_lines = if self.mode == Mode::Select {
            let extra = context_lines.as_ref().map_or(0, |lines| {
                if lines.is_empty() { 0 } else { lines.len() + 1 }
            });
            let visible = max_height.map_or(if question.allow_multiple { 10 } else { 12 }, |max| {
                max.saturating_sub(10 + question_rows + extra).max(1)
            });
            lines(self.select.render(
                question,
                theme,
                width,
                visible,
                options.single_select_layout,
            ))
        } else {
            let mut rows: Vec<_> = self.text_mode_title.render(width).iter().cloned().collect();
            if self.mode == Mode::Comment {
                rows.extend(self.pending_text.render(width).iter().cloned());
            }
            rows.push(Rc::from(""));
            rows.extend(self.editor(env).render(width).iter().cloned());
            lines(rows)
        };
        let help = self.help.render(width);
        let title = self.title.render(width);
        let mut body = vec![""];
        body.extend(title.iter().map(AsRef::as_ref));
        body.push("");
        body.extend(question_lines.iter().map(AsRef::as_ref));
        if let Some(context) = &context_lines {
            body.push("");
            body.extend(context.iter().map(AsRef::as_ref));
        }
        body.push("");
        body.extend(mode_lines.iter().map(AsRef::as_ref));
        body.push("");
        body.extend(help.iter().map(AsRef::as_ref));
        body.push("");
        if let Some(max) = max_height.filter(|&max| body.len() + 2 > max) {
            if max == 1 {
                return vec![frame.top()];
            }
            if max == 2 {
                return vec![frame.top(), frame.bottom()];
            }
            let limit = max - 2;
            let mut prioritized = &mode_lines[..];
            if prioritized.len() > 1 {
                if self.mode != Mode::Select {
                    prioritized = &prioritized[..prioritized.len() - 1];
                } else if !question.allow_multiple {
                    prioritized = &prioritized[1..];
                }
            }
            let mode = &prioritized[prioritized.len().saturating_sub(limit)..];
            let prompt = question_lines
                .iter()
                .chain(context_lines.iter().flat_map(|lines| lines.iter()))
                .take(limit - mode.len());
            return frame.body(prompt.chain(mode).map(AsRef::as_ref));
        }
        frame.body(body.into_iter())
    }

    fn update_context_text(
        &mut self,
        context: &str,
        (collapsible, expanded, rows): (bool, bool, usize),
        theme: &Theme,
    ) {
        if collapsible && !expanded {
            self.context.set_text(theme.fg(
                Dim,
                &format!("Context ({rows} lines) — {CONTEXT_TOGGLE} expand"),
            ));
        } else {
            self.context.set_text(format!(
                "{}\n{}",
                theme.fg(Accent, &theme.bold("Context:")),
                theme.fg(Dim, context)
            ));
        }
    }
}

fn text(value: impl Into<String>) -> Text {
    Text::new(value, 1, 0, None)
}

fn overlay_max_height(rows: usize) -> usize {
    let rows = rows.max(1);
    let available = rows.saturating_sub(2).max(1);
    (((rows as f64 * 0.85).floor() as usize).max(8)).min(available)
}

struct Frame<'a> {
    theme: &'a Theme,
    width: usize,
    inner: usize,
    overlay: bool,
    version: &'a str,
}

impl<'a> Frame<'a> {
    fn new(width: usize, display: DisplayMode, env: &'a FormEnvironment) -> Self {
        let overlay = display == DisplayMode::Overlay;
        Self {
            theme: &env.theme,
            width,
            inner: width.saturating_sub(if overlay { 4 } else { 0 }).max(1),
            overlay,
            version: &env.version,
        }
    }

    fn line(&self, text: &str) -> String {
        let content = truncate_to_width(
            text,
            if self.overlay { self.inner } else { self.width },
            "",
            true,
        );
        if self.overlay {
            format!(
                "{}{content}{}",
                self.theme.fg(Accent, BOX_LEFT),
                self.theme.fg(Accent, BOX_RIGHT)
            )
        } else {
            content
        }
    }

    fn top(&self) -> String {
        let accent = |s: &str| self.theme.fg(Accent, s);
        if !self.overlay {
            return accent(&"─".repeat(self.width.max(1)));
        }
        let inner = self.width.saturating_sub(2);
        if inner < "ask_user".len() + 4 {
            return accent(&format!("╭{}╮", "─".repeat(inner)));
        }
        format!(
            "{}{}{}",
            accent("╭─"),
            self.theme.fg(Dim, &self.theme.bold(" ask_user ")),
            accent(&format!("{}╮", "─".repeat(inner - 11)))
        )
    }

    fn bottom(&self) -> String {
        let accent = |s: &str| self.theme.fg(Accent, s);
        if !self.overlay {
            return accent(&"─".repeat(self.width.max(1)));
        }
        let inner = self.width.saturating_sub(2);
        let len = self.version.encode_utf16().count() + 1;
        if inner < len + 4 {
            return accent(&format!("╰{}╯", "─".repeat(inner)));
        }
        format!(
            "{}{}{}",
            accent(&format!("╰{}", "─".repeat(inner - len - 3))),
            self.theme.fg(Dim, &format!(" v{} ", self.version)),
            accent("─╯")
        )
    }

    fn body<'b>(&self, body: impl Iterator<Item = &'b str>) -> Vec<String> {
        std::iter::once(self.top())
            .chain(body.map(|line| self.line(line)))
            .chain([self.bottom()])
            .collect()
    }
}
