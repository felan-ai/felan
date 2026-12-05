use std::{
    cell::RefCell,
    collections::{HashMap, HashSet},
    rc::Rc,
};

use felan_tui_core::{
    Component, ComponentHandle, Container, Lines, MouseEvent, MouseResponse, component_handle,
    terminal_image::TerminalImagesHandle,
};
use felan_tui_input::SharedKeybindings;
use felan_tui_markdown::{DefaultTextStyle, Markdown, MarkdownOptions};
use felan_tui_widgets::{ImageContext, Spacer, Text};
use serde_json::Value;

use super::{
    completion_presentation::{
        SESSION_EXECUTION_COMPLETION_MESSAGE_TYPE, SubagentCompletionComponent, completion_notices,
    },
    transcript_components::{
        AgentToolPresentation, ThemeSource, TranscriptAssistant, TranscriptSkillInvocation,
        TranscriptStyle, TranscriptTool, parse_skill_block,
    },
    types::{AgentViewTranscript, NoteLevel, StreamContent},
};
use crate::{
    compaction_presentation::{CompactionLayout, TranscriptCompaction},
    completion_text::message_text,
    markdown_view::MarkdownView,
    shell_execution::{ShellExecution, ShellExecutionMessage},
    theme::{Theme, ThemeBg, ThemeColor, key_text},
    tool_activity::{LocalToolDisplayMode, ProjectedToolState, SnapshotLive, ToolActivityState},
    transcript::{items, string, transcript_note_text},
};

pub type ToolPresentation = Rc<dyn Fn(&str) -> Option<AgentToolPresentation>>;
pub type MessagePresentation =
    Rc<dyn Fn(&Value, bool, &TranscriptStyle) -> Option<ComponentHandle>>;

// Only these two kinds of custom message have a place in the transcript. Any
// other kind must not leave the blank line that precedes a rendered message.
const BACKGROUND_BASH_COMPLETION_MESSAGE_TYPE: &str = "felan-background-bash-completion";

enum Expandable {
    Tool(Rc<RefCell<TranscriptTool>>),
    Skill(Rc<RefCell<TranscriptSkillInvocation>>),
    Compaction(Rc<RefCell<TranscriptCompaction>>),
    Shell(Rc<RefCell<ShellExecution>>),
}

impl Expandable {
    fn set_expanded(&self, value: bool) {
        match self {
            Self::Tool(item) => item.borrow_mut().set_expanded(value),
            Self::Skill(item) => item.borrow_mut().set_expanded(value),
            Self::Compaction(item) => item.borrow_mut().set_expanded(value),
            Self::Shell(item) => item.borrow_mut().set_expanded(value),
        }
    }
}

pub struct AgentTranscript {
    container: Container,
    style: TranscriptStyle,
    base_style: TranscriptStyle,
    tools: Rc<RefCell<ToolActivityState>>,
    keys: SharedKeybindings,
    darwin: bool,
    request: Rc<dyn Fn()>,
    tool_presentation: ToolPresentation,
    message_presentation: Option<MessagePresentation>,
    images: Option<Rc<ImageContext>>,
    terminal_images: Option<TerminalImagesHandle>,
    projection: Option<Rc<AgentViewTranscript>>,
    projected_pending: HashSet<String>,
    expanded: bool,
    hide_thinking: bool,
    assistants: HashMap<String, Rc<RefCell<TranscriptAssistant>>>,
    tool_components: HashMap<String, Rc<RefCell<TranscriptTool>>>,
    expandable: Vec<Expandable>,
    static_expandable_len: usize,
    stable_len: usize,
    user_keys: HashSet<(String, String)>,
    compaction_keys: HashSet<(u64, String)>,
    streamed: Option<Rc<RefCell<TranscriptAssistant>>>,
    completion: Vec<(Rc<Value>, Rc<RefCell<RenderedMessage>>)>,
}

impl AgentTranscript {
    pub fn new(
        style: TranscriptStyle,
        keys: SharedKeybindings,
        darwin: bool,
        request: Rc<dyn Fn()>,
        tool_presentation: ToolPresentation,
    ) -> Self {
        Self {
            container: Container::default(),
            base_style: style.clone(),
            style,
            tools: Rc::new(RefCell::new(ToolActivityState::new(
                LocalToolDisplayMode::Grouped,
                false,
            ))),
            keys,
            darwin,
            request,
            tool_presentation,
            message_presentation: None,
            images: None,
            terminal_images: None,
            projection: None,
            projected_pending: HashSet::new(),
            expanded: false,
            hide_thinking: false,
            assistants: HashMap::new(),
            tool_components: HashMap::new(),
            expandable: Vec::new(),
            static_expandable_len: 0,
            stable_len: 0,
            user_keys: HashSet::new(),
            compaction_keys: HashSet::new(),
            streamed: None,
            completion: Vec::new(),
        }
    }

    pub fn with_terminal_images(mut self, images: TerminalImagesHandle) -> Self {
        self.set_terminal_images(images);
        self
    }

    pub fn set_terminal_images(&mut self, images: TerminalImagesHandle) {
        self.terminal_images = Some(images);
    }

    pub fn set_images(&mut self, images: Option<Rc<ImageContext>>) {
        self.images = images;
    }
    pub fn set_message_presentation(&mut self, presentation: Option<MessagePresentation>) {
        self.message_presentation = presentation;
    }
    pub fn tools_expanded(&self) -> bool {
        self.expanded
    }
    pub fn tool_activity(&self) -> Rc<RefCell<ToolActivityState>> {
        self.tools.clone()
    }

    pub fn set_tools_expanded(&mut self, expanded: bool) {
        self.expanded = expanded;
        for item in &self.expandable {
            item.set_expanded(expanded);
        }
        for (_, item) in &self.completion {
            item.borrow_mut().set_expanded(expanded);
        }
        (self.request)();
    }

    pub fn set_thinking_hidden(&mut self, hidden: bool) {
        if hidden == self.hide_thinking {
            return;
        }
        self.hide_thinking = hidden;
        for component in self.assistants.values() {
            component.borrow_mut().set_hide_thinking(hidden);
        }
        if let Some(stream) = &self.streamed {
            stream.borrow_mut().set_hide_thinking(hidden);
        }
        (self.request)();
    }

    pub fn toggle_hints(&self) -> (String, String) {
        let keys = self.keys.read().unwrap_or_else(|error| error.into_inner());
        let tools = if self.expanded {
            "collapse tools"
        } else {
            "expand tools"
        };
        let thinking = if self.hide_thinking {
            "show thinking"
        } else {
            "hide thinking"
        };
        (
            format!(
                "{} {tools}",
                key_text(&keys, "app.tools.expand", self.darwin)
            ),
            format!(
                "{} {thinking}",
                key_text(&keys, "app.thinking.toggle", self.darwin)
            ),
        )
    }

    pub fn detach(&mut self) {
        self.container.clear();
        self.assistants.clear();
        self.tool_components.clear();
        self.expandable.clear();
        self.user_keys.clear();
        self.compaction_keys.clear();
        self.completion.clear();
        self.streamed = None;
        self.projection = None;
        self.projected_pending.clear();
        self.stable_len = 0;
        self.static_expandable_len = 0;
    }

    pub fn show_snapshot(&mut self, messages: &[Rc<Value>], cwd: &str, now: f64) {
        self.detach();
        self.hide_thinking = false;
        self.style = self.base_style.clone();
        self.tools = Rc::new(RefCell::new(ToolActivityState::new(
            LocalToolDisplayMode::Grouped,
            true,
        )));
        self.tools
            .borrow_mut()
            .show_snapshot_iter(messages.iter().map(Rc::as_ref), cwd, None, now);
        for message in messages {
            self.replay(message, false, None);
        }
        (self.request)();
    }

    pub fn show_projection(&mut self, projection: Rc<AgentViewTranscript>, now: f64) {
        if self
            .projection
            .as_ref()
            .is_some_and(|previous| Rc::ptr_eq(previous, &projection))
        {
            return;
        }
        let history_bound = history_len(&projection).unwrap_or_default();
        let history = &projection.messages[..history_bound];
        let trailing: Vec<_> = projection.messages[history_bound..]
            .iter()
            .map(|message| message.as_ref().clone())
            .collect();
        let pending: HashSet<_> = projection.pending_tools.iter().cloned().collect();
        let live = || SnapshotLive {
            streaming: projection.streaming.as_deref(),
            trailing_messages: &trailing,
            pending_tool_calls: &pending,
        };
        let previous = self.projection.clone();
        let prior_history = previous
            .as_deref()
            .and_then(history_len)
            .unwrap_or_default();
        let mut extend = previous
            .as_ref()
            .is_some_and(|previous| can_extend(previous, &projection));
        let mut tail_changed = true;
        if extend && let Some(previous) = &previous {
            tail_changed = prior_history != history_bound
                || previous.streaming.as_deref() != projection.streaming.as_deref()
                || previous.pending_tools != projection.pending_tools
                || previous.streaming_content != projection.streaming_content
                || previous.messages[prior_history..] != projection.messages[history_bound..];
            if tail_changed {
                extend = self.tools.borrow_mut().extend_snapshot_iter(
                    history[prior_history..].iter().map(Rc::as_ref),
                    live(),
                    now,
                );
            }
        }
        let mut replay_start = prior_history;
        if !extend {
            let initialize = previous.as_ref().is_none_or(|previous| {
                previous.agent_id != projection.agent_id
                    || previous.settings.hide_thinking != projection.settings.hide_thinking
            });
            self.detach();
            if initialize {
                self.hide_thinking = projection.settings.hide_thinking;
            }
            self.style = self.base_style.clone();
            self.style.padding = usize::from(projection.settings.output_pad != 0);
            self.style.mermaid = projection.settings.mermaid.unwrap_or_default();
            self.tools = Rc::new(RefCell::new(ToolActivityState::new(
                projection.settings.tool_mode,
                false,
            )));
            self.tools.borrow_mut().show_snapshot_iter(
                history.iter().map(Rc::as_ref),
                &projection.cwd,
                Some(live()),
                now,
            );
            replay_start = 0;
        }
        self.projection = Some(projection.clone());
        if !extend || tail_changed {
            self.container.children.truncate(self.stable_len);
            self.expandable.truncate(self.static_expandable_len);
            let old_stream = self.streamed.take();
            if let Some(old_stream) = old_stream
                && previous
                    .as_ref()
                    .and_then(|previous| previous.streaming.as_ref())
                    .zip(projection.streaming.as_ref())
                    .is_some_and(|(previous, next)| assistant_key(previous) == assistant_key(next))
            {
                self.streamed = Some(old_stream);
            }
            for index in replay_start..history_bound {
                self.replay_at(&projection, index);
            }
            self.stable_len = self.container.children.len();
            self.static_expandable_len = self.expandable.len();
            for index in history_bound..projection.messages.len() {
                self.replay_at(&projection, index);
            }
            self.annotations(&projection, projection.messages.len());
            if let Some(streaming) = &projection.streaming
                && streaming["role"] == "assistant"
            {
                let stream = self.streamed.get_or_insert_with(|| {
                    component_handle(
                        TranscriptAssistant::new(
                            streaming.clone(),
                            self.hide_thinking,
                            true,
                            self.style.clone(),
                        )
                        .with_terminal_images(self.terminal_images.clone()),
                    )
                });
                stream.borrow_mut().update_content(streaming.clone(), true);
                self.container.add_child(stream.clone());
                self.add_tools(streaming);
            } else if let Some(parts) = &projection.streaming_content {
                for part in parts {
                    self.spacer();
                    let component: ComponentHandle = match part {
                        StreamContent::Text { text } => component_handle(
                            MarkdownView::new(Markdown::new(
                                text,
                                self.style.padding,
                                0,
                                self.style.markdown.clone(),
                                None,
                                self.style.assistant_markdown((self.style.theme)(), true),
                            ))
                            .with_terminal_images(self.terminal_images.clone()),
                        ),
                        StreamContent::Thinking { thinking } => {
                            self.style.thinking_with_terminal_images(
                                thinking,
                                self.hide_thinking,
                                self.terminal_images.clone(),
                            )
                        }
                    };
                    self.container.add_child(component);
                }
            }
        }
        for (id, tool) in &self.tool_components {
            tool.borrow_mut()
                .set_execution_started(pending.contains(id));
        }
        let old_tools: HashMap<_, _> = previous
            .iter()
            .flat_map(|previous| &previous.tools)
            .map(|tool| (string(&tool["id"]), tool))
            .collect();
        for tool in &projection.tools {
            let id = string(&tool["id"]);
            if !self.projected_pending.contains(id) {
                continue;
            }
            if extend
                && !tail_changed
                && old_tools.get(id).is_some_and(|previous| *previous == tool)
            {
                continue;
            }
            let state = match tool["state"].as_str() {
                Some("running") => ProjectedToolState::Running,
                Some("completed") => ProjectedToolState::Completed,
                Some("failed") => ProjectedToolState::Failed,
                Some("interrupted") => ProjectedToolState::Interrupted,
                _ => continue,
            };
            let mut output = string(&tool["output"]).to_owned();
            if tool["truncated"] == true {
                output.push_str("\n[Tool output truncated]");
            }
            self.tools.borrow_mut().project_tool(id, state, output);
            if state != ProjectedToolState::Running {
                self.projected_pending.remove(id);
            }
        }
    }

    fn spacer(&mut self) {
        self.container.add_child(component_handle(Spacer::new(1)));
    }

    fn hint(&self) -> Rc<dyn Fn() -> String> {
        let keys = self.keys.clone();
        let darwin = self.darwin;
        Rc::new(move || {
            key_text(
                &keys.read().unwrap_or_else(|error| error.into_inner()),
                "app.tools.expand",
                darwin,
            )
        })
    }

    fn replay_at(&mut self, projection: &AgentViewTranscript, index: usize) {
        self.annotations(projection, index);
        let method = projection
            .compactions
            .iter()
            .find(|method| method.message == index)
            .map(|method| method.method);
        self.replay(
            &projection.messages[index],
            projection.running_shells.contains(&index),
            method,
        );
    }

    fn annotations(&mut self, projection: &AgentViewTranscript, index: usize) {
        for note in projection.notes.iter().filter(|note| note.before == index) {
            self.spacer();
            let color = match note.level {
                NoteLevel::Info => ThemeColor::Dim,
                NoteLevel::Warning => ThemeColor::Warning,
                NoteLevel::Error => ThemeColor::Error,
            };
            self.container.add_child(component_handle(TranscriptNote {
                theme: self.style.theme.clone(),
                color,
                text: transcript_note_text(&note.text, note.level),
                styled: None,
            }));
        }
        for fallback in projection
            .fallbacks
            .iter()
            .filter(|fallback| fallback.before == index)
        {
            self.container.add_child(component_handle(
                MarkdownView::new(Markdown::new(
                    &fallback.text,
                    self.style.padding,
                    0,
                    self.style.markdown.clone(),
                    None,
                    Default::default(),
                ))
                .with_terminal_images(self.terminal_images.clone()),
            ));
        }
    }

    fn replay(
        &mut self,
        message: &Rc<Value>,
        running_shell: bool,
        method: Option<crate::compaction_presentation::CompactionMethod>,
    ) {
        match message["role"].as_str() {
            Some("bashExecution") => {
                if let Ok(message) =
                    serde_json::from_value::<ShellExecutionMessage>(message.as_ref().clone())
                {
                    let mut shell = ShellExecution::new(
                        message,
                        running_shell,
                        self.style.padding,
                        self.style.theme.clone(),
                        self.keys.clone(),
                    );
                    shell.set_expanded(self.expanded);
                    let shell = component_handle(shell);
                    self.expandable.push(Expandable::Shell(shell.clone()));
                    self.container.add_child(shell);
                }
            }
            Some("custom") if message["display"] == true => {
                let fallback = message_text(&message["content"]);
                if message["customType"] == SESSION_EXECUTION_COMPLETION_MESSAGE_TYPE
                    || (message["customType"] == BACKGROUND_BASH_COMPLETION_MESSAGE_TYPE
                        && self.message_presentation.is_some())
                {
                    self.spacer();
                    let rendered = component_handle(RenderedMessage {
                        message: message.clone(),
                        fallback,
                        style: self.style.clone(),
                        custom: self.message_presentation.clone(),
                        expanded: self.expanded,
                        built: None,
                    });
                    self.completion.push((message.clone(), rendered.clone()));
                    self.container.add_child(rendered);
                }
            }
            Some("user") => self.add_user(message),
            Some("assistant") => {
                let key = assistant_key(message);
                let component = if let Some(existing) = self.assistants.get(&key) {
                    existing.borrow_mut().update_content(message.clone(), false);
                    None
                } else {
                    Some(component_handle(
                        TranscriptAssistant::new(
                            message.clone(),
                            self.hide_thinking,
                            false,
                            self.style.clone(),
                        )
                        .with_terminal_images(self.terminal_images.clone()),
                    ))
                };
                if let Some(component) = component {
                    self.container.add_child(component.clone());
                    self.assistants.insert(key, component);
                }
                self.add_tools(message);
            }
            Some("toolResult") => {
                self.projected_pending
                    .remove(string(&message["toolCallId"]));
            }
            Some("compactionSummary") => {
                let key = (
                    message["tokensBefore"].as_u64().unwrap_or_default(),
                    string(&message["summary"]).to_owned(),
                );
                if self.compaction_keys.insert(key) {
                    let mut component = TranscriptCompaction::new(
                        message.clone(),
                        method,
                        CompactionLayout::Boxed,
                        self.style.theme.clone(),
                        self.style.markdown.clone(),
                        self.hint(),
                        self.style.padding,
                    )
                    .with_terminal_images(self.terminal_images.clone());
                    component.set_expanded(self.expanded);
                    let component = component_handle(component);
                    self.expandable
                        .push(Expandable::Compaction(component.clone()));
                    self.spacer();
                    self.container.add_child(component);
                }
            }
            _ => (),
        }
    }

    fn add_tools(&mut self, message: &Value) {
        for part in items(&message["content"]).filter(|part| part["type"] == "toolCall") {
            let id = string(&part["id"]);
            if self.tool_components.contains_key(id) {
                continue;
            }
            let definition = (self.tool_presentation)(string(&part["name"])).unwrap_or_default();
            let mut tool = TranscriptTool::new(
                id.into(),
                self.tools.clone(),
                self.style.clone(),
                definition,
                self.hint(),
            );
            tool.set_expanded(self.expanded);
            if let Some(projection) = &self.projection
                && projection.settings.show_images
            {
                tool.set_images(self.images.clone(), projection.settings.image_width_cells);
            }
            if !matches!(message["stopReason"].as_str(), Some("aborted" | "error")) {
                self.projected_pending.insert(id.into());
            }
            let tool = component_handle(tool);
            self.tool_components.insert(id.into(), tool.clone());
            self.expandable.push(Expandable::Tool(tool.clone()));
            self.container.add_child(tool);
        }
    }

    fn add_user(&mut self, message: &Value) {
        let content = &message["content"];
        let owned;
        let mut text = if let Some(text) = content.as_str() {
            text
        } else {
            owned = items(content)
                .filter(|part| part["type"] == "text")
                .filter_map(|part| part["text"].as_str())
                .collect::<String>();
            &owned
        };
        if text.is_empty()
            || !self
                .user_keys
                .insert((felan_json::to_string(&message["timestamp"]), text.into()))
        {
            return;
        }
        if let Some(skill) = parse_skill_block(text) {
            let mut component =
                TranscriptSkillInvocation::new(&skill, self.style.clone(), self.hint())
                    .with_terminal_images(self.terminal_images.clone());
            component.set_expanded(self.expanded);
            let component = component_handle(component);
            self.spacer();
            self.container.add_child(component.clone());
            self.expandable.push(Expandable::Skill(component));
            if skill.user_message.is_empty() {
                return;
            }
            self.spacer();
            text = skill.user_message;
        }
        let fg = self.style.theme.clone();
        let bg = fg.clone();
        let default = DefaultTextStyle {
            color: Some(Rc::new(move |text| {
                fg().fg(ThemeColor::UserMessageText, text)
            })),
            bg_color: Some(Rc::new(move |text| bg().bg(ThemeBg::UserMessageBg, text))),
            ..Default::default()
        };
        self.container.add_child(component_handle(
            MarkdownView::new(Markdown::new(
                text,
                self.style.padding,
                1,
                self.style.markdown.clone(),
                Some(default),
                MarkdownOptions {
                    preserve_ordered_list_markers: true,
                    preserve_backslash_escapes: true,
                    ..Default::default()
                },
            ))
            .with_terminal_images(self.terminal_images.clone()),
        ));
    }
}

impl AgentTranscript {
    pub fn handle_shortcut(&mut self, data: &str) -> bool {
        let (expand, thinking) = {
            let keys = self.keys.read().unwrap_or_else(|error| error.into_inner());
            (
                keys.matches(data.as_bytes(), "app.tools.expand"),
                keys.matches(data.as_bytes(), "app.thinking.toggle"),
            )
        };
        if expand {
            self.set_tools_expanded(!self.expanded);
        } else if thinking {
            self.set_thinking_hidden(!self.hide_thinking);
        }
        expand || thinking
    }
}

impl Component for AgentTranscript {
    fn render(&mut self, width: usize) -> Lines {
        self.container.render(width)
    }
    fn invalidate(&mut self) {
        self.container.invalidate();
    }
    fn handles_input(&self) -> bool {
        true
    }
    fn handle_input(&mut self, data: &str) {
        self.handle_shortcut(data);
    }
    fn handle_mouse(&mut self, event: MouseEvent) -> Option<MouseResponse> {
        self.container.handle_mouse(event)
    }
}

struct TranscriptNote {
    theme: ThemeSource,
    color: ThemeColor,
    text: String,
    styled: Option<(Rc<Theme>, Text)>,
}

impl Component for TranscriptNote {
    fn render(&mut self, width: usize) -> Lines {
        let theme = (self.theme)();
        if self
            .styled
            .as_ref()
            .is_none_or(|(current, _)| !Rc::ptr_eq(current, &theme))
        {
            let text = Text::new(theme.fg(self.color, &self.text), 1, 0, None);
            self.styled = Some((theme, text));
        }
        self.styled
            .as_mut()
            .map_or_else(Lines::default, |(_, text)| text.render(width))
    }

    fn invalidate(&mut self) {
        self.styled = None;
    }
}

type RenderedComponent = (Rc<Theme>, Option<ComponentHandle>);
struct RenderedMessage {
    message: Rc<Value>,
    fallback: String,
    style: TranscriptStyle,
    custom: Option<MessagePresentation>,
    expanded: bool,
    built: Option<RenderedComponent>,
}
impl RenderedMessage {
    fn set_expanded(&mut self, value: bool) {
        if self.expanded != value {
            self.expanded = value;
            self.invalidate();
        }
    }
}
impl Component for RenderedMessage {
    fn render(&mut self, width: usize) -> Lines {
        let theme = (self.style.theme)();
        if self
            .built
            .as_ref()
            .is_none_or(|(current, _)| !Rc::ptr_eq(current, &theme))
        {
            let built: Option<ComponentHandle> =
                if self.message["customType"] == SESSION_EXECUTION_COMPLETION_MESSAGE_TYPE {
                    Some(component_handle(SubagentCompletionComponent::new(
                        &completion_notices(&self.message["details"]),
                        &self.fallback,
                        self.expanded,
                        self.style.padding,
                        theme.clone(),
                    )))
                } else {
                    self.custom
                        .as_ref()
                        .and_then(|render| render(&self.message, self.expanded, &self.style))
                };
            self.built = Some((theme, built));
        }
        self.built
            .as_ref()
            .and_then(|(_, built)| built.as_ref())
            .map_or_else(Lines::default, |built| built.borrow_mut().render(width))
    }
    fn invalidate(&mut self) {
        self.built = None;
    }
}

fn history_len(projection: &AgentViewTranscript) -> Option<usize> {
    let mut length = projection.messages.len();
    while length > 0
        && projection.running_shells.contains(&(length - 1))
        && projection.messages[length - 1]["role"] == "bashExecution"
    {
        length -= 1;
    }
    (projection.running_shells.len() == projection.messages.len() - length).then_some(length)
}

fn can_extend(left: &AgentViewTranscript, right: &AgentViewTranscript) -> bool {
    let (Some(before), Some(after)) = (history_len(left), history_len(right)) else {
        return false;
    };
    if after < before
        || left.agent_id != right.agent_id
        || left.cwd != right.cwd
        || left.settings != right.settings
        || left.notes != right.notes
        || left.fallbacks != right.fallbacks
        || left.compactions != right.compactions
    {
        return false;
    }
    if [&left.streaming, &right.streaming]
        .into_iter()
        .flatten()
        .any(|message| {
            message["role"] != "assistant"
                || items(&message["content"]).any(|part| part["type"] == "toolCall")
        })
    {
        return false;
    }
    if left.messages[..before]
        .iter()
        .zip(&right.messages)
        .any(|(left, right)| !Rc::ptr_eq(left, right) && left.as_ref() != right.as_ref())
    {
        return false;
    }
    let tools: HashSet<_> = right.tools.iter().map(|tool| string(&tool["id"])).collect();
    let results: HashSet<_> = right
        .messages
        .iter()
        .filter(|message| message["role"] == "toolResult")
        .map(|message| string(&message["toolCallId"]))
        .collect();
    left.tools.iter().all(|tool| {
        let id = string(&tool["id"]);
        tools.contains(id) || results.contains(id)
    })
}

fn assistant_key(message: &Value) -> String {
    let stamp = message
        .get("timestamp")
        .map_or_else(|| "undefined".into(), felan_json::to_string);
    format!(
        "{stamp}:{}:{}",
        message["provider"].as_str().unwrap_or("undefined"),
        message["model"].as_str().unwrap_or("undefined")
    )
}
