use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    time::Duration,
};

use felan_client::{
    ConnectionStatus,
    reducer::SessionStatus,
    ui::{status_text, ui_text},
};
use felan_protocol::{Execution, Operation};
use felan_tui_agents::{AgentRailEditor, AgentRailEditorOptions};
use felan_tui_core::{Component, Container, Lines, component_handle, erase_component, lines};
use felan_tui_dialogs::dialogs::{ThemeSource, TuiDialogs};
use felan_tui_editor::{
    CombinedAutocompleteProvider, Editor, EditorComponent, EditorOptions, EditorTheme,
    RealAutocompleteIo,
};
use felan_tui_forms::ask_user_tool_presentation;
use felan_tui_input::{SharedKeybindings, is_key_release};
use felan_tui_panels::{
    powerline::{Config, Display, PowerlineFooter},
    processes::completion_presentation,
};
use felan_tui_screen::{InputAction, SharedTui, WheelScrollLines};
use felan_tui_view::{
    client::powerline_presenter::{is_powerline_presentation, powerline_inputs, process_status},
    renderers::tools::terminal_tool_presentation,
    startup_header::{StartupQuiet, startup_header_with_trial_label, startup_prompts},
    subagents::{
        agent_transcript::AgentTranscript,
        transcript_components::TranscriptStyle,
        types::{MermaidMode, NoteLevel, TranscriptSettings},
    },
    theme::{Theme, ThemeColor, client_markdown_theme, client_select_list_theme},
    tool_activity::LocalToolDisplayMode,
    transcript::{TranscriptProjector, transcript_note_text},
};
use felan_tui_widgets::{
    ScrollFollow, ScrollView, ScrollViewOptions, ScrollViewScrollbar, StackEntry,
    StackEntryOptions, StackOptions, Text, TruncatedText, VStack,
};
use serde_json::Value;
use tokio::{
    sync::{Notify, mpsc},
    time::Instant,
};

use crate::{
    commands::tui_commands,
    controller::{TuiSessionController, connection_text, is_idle, now_ms, rows, string},
    interactions::LocalDialogs,
};

/// Shortcuts that run a session command. None has a default key.
const SESSION_SHORTCUTS: [(&str, &str); 4] = [
    ("app.session.new", "/new"),
    ("app.session.tree", "/tree"),
    ("app.session.fork", "/fork"),
    ("app.session.resume", "/sessions"),
];

fn current_model(snapshot: &Value) -> (&[Value], Option<usize>) {
    let models = rows(&snapshot["catalog"]["models"]);
    let current = &snapshot["model"];
    let at = models
        .iter()
        .position(|m| m["provider"] == current["provider"] && m["id"] == current["id"]);
    (models, at)
}

/// The model after or before the session's model in the catalog, as `provider/id`. A model that is not
/// in the catalog counts as standing before the first one.
fn next_model(snapshot: &Value, backward: bool) -> Option<String> {
    let (models, at) = current_model(snapshot);
    let count = models.len() as isize;
    if count == 0 {
        return None;
    }
    let at = at.map_or(-1, |at| at as isize);
    let step = if backward { -1 } else { 1 };
    let model = &models[(at + step + count).rem_euclid(count) as usize];
    Some(format!(
        "{}/{}",
        string(&model["provider"]),
        string(&model["id"])
    ))
}

/// The thinking level after the session's level among the levels of its model.
fn next_thinking(snapshot: &Value) -> Option<String> {
    let (models, at) = current_model(snapshot);
    let levels = rows(&models[at?]["thinking"]);
    if levels.is_empty() {
        return None;
    }
    let at = levels
        .iter()
        .position(|level| *level == snapshot["thinking"])
        .map_or(0, |at| (at + 1) % levels.len());
    Some(string(&levels[at]).into())
}

pub enum Input {
    Submit(String, bool),
    Interrupt,
    Exit,
    Clear,
    FollowUp,
    Dequeue,
    Expanded,
    Agent(String),
}

pub struct DaemonTuiScreen {
    pub controller: Rc<TuiSessionController>,
    pub dialogs: LocalDialogs,
    pub editor: Rc<RefCell<AgentRailEditor>>,
    pub scroll: Rc<RefCell<ScrollView>>,
    root: Rc<RefCell<VStack>>,
    header: Rc<RefCell<Text>>,
    startup_quiet: Rc<Cell<StartupQuiet>>,
    notices: Rc<RefCell<Container>>,
    queue: Rc<RefCell<Container>>,
    activity: Rc<RefCell<WorkingIndicator>>,
    transcript: Rc<RefCell<AgentTranscript>>,
    projector: RefCell<TranscriptProjector>,
    transcript_key: RefCell<Option<TranscriptKey>>,
    voice_status: Rc<RefCell<VoiceStatusLine>>,
    footer: Rc<RefCell<PowerlineFooter>>,
    has_footer: Rc<Cell<bool>>,
    footer_input: RefCell<Option<(Vec<Value>, Value)>>,
    footer_revision: Cell<u64>,
    commands: RefCell<Option<(String, Value)>>,
    thinking: Rc<RefCell<String>>,
    progress_active: Cell<bool>,
    startup: Cell<bool>,
    input_enabled: Rc<Cell<bool>>,
    trial: bool,
    draft_cwd: String,
}

#[derive(PartialEq, Eq)]
struct TranscriptKey {
    session: String,
    revision: u64,
    streams: Vec<(String, u64, usize)>,
    generation: u64,
}

impl DaemonTuiScreen {
    pub fn new(
        controller: Rc<TuiSessionController>,
        tui: SharedTui,
        theme: ThemeSource,
        keys: SharedKeybindings,
        version: Rc<str>,
        cwd: String,
        trial: bool,
    ) -> (Self, mpsc::UnboundedReceiver<Input>) {
        let wake = Rc::new(Notify::new());
        let (send, receive) = mpsc::unbounded_channel();
        let host = tui.borrow().host();
        let thinking = Rc::new(RefCell::new("off".to_owned()));
        let bash = Rc::new(Cell::new(false));
        let mut editor = Editor::new(
            host.clone(),
            EditorTheme {
                border_color: Rc::new({
                    let (thinking, theme, bash) = (thinking.clone(), theme.clone(), bash.clone());
                    move |text| {
                        (theme)().fg(
                            if bash.get() {
                                ThemeColor::BashMode
                            } else {
                                ThemeColor::thinking_border(&thinking.borrow())
                            },
                            text,
                        )
                    }
                }),
                select_list: client_select_list_theme({
                    let theme = theme.clone();
                    move || theme()
                }),
            },
            EditorOptions {
                padding_x: 1,
                autocomplete_max_visible: Some(5),
            },
        );
        editor.set_on_change(Some(Box::new(move |text| {
            bash.set(text.trim_start().starts_with('!'))
        })));
        editor.set_on_submit(Some(Box::new({
            let send = send.clone();
            move |text| {
                let _ = send.send(Input::Submit(text.into(), false));
            }
        })));
        let editor = component_handle(AgentRailEditor::new(
            editor,
            AgentRailEditorOptions {
                host: host.clone(),
                clock: Rc::new(|| now_ms() as i64),
                theme: theme.clone(),
                keybindings: keys.clone(),
                open_agent: Rc::new({
                    let send = send.clone();
                    move |id| {
                        let _ = send.send(Input::Agent(id.into()));
                    }
                }),
                render_rail_in_editor: false,
            },
        ));
        let images = tui.borrow().terminal_images();
        let transcript = component_handle(
            AgentTranscript::new(
                TranscriptStyle {
                    theme: theme.clone(),
                    markdown: Rc::new(client_markdown_theme({
                        let theme = theme.clone();
                        move || theme()
                    })),
                    padding: 1,
                    mermaid: MermaidMode::Streaming,
                    transform_mermaid: Some(crate::mermaid::mermaid_transform(images.clone())),
                },
                keys.clone(),
                cfg!(target_os = "macos"),
                Rc::new(move || host.request_render()),
                Rc::new(|name| {
                    ask_user_tool_presentation(name).or_else(|| terminal_tool_presentation(name))
                }),
            )
            .with_terminal_images(images.clone()),
        );
        {
            let mut transcript = transcript.borrow_mut();
            transcript.set_images(crate::terminal_capabilities::tool_images(&images));
            transcript.set_message_presentation(Some(completion_presentation()));
        }
        let header = component_handle(Text::new("", 1, 1, None));
        let startup_quiet = Rc::new(Cell::new(StartupQuiet::Off));
        let prompts = component_handle(StartupPrompts {
            controller: controller.clone(),
            theme: theme.clone(),
            quiet: startup_quiet.clone(),
        });
        let notices = component_handle(Container::default());
        let content = component_handle(Container::default());
        content.borrow_mut().add_child(erase_component(&header));
        content.borrow_mut().add_child(erase_component(&prompts));
        content.borrow_mut().add_child(erase_component(&transcript));
        content.borrow_mut().add_child(erase_component(&notices));
        let scroll = component_handle(ScrollView::new(
            erase_component(&content),
            ScrollViewOptions {
                follow: ScrollFollow::End,
                primary: true,
                scrollbar: ScrollViewScrollbar::Auto,
                ..Default::default()
            },
        ));
        let queue = component_handle(Container::default());
        let activity = component_handle(WorkingIndicator::default());
        let inline = component_handle(Container::default());
        let frame_width = Rc::new(Cell::new(tui.borrow().terminal().columns()));
        let voice_status = component_handle(VoiceStatusLine {
            text: String::new(),
            theme: theme.clone(),
            frame_width: frame_width.clone(),
        });
        let footer = component_handle(PowerlineFooter::default());
        let has_footer = Rc::new(Cell::new(false));
        let rail = component_handle(Rail(editor.clone()));
        let inline_active = Rc::new(Cell::new(false));
        let editor_visible = StackEntryOptions {
            shrink: Some(0),
            visible: Some(Rc::new({
                let active = inline_active.clone();
                move |_| !active.get()
            })),
            ..Default::default()
        };
        let fixed = StackEntryOptions {
            shrink: Some(0),
            ..Default::default()
        };
        let root = component_handle(VStack::new(
            vec![
                StackEntry::new(
                    scroll.clone(),
                    StackEntryOptions {
                        basis: Some(0),
                        grow: Some(1),
                        min_size: Some(0),
                        ..Default::default()
                    },
                ),
                StackEntry::new(erase_component(&queue), editor_visible.clone()),
                StackEntry::new(erase_component(&activity), editor_visible.clone()),
                StackEntry::new(erase_component(&editor), editor_visible),
                StackEntry::new(
                    erase_component(&inline),
                    StackEntryOptions {
                        shrink: Some(1),
                        min_size: Some(1),
                        visible: Some(Rc::new({
                            let active = inline_active.clone();
                            move |_| active.get()
                        })),
                        ..Default::default()
                    },
                ),
                StackEntry::new(erase_component(&voice_status), fixed.clone()),
                StackEntry::new(
                    erase_component(&footer),
                    StackEntryOptions {
                        visible: Some(Rc::new({
                            let has_footer = has_footer.clone();
                            move |_| has_footer.get()
                        })),
                        ..fixed.clone()
                    },
                ),
                StackEntry::new(erase_component(&rail), fixed),
            ],
            StackOptions::default(),
        ));
        let mut dialogs = TuiDialogs::new(theme.clone());
        let input_enabled = Rc::new(Cell::new(true));
        let listener_inline = inline_active.clone();
        dialogs.set_inline(
            Box::new({
                let editor = editor.clone();
                move |tui, component| {
                    inline_active.set(true);
                    inline.borrow_mut().add_child(component.clone());
                    tui.set_focus(Some(component.clone()));
                    tui.request_render();
                    let (inline, inline_active, editor) =
                        (inline.clone(), inline_active.clone(), editor.clone());
                    Ok(Box::new(move |tui| {
                        inline.borrow_mut().remove_child(&component);
                        inline_active.set(false);
                        tui.set_focus(Some(erase_component(&editor)));
                        tui.request_render();
                        Ok(())
                    }))
                }
            }),
            Some(Box::new({
                let host = tui.borrow().host();
                let editor = editor.clone();
                let footer = footer.clone();
                let voice_status = voice_status.clone();
                move || {
                    let width = frame_width.get();
                    host.terminal_rows()
                        .saturating_sub(
                            editor.borrow_mut().render_rail(width).len()
                                + footer.borrow_mut().render(width).len()
                                + voice_status.borrow_mut().render(width).len(),
                        )
                        .max(1)
                }
            })),
        );
        {
            let mut tui = tui.borrow_mut();
            tui.set_layout_root(Some(root.clone().into()));
            tui.set_focus(Some(erase_component(&editor)));
            let input_editor = editor.clone();
            let input_keys = keys.clone();
            let input_transcript = transcript.clone();
            let input_wake = wake.clone();
            let input_controller = controller.clone();
            let enabled = input_enabled.clone();
            tui.add_input_listener(move |data| {
                input_wake.notify_one();
                if !enabled.get() || listener_inline.get() || is_key_release(data.as_bytes()) {
                    return InputAction::Keep;
                }
                let binding = |action| {
                    input_keys
                        .read()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .matches(data.as_bytes(), action)
                };
                let editor_accepts_shortcut = || {
                    let editor = input_editor.borrow();
                    !editor.is_rail_focused() && !editor.editor().is_showing_autocomplete()
                };
                let command = if binding("app.interrupt")
                    && editor_accepts_shortcut()
                    && input_controller.with_snapshot(|s| s.is_some_and(|s| !is_idle(s)))
                {
                    Some(Input::Interrupt)
                } else if binding("app.clear") {
                    Some(Input::Clear)
                } else if binding("app.exit") && input_editor.borrow().editor().text().is_empty() {
                    Some(Input::Exit)
                } else if binding("app.tools.inspect") {
                    Some(Input::Submit("/tools".into(), true))
                } else if binding("app.history.search") {
                    Some(Input::Submit("/prompt-history".into(), true))
                } else if binding("app.agents.open") {
                    Some(Input::Agent(String::new()))
                } else if binding("app.model.select") {
                    Some(Input::Submit("/model".into(), true))
                } else if let Some((_, command)) =
                    SESSION_SHORTCUTS.iter().find(|(action, _)| binding(action))
                {
                    Some(Input::Submit((*command).into(), true))
                } else if binding("app.model.cycleForward") || binding("app.model.cycleBackward") {
                    let backward = binding("app.model.cycleBackward");
                    let next = input_controller
                        .with_snapshot(|snapshot| snapshot.and_then(|s| next_model(s, backward)));
                    // The key is taken even when the catalog has no model to move to.
                    let Some(model) = next else {
                        return InputAction::Consume;
                    };
                    Some(Input::Submit(format!("/model {model}"), true))
                } else if binding("app.thinking.cycle") {
                    let next =
                        input_controller.with_snapshot(|snapshot| snapshot.and_then(next_thinking));
                    let Some(level) = next else {
                        return InputAction::Consume;
                    };
                    Some(Input::Submit(format!("/thinking {level}"), true))
                } else if binding("app.message.followUp") {
                    Some(Input::FollowUp)
                } else if binding("app.message.dequeue")
                    && editor_accepts_shortcut()
                    && input_controller.supports(Operation::QueueClear)
                {
                    Some(Input::Dequeue)
                } else if binding("app.tools.expand") || binding("app.thinking.toggle") {
                    input_transcript.borrow_mut().handle_input(data);
                    if binding("app.tools.expand") {
                        Some(Input::Expanded)
                    } else {
                        return InputAction::Consume;
                    }
                } else {
                    None
                };
                if let Some(command) = command {
                    let _ = send.send(command);
                    InputAction::Consume
                } else {
                    InputAction::Keep
                }
            });
        }
        let dialogs = LocalDialogs {
            tui,
            dialogs: Rc::new(RefCell::new(dialogs)),
            theme,
            keys,
            version,
            wake,
        };
        (
            Self {
                controller,
                dialogs,
                editor,
                scroll,
                root,
                header,
                startup_quiet,
                notices,
                queue,
                activity,
                transcript,
                projector: RefCell::default(),
                transcript_key: RefCell::default(),
                voice_status,
                footer,
                has_footer,
                footer_input: RefCell::default(),
                footer_revision: Cell::default(),
                commands: RefCell::default(),
                thinking,
                progress_active: Cell::default(),
                startup: Cell::new(true),
                input_enabled,
                trial,
                draft_cwd: cwd,
            },
            receive,
        )
    }

    pub(crate) fn refresh_input_focus(&self) {
        self.input_enabled
            .set(self.focus_is_editor() && !self.dialogs.tui.borrow().has_overlay());
    }

    pub fn focus_is_editor(&self) -> bool {
        self.dialogs
            .tui
            .borrow()
            .focused_component()
            .is_some_and(|component| Rc::ptr_eq(component, &erase_component(&self.editor)))
    }

    pub fn draft(&self) -> String {
        self.editor.borrow().editor().expanded_text()
    }
    pub(crate) fn set_submit_disabled(&self, disabled: bool) {
        self.editor.borrow_mut().editor_mut().disable_submit = disabled;
    }
    pub(crate) fn remember_input(&self, text: &str) {
        self.editor
            .borrow_mut()
            .editor_mut()
            .add_to_history(crate::remote::history_input(text));
    }
    pub fn tools_expanded(&self) -> bool {
        self.transcript.borrow().tools_expanded()
    }
    pub fn set_draft(&self, text: &str) {
        self.editor.borrow_mut().editor_mut().set_text(text);
        self.dialogs.tui.borrow().request_render();
    }
    pub fn set_startup_complete(&self) {
        self.startup.set(false);
    }
    pub fn set_executions(&self, records: &[Rc<Execution>]) {
        self.editor.borrow_mut().set_records(records);
        self.dialogs.tui.borrow().request_render();
    }

    pub fn apply_preferences(&self, values: &Value) -> Result<(), String> {
        crate::preferences::apply_keybindings(&self.dialogs.keys, values)?;
        let mut tui = self.dialogs.tui.borrow_mut();
        tui.set_show_hardware_cursor(values["hardwareCursor"] == true)
            .map_err(|error| error.to_string())?;
        tui.set_clear_on_shrink(values["clearOnShrink"] == true);
        tui.set_copy_on_select(values["fullscreenCopyOnSelect"] == true);
        tui.set_wheel_scroll_lines(
            values["fullscreenWheelScrollLines"]
                .as_u64()
                .map_or(WheelScrollLines::Auto, |lines| {
                    WheelScrollLines::Fixed(lines as f64)
                }),
        );
        self.scroll
            .borrow_mut()
            .set_scrollbar(match values["fullscreenScrollbar"].as_str() {
                Some("always") => ScrollViewScrollbar::Always,
                Some("hidden") => ScrollViewScrollbar::Hidden,
                _ => ScrollViewScrollbar::Auto,
            });
        let mut editor = self.editor.borrow_mut();
        editor
            .editor_mut()
            .set_padding_x(values["editorPadding"].as_u64().unwrap_or(1) as usize);
        editor.editor_mut().set_autocomplete_max_visible(
            values["autocompleteMaxVisible"].as_u64().unwrap_or(5) as usize,
        );
        drop(editor);
        self.transcript_key.take();
        self.footer_input.take();
        self.root.borrow_mut().invalidate();
        tui.request_forced_render();
        Ok(())
    }

    pub(crate) fn activity_deadline(&self) -> Option<Instant> {
        self.activity.borrow().deadline
    }

    pub(crate) fn set_voice_status(&self, text: String) {
        self.voice_status.borrow_mut().text = text;
    }

    pub(crate) fn clear_footer(&self) {
        *self.footer.borrow_mut() = PowerlineFooter::default();
    }

    pub(crate) fn advance_activity(&self) {
        let mut activity = self.activity.borrow_mut();
        if let Some(deadline) = activity.deadline {
            let elapsed = (Instant::now() - deadline).as_millis() / WORKING_INTERVAL.as_millis();
            let steps = u32::try_from(elapsed + 1).unwrap_or(1);
            activity.frame = (activity.frame + steps as usize) % WORKING_FRAMES.len();
            activity.deadline = Some(deadline + WORKING_INTERVAL * steps);
            activity.invalidate();
            self.dialogs.tui.borrow().request_render();
        }
    }

    pub fn update(&self, values: &Value) {
        self.controller.refresh();
        self.update_view(values);
        self.dialogs.tui.borrow().request_render();
    }

    pub(crate) fn update_view(&self, values: &Value) {
        let theme = (self.dialogs.theme)();
        let expanded = self.transcript.borrow().tools_expanded();
        let quiet = match &values["quietStartup"] {
            Value::Bool(true) => StartupQuiet::All,
            Value::String(value) if value == "header" => StartupQuiet::Header,
            _ => StartupQuiet::Off,
        };
        self.startup_quiet.set(quiet);
        self.header
            .borrow_mut()
            .set_text(startup_header_with_trial_label(
                &theme,
                &self
                    .dialogs
                    .keys
                    .read()
                    .unwrap_or_else(std::sync::PoisonError::into_inner),
                &self.dialogs.version,
                expanded,
                quiet,
                self.trial,
            ));
        let connection = self.controller.client.status();
        let connection_error = self.controller.client.connection_error();
        let connecting = self.controller.client.reconnection().is_some()
            || connection == ConnectionStatus::Connecting;
        let unavailable = connection_text(&self.controller.client);
        let mut queue = self.queue.borrow_mut();
        queue.clear();
        let mut notices = self.notices.borrow_mut();
        notices.clear();
        let mut working = String::new();
        let mut running = false;
        let mut notice = |message: &str, color| {
            notices.add_child(component_handle(Text::new(
                theme.fg(color, &ui_text(message)),
                1,
                1,
                None,
            )))
        };
        self.has_footer.set(self.controller.has_session());
        let can_restore_queue = self.controller.supports(Operation::QueueClear);
        self.controller.with_attachment(|attachment| {
            let snapshot = attachment.and_then(|a| a.state.snapshot.as_ref());
            let reconnecting = connection_error.is_none()
                && (connecting
                    || (connection == ConnectionStatus::Ready
                        && attachment.is_some_and(|a| {
                            matches!(
                                a.state.status,
                                SessionStatus::Disconnected | SessionStatus::Recovering
                            )
                        })));
            if let Some(error) = &connection_error {
                notice(&error.message, ThemeColor::Warning);
            } else if attachment.is_some_and(|a| a.state.status == SessionStatus::Blocked) {
                notice(
                    "Session recovery did not complete. Use /reconnect to retry.",
                    ThemeColor::Warning,
                );
            } else if !reconnecting && connection != ConnectionStatus::Ready && !self.startup.get()
            {
                notice(
                    unavailable
                        .as_deref()
                        .unwrap_or("Daemon connection is unavailable."),
                    ThemeColor::Warning,
                );
            } else if snapshot.is_none() && !reconnecting && !self.startup.get() {
                notice(
                    "No session attached. Use /new or /sessions.",
                    ThemeColor::Warning,
                );
            }
            if reconnecting {
                working = "Reconnecting…".into();
            }
            let Some(snapshot) = snapshot else {
                if self.footer_input.take().is_some() {
                    *self.footer.borrow_mut() = PowerlineFooter::default();
                }
                self.controller.with_transcript(|_, notes, _| {
                    for entry in notes {
                        notice(
                            &transcript_note_text(&entry.text, entry.level),
                            match entry.level {
                                NoteLevel::Info => ThemeColor::Muted,
                                NoteLevel::Warning => ThemeColor::Warning,
                                NoteLevel::Error => ThemeColor::Error,
                            },
                        );
                    }
                });
                self.update_commands(None);
                return;
            };
            if snapshot["policy"]["effective"] == "acp-strict" {
                notice("Approvals required.", ThemeColor::Muted);
            }
            let pending = rows(&snapshot["queue"]);
            for item in pending {
                let prompt = &item["prompt"];
                let mut parts = vec![string(&prompt["text"])];
                parts.extend(rows(&prompt["attachments"]).iter().map(|part| {
                    match part["type"].as_str() {
                        Some("text") => string(&part["text"]),
                        Some("image") => "[image]",
                        _ => part["name"]
                            .as_str()
                            .unwrap_or_else(|| string(&part["uri"])),
                    }
                }));
                let label = parts
                    .join(" ")
                    .split_whitespace()
                    .collect::<Vec<_>>()
                    .join(" ");
                queue.add_child(component_handle(TruncatedText::new(
                    theme.fg(
                        ThemeColor::Dim,
                        &ui_text(&format!(
                            "{}: {label}",
                            if item["kind"] == "steer" {
                                "Steering"
                            } else {
                                "Follow-up"
                            }
                        )),
                    ),
                    1,
                    0,
                )));
            }
            if !pending.is_empty() && can_restore_queue {
                let keys = self
                    .dialogs
                    .keys
                    .read()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                let key = label_keys(keys.get_keys("app.message.dequeue"));
                if !key.is_empty() {
                    queue.add_child(component_handle(TruncatedText::new(
                        theme.fg(
                            ThemeColor::Dim,
                            &format!("↳ {key} to edit all queued messages"),
                        ),
                        1,
                        0,
                    )));
                }
            }
            let presentation = rows(&snapshot["presentation"]);
            let has_powerline = presentation.iter().any(is_powerline_presentation);
            if !has_powerline && let Some(processes) = process_status(rows(&snapshot["processes"]))
            {
                notice(&processes, ThemeColor::Muted);
            }
            for item in presentation {
                if item["kind"] == "status" && item["id"] != "working" && !has_powerline {
                    notice(&status_text(item), ThemeColor::Muted);
                } else if item["kind"] == "progress" {
                    let fraction = item["fraction"]
                        .as_f64()
                        .map_or_else(String::new, |fraction| {
                            format!(" ({}%)", (fraction * 100.0).round())
                        });
                    notice(
                        &format!(
                            "{}: {}{fraction}",
                            string(&item["label"]),
                            string(&item["state"])
                        ),
                        ThemeColor::Muted,
                    );
                }
            }
            if snapshot["run"]["state"] == "waiting" {
                notice("Waiting for UI", ThemeColor::Muted);
            }
            running = !is_idle(snapshot);
            if !reconnecting
                && matches!(
                    snapshot["run"]["state"].as_str(),
                    Some("running" | "cancelling")
                )
            {
                working = presentation
                    .iter()
                    .find(|item| item["kind"] == "status" && item["id"] == "working")
                    .map_or_else(|| "Working".into(), status_text);
            }
            let thinking = string(&snapshot["thinking"]);
            if self.thinking.borrow().as_str() != thinking {
                self.thinking.replace(thinking.into());
            }
            self.update_commands(Some(snapshot));
            self.update_transcript(snapshot, values);
            self.update_footer(snapshot, values);
        });
        let border = if self
            .editor
            .borrow()
            .editor()
            .text()
            .trim_start()
            .starts_with('!')
        {
            ThemeColor::BashMode
        } else {
            ThemeColor::thinking_border(&self.thinking.borrow())
        };
        {
            let mut activity = self.activity.borrow_mut();
            let deadline = activity.deadline;
            activity.update(working, theme, border);
            if activity.deadline != deadline {
                self.dialogs.wake.notify_one();
            }
        }
        let terminal_progress = values["terminalProgress"] == true && running;
        if self.progress_active.replace(terminal_progress) != terminal_progress {
            let _ = self
                .dialogs
                .tui
                .borrow_mut()
                .terminal_mut()
                .set_progress(terminal_progress);
        }
    }

    fn update_transcript(&self, snapshot: &Value, values: &Value) {
        let mut previous = self.transcript_key.borrow_mut();
        let session = string(&snapshot["session"]);
        let revision = snapshot["revision"].as_u64().unwrap_or_default();
        let generation = self.controller.generation();
        let streams = rows(&snapshot["activeStreams"]);
        let stream_length = |stream: &Value| stream["text"].as_str().map_or(0, str::len);
        let stream_offset = |stream: &Value| stream["offset"].as_u64().unwrap_or_default();
        if previous.as_ref().is_some_and(|old| {
            old.session == session
                && old.revision == revision
                && old.generation == generation
                && old.streams.len() == streams.len()
                && old
                    .streams
                    .iter()
                    .zip(streams)
                    .all(|((id, offset, len), stream)| {
                        *id == stream["id"]
                            && *offset == stream_offset(stream)
                            && *len == stream_length(stream)
                    })
        }) {
            return;
        }
        if previous.as_ref().is_none_or(|old| old.session != session) {
            self.projector.borrow_mut().clear();
        }
        let projection = self.controller.with_transcript(|history, notes, echoes| {
            self.projector.borrow_mut().project(
                snapshot,
                history,
                transcript_settings(values),
                notes,
                echoes,
            )
        });
        self.transcript
            .borrow_mut()
            .show_projection(Rc::new(projection), now_ms());
        *previous = Some(TranscriptKey {
            session: session.into(),
            revision,
            generation,
            streams: streams
                .iter()
                .map(|stream| {
                    (
                        string(&stream["id"]).into(),
                        stream_offset(stream),
                        stream_length(stream),
                    )
                })
                .collect(),
        });
    }

    fn update_footer(&self, snapshot: &Value, values: &Value) {
        let presentation = rows(&snapshot["presentation"]);
        let footer = presentation.iter().filter(|item| {
            is_powerline_presentation(item) || item["kind"] == "status" && item["id"] != "working"
        });
        let mut previous = self.footer_input.borrow_mut();
        if previous.as_ref().is_some_and(|(items, processes)| {
            footer.clone().eq(items.iter()) && *processes == snapshot["processes"]
        }) {
            return;
        }
        let inputs = powerline_inputs(
            presentation,
            rows(&snapshot["processes"]),
            &self.dialogs.version,
        );
        if let Ok(inputs) = inputs {
            let settings = &values["presentation"]["powerline"];
            let config = serde_json::from_value::<Display>(settings.clone())
                .ok()
                .and_then(|display| Config::new(display, &settings["lines"]).ok())
                .unwrap_or_default();
            let revision = self.footer_revision.get().wrapping_add(1);
            self.footer_revision.set(revision);
            let update = if self.trial {
                PowerlineFooter::update_for_trial
            } else {
                PowerlineFooter::update
            };
            update(
                &mut self.footer.borrow_mut(),
                revision,
                &config,
                inputs.as_ref(),
                (self.dialogs.theme)(),
                now_ms() as i64,
                lines(std::iter::empty::<String>()),
            );
        } else {
            *self.footer.borrow_mut() = PowerlineFooter::default();
        }
        *previous = Some((footer.cloned().collect(), snapshot["processes"].clone()));
    }

    fn update_commands(&self, snapshot: Option<&Value>) {
        let commands = snapshot.map_or(&Value::Null, |s| &s["catalog"]["commands"]);
        let cwd = snapshot
            .and_then(|s| s["cwd"].as_str())
            .unwrap_or(&self.draft_cwd);
        let mut previous = self.commands.borrow_mut();
        if previous
            .as_ref()
            .is_some_and(|(directory, old)| directory == cwd && old == commands)
        {
            return;
        }
        self.editor
            .borrow_mut()
            .editor_mut()
            .set_autocomplete_provider(Some(Rc::new(CombinedAutocompleteProvider::new(
                tui_commands(rows(commands)),
                cwd,
                std::env::var("HOME").unwrap_or_default(),
                Rc::new(RealAutocompleteIo),
            ))));
        *previous = Some((cwd.into(), commands.clone()));
    }
}

fn show_startup_prompts(snapshot: Option<&Value>, history_empty: bool, echoes_empty: bool) -> bool {
    history_empty
        && echoes_empty
        && snapshot.is_none_or(|snapshot| rows(&snapshot["history"]["entries"]).is_empty())
}

struct StartupPrompts {
    controller: Rc<TuiSessionController>,
    theme: ThemeSource,
    quiet: Rc<Cell<StartupQuiet>>,
}

impl Component for StartupPrompts {
    fn render(&mut self, width: usize) -> Lines {
        let visible = self.controller.with_snapshot(|snapshot| {
            self.controller.with_transcript(|history, _, echoes| {
                show_startup_prompts(snapshot, history.is_empty(), echoes.is_empty())
            })
        });
        if !visible {
            return Lines::default();
        }
        lines(startup_prompts(&(self.theme)(), width, self.quiet.get()))
    }
}

#[cfg(test)]
mod startup_prompt_tests {
    use super::show_startup_prompts;
    use serde_json::json;

    #[test]
    fn examples_disappear_for_history_or_first_prompt_echo() {
        assert!(show_startup_prompts(None, true, true));
        assert!(show_startup_prompts(
            Some(&json!({"history": {"entries": []}})),
            true,
            true
        ));
        assert!(!show_startup_prompts(None, false, true));
        assert!(!show_startup_prompts(None, true, false));
        assert!(!show_startup_prompts(
            Some(&json!({"history": {"entries": [{}]}})),
            true,
            true
        ));
    }
}

pub(crate) fn label_keys(keys: &[String]) -> String {
    keys.iter()
        .map(|key| {
            key.split('+')
                .map(|word| {
                    let mut chars = word.chars();
                    chars
                        .next()
                        .into_iter()
                        .flat_map(char::to_uppercase)
                        .chain(chars)
                        .collect::<String>()
                })
                .collect::<Vec<_>>()
                .join("+")
        })
        .collect::<Vec<_>>()
        .join("/")
}

pub(crate) fn transcript_settings(values: &Value) -> TranscriptSettings {
    TranscriptSettings {
        hide_thinking: values["hideThinking"] == true,
        show_images: values["showImages"] != false,
        image_width_cells: values["imageWidthCells"].as_u64().unwrap_or(60) as usize,
        output_pad: values["outputPad"].as_u64().unwrap_or(1) as usize,
        tool_mode: if values["toolDisplay"] == "full" {
            LocalToolDisplayMode::Full
        } else {
            LocalToolDisplayMode::Grouped
        },
        mermaid: Some(match values["mermaid"].as_str() {
            Some("off") => MermaidMode::Off,
            Some("final") => MermaidMode::Final,
            _ => MermaidMode::Streaming,
        }),
    }
}

const WORKING_FRAMES: [&str; 6] = ["⠐◉ ", "⠈◉ ", " ◉⠁", " ◉⠂", " ◉⠄", "⠠◉ "];
const WORKING_INTERVAL: Duration = Duration::from_millis(120);

#[derive(Default)]
struct WorkingIndicator {
    message: String,
    palette: Option<(Rc<Theme>, ThemeColor)>,
    frame: usize,
    deadline: Option<Instant>,
    cached: Option<(usize, Lines)>,
}

impl WorkingIndicator {
    fn update(&mut self, message: String, theme: Rc<Theme>, border: ThemeColor) {
        let new_theme = self
            .palette
            .as_ref()
            .is_none_or(|(old, _)| !Rc::ptr_eq(old, &theme));
        let color_changed =
            new_theme || self.palette.as_ref().is_some_and(|(_, old)| *old != border);
        if message.is_empty() {
            self.deadline = None;
        } else if self.deadline.is_none() || new_theme {
            self.frame = 0;
            self.deadline = Some(Instant::now() + WORKING_INTERVAL);
        }
        if color_changed || self.message != message {
            self.message = message;
            self.palette = Some((theme, border));
            self.invalidate();
        }
    }
}

impl Component for WorkingIndicator {
    fn render(&mut self, width: usize) -> Lines {
        if self.message.is_empty() || self.palette.is_none() {
            return Lines::default();
        }
        if let Some((cached_width, output)) = &self.cached
            && *cached_width == width
        {
            return output.clone();
        }
        let Some((theme, border)) = &self.palette else {
            return Lines::default();
        };
        let spinner = theme.fg(ThemeColor::Accent, WORKING_FRAMES[self.frame]);
        let message = theme.fg(*border, &self.message);
        let body = Text::new(format!("{spinner} {message}"), 1, 0, None).render(width);
        let output = lines(std::iter::once(Rc::<str>::from("")).chain(body.iter().cloned()));
        self.cached = Some((width, output.clone()));
        output
    }

    fn invalidate(&mut self) {
        self.cached = None;
    }
}

struct Rail(Rc<RefCell<AgentRailEditor>>);
impl Component for Rail {
    fn render(&mut self, width: usize) -> Lines {
        self.0.borrow_mut().render_rail(width)
    }
    fn invalidate(&mut self) {}
}

struct VoiceStatusLine {
    text: String,
    theme: ThemeSource,
    frame_width: Rc<Cell<usize>>,
}
impl Component for VoiceStatusLine {
    fn render(&mut self, width: usize) -> Lines {
        self.frame_width.set(width);
        if self.text.is_empty() || width == 0 {
            return lines(std::iter::empty::<String>());
        }
        let theme = (self.theme)();
        let text = theme.fg(felan_tui_view::theme::ThemeColor::Dim, &self.text);
        let text =
            felan_tui_core::utils::truncate_to_width(&text, width.saturating_sub(2), "…", false);
        lines([format!(" {text}")])
    }
}
