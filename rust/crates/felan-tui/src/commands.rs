use std::{
    cell::{Cell, RefCell},
    collections::HashSet,
    path::{Component as PathComponent, Path, PathBuf},
    rc::Rc,
};

use felan_client::{DaemonRecovery, Error, format_host_blocked};
use felan_protocol::{Operation, SessionSummary, TreePage};
use felan_tui_core::{component_handle, erase_component};
use felan_tui_dialogs::{
    command_help::{self, CommandHelp},
    dialogs::{CustomOptions, DialogOptions, SecondaryAction},
    session_navigator::{
        SessionAction, SessionListing, SessionNavigatorOptions, SessionSelection, pick_session,
    },
    settings_menu::SettingsEntry,
    tree_navigator::{TreeNavigatorOptions, TreeSelection, TreeViewState, pick_tree_entry},
};
use felan_tui_editor::{AutocompleteItem, SlashCommand};
use felan_tui_screen::{OverlayOptions, SizeValue};
use felan_tui_view::{
    theme::{Appearance, config::ClientThemes},
    tool_inspector::{ToolInspector, inspect_tools},
};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use crate::{
    controller::{
        Result, SessionEntry, TuiSessionController, TuiSessionOptions, is_idle, now_ms, rows,
        string,
    },
    interactions::{LocalDialogs, TerminalFormHost, choice},
    preferences::ClientPreferences,
    remote,
    screen::DaemonTuiScreen,
    setup::TerminalSetup,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DaemonAction {
    Stop,
    Restart,
    Relaunch,
}

pub enum Outcome {
    Accepted,
    Ignored,
    Exit,
    Daemon(DaemonAction, bool),
    Agents(String),
}

const BUILTINS: &[(&str, &str)] = &[
    ("settings", "Open settings menu"),
    ("model", "Select model (opens selector UI)"),
    ("tree", "Navigate session tree (switch branches)"),
    ("thinking", "Set thinking level"),
    ("fork", "Create a new fork from a previous user message"),
    ("login", "Configure provider authentication"),
    ("logout", "Remove stored provider credentials"),
    ("new", "Start a new session"),
    ("compact", "Manually compact the session context"),
    ("resume", "Resume a different session"),
    ("reload", "Reload session configuration"),
    ("cwd", "Start a session in a different directory"),
    ("sessions", "Select a session"),
    ("dependencies", "Set up runtime dependencies"),
    ("rename", "Set session display name"),
    (
        "reconnect",
        "Reconnect to the daemon now, starting it if needed",
    ),
    (
        "restart",
        "Restart the daemon and Felan Code, resuming this session",
    ),
    ("steer", "Steer the active run"),
    ("follow-up", "Queue a follow-up message"),
    ("cancel", "Interrupt the active run"),
    ("close", "Close the current session"),
    ("history", "Load session history"),
    ("ui", "Open session UI"),
    ("help", "Show keyboard shortcuts and commands"),
    ("hotkeys", "Show keyboard shortcuts and commands"),
    ("tools", "[t] Inspect tool calls and results"),
    ("agents", "[t] Open agent navigator"),
    ("exit", "Quit Felan"),
    ("daemon", "Manage the daemon"),
    ("remote", "Share sessions and manage the Felan connection"),
];

pub fn tui_commands(commands: &[Value]) -> Vec<SlashCommand> {
    let mut list = BUILTINS
        .iter()
        .map(|(name, description)| {
            let mut command = SlashCommand::new(*name);
            command.description = Some((*description).into());
            if *name == "remote" {
                command.argument_completions = Some(Rc::new(|prefix| {
                    let options = remote::COMPLETIONS
                        .iter()
                        .filter(|value| value.starts_with(prefix))
                        .map(|value| AutocompleteItem {
                            value: (*value).into(),
                            label: (*value).into(),
                            description: None,
                        })
                        .collect();
                    Box::pin(async move { Some(options) })
                }));
            }
            command
        })
        .collect::<Vec<_>>();
    for value in commands {
        let name = string(&value["name"]);
        if BUILTINS.iter().any(|(builtin, _)| *builtin == name) {
            continue;
        }
        let mut command = SlashCommand::new(name);
        let marker = match value["scope"].as_str() {
            Some("temporary") => "[t] ",
            Some("project") => "[p] ",
            Some("user") => "[u] ",
            _ => "",
        };
        command.description = value["description"]
            .as_str()
            .map(|desc| format!("{marker}{desc}"));
        list.push(command);
    }
    list
}

pub struct CommandContext {
    pub screen: Rc<DaemonTuiScreen>,
    pub options: TuiSessionOptions,
    pub setup: TerminalSetup,
    pub signal: CancellationToken,
    pub form_host: TerminalFormHost,
    pub preferences: Rc<RefCell<ClientPreferences>>,
    pub themes: Rc<RefCell<ClientThemes>>,
    pub appearance: Rc<Cell<Appearance>>,
    pub config_root: Option<PathBuf>,
}

impl CommandContext {
    fn controller(&self) -> &TuiSessionController {
        &self.screen.controller
    }
    fn dialogs(&self) -> &LocalDialogs {
        &self.screen.dialogs
    }

    pub async fn submit(&self, text: &str) -> Result<Outcome> {
        let trimmed = text.trim();
        let controller = self.controller();
        let dialogs = self.dialogs();
        let signal = &self.signal;
        let outcome = |accepted| {
            if accepted {
                Outcome::Accepted
            } else {
                Outcome::Ignored
            }
        };
        if !trimmed.starts_with('/') {
            if let Some(shell) = trimmed.strip_prefix('!') {
                let (command, include) = shell
                    .strip_prefix('!')
                    .map_or((shell, true), |command| (command, false));
                if command.trim().is_empty() {
                    return Ok(Outcome::Ignored);
                }
                let session = require_session(controller)?;
                controller
                    .perform(
                        Operation::ShellExecute,
                        json!({"command":command.trim(),"includeInContext":include}),
                        Some(session),
                    )
                    .await?;
                return Ok(Outcome::Accepted);
            }
            return Ok(outcome(controller.submit(text, None).await?));
        }
        let (name, argument) = trimmed[1..]
            .split_once(char::is_whitespace)
            .map_or((&trimmed[1..], ""), |(name, rest)| {
                (name, rest.trim_start())
            });
        controller.set_notice("");
        match name {
            "exit" | "quit" if argument.is_empty() => return Ok(Outcome::Exit),
            "history" if argument.is_empty() => {
                controller.reload_history().await;
                return Ok(Outcome::Accepted);
            }
            "cancel" if argument.is_empty() => {
                controller.cancel().await?;
                return Ok(Outcome::Accepted);
            }
            "reconnect" if argument.is_empty() => {
                controller.reconnect().await?;
                return Ok(Outcome::Accepted);
            }
            "tools" if argument.is_empty() => {
                self.tools().await?;
                return Ok(Outcome::Accepted);
            }
            "help" | "hotkeys" if argument.is_empty() => {
                self.help().await?;
                return Ok(Outcome::Accepted);
            }
            "agents" => return Ok(Outcome::Agents(argument.into())),
            "remote" => return Ok(outcome(remote::submit(controller, argument).await?)),
            "settings" if argument.is_empty() => {
                self.settings().await?;
                return Ok(Outcome::Accepted);
            }
            "login" | "logout" | "dependencies" if name == "login" || argument.is_empty() => {
                return Ok(outcome(self.setup.run(name, argument, false).await?));
            }
            "daemon" | "restart" => return self.daemon(name, argument).await,
            "new" | "cwd" => {
                let (cwd, idle) = controller.with_snapshot(|snapshot| {
                    snapshot.map_or((self.options.cwd.clone(), true), |s| {
                        (string(&s["cwd"]).into(), is_idle(s))
                    })
                });
                if name == "cwd" && !idle {
                    return Err(error(
                        "Wait for the current run before changing directories.",
                    ));
                }
                let cwd = if name == "cwd" && argument.is_empty() {
                    let Some(directory) = dialogs
                        .input("Working directory", &cwd, DialogOptions::default(), signal)
                        .await?
                    else {
                        return Ok(Outcome::Ignored);
                    };
                    resolve(&cwd, &directory)
                } else {
                    resolve(&cwd, argument)
                };
                controller
                    .create(&TuiSessionOptions {
                        cwd,
                        ..Default::default()
                    })
                    .await?;
                if name == "new" {
                    controller.set_notice("✓ New session started");
                }
                return Ok(Outcome::Accepted);
            }
            "resume" | "sessions" => return Ok(outcome(self.sessions(true).await?)),
            "ui" if argument.is_empty() => {
                let session = require_session(controller)?;
                let elements=controller.with_snapshot(|snapshot|snapshot.map_or_else(Vec::new,|snapshot|rows(&snapshot["presentation"]).iter().filter(|item| matches!(item["kind"].as_str(),Some("document"|"view"|"progress"|"status")) && !felan_tui_view::client::powerline_presenter::is_powerline_presentation(item)).cloned().collect::<Vec<_>>()));
                if elements.is_empty() {
                    controller.set_notice("No session UI surfaces are available.");
                    return Ok(Outcome::Ignored);
                }
                let choices: Vec<_> = elements
                    .iter()
                    .map(|item| {
                        choice(
                            string(&item["id"]),
                            string(
                                &item[match item["kind"].as_str() {
                                    Some("progress") => "label",
                                    Some("status") => "key",
                                    _ => "title",
                                }],
                            ),
                            item["fallback"].as_str(),
                        )
                    })
                    .collect();
                if let Some(id) = dialogs
                    .select("Session UI", &choices, DialogOptions::default(), signal)
                    .await?
                    && let Some(element) = elements.iter().find(|e| e["id"] == id)
                {
                    crate::panels::present(self, element, signal, &session).await?;
                    return Ok(Outcome::Accepted);
                }
                return Ok(Outcome::Ignored);
            }
            _ => (),
        }
        let session = require_session(controller)?;
        match name {
            "close" => controller.close_session().await?,
            "steer" | "follow-up" => {
                return Ok(outcome(
                    controller
                        .submit(
                            argument,
                            Some(if name == "steer" {
                                Operation::Steer
                            } else {
                                Operation::FollowUp
                            }),
                        )
                        .await?,
                ));
            }
            "reload" if argument.is_empty() => {
                controller
                    .perform(Operation::SessionReload, json!({}), Some(session))
                    .await?;
                controller
                    .set_notice("Reloaded extensions, skills, prompts, themes, and context files.");
            }
            "compact" => {
                controller
                    .perform(
                        Operation::Compact,
                        if argument.is_empty() {
                            json!({})
                        } else {
                            json!({"instructions":argument})
                        },
                        Some(session),
                    )
                    .await?;
            }
            "rename" => return Ok(outcome(self.rename(session, argument).await?)),
            "model" => return Ok(outcome(self.model(session, argument).await?)),
            "thinking" => return Ok(outcome(self.thinking(session, argument).await?)),
            "fork" => return Ok(outcome(self.fork(session, argument).await?)),
            "tree" => return Ok(outcome(self.navigate_tree(session).await?)),
            _ => {
                let delivery = controller.with_snapshot(|snapshot| {
                    snapshot.and_then(|s| {
                        rows(&s["catalog"]["commands"])
                            .iter()
                            .find(|command| command["name"] == name)
                            .map(|command| command["kind"] == "skill" && !is_idle(s))
                    })
                });
                let Some(steer) = delivery else {
                    return Err(error(format!("Unknown or unavailable command: /{name}")));
                };
                let mut params = json!({"name":name,"arguments":argument});
                if steer {
                    params["delivery"] = json!("steer");
                }
                controller
                    .perform(Operation::CommandInvoke, params, Some(session))
                    .await?;
            }
        }
        Ok(Outcome::Accepted)
    }

    pub async fn sessions(&self, manage: bool) -> Result<bool> {
        let controller = self.controller();
        let local = self.dialogs();
        let cwd = controller.with_snapshot(|s| {
            s.and_then(|s| s["cwd"].as_str())
                .unwrap_or(&self.options.cwd)
                .to_owned()
        });
        let (first, _) = controller.session_page(Some(&cwd), None, 20).await?;
        let first = decode_sessions(first)?;
        let options = SessionNavigatorOptions {
            cwd,
            home: std::env::var("HOME").unwrap_or_default(),
            current: controller.session_id(),
            manage,
            viewport_height: viewport(local),
            now_millis: Rc::new(|| now_ms() as u64),
        };
        let source = self.screen.controller.clone();
        let (page_signal, listen) = (self.signal.child_token(), self.signal.child_token());
        let pages = page_signal.clone();
        let selected=local.run(&listen,|dialogs,tui,done|{
            let picker=pick_session(dialogs,tui,SessionListing{first,has_more:true},options,done)?;
            let id=picker.id;
            tokio::task::spawn_local(async move {
                let mut cursor=None;
                let mut seen=HashSet::new();
                loop {
                    let page=tokio::select!{biased;()=pages.cancelled()=>return,result=source.session_page(None,cursor.as_deref(),100)=>result};
                    if !picker.is_open() {return;}
                    match page.and_then(|(rows,cursor)|Ok((decode_sessions(rows)?,cursor))) {
                        Ok((rows,next))=>{
                            picker.add_page(rows);
                            if let Some(next)=next {
                                if !seen.insert(next.clone()){picker.finish_pages(true);break;}
                                cursor=Some(next);
                            } else {picker.finish_pages(false);break;}
                        }
                        Err(_)=>{picker.finish_pages(true);break;}
                    }
                }
            });
            Ok(id)
        }).await;
        page_signal.cancel();
        let Some(SessionSelection { session, action }) = selected? else {
            return Ok(false);
        };
        match action {
            SessionAction::Resume => {
                controller
                    .attach(&session, SessionEntry::Resume, None)
                    .await?
            }
            SessionAction::Rename => {
                if controller.session_id().as_deref() != Some(&session) {
                    return Err(error("Attach to a session before renaming it."));
                }
                return self.rename(session, "").await;
            }
            SessionAction::Delete => {
                controller
                    .perform(Operation::SessionDelete, json!({}), Some(session))
                    .await?;
                controller.set_notice("Session deleted");
            }
        }
        Ok(true)
    }

    async fn rename(&self, session: String, argument: &str) -> Result<bool> {
        let title = if argument.is_empty() {
            let previous = self
                .controller()
                .with_snapshot(|s| s.map_or_else(String::new, |s| string(&s["title"]).into()));
            let Some(title) = self
                .dialogs()
                .input(
                    "Session name",
                    &previous,
                    DialogOptions::default(),
                    &self.signal,
                )
                .await?
            else {
                return Ok(false);
            };
            title
        } else {
            argument.into()
        };
        self.controller()
            .perform(
                Operation::SessionRename,
                json!({"name":title}),
                Some(session),
            )
            .await?;
        self.controller()
            .set_notice(format!("Session name set: {title}"));
        Ok(true)
    }

    async fn model(&self, session: String, argument: &str) -> Result<bool> {
        let controller = self.controller();
        let (models, current) = controller.with_snapshot(|s| {
            s.map_or_else(
                || (Vec::new(), String::new()),
                |s| {
                    (
                        rows(&s["catalog"]["models"]).to_vec(),
                        model_ref(&s["model"]),
                    )
                },
            )
        });
        let persist = Rc::new(Cell::new(false));
        let selected = if argument.is_empty() {
            let response = controller
                .perform(Operation::ConfigGet, json!({"scope":"global"}), None)
                .await?;
            let global = &response["result"];
            let writable = global["writable"] == true;
            persist.set(writable);
            let default = string(&global["values"]["defaultModel"]);
            let rank = |value: &str| {
                if value == current {
                    0
                } else if value == default {
                    1
                } else {
                    2
                }
            };
            let mut list = models
                .iter()
                .map(|model| {
                    let id = model_ref(model);
                    let label = format!(
                        "{}{} [{}]{}",
                        if id == current { "✓ " } else { "  " },
                        string(&model["id"]),
                        string(&model["provider"]),
                        if id == default { " · default" } else { "" }
                    );
                    let description = format!(
                        "Model Name: {}{}",
                        string(&model["label"]),
                        if writable {
                            ""
                        } else {
                            " · host defaults are read-only"
                        }
                    );
                    (
                        rank(&id),
                        string(&model["provider"]),
                        choice(&id, &label, Some(&description)),
                    )
                })
                .collect::<Vec<_>>();
            list.sort_by(|a, b| (a.0, a.1).cmp(&(b.0, b.1)));
            let list = list.into_iter().map(|(_, _, row)| row).collect::<Vec<_>>();
            let secondary = writable.then(|| SecondaryAction {
                key: "app.models.save".into(),
                label: "select for this session".into(),
                select: Box::new({
                    let persist = persist.clone();
                    move |_| persist.set(false)
                }),
            });
            let Some(selected) = self
                .dialogs()
                .select(
                    "Model",
                    &list,
                    DialogOptions {
                        initial_value: Some(current),
                        confirm_label: Some(
                            if writable {
                                "set as default"
                            } else {
                                "select for this session"
                            }
                            .into(),
                        ),
                        secondary,
                        ..Default::default()
                    },
                    &self.signal,
                )
                .await?
            else {
                return Ok(false);
            };
            selected
        } else {
            argument.into()
        };
        let model = models
            .iter()
            .find(|model| model_ref(model) == selected)
            .ok_or_else(|| error("Choose a model advertised by this daemon."))?;
        controller
            .perform(
                Operation::SetModel,
                json!({"provider":model["provider"],"id":model["id"]}),
                Some(session),
            )
            .await?;
        let id = string(&model["id"]);
        if persist.get() {
            if controller
                .request(
                    Operation::ConfigSet,
                    json!({"scope":"global","values":{"defaultModel":selected}}),
                    None,
                )
                .await
                .is_err()
            {
                controller.set_notice(format!(
                    "Model: {id} set for this session; saving default failed"
                ));
            } else {
                controller.set_notice(format!("Default model: {selected}"));
            }
        } else {
            controller.set_notice(format!("Model: {id}"));
        }
        Ok(true)
    }

    async fn thinking(&self, session: String, argument: &str) -> Result<bool> {
        let controller = self.controller();
        let values = controller.with_snapshot(|s| {
            s.map_or_else(
                || (Vec::new(), String::new()),
                |s| {
                    let levels = rows(&s["catalog"]["models"])
                        .iter()
                        .find(|m| {
                            m["provider"] == s["model"]["provider"] && m["id"] == s["model"]["id"]
                        })
                        .map_or_else(Vec::new, |m| rows(&m["thinking"]).to_vec());
                    (levels, string(&s["thinking"]).into())
                },
            )
        });
        let persist = Rc::new(Cell::new(false));
        let selected = if argument.is_empty() {
            let response = controller
                .perform(
                    Operation::ConfigGet,
                    json!({"scope":"global"}),
                    Some(session.clone()),
                )
                .await?;
            let writable = response["result"]["writable"] == true;
            let default = &response["result"]["values"]["defaultThinking"];
            let options = values
                .0
                .iter()
                .map(|value| {
                    let level = string(value);
                    let detail = match level {
                        "off" => "No reasoning",
                        "minimal" => "Very brief reasoning (~1k tokens)",
                        "low" => "Light reasoning (~2k tokens)",
                        "medium" => "Moderate reasoning (~8k tokens)",
                        "high" => "Deep reasoning (~16k tokens)",
                        "xhigh" => "Extra-high reasoning (~32k tokens)",
                        _ => "Maximum reasoning",
                    };
                    choice(
                        level,
                        &format!(
                            "{}{level}{}",
                            if level == values.1 { "✓ " } else { "  " },
                            if level == default { " · default" } else { "" }
                        ),
                        Some(&format!(
                            "{detail}{}",
                            if writable {
                                ""
                            } else {
                                " · host defaults are read-only"
                            }
                        )),
                    )
                })
                .collect::<Vec<_>>();
            let secondary = writable.then(|| SecondaryAction {
                key: "app.thinking.save".into(),
                label: "set as default".into(),
                select: Box::new({
                    let persist = persist.clone();
                    move |_| persist.set(true)
                }),
            });
            let Some(level) = self
                .dialogs()
                .select(
                    "Thinking Level",
                    &options,
                    DialogOptions {
                        initial_value: Some(values.1),
                        confirm_label: Some("select for this session".into()),
                        secondary,
                        ..Default::default()
                    },
                    &self.signal,
                )
                .await?
            else {
                return Ok(false);
            };
            level
        } else {
            argument.into()
        };
        controller
            .perform(
                Operation::SetThinking,
                json!({"thinking":selected}),
                Some(session),
            )
            .await?;
        if persist.get() {
            if controller
                .request(
                    Operation::ConfigSet,
                    json!({"scope":"global","values":{"defaultThinking":selected}}),
                    None,
                )
                .await
                .is_err()
            {
                controller.set_notice(format!(
                    "Thinking level: {selected} set for this session; saving default failed"
                ));
            } else {
                controller.set_notice(format!("Default thinking level: {selected}"));
            }
        } else {
            controller.set_notice(format!("Thinking level: {selected}"));
        }
        Ok(true)
    }

    async fn fork(&self, session: String, argument: &str) -> Result<bool> {
        let tree = tree(self.controller(), &session).await?;
        let users = tree
            .entries
            .iter()
            .filter(|row| {
                row.role
                    .as_ref()
                    .is_some_and(|role| role.as_str() == "user")
            })
            .collect::<Vec<_>>();
        let mut position = parse_position(argument);
        let selected = if argument.is_empty() {
            if users.is_empty() {
                if !tree
                    .entries
                    .iter()
                    .any(|row| row.kind.as_str() == "message" && row.role.is_none())
                {
                    return Err(error("There are no user messages to fork."));
                }
                let Some(input)=self.dialogs().input("This daemon does not list message roles. Enter a zero-based user-message position","",DialogOptions::default(),&self.signal).await? else{return Ok(false);};
                position = parse_position(&input);
                None
            } else {
                let choices = users
                    .iter()
                    .enumerate()
                    .map(|(index, user)| {
                        choice(&user.id, &format!("{index}. {}", user.summary), None)
                    })
                    .collect::<Vec<_>>();
                let Some(selected) = self
                    .dialogs()
                    .select(
                        "Fork before user message",
                        &choices,
                        DialogOptions::default(),
                        &self.signal,
                    )
                    .await?
                else {
                    return Ok(false);
                };
                Some(selected)
            }
        } else {
            position
                .and_then(|index| users.get(index as usize))
                .map(|entry| entry.id.clone())
        };
        let draft = selected
            .as_ref()
            .and_then(|id| draft_for(self.controller(), id));
        let from = if let Some(id) = selected {
            json!({"kind":"entry","entryId":id})
        } else {
            json!({"kind":"position","position":position.ok_or_else(||error("Fork position must be a zero-based integer."))?})
        };
        let reply = self
            .controller()
            .perform(Operation::Fork, json!({"from":from}), Some(session))
            .await?;
        self.controller()
            .attach(
                string(&reply["result"]["sessionId"]),
                SessionEntry::Fork,
                None,
            )
            .await?;
        if let Some(draft) = draft {
            self.screen.set_draft(&draft);
        }
        Ok(true)
    }

    async fn navigate_tree(&self, session: String) -> Result<bool> {
        let mut view = TreeViewState::default();
        let mut selected = None;
        let local = self.dialogs();
        while self.controller().session_id().as_deref() == Some(&session) {
            let tree = tree(self.controller(), &session).await?;
            if tree.entries.is_empty() {
                self.controller().set_notice("No entries in session");
                return Ok(true);
            }
            let branch = tree.branch.clone();
            let options = TreeNavigatorOptions {
                selected: selected.take(),
                view: view.clone(),
                height: viewport(local),
                now_millis: Rc::new(|| now_ms() as u64),
                local_date: Rc::new(|_| None),
                copy: Rc::new(|_, done| done(false)),
                request_render: Rc::new({
                    let host = local.tui.borrow().host();
                    move || host.request_render()
                }),
                darwin: cfg!(target_os = "macos"),
            };
            let Some(selection) = local
                .run(&self.signal, |dialogs, tui, done| {
                    pick_tree_entry(dialogs, tui, tree, options, done)
                })
                .await?
            else {
                return Ok(false);
            };
            match selection {
                TreeSelection::Label {
                    entry_id,
                    label,
                    view: next,
                } => {
                    self.controller()
                        .perform(
                            Operation::SessionEntryLabel,
                            json!({"entryId":entry_id,"label":label}),
                            Some(session.clone()),
                        )
                        .await?;
                    selected = Some(entry_id);
                    view = next;
                }
                TreeSelection::Select { entry_id } => {
                    if entry_id == branch {
                        self.controller().set_notice("Already at this point");
                        return Ok(true);
                    }
                    let choices = [
                        choice("no", "No summary", None),
                        choice("yes", "Summarize", None),
                    ];
                    let Some(answer) = local
                        .select(
                            "Summarize branch?",
                            &choices,
                            DialogOptions::default(),
                            &self.signal,
                        )
                        .await?
                    else {
                        selected = Some(entry_id);
                        continue;
                    };
                    let draft = draft_for(self.controller(), &entry_id);
                    self.controller()
                        .perform(
                            Operation::SessionBranchSelect,
                            json!({"entryId":entry_id,"summarize":answer=="yes"}),
                            Some(session.clone()),
                        )
                        .await?;
                    self.controller().reload_history().await;
                    if let Some(draft) = draft {
                        self.screen.set_draft(&draft);
                    }
                    return Ok(true);
                }
            }
        }
        Ok(false)
    }

    async fn tools(&self) -> Result<()> {
        let tools = self.controller().with_snapshot(|snapshot| {
            self.controller()
                .with_transcript(|h, _, _| Rc::<[_]>::from(inspect_tools(h, snapshot)))
        });
        let theme = self.dialogs().theme.clone();
        self.dialogs()
            .run(&self.signal, |dialogs, tui, done| {
                let host = tui.host();
                dialogs.custom(tui, false, None, CustomOptions::default(), done, |finish| {
                    erase_component(&component_handle(ToolInspector::new(
                        move || tools.clone(),
                        move || theme(),
                        move || host.request_render(),
                        move || finish(Some(())),
                    )))
                })
            })
            .await?;
        Ok(())
    }

    async fn help(&self) -> Result<()> {
        let commands = self
            .controller()
            .with_snapshot(|s| tui_commands(s.map_or(&[], |s| rows(&s["catalog"]["commands"]))));
        let list = commands
            .iter()
            .map(|command| command_help::SlashCommand {
                name: &command.name,
                description: command.description.as_deref(),
            })
            .collect::<Vec<_>>();
        let text = command_help::command_help(
            &self
                .dialogs()
                .keys
                .read()
                .unwrap_or_else(std::sync::PoisonError::into_inner),
            &list,
        );
        self.dialogs()
            .run(&self.signal, |dialogs, tui, done| {
                let host = tui.host();
                let options = CustomOptions {
                    overlay: true,
                    overlay_options: Some(Box::new(|| OverlayOptions {
                        width: Some(SizeValue::Percent(90.0)),
                        max_height: Some(SizeValue::Percent(90.0)),
                        ..Default::default()
                    })),
                    ..Default::default()
                };
                dialogs.custom(tui, false, None, options, done, |finish| {
                    erase_component(&component_handle(CommandHelp::new(
                        &text,
                        Box::new(move || host.request_render()),
                        Box::new(move || finish(Some(()))),
                    )))
                })
            })
            .await?;
        Ok(())
    }

    async fn daemon(&self, name: &str, argument: &str) -> Result<Outcome> {
        let mut words = argument.split_whitespace();
        let action = if name == "restart" {
            "restart"
        } else {
            words.next().unwrap_or("status")
        };
        let mode = words.next();
        if words.next().is_some() || mode.is_some_and(|mode| mode != "force") {
            return Err(error("Usage: /daemon status|logs|stop|restart [force]"));
        }
        let controller = self.controller();
        let dialogs = self.dialogs();
        match action {
            "status" | "logs" => {
                if mode.is_some() {
                    return Err(error("Force applies only to daemon stop/restart."));
                }
                let (title, items) = if action == "logs" {
                    let reply = controller
                        .perform(Operation::HostLogs, json!({"limit":64}), None)
                        .await?;
                    let result = &reply["result"];
                    (
                        format!(
                            "Daemon logs{}",
                            if result["cursor"].is_string() {
                                " (first page; use felan daemon logs for all)"
                            } else {
                                ""
                            }
                        ),
                        rows(&result["entries"])
                            .iter()
                            .enumerate()
                            .map(|(index, row)| {
                                choice(
                                    &index.to_string(),
                                    &format!(
                                        "{}: {}",
                                        string(&row["level"]),
                                        string(&row["message"])
                                    ),
                                    None,
                                )
                            })
                            .collect::<Vec<_>>(),
                    )
                } else {
                    let reply = controller
                        .perform(Operation::HostStatus, json!({}), None)
                        .await?;
                    let status = &reply["result"];
                    let active = &status["active"];
                    let mut rows_out = vec![choice(
                        "summary",
                        &format!(
                            "{} sessions · {} runs · {} active tasks · {} attachments",
                            active["sessions"],
                            active["runs"],
                            active["work"],
                            active["attachments"]
                        ),
                        None,
                    )];
                    rows_out.extend(rows(&status["setupNeeds"]).iter().map(|row| {
                        choice(
                            string(&row["code"]),
                            &format!(
                                "{}{}",
                                if row["code"] == "remote" {
                                    "Remote: "
                                } else {
                                    ""
                                },
                                string(&row["message"])
                            ),
                            None,
                        )
                    }));
                    (
                        format!(
                            "Daemon {} · {}",
                            string(&status["daemonVersion"]),
                            string(&status["state"])
                        ),
                        rows_out,
                    )
                };
                dialogs
                    .select(&title, &items, DialogOptions::default(), &self.signal)
                    .await?;
                Ok(Outcome::Accepted)
            }
            "stop" | "restart" => {
                let reply = controller
                    .perform(Operation::HostStatus, json!({}), None)
                    .await?;
                let status = &reply["result"];
                if status["state"] == "blocked" && status["blocked"]["recoverable"] == false {
                    let blocked = status
                        .get("blocked")
                        .and_then(|value| serde_json::from_value(value.clone()).ok());
                    controller.set_notice(format_host_blocked(
                        blocked.as_ref(),
                        DaemonRecovery {
                            tui: true,
                            stop: action == "stop",
                            daemon_runtime: None,
                        },
                    ));
                    return Ok(Outcome::Ignored);
                }
                let active = status["active"]["work"].as_u64();
                if active != Some(0) {
                    let work = active.map_or_else(
                        || "Active work".into(),
                        |count| format!("{count} active task{}", if count == 1 { "" } else { "s" }),
                    );
                    if !dialogs
                        .confirm(
                            if action == "stop" {
                                "Stop daemon"
                            } else {
                                "Restart daemon"
                            },
                            &format!("{work} across all sessions will be interrupted. Continue?"),
                            DialogOptions::default(),
                            &self.signal,
                        )
                        .await?
                    {
                        return Ok(Outcome::Ignored);
                    }
                }
                Ok(Outcome::Daemon(
                    if name == "restart" {
                        DaemonAction::Relaunch
                    } else if action == "stop" {
                        DaemonAction::Stop
                    } else {
                        DaemonAction::Restart
                    },
                    mode == Some("force") || active != Some(0),
                ))
            }
            _ => Err(error("Usage: /daemon status|logs|stop|restart [force]")),
        }
    }

    async fn settings(&self) -> Result<()> {
        let values = self.preferences.borrow().values().clone();
        let entries = [
            ("theme", "Theme", vec![]),
            ("hideThinking", "Hide thinking", vec!["false", "true"]),
            ("showImages", "Show images", vec!["true", "false"]),
            ("editorPadding", "Editor padding", vec!["0", "1", "2", "3"]),
            ("toolDisplay", "Tool display", vec!["grouped", "full"]),
            (
                "quietStartup",
                "Quiet startup",
                vec!["false", "header", "true"],
            ),
            (
                "fullscreenScrollbar",
                "Fullscreen scrollbar",
                vec!["auto", "always", "hidden"],
            ),
            (
                "fullscreenCopyOnSelect",
                "Copy on select",
                vec!["true", "false"],
            ),
        ]
        .into_iter()
        .map(|(id, label, options)| {
            let preview = (id == "theme").then(|| {
                let (screen, themes, preferences) = (
                    self.screen.clone(),
                    self.themes.clone(),
                    self.preferences.clone(),
                );
                Rc::new(move |value: Option<&str>| {
                    let _ = themes.borrow_mut().preview(value.map(str::to_owned));
                    let values = preferences.borrow();
                    let _ = screen.apply_preferences(values.values());
                    screen.update(values.values());
                }) as felan_tui_dialogs::theme_picker::ThemePreview
            });
            let (screen, themes, preferences, root) = (
                self.screen.clone(),
                self.themes.clone(),
                self.preferences.clone(),
                self.config_root.clone(),
            );
            let change = Rc::new(
                move |value: String, saved: felan_tui_dialogs::settings_menu::SettingsSaved| {
                    let (screen, themes, preferences, root) = (
                        screen.clone(),
                        themes.clone(),
                        preferences.clone(),
                        root.clone(),
                    );
                    tokio::task::spawn_local(async move {
                        let result = async {
                            let parsed = if id == "theme" {
                                themes.borrow().validate(&value)?;
                                json!(value)
                            } else {
                                felan_json::parse(&value).unwrap_or_else(|_| json!(value))
                            };
                            let old = preferences.borrow().clone();
                            let next = old.update(root, json!({id:parsed})).await?;
                            if id == "theme" {
                                themes.borrow_mut().set_saved(value.clone())?;
                            }
                            screen.apply_preferences(next.values())?;
                            screen.update(next.values());
                            preferences.replace(next);
                            Ok(Some(value))
                        }
                        .await;
                        saved(result);
                    });
                },
            );
            let options = if id == "theme" {
                self.themes
                    .borrow()
                    .names()
                    .into_iter()
                    .map(str::to_owned)
                    .collect()
            } else {
                options.into_iter().map(str::to_owned).collect()
            };
            SettingsEntry {
                id: id.into(),
                label: label.into(),
                description: "Display only · saved defaults and this client; execution unchanged."
                    .into(),
                current_value: values[id]
                    .as_str()
                    .map_or_else(|| values[id].to_string(), str::to_owned),
                values: options,
                preview,
                change: Some(change),
                ..Default::default()
            }
        })
        .collect();
        let appearance = self.appearance.clone();
        self.dialogs()
            .run(&self.signal, |dialogs, tui, done| {
                dialogs.settings(tui, entries, Rc::new(move || appearance.get()), done)
            })
            .await?;
        Ok(())
    }
}

fn error(message: impl Into<String>) -> Error {
    Error::new("invalid_request", message)
}
fn require_session(controller: &TuiSessionController) -> Result<String> {
    controller
        .session_id()
        .ok_or_else(|| error("No session is attached. Use /new or /sessions."))
}
fn decode_sessions(values: Vec<Value>) -> Result<Vec<SessionSummary>> {
    values
        .into_iter()
        .map(|value| serde_json::from_value(value).map_err(Error::from))
        .collect()
}
fn model_ref(model: &Value) -> String {
    format!("{}/{}", string(&model["provider"]), string(&model["id"]))
}
fn viewport(local: &LocalDialogs) -> Rc<dyn Fn() -> usize> {
    let host = local.tui.borrow().host();
    Rc::new(move || host.terminal_rows())
}
fn resolve(cwd: &str, arg: &str) -> String {
    Path::new(cwd)
        .join(arg)
        .components()
        .fold(PathBuf::new(), |mut path, component| {
            match component {
                PathComponent::ParentDir => {
                    path.pop();
                }
                PathComponent::CurDir => (),
                _ => path.push(component),
            }
            path
        })
        .to_string_lossy()
        .into_owned()
}
fn parse_position(value: &str) -> Option<u64> {
    if value == "0" || !value.starts_with('0') && value.bytes().all(|c| c.is_ascii_digit()) {
        value
            .parse::<u64>()
            .ok()
            .filter(|n| *n <= 9_007_199_254_740_991)
    } else {
        None
    }
}
fn draft_for(controller: &TuiSessionController, id: &str) -> Option<String> {
    controller.with_transcript(|history, _, _| {
        history
            .iter()
            .find(|row| row["entryId"] == id && row["role"] == "user")
            .map(|row| {
                rows(&row["content"])
                    .iter()
                    .filter(|part| part["type"] == "text")
                    .map(|part| string(&part["text"]))
                    .collect::<Vec<_>>()
                    .join("\n")
            })
    })
}

async fn tree(controller: &TuiSessionController, session: &str) -> Result<TreePage> {
    for _ in 0..3 {
        let mut entries = Vec::new();
        let mut cursor = None;
        let mut seen = HashSet::new();
        let mut expected = None;
        loop {
            let mut params = json!({"limit":100});
            if let Some(cursor) = &cursor {
                params["cursor"] = json!(cursor);
            }
            let reply = match controller
                .request(Operation::SessionTree, params, Some(session.into()))
                .await
            {
                Ok(reply) => reply,
                Err(error) if error.code == "resync_required" => break,
                Err(error) => return Err(error),
            };
            let mut result: TreePage = serde_json::from_value(reply["result"].clone())?;
            if expected.as_ref().is_some_and(|(revision, branch)| {
                *revision != result.revision || *branch != result.branch
            }) {
                break;
            }
            expected = Some((result.revision, result.branch.clone()));
            entries.append(&mut result.entries);
            let Some(next) = result.cursor else {
                if controller.session_id().as_deref() != Some(session) {
                    return Err(error("Session selection changed."));
                }
                return Ok(TreePage {
                    entries,
                    cursor: None,
                    ..result
                });
            };
            if !seen.insert(next.clone()) {
                return Err(error("Session tree cursor repeated."));
            }
            cursor = Some(next);
        }
    }
    Err(error(
        "Session tree changed while loading. Try again after the turn settles.",
    ))
}
