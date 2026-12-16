use std::{
    cell::{Cell, RefCell},
    collections::HashSet,
    path::{Component as PathComponent, Path, PathBuf},
    rc::Rc,
};

use felan_client::{
    ConnectionStatus, DaemonRecovery, Error, describe_host_blocked, diagnostics::ClientDiagnostic,
    format_host_blocked, reducer::SessionStatus,
};
use felan_protocol::{Operation, SessionSummary, TreePage, limits};
use felan_tui_core::{component_handle, erase_component};
use felan_tui_dialogs::{
    command_help::{self, CommandHelp},
    dialogs::{CustomOptions, DialogOptions, SecondaryAction},
    session_navigator::{
        SessionAction, SessionListing, SessionNavigatorOptions, SessionSelection, pick_session,
    },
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
    ("voice", "Start, stop, or set up voice"),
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
            if *name == "voice" {
                command.argument_completions = Some(Rc::new(|prefix| {
                    let options = ["setup", "stop"]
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
    #[cfg(unix)]
    pub voice: Option<Rc<crate::voice::TerminalVoice>>,
    pub screen: Rc<DaemonTuiScreen>,
    pub options: TuiSessionOptions,
    pub setup: TerminalSetup,
    pub(crate) startup_login_draft: RefCell<Option<String>>,
    pub signal: CancellationToken,
    pub form_host: TerminalFormHost,
    pub preferences: Rc<RefCell<ClientPreferences>>,
    pub themes: Rc<RefCell<ClientThemes>>,
    pub appearance: Rc<Cell<Appearance>>,
    pub config_root: Option<PathBuf>,
    pub(crate) panel_state: crate::panels::PanelState,
}

impl CommandContext {
    pub(crate) async fn setup_action(&self, action: &str, provider: &str) -> bool {
        let controller = self.controller();
        let deferred_login = action == "login"
            && self.startup_login_draft.borrow().is_some()
            && !controller.has_session()
            && !self.setup.busy();
        let completed = self.setup.run(action, provider).await;
        if deferred_login && !controller.has_session() && !self.signal.is_cancelled() {
            if self.screen.draft().is_empty()
                && let Some(draft) = self.startup_login_draft.borrow().as_ref()
            {
                self.screen.set_draft(draft);
            }
            if completed {
                if let Err(error) = Box::pin(self.submit("/new")).await {
                    controller.set_notice(error.message);
                }
            } else {
                controller.set_notice("No model is available. Use /login, then /new. Your input is retained in the editor/history and was not sent.");
            }
        }
        completed
    }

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
            "voice" => {
                #[cfg(unix)]
                let voice = self
                    .voice
                    .as_ref()
                    .ok_or_else(|| error("Voice is unavailable in this client."))?;
                #[cfg(unix)]
                return Ok(outcome(voice.submit(dialogs.clone(), argument).await));
                #[cfg(not(unix))]
                return Err(error("Voice is unavailable in this client."));
            }
            "remote" => return Ok(outcome(remote::submit(self, argument).await?)),
            "settings" if argument.is_empty() => {
                self.settings().await?;
                return Ok(Outcome::Accepted);
            }
            "login" | "logout" | "dependencies" if name == "login" || argument.is_empty() => {
                return Ok(outcome(self.setup_action(name, argument).await));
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
                    self.startup_login_draft.replace(None);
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
                    let page=tokio::select!{biased;()=pages.cancelled()=>return,result=source.session_page(None,cursor.as_deref(),limits::PAGE_ENTRIES as u64)=>result};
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
        static ZONE: std::sync::LazyLock<jiff::tz::TimeZone> =
            std::sync::LazyLock::new(jiff::tz::TimeZone::system);

        let mut view = TreeViewState::default();
        let mut selected = None;
        let mut refreshed = None;
        let local = self.dialogs();
        while self.controller().session_id().as_deref() == Some(&session) {
            let tree = match refreshed.take() {
                Some(tree) => tree,
                None => tree(self.controller(), &session).await?,
            };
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
                local_date: Rc::new(|ms| tree_label_date(&ZONE, ms)),
                copy: Rc::new(|text, done| {
                    tokio::task::spawn_local(async move {
                        done(crate::clipboard::copy(&text).await.is_ok());
                    });
                }),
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
                    refreshed =
                        Some(tree_after_label(self.controller(), &session, &self.signal).await?);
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
                let restart = if name == "restart" {
                    DaemonAction::Relaunch
                } else {
                    DaemonAction::Restart
                };
                if action == "restart" {
                    if status["state"] == "blocked" {
                        let blocked = status
                            .get("blocked")
                            .and_then(|value| serde_json::from_value(value.clone()).ok());
                        if mode != Some("force")
                            && !dialogs
                                .confirm(
                                    "Retry daemon cleanup with force?",
                                    &format!(
                                        "{} Remaining work will be interrupted.",
                                        describe_host_blocked(blocked.as_ref())
                                    ),
                                    DialogOptions::default(),
                                    &self.signal,
                                )
                                .await?
                        {
                            return Ok(Outcome::Ignored);
                        }
                        return Ok(Outcome::Daemon(restart, true));
                    }
                    if mode != Some("force")
                        && status["holdsRuns"] == true
                        && status["stopModes"]
                            .as_array()
                            .is_some_and(|modes| modes.iter().any(|mode| mode == "hold"))
                    {
                        return Ok(Outcome::Daemon(restart, false));
                    }
                }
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
                    if action == "stop" {
                        DaemonAction::Stop
                    } else {
                        restart
                    },
                    mode == Some("force") || active != Some(0),
                ))
            }
            _ => Err(error("Usage: /daemon status|logs|stop|restart [force]")),
        }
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

fn tree_label_date(
    zone: &jiff::tz::TimeZone,
    millis: u64,
) -> Option<felan_tui_dialogs::tree_navigator::LabelDate> {
    let timestamp = jiff::Timestamp::from_millisecond(i64::try_from(millis).ok()?).ok()?;
    let date = zone.to_datetime(timestamp);
    Some(felan_tui_dialogs::tree_navigator::LabelDate {
        year: date.year().into(),
        month: date.month() as u8,
        day: date.day() as u8,
        hour: date.hour() as u8,
        minute: date.minute() as u8,
    })
}

async fn tree_after_label(
    controller: &TuiSessionController,
    session: &str,
    signal: &CancellationToken,
) -> Result<TreePage> {
    let client = &controller.client;
    let mut changes = client.subscribe();
    let mut diagnostics = client.subscribe_diagnostics();
    let binding = client.with_attachment(session, |a| a.and_then(|a| a.binding.clone()));
    let failure = match tree(controller, session).await {
        Err(error) if error.code == "unavailable" => error,
        result => return result,
    };
    let delivery_failed = matches!(
        failure.message.as_str(),
        "Rejected: Daemon is not connected" | "Outcome uncertain: Request could not be delivered"
    );

    // The label is already saved. Only the read can be retried if the daemon closed the old attachment first.
    loop {
        if controller.session_id().as_deref() != Some(session) {
            return Err(error("Session selection changed."));
        }
        let status = client.status();
        let (live, rebound) = client.with_attachment(session, |a| {
            a.map_or((false, false), |a| {
                (a.state.status == SessionStatus::Live, a.binding != binding)
            })
        });
        match status {
            ConnectionStatus::Ready if live && rebound => return tree(controller, session).await,
            ConnectionStatus::Ready if live && delivery_failed => (),
            ConnectionStatus::Connecting => (),
            ConnectionStatus::Disconnected if client.reconnection().is_some() => (),
            _ => return Err(failure),
        }
        tokio::select! {
            () = signal.cancelled() => return Err(failure),
            result = changes.changed() => if result.is_err() { return Err(failure); },
            event = diagnostics.recv() => match event {
                Ok(ClientDiagnostic::ConnectionFailed { .. }) | Err(_) => return Err(failure),
                _ => (),
            },
        }
    }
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

#[cfg(all(test, unix))]
#[path = "tree_reconnect_tests.rs"]
mod tree_reconnect_tests;

#[cfg(test)]
mod tree_label_date_tests {
    use super::tree_label_date;
    use jiff::tz::TimeZone;
    use serde_json::json;

    const RECORDING: &str = r#"
["America/New_York",1741496340000,2025,3,8,23,59]
["America/New_York",1741503540000,2025,3,9,1,59]
["America/New_York",1741503600000,2025,3,9,3,0]
["America/New_York",1762061400000,2025,11,2,1,30]
["America/New_York",1762065000000,2025,11,2,1,30]
["Asia/Kathmandu",1767225540000,2026,1,1,5,44]
"#;

    #[test]
    fn label_dates_match_javascript_across_dst_and_date_boundaries() {
        for line in RECORDING.lines().filter(|line| !line.is_empty()) {
            let case = felan_json::parse(line).unwrap();
            let zone = TimeZone::get(case[0].as_str().unwrap()).unwrap();
            let millis = case[1].as_u64().unwrap();
            let date = tree_label_date(&zone, millis).unwrap();
            assert_eq!(
                json!([date.year, date.month, date.day, date.hour, date.minute]),
                json!(case.as_array().unwrap()[2..]),
                "{line}"
            );
        }
    }
}
