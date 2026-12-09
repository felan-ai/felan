use std::{
    cell::RefCell,
    collections::HashMap,
    io,
    rc::{Rc, Weak},
};

use felan_client::{Error, ui::present_ui_element};
use felan_protocol::Operation;
use felan_tui_core::{
    Component, Lines, MouseEvent, MouseEventType, MouseResponse, MouseResult, TuiHostHandle,
    component_handle, erase_component,
};
use felan_tui_dialogs::dialogs::{CustomOptions, DialogFinish, DialogOptions};
use felan_tui_forms::{ask_user_tool_presentation, create_generic_tui_driver};
use felan_tui_input::matches_key;
use felan_tui_panels::{
    ActionSink,
    insights::{InsightsOutcome, InsightsPanel, InsightsState},
    processes::{ProcessNavigation, ProcessesPanel},
    prompt_history::{PromptHistoryPicker, PromptNavigation, PromptOptions, format_date_utc},
    savings::{SavingsPanel, SavingsState},
    tasks::{TasksNavigation, TasksPanel},
};
use felan_tui_screen::{OverlayAnchor, OverlayMargin, OverlayOptions, SizeValue};
use felan_tui_view::{
    renderers::{
        context_view::ContextDocument,
        fusion::{FusionView, fusion_source},
        memory::{MemoryHistory, MemoryMovement, memory_transcript},
        navigation::ElementNavigation,
        panel_actions::checked_action,
        prompt_history::{PromptHistoryPages, PromptHistoryStep},
        tools::terminal_tool_presentation,
    },
    subagents::{
        agent_transcript::AgentTranscript, transcript_components::TranscriptStyle,
        types::MermaidMode,
    },
    theme::client_markdown_theme,
};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use crate::{
    commands::CommandContext,
    controller::{Result, TuiSessionController, now_ms, rows},
    interactions::present_element,
};

#[derive(Default)]
pub(crate) struct PanelState {
    context: RefCell<ElementNavigation<usize>>,
    history: RefCell<ElementNavigation<PromptNavigation>>,
    history_pages: RefCell<PromptHistoryPages>,
    insights: RefCell<ElementNavigation<InsightsState>>,
    memory: RefCell<ElementNavigation<(Option<String>, usize)>>,
    tasks: RefCell<ElementNavigation<TasksNavigation>>,
    processes: RefCell<ElementNavigation<ProcessNavigation>>,
    savings: RefCell<HashMap<String, SavingsState>>,
}

pub(crate) struct ActiveElement {
    pub session: String,
    pub id: String,
    pub signal: CancellationToken,
    source: RefCell<Rc<Value>>,
    processes: RefCell<Weak<RefCell<ProcessesPanel>>>,
}

impl ActiveElement {
    pub fn new(session: String, id: String, source: Value, signal: CancellationToken) -> Self {
        Self {
            session,
            id,
            signal,
            source: RefCell::new(Rc::new(source)),
            processes: RefCell::default(),
        }
    }

    pub fn revision(&self) -> Option<u64> {
        self.source.borrow()["revision"].as_u64()
    }

    fn current<'a>(&self, snapshot: &'a Value) -> Option<&'a Value> {
        if snapshot["session"] != self.session {
            return None;
        }
        let source = self.source.borrow();
        rows(&snapshot["presentation"])
            .iter()
            .find(|item| item["id"] == self.id && item["kind"] == source["kind"])
    }

    pub fn reconcile(&self, controller: &TuiSessionController, redraw: impl FnOnce()) {
        if self.signal.is_cancelled() {
            return;
        }
        controller.with_snapshot(|snapshot| {
            let Some(next) = snapshot.and_then(|snapshot| self.current(snapshot)) else {
                self.signal.cancel();
                return;
            };
            if next["revision"].as_u64() == self.revision() {
                return;
            }
            if next["hint"] == self.source.borrow()["hint"]
                && let Some(panel) = self.processes.borrow().upgrade()
                && panel.borrow_mut().update_element(next) == Ok(true)
            {
                self.source.replace(Rc::new(next.clone()));
                redraw();
            } else {
                self.signal.cancel();
            }
        });
    }
}

pub(crate) async fn present(
    context: &CommandContext,
    source: &Value,
    signal: &CancellationToken,
    session: &str,
) -> Result<()> {
    let active = Rc::new(ActiveElement::new(
        session.into(),
        source["id"].as_str().unwrap_or_default().into(),
        source.clone(),
        signal.child_token(),
    ));
    present_active(context, &active).await
}

pub(crate) async fn present_active(
    context: &CommandContext,
    active: &Rc<ActiveElement>,
) -> Result<()> {
    let local = &context.screen.dialogs;
    let controller = &context.screen.controller;
    let initial = active.source.borrow().clone();
    let source = &*initial;
    let signal = &active.signal;
    let session = active.session.as_str();
    let hint = source["hint"]["id"].as_str().unwrap_or_default();
    let theme = (local.theme)();
    let images = local.tui.borrow().terminal_images();
    let action = match hint {
        "felan.context-report" => {
            let positions = &context.panel_state.context;
            let offset = positions
                .borrow()
                .get(&active.id)
                .copied()
                .unwrap_or_default();
            let overlay = context.preferences.borrow().values()["presentation"]["contextView"]["displayMode"]
                == "overlay";
            let panel = RefCell::new(None);
            let result = local
                .run(signal, |dialogs, tui, done| {
                    let host = tui.host();
                    let options = panel_options(overlay, 85.0, 72);
                    dialogs.try_custom(tui, false, None, options, done, |finish| {
                        let rows = Rc::new({
                            let host = host.clone();
                            move || host.terminal_rows()
                        });
                        let view = ContextDocument::new(
                            source,
                            theme,
                            rows,
                            Rc::new(move || host.request_render()),
                            move |action| finish(Some(action)),
                            offset,
                        )
                        .map(|view| component_handle(view.with_terminal_images(images)))
                        .map_err(io::Error::other)?;
                        panel.replace(Some(view.clone()));
                        Ok(erase_component(&view))
                    })
                })
                .await?;
            if let Some(view) = panel.into_inner() {
                positions
                    .borrow_mut()
                    .set(active.id.clone(), view.borrow().offset());
            }
            result
        }
        "felan.prompt-history" => present_history(context, source, signal).await?,
        "felan.memory-history" => present_memory(context, initial.clone(), signal).await?,
        "fusion.review" | "fusion.model-picker" => {
            let element = fusion_source(source, hint == "fusion.model-picker")
                .map_err(|message| Error::new("invalid_request", message))?;
            let action = local
                .run(signal, |dialogs, tui, done| {
                    let host = tui.host();
                    let rows = Rc::new({
                        let host = host.clone();
                        move || host.terminal_rows()
                    });
                    dialogs.custom(tui, false, None, fullscreen(), done, |finish| {
                        erase_component(&component_handle(FusionPanel {
                            view: FusionView::new(element, theme, rows, None)
                                .with_terminal_images(images),
                            host,
                            finish,
                        }))
                    })
                })
                .await?;
            if let Some(action) = &action
                && let Some(id) = action["inputAction"].as_str()
            {
                present_ui_element(
                    source,
                    &create_generic_tui_driver(&context.form_host),
                    signal,
                    true,
                    Some((id, None)),
                )
                .await?
            } else {
                action
            }
        }
        "felan.tasks" | "felan.processes" => {
            let overlay = hint == "felan.tasks"
                && context.preferences.borrow().values()["presentation"]["tasks"]["displayMode"]
                    == "overlay";
            let tasks = &context.panel_state.tasks;
            let processes = &context.panel_state.processes;
            let tasks_panel = RefCell::new(None);
            let processes_panel = RefCell::new(None);
            let selected = local
                .run(signal, |dialogs, tui, done| {
                    let overlay_options = overlay.then(|| {
                        Box::new(|| OverlayOptions {
                            width: Some(SizeValue::Percent(92.0)),
                            max_height: Some(SizeValue::Percent(85.0)),
                            ..Default::default()
                        }) as Box<_>
                    });
                    dialogs.try_custom(
                        tui,
                        false,
                        None,
                        CustomOptions {
                            overlay,
                            overlay_options,
                            ..Default::default()
                        },
                        done,
                        |finish| {
                            let active_route = active.clone();
                            let action: ActionSink = Rc::new(move |id, item| {
                                let action_source = active_route.source.borrow();
                                if id.is_none_or(|id| {
                                    rows(&action_source["actions"]).iter().any(|action| {
                                        action["id"] == id
                                            && (action["target"] != "item"
                                                || rows(&action_source["items"])
                                                    .iter()
                                                    .any(|row| row["id"].as_str() == item))
                                    })
                                }) {
                                    active_route.processes.take();
                                    finish(Some((id.map(str::to_owned), item.map(str::to_owned))));
                                }
                            });
                            if hint == "felan.tasks" {
                                let navigation = tasks.borrow().get(&active.id).cloned();
                                let panel = TasksPanel::from_element(
                                    source,
                                    theme,
                                    overlay,
                                    navigation.unwrap_or_default(),
                                    action,
                                )
                                .map(component_handle)
                                .map_err(io::Error::other)?;
                                tasks_panel.replace(Some(panel.clone()));
                                Ok(erase_component(&panel))
                            } else {
                                let navigation = processes.borrow().get(&active.id).cloned();
                                let panel = ProcessesPanel::from_element(
                                    source,
                                    theme,
                                    navigation.unwrap_or_default(),
                                    action,
                                )
                                .map(component_handle)
                                .map_err(io::Error::other)?;
                                active.processes.replace(Rc::downgrade(&panel));
                                processes_panel.replace(Some(panel.clone()));
                                Ok(erase_component(&panel))
                            }
                        },
                    )
                })
                .await;
            if let Some(panel) = tasks_panel.into_inner() {
                tasks
                    .borrow_mut()
                    .set(active.id.clone(), panel.borrow().navigation());
            }
            if let Some(panel) = processes_panel.into_inner() {
                processes
                    .borrow_mut()
                    .set(active.id.clone(), panel.borrow().navigation());
            }
            let Some((id, item)) = selected? else {
                return Ok(());
            };
            let source = active.source.borrow().clone();
            if let Some(id) = id.as_deref()
                && !rows(&source["actions"])
                    .iter()
                    .find(|row| row["id"] == id)
                    .is_some_and(|row| !rows(&row["input"]["fields"]).is_empty())
            {
                felan_tui_view::renderers::panel_actions::checked_action(
                    &source,
                    id,
                    item.as_deref(),
                    json!({}),
                )
                .map_err(|error| Error::new("invalid_request", error))?
            } else {
                present_ui_element(
                    &source,
                    &create_generic_tui_driver(&context.form_host),
                    signal,
                    true,
                    id.as_deref().map(|id| (id, item.as_deref())),
                )
                .await?
            }
        }
        "felan.savings-dashboard" => {
            let states = &context.panel_state.savings;
            let previous = states.borrow().get(&active.id).cloned();
            let panel = RefCell::new(None);
            let result = local
                .run(signal, |dialogs, tui, done| {
                    let host = tui.host();
                    dialogs.try_custom(tui, false, None, fullscreen(), done, |finish| {
                        let view = SavingsPanel::new(source, previous, theme, host, finish)
                            .map(|view| component_handle(view.with_terminal_images(images)))
                            .map_err(io::Error::other)?;
                        panel.replace(Some(view.clone()));
                        Ok(erase_component(&view))
                    })
                })
                .await;
            let discard = !signal.is_cancelled()
                && result.as_ref().is_ok_and(|outcome| {
                    outcome
                        .as_ref()
                        .is_none_or(|action| action["actionId"] == "close")
                });
            if discard {
                states.borrow_mut().remove(&active.id);
            } else if let Some(view) = panel.into_inner() {
                states
                    .borrow_mut()
                    .insert(active.id.clone(), view.borrow().state().clone());
            }
            result?
        }
        "felan.insights-report" => {
            let states = &context.panel_state.insights;
            let state = states.borrow().get(&active.id).cloned().unwrap_or_default();
            let panel = RefCell::new(None);
            let selected = local
                .run(signal, |dialogs, tui, done| {
                    let host = tui.host();
                    dialogs.try_custom(tui, false, None, fullscreen(), done, |finish| {
                        let view = InsightsPanel::new(
                            source,
                            state,
                            theme,
                            host,
                            Rc::new(move |event| finish(Some(event))),
                        )
                        .map(|view| component_handle(view.with_terminal_images(images)))
                        .map_err(io::Error::other)?;
                        panel.replace(Some(view.clone()));
                        Ok(erase_component(&view))
                    })
                })
                .await?;
            let mut query = String::new();
            if let Some(view) = panel.into_inner() {
                let view = view.borrow();
                states
                    .borrow_mut()
                    .set(active.id.clone(), view.state().clone());
                query = view.sessions_query().into();
            }
            match selected {
                Some(InsightsOutcome::Action(action)) => {
                    if action["actionId"] == "close" {
                        states.borrow_mut().delete(&active.id);
                    }
                    Some(action)
                }
                Some(InsightsOutcome::Search) => {
                    let input = local
                        .input("Search sessions", &query, DialogOptions::default(), signal)
                        .await?;
                    if let Some(query) = input {
                        felan_tui_view::renderers::panel_actions::checked_action(
                            source,
                            "search",
                            None,
                            json!({"query":query}),
                        )
                        .map_err(|error| Error::new("invalid_request", error))?
                    } else {
                        None
                    }
                }
                Some(InsightsOutcome::Dismiss) | None => None,
            }
        }
        _ => return present_element(controller, &context.form_host, source, signal, session).await,
    };
    if let Some(action) = action
        && !signal.is_cancelled()
        && controller.with_snapshot(|snapshot| {
            snapshot
                .and_then(|snapshot| active.current(snapshot))
                .is_some_and(|item| item["revision"] == action["revision"])
        })
    {
        controller
            .perform(Operation::UiAction, action, Some(session.into()))
            .await?;
    }
    Ok(())
}

pub(crate) fn fullscreen() -> CustomOptions {
    full_overlay(OverlayAnchor::TopLeft)
}

fn full_overlay(anchor: OverlayAnchor) -> CustomOptions {
    CustomOptions {
        overlay: true,
        overlay_options: Some(Box::new(move || OverlayOptions {
            anchor,
            width: Some(SizeValue::Percent(100.0)),
            max_height: Some(SizeValue::Percent(100.0)),
            ..Default::default()
        })),
        ..Default::default()
    }
}

fn panel_options(overlay: bool, width: f64, min_width: usize) -> CustomOptions {
    CustomOptions {
        overlay,
        overlay_options: overlay.then(|| {
            Box::new(move || OverlayOptions {
                width: Some(SizeValue::Percent(width)),
                min_width: Some(min_width),
                max_height: Some(SizeValue::Percent(90.0)),
                margin: OverlayMargin::all(2),
                ..Default::default()
            }) as Box<_>
        }),
        ..Default::default()
    }
}

struct FusionPanel {
    view: FusionView,
    host: TuiHostHandle,
    finish: DialogFinish<Value>,
}

impl Component for FusionPanel {
    fn render(&mut self, width: usize) -> Lines {
        self.view.render(width)
    }
    fn invalidate(&mut self) {
        self.view.invalidate();
    }
    fn handles_input(&self) -> bool {
        true
    }
    fn handle_mouse(&mut self, event: MouseEvent) -> Option<MouseResponse> {
        if event.kind != MouseEventType::Wheel {
            return None;
        }
        let delta = event.wheel_delta.unwrap_or_default().signum() * 3;
        self.view.scroll = self
            .view
            .scroll
            .saturating_add_signed(delta)
            .min(self.view.maximum_scroll);
        self.host.request_render();
        Some(MouseResponse::Direct(MouseResult {
            handled: true,
            ..Default::default()
        }))
    }
    fn handle_input(&mut self, data: &str) {
        let is = |key| matches_key(data.as_bytes(), key);
        let element = self.view.element();
        let actions = rows(&element["actions"]);
        let picker = element["kind"] == "view";
        let selected = if is("escape") {
            let cancel = actions
                .iter()
                .find(|action| action["target"] == "element" && action["outcome"] == "cancel");
            if cancel.is_none() {
                (self.finish)(None);
                return;
            }
            cancel
        } else if is("return") || is("enter") {
            actions.get(self.view.selected_action)
        } else if picker {
            let id = if is("left") {
                element["paging"]["previousActionId"].as_str()
            } else if is("right") {
                element["paging"]["nextActionId"].as_str()
            } else if data == "/" {
                element["query"]["actionId"].as_str()
            } else if is("ctrl+s") {
                Some("save")
            } else if is("ctrl+l") {
                Some("clear")
            } else {
                None
            };
            id.and_then(|id| actions.iter().find(|action| action["id"] == id))
        } else {
            None
        };
        if let Some(selected) = selected {
            if let Some(id) = selected["id"].as_str() {
                if !rows(&selected["input"]["fields"]).is_empty() {
                    (self.finish)(Some(json!({"inputAction": id})));
                    return;
                }
                match self.view.action(id, json!({})) {
                    Ok(Some(action)) => (self.finish)(Some(action)),
                    Ok(None) => (),
                    Err(error) => self.view.error = Some(error),
                }
            }
        } else if picker && (is("up") || is("down")) {
            self.view.selected_item = self
                .view
                .selected_item
                .saturating_add_signed(if is("up") { -1 } else { 1 })
                .min(rows(&element["items"]).len().saturating_sub(1));
        } else if is("up") {
            self.view.selected_action = self.view.selected_action.saturating_sub(1);
        } else if is("down") {
            self.view.selected_action =
                (self.view.selected_action + 1).min(actions.len().saturating_sub(1));
        } else if is("tab") {
            self.view.selected_action = (self.view.selected_action + 1) % actions.len().max(1);
        } else if is("pageUp") {
            self.view.scroll = self.view.scroll.saturating_sub(self.view.viewport);
        } else if is("pageDown") {
            self.view.scroll =
                (self.view.scroll + self.view.viewport).min(self.view.maximum_scroll);
        } else if is("home") {
            self.view.scroll = 0;
        } else if is("end") {
            self.view.scroll = self.view.maximum_scroll;
        }
        self.host.request_render();
    }
}

async fn present_memory(
    context: &CommandContext,
    source: Rc<Value>,
    signal: &CancellationToken,
) -> Result<Option<Value>> {
    let local = &context.screen.dialogs;
    let states = &context.panel_state.memory;
    let id = source["id"].as_str().unwrap_or_default();
    let (selected, offset) = states.borrow().get(id).cloned().unwrap_or_default();
    let mounted = RefCell::new(None);
    let choice = local
        .run(signal, |dialogs, tui, done| {
            let host = tui.host();
            let images = tui.terminal_images();
            let options = full_overlay(OverlayAnchor::Center);
            dialogs.try_custom(tui, false, None, options, done, |finish| {
                let theme = (local.theme)();
                let rows = Rc::new({
                    let host = host.clone();
                    move || host.terminal_rows()
                });
                let mut view =
                    MemoryHistory::new(source.clone(), theme, rows, selected.as_deref(), offset)
                        .map_err(io::Error::other)?
                        .with_terminal_images(images.clone());
                if let Some(run) = memory_transcript(&source["hint"]["data"]) {
                    let theme = local.theme.clone();
                    let style = TranscriptStyle {
                        theme: theme.clone(),
                        markdown: Rc::new(client_markdown_theme(move || theme())),
                        padding: 1,
                        mermaid: MermaidMode::Streaming,
                        transform_mermaid: Some(crate::mermaid::mermaid_transform(images.clone())),
                    };
                    let request = Rc::new({
                        let host = host.clone();
                        move || host.request_render()
                    });
                    let mut transcript = AgentTranscript::new(
                        style,
                        local.keys.clone(),
                        cfg!(target_os = "macos"),
                        request,
                        Rc::new(|name| {
                            ask_user_tool_presentation(name)
                                .or_else(|| terminal_tool_presentation(name))
                        }),
                    )
                    .with_terminal_images(images);
                    let messages = run
                        .messages
                        .iter()
                        .cloned()
                        .map(Rc::new)
                        .collect::<Vec<_>>();
                    transcript.show_snapshot(&messages, run.cwd, now_ms());
                    view.set_transcript(transcript);
                }
                let component = component_handle(MemoryPanel {
                    view,
                    source: source.clone(),
                    host,
                    finish,
                });
                mounted.replace(Some(component.clone()));
                Ok(erase_component(&component))
            })
        })
        .await?;
    let Some(panel) = mounted.into_inner() else {
        return Ok(None);
    };
    let selected = {
        let panel = panel.borrow();
        let selected = panel.view.selection().map(str::to_owned);
        states
            .borrow_mut()
            .set(id.into(), (selected.clone(), panel.view.offset()));
        selected
    };
    let Some(action) = choice else {
        return Ok(None);
    };
    let values = if source["kind"] == "view" && source["query"]["actionId"] == action {
        let Some(declared) = rows(&source["actions"])
            .iter()
            .find(|item| item["id"] == action)
        else {
            return Ok(None);
        };
        let input = local
            .input(
                declared["label"].as_str().unwrap_or_default(),
                source["query"]["values"]["query"]
                    .as_str()
                    .unwrap_or_default(),
                DialogOptions::default(),
                signal,
            )
            .await?;
        let Some(query) = input else { return Ok(None) };
        json!({"query":query})
    } else {
        json!({})
    };
    checked_action(&source, &action, selected.as_deref(), values)
        .map_err(|message| Error::new("invalid_request", message))
}

struct MemoryPanel {
    view: MemoryHistory,
    source: Rc<Value>,
    host: TuiHostHandle,
    finish: DialogFinish<String>,
}

impl Component for MemoryPanel {
    fn render(&mut self, width: usize) -> Lines {
        self.view.render(width)
    }
    fn invalidate(&mut self) {
        self.view.invalidate();
    }
    fn handles_input(&self) -> bool {
        true
    }
    fn handle_input(&mut self, data: &str) {
        if self.view.handle_transcript_input(data) {
            self.host.request_render();
            return;
        }
        let is = |key| matches_key(data.as_bytes(), key);
        let view = self.source["kind"] == "view";
        let actions = rows(&self.source["actions"]);
        let action = if is("escape") || data == "q" {
            Some("close")
        } else if is("backspace") {
            Some("back")
        } else if is("left") {
            Some("previous")
        } else if is("right") {
            Some("next")
        } else if is("ctrl+r") {
            Some("refresh")
        } else if view && is("ctrl+f") {
            self.source["query"]["actionId"].as_str()
        } else if view && (is("enter") || is("return")) {
            Some("inspect")
        } else {
            None
        };
        if let Some(id) = action {
            if actions.iter().any(|action| {
                action["id"] == id
                    && (action["target"] != "item" || self.view.selection().is_some())
            }) {
                (self.finish)(Some(id.into()));
            } else if is("escape") {
                (self.finish)(None);
            }
            return;
        }
        for (key, movement) in [
            ("up", MemoryMovement::Up),
            ("down", MemoryMovement::Down),
            ("pageUp", MemoryMovement::PageUp),
            ("pageDown", MemoryMovement::PageDown),
            ("home", MemoryMovement::Home),
            ("end", MemoryMovement::End),
        ] {
            if is(key) {
                self.view.navigate(movement);
                self.host.request_render();
                return;
            }
        }
    }
}

enum HistoryChoice {
    Action(Option<String>, Option<String>),
    Search(Value),
    Use,
}

async fn present_history(
    context: &CommandContext,
    source: &Value,
    signal: &CancellationToken,
) -> Result<Option<Value>> {
    let pages = &context.panel_state.history_pages;
    let navigation = &context.panel_state.history;
    let id = source["id"].as_str().unwrap_or_default();
    let invalid = |message| Error::new("invalid_request", message);
    let apply = |step| match step {
        PromptHistoryStep::Request(action) => Some(action),
        PromptHistoryStep::Use { text, close } => {
            context.screen.set_draft(&text);
            close
        }
    };
    if let Some(step) = pages
        .borrow_mut()
        .document(source, false)
        .map_err(invalid)?
    {
        return Ok(apply(step));
    }
    let local = &context.screen.dialogs;
    let overlay = context.preferences.borrow().values()["presentation"]["promptHistory"]["displayMode"]
        == "overlay";
    let previous = navigation.borrow().get(id).cloned().unwrap_or_default();
    let panel = RefCell::new(None);
    let result = local
        .run(signal, |dialogs, tui, done| {
            dialogs.try_custom(
                tui,
                false,
                None,
                panel_options(overlay, 80.0, 64),
                done,
                |finish| {
                    let action: ActionSink = Rc::new({
                        let finish = finish.clone();
                        move |action, item| {
                            finish(Some(HistoryChoice::Action(
                                action.map(str::to_owned),
                                item.map(str::to_owned),
                            )));
                        }
                    });
                    let search = Rc::new({
                        let finish = finish.clone();
                        move |request: felan_tui_panels::prompt_history::SearchRequest| {
                            finish(Some(HistoryChoice::Search(
                                json!({"scope":request.scope.as_str(), "query":request.query}),
                            )));
                        }
                    });
                    let options = PromptOptions {
                        theme: (local.theme)(),
                        overlay,
                        navigation: previous,
                        search,
                        date: Rc::new(format_date_utc),
                    };
                    let view = PromptHistoryPicker::from_element(
                        source,
                        options,
                        action,
                        Rc::new(move || finish(Some(HistoryChoice::Use))),
                    )
                    .map(component_handle)
                    .map_err(io::Error::other)?;
                    panel.replace(Some(view.clone()));
                    Ok(erase_component(&view))
                },
            )
        })
        .await?;
    if let Some(view) = panel.into_inner() {
        navigation
            .borrow_mut()
            .set(id.into(), view.borrow().navigation());
    }
    match result {
        Some(HistoryChoice::Action(None, _)) => {
            present_ui_element(
                source,
                &create_generic_tui_driver(&context.form_host),
                signal,
                true,
                None,
            )
            .await
        }
        Some(HistoryChoice::Action(Some(action), item)) => {
            if action == "close" {
                pages.borrow_mut().close(source);
            }
            let result = checked_action(source, &action, item.as_deref(), json!({}))
                .map_err(|message| Error::new("invalid_request", message))?;
            if action == "detail"
                && result.is_some()
                && let Some(item) = &item
            {
                pages.borrow_mut().detail_requested(item);
            }
            Ok(result)
        }
        Some(HistoryChoice::Search(values)) => checked_action(source, "search", None, values)
            .map_err(|message| Error::new("invalid_request", message)),
        Some(HistoryChoice::Use) => Ok(pages
            .borrow_mut()
            .document(source, true)
            .map_err(invalid)?
            .and_then(apply)),
        None => Ok(None),
    }
}
