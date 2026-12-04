use std::{
    cell::{Cell, RefCell},
    collections::BTreeMap,
    future::{pending, poll_fn},
    io,
    path::PathBuf,
    rc::Rc,
    sync::{Arc, RwLock},
    task::Poll,
    time::{Duration, Instant as StdInstant},
};

use felan_client::{
    ControlOperation, DaemonRecovery, Error, SessionClient, format_host_blocked,
    wait_for_daemon_stop,
};
use felan_protocol::{ControlResponseOutcome, DaemonIdentity, HostMode, Operation};
use felan_tui_core::{colors::TerminalColorMode, terminal_colors::TerminalColors};
use felan_tui_dialogs::{
    dialogs::{DialogId, DialogTimer, ThemeSource},
    keybindings::{create_client_keybindings, parse_client_keybindings},
};
use felan_tui_editor::EditorComponent;
use felan_tui_input::set_keybindings;
use felan_tui_screen::{
    AltScreenOptions, DriveExit, ProcessTerminal, ProgramStatus, Terminal, Tui, TuiOptions,
    UnixInput, drive_unix_with_prepare,
};
use felan_tui_view::{
    subagents::types::NoteLevel,
    theme::{Appearance, ThemeOptions, config::ClientThemes},
};
use serde_json::{Value, json};
use tokio::{
    signal::unix::{SignalKind, signal},
    sync::mpsc,
    task::LocalSet,
    time::{Instant, sleep_until},
};
use tokio_util::sync::CancellationToken;

use crate::{
    commands::{CommandContext, DaemonAction, Outcome},
    controller::{
        Result, SessionEntry, TuiSessionController, TuiSessionOptions, is_idle, rows, string,
    },
    interactions::{
        TerminalFormHost, TerminalInteractions, handle_form_request,
        pending as pending_interactions, present_interaction,
    },
    preferences::{ClientPreferences, theme_files},
    remote::history_input,
    screen::{DaemonTuiScreen, Input, label_keys},
    setup::TerminalSetup,
};

#[derive(Default)]
pub struct TerminalOptions {
    pub session: TuiSessionOptions,
    pub initial_message: Option<String>,
    pub initial_draft: String,
    pub version: String,
    pub config_root: Option<PathBuf>,
    pub presentation: Value,
    pub verbose: bool,
}

#[derive(Default)]
pub struct TerminalExit {
    pub session: Option<String>,
    pub draft: String,
    pub cwd: String,
    pub relaunch: Option<DaemonIdentity>,
}

pub async fn run_daemon_terminal(
    client: SessionClient,
    options: TerminalOptions,
) -> std::result::Result<TerminalExit, String> {
    LocalSet::new().run_until(run(client, options)).await
}

async fn run(
    client: SessionClient,
    options: TerminalOptions,
) -> std::result::Result<TerminalExit, String> {
    let mut preferences = ClientPreferences::load(options.config_root.clone()).await?;
    if let Some(presentation) = options.presentation.as_object().filter(|v| !v.is_empty()) {
        preferences = preferences
            .update(None, json!({"presentation":presentation}))
            .await?;
    }
    let mode = if std::env::var("COLORTERM")
        .is_ok_and(|value| matches!(value.as_str(), "truecolor" | "24bit"))
    {
        TerminalColorMode::TrueColor
    } else {
        TerminalColorMode::Ansi256
    };
    let appearance = Rc::new(Cell::new(ClientThemes::appearance_hint(
        &std::env::var("COLORFGBG").unwrap_or_default(),
    )));
    let saved = preferences.values()["theme"]
        .as_str()
        .unwrap_or("felan-dark")
        .to_owned();
    let mut themes = ClientThemes::new(
        saved,
        None,
        appearance.get(),
        ThemeOptions {
            mode,
            attributes: true,
        },
    )?;
    let files = theme_files(options.config_root.clone()).await?;
    themes.load_files(files.iter().map(|(name, result)| {
        (
            name.as_str(),
            result
                .as_ref()
                .map(|text| text.as_deref())
                .map_err(Clone::clone),
        )
    }))?;
    let mut warnings = preferences.warnings.clone();
    warnings.extend_from_slice(themes.warnings());
    if let Err(message) = themes.validate(themes.value()) {
        warnings.push(format!(
            "{message} The saved name is retained; displaying felan-dark until corrected."
        ));
    }
    let preferences = Rc::new(RefCell::new(preferences));
    let themes = Rc::new(RefCell::new(themes));
    let theme: ThemeSource = Rc::new({
        let themes = themes.clone();
        move || themes.borrow().theme()
    });
    let keys = Arc::new(RwLock::new(create_client_keybindings(
        parse_client_keybindings(&preferences.borrow().values()["keybindings"])?,
    )));
    set_keybindings(keys.clone());
    let terminal = ThemedTerminal {
        terminal: ProcessTerminal::new(),
        theme: theme.clone(),
    };
    let tui = Rc::new(RefCell::new(Tui::new_alternate(
        terminal,
        TuiOptions::default(),
        AltScreenOptions::default(),
    )));
    let input = UnixInput::open().map_err(|error| error.to_string())?;
    let controller = TuiSessionController::new(client);
    let hyperlinks = std::env::var("PI_HYPERLINKS").as_deref() != Ok("0");
    let (screen, inputs) = DaemonTuiScreen::new(
        controller.clone(),
        tui.clone(),
        theme,
        keys,
        options.version.into(),
        options.session.cwd.clone(),
        hyperlinks,
    );
    let screen = Rc::new(screen);
    let (form_sender, forms) = mpsc::unbounded_channel();
    let signal = CancellationToken::new();
    let context = Rc::new(CommandContext {
        setup: TerminalSetup::new(controller.clone(), screen.dialogs.clone()),
        screen: screen.clone(),
        options: options.session,
        signal: signal.clone(),
        form_host: TerminalFormHost(form_sender),
        preferences,
        themes,
        appearance,
        config_root: options.config_root,
        panel_state: Default::default(),
    });
    if !options.initial_draft.is_empty() {
        screen.set_draft(&options.initial_draft);
    }
    for warning in warnings {
        controller.announce(warning, NoteLevel::Warning);
    }
    screen.apply_preferences(context.preferences.borrow().values())?;
    screen.update(context.preferences.borrow().values());
    let view_dirty = Cell::new(false);
    match drive_unix_with_prepare(
        tui,
        input,
        || {
            if view_dirty.replace(false) {
                screen.update_view(context.preferences.borrow().values());
            }
        },
        async {
            let relaunch = event_loop(
                context.clone(),
                inputs,
                forms,
                options.initial_message,
                options.verbose,
                &view_dirty,
            )
            .await;
            finish(&context, relaunch).await
        },
    )
    .await
    {
        Ok(DriveExit::Application(result)) => result,
        Ok(DriveExit::EndOfInput) => finish(&context, Ok(None)).await,
        Err(error) => finish(&context, Err(error.to_string())).await,
    }
}

async fn finish(
    context: &CommandContext,
    relaunch: std::result::Result<Option<DaemonIdentity>, String>,
) -> std::result::Result<TerminalExit, String> {
    let screen = &context.screen;
    let controller = &screen.controller;
    context.signal.cancel();
    context.setup.dispose();
    screen
        .dialogs
        .dialogs
        .borrow_mut()
        .dispose(&mut screen.dialogs.tui.borrow_mut());
    let restarting = matches!(&relaunch, Ok(Some(_)));
    let cwd = controller.with_snapshot(|s| {
        s.and_then(|s| s["cwd"].as_str())
            .unwrap_or(&context.options.cwd)
            .to_owned()
    });
    let draft = screen.draft();
    controller.dispose().await;
    screen.clear_footer();
    let session = if restarting {
        controller
            .session_id()
            .or_else(|| context.options.session_id.clone())
    } else {
        let resumable = controller.with_snapshot(|s| {
            s.map_or(controller.session_entry() != SessionEntry::New, |s| {
                rows(&s["history"]["entries"]).iter().any(|entry| {
                    matches!(entry["role"].as_str(), Some("user" | "assistant"))
                        || entry["customType"] == "bashExecution"
                })
            })
        });
        resumable.then(|| controller.session_id()).flatten()
    };
    Ok(TerminalExit {
        session,
        draft,
        cwd,
        relaunch: relaunch?,
    })
}

enum Event {
    Startup(Result<bool>),
    Interaction(bool),
    Element,
    Submitted(String, bool, Result<Outcome>),
    Lifecycle(Result<Option<DaemonIdentity>>, bool),
    Colors(Box<TerminalColors>),
    Appearance(Appearance),
    AgentsClosed,
    Executions((String, String), Result<Vec<felan_protocol::Execution>>),
}

async fn event_loop(
    context: Rc<CommandContext>,
    mut inputs: mpsc::UnboundedReceiver<Input>,
    mut forms: mpsc::UnboundedReceiver<crate::interactions::FormRequest>,
    initial_message: Option<String>,
    verbose: bool,
    view_dirty: &Cell<bool>,
) -> std::result::Result<Option<DaemonIdentity>, String> {
    let mut int = signal(SignalKind::interrupt()).map_err(|err| err.to_string())?;
    let mut term = signal(SignalKind::terminate()).map_err(|err| err.to_string())?;
    let mut hup = signal(SignalKind::hangup()).map_err(|err| err.to_string())?;
    let (events, mut incoming) = mpsc::unbounded_channel();
    let screen = &context.screen;
    let local = &screen.dialogs;
    let controller = &screen.controller;
    {
        let mut tui = local.tui.borrow_mut();
        let events = events.clone();
        tui.on_terminal_color_scheme_change({
            let events = events.clone();
            move |value| {
                let _ = events.send(Event::Appearance(value));
            }
        });
        let _ = tui.set_terminal_color_scheme_notifications(true);
        if let Ok(colors) = tui.query_terminal_colors(Duration::from_secs(1), None) {
            tokio::task::spawn_local(async move {
                if let Ok(colors) = colors.await {
                    let _ = events.send(Event::Colors(Box::new(colors)));
                }
            });
        }
    }
    let mut updates = controller.client.subscribe();
    let mut local_changes = controller.subscribe();
    let mut interactions = TerminalInteractions::default();
    let mut timers = BTreeMap::new();
    let mut autocomplete_timer = None;
    let mut last_clear = None::<Instant>;
    let mut submission = false;
    let mut startup_running = true;
    let mut title = None;
    let mut open_element = None::<Rc<crate::panels::ActiveElement>>;
    let mut seen_elements = BTreeMap::<(String, String), Option<u64>>::new();
    let executions = crate::agents::ExecutionRecords::default();
    let children = Rc::new(crate::agents::ChildAttachments::new(
        controller.client.clone(),
    ));
    let mut rail_attachments = crate::agents::RailAttachments::default();
    let mut executions_key = None;
    let mut agents_open = false;
    let mut latest_prompts = Vec::new();
    let herdr = crate::herdr::HerdrPane::from_env();
    tokio::task::spawn_local({
        let context = context.clone();
        let events = events.clone();
        async move {
            let result = startup(&context, initial_message.as_deref()).await;
            let _ = events.send(Event::Startup(result));
        }
    });
    loop {
        screen.refresh_input_focus();
        {
            let mut dialogs = local.dialogs.borrow_mut();
            dialogs.reconcile(&mut local.tui.borrow_mut());
            for timer in dialogs.take_timers() {
                match timer {
                    DialogTimer::Start(id, wait) => {
                        timers.insert(id, Instant::now() + wait);
                    }
                    DialogTimer::Cancel(id) => {
                        timers.remove(&id);
                    }
                }
            }
        }
        let timer = screen.editor.borrow().editor().autocomplete_timer();
        if timer.as_ref().map(|timer| timer.revision)
            != autocomplete_timer.map(|(revision, _)| revision)
        {
            autocomplete_timer = timer.map(|timer| {
                (
                    timer.revision,
                    Instant::now() + Duration::from_millis(timer.delay_ms),
                )
            });
        }
        let dialogue_deadline = timers.values().min().copied();
        let activity_deadline = screen.activity_deadline();
        let mut redraw = false;
        tokio::select! {
            biased;
            _=int.recv()=>break,
            _=term.recv()=>break,
            _=hup.recv()=>break,
            _=context.signal.cancelled()=>break,
            ()=wait_for(dialogue_deadline)=>{
                let due:Vec<DialogId>=timers.iter().filter(|(_,when)|**when<=Instant::now()).map(|(id,_)|*id).collect();
                for id in due {timers.remove(&id);local.dialogs.borrow_mut().timeout(&mut local.tui.borrow_mut(),id);}
            }
            ()=wait_for(autocomplete_timer.map(|(_,when)|when))=>{
                if let Some((revision,_))=autocomplete_timer.take(){screen.editor.borrow_mut().editor_mut().fire_autocomplete_timer(revision);}
            }
            ()=wait_for(activity_deadline)=>screen.advance_activity(),
            Some(form)=forms.recv()=>handle_form_request(local.clone(),controller.clone(),form),
            Some(event)=incoming.recv()=>{
                match event {
                    Event::Startup(result)=>{
                        redraw=true;
                        startup_running=false;
                        screen.set_startup_complete();
                        match result {
                            Ok(false) if context.options.resume=>break,
                            Ok(_)=>{
                                if verbose{controller.set_notice(format!("Daemon {} · {}",controller.client.capabilities().as_ref().map_or("unavailable",|hello|hello.daemon_version.as_str()),controller.session_id().as_deref().unwrap_or("no session")));}
                            }
                            Err(err)=>return Err(err.message),
                        }
                    }
                    Event::Interaction(handled)=>interactions.finish(handled),
                    Event::Element=>{
                        if let Some(active)=open_element.take() && !active.signal.is_cancelled() {
                            seen_elements.insert((active.session.clone(),active.id.clone()),active.revision());
                        }
                    },
                    Event::AgentsClosed=>{agents_open=false;},
                    Event::Executions(key,result)=>{
                        if executions_key.as_ref()==Some(&key) && let Ok(records)=result {
                            crate::agents::update_records(&executions,records);
                            screen.set_executions(&executions.borrow());
                            rail_attachments.reconcile(&executions.borrow(), &children);
                            crate::agents::refresh_rail(screen, &executions.borrow());
                        }
                    },
                    Event::Submitted(text,preserve,result)=>{
                        submission=false;
                        match result {
                            Ok(Outcome::Exit)=>break,
                            Ok(Outcome::Accepted)=>{if !preserve{screen.scroll.borrow_mut().scroll_to_end();}}
                            Ok(Outcome::Agents(id)) if !agents_open=>{
                                agents_open=true;
                                let (context,events,records)=(context.clone(),events.clone(),executions.clone());
                                let children=children.clone();
                                tokio::task::spawn_local(async move{
                                    if let Err(error)=crate::agents::open(&context,records,children,&id).await {context.screen.controller.set_notice(error.message);}
                                    let _=events.send(Event::AgentsClosed);
                                });
                            }
                            Ok(Outcome::Agents(_))=>(),
                            Ok(Outcome::Daemon(action,force))=>{
                                submission=true;
                                let context=context.clone();let events=events.clone();
                                tokio::task::spawn_local(async move{let result=lifecycle(&context,action,force).await;let _=events.send(Event::Lifecycle(result,action==DaemonAction::Stop));});
                            }
                            Ok(Outcome::Ignored)=>{
                                if !preserve && !text.starts_with('/') && screen.draft().is_empty(){screen.set_draft(&text);}
                            }
                            Err(error)=>{
                                if !preserve && !text.starts_with('/') && screen.draft().is_empty(){screen.set_draft(&text);}
                                controller.set_notice(error.message);
                            }
                        }
                    }
                    Event::Lifecycle(result,stop)=>{submission=false;match result{Ok(Some(identity))=>return Ok(Some(identity)),Ok(None) if stop=>break,Ok(None)=>(),Err(error)=>controller.set_notice(error.message)}},
                    Event::Colors(colors)=>{redraw=true;context.themes.borrow_mut().set_terminal_colors(*colors);let _=screen.apply_preferences(context.preferences.borrow().values());}
                    Event::Appearance(appearance)=>{redraw=true;context.appearance.set(appearance);context.themes.borrow_mut().set_appearance(appearance);let _=screen.apply_preferences(context.preferences.borrow().values());}
                }
            }
            Some(input)=inputs.recv()=>{
                let root=screen.focus_is_editor();
                match input {
                    Input::Exit if root=>break,
                    Input::Clear if root=>{
                        let now=Instant::now();if last_clear.is_some_and(|last|now.duration_since(last)<Duration::from_millis(500)){break;}last_clear=Some(now);screen.set_draft("");
                    }
                    Input::Interrupt if root && !screen.editor.borrow().is_rail_focused() && !screen.editor.borrow().editor().is_showing_autocomplete()=>{
                        let busy=controller.with_snapshot(|s|s.is_some_and(|s|!is_idle(s)));
                        if busy{let controller=controller.clone();tokio::task::spawn_local(async move{let _=controller.cancel().await;});}
                    }
                    Input::Expanded if root=>{
                        let keys=local.keys.read().unwrap_or_else(std::sync::PoisonError::into_inner);
                        let inspect=label_keys(keys.get_keys("app.tools.inspect"));
                        let state=if screen.tools_expanded(){"expanded"}else{"collapsed"};
                        controller.set_notice(format!("Tool output: {state}{}",if inspect.is_empty(){String::new()}else{format!(" · {inspect} full details")}));
                    }
                    Input::Dequeue if root && !submission=>{
                        let controller=controller.clone();let screen=screen.clone();
                        tokio::task::spawn_local(async move{
                            let Some(session)=controller.session_id() else{return;};
                            if let Ok(response)=controller.perform(Operation::QueueClear,json!({}),Some(session)).await{
                                let mut messages=rows(&response["result"]["removed"]).iter().map(|item|string(&item["prompt"]["text"])).filter(|item|!item.is_empty()).map(str::to_owned).collect::<Vec<_>>();
                                let draft=screen.draft();if !draft.is_empty(){messages.push(draft);}screen.set_draft(&messages.join("\n\n"));
                            }
                        });
                    }
                    Input::FollowUp if root && !submission=>{
                        let text=screen.draft();if !text.is_empty(){screen.set_draft("");submission=true;submit_task(context.clone(),events.clone(),format!("/follow-up {text}"),true);}
                    }
                    Input::Agent(id) if root && !submission=>{submission=true;submit_task(context.clone(),events.clone(),if id.is_empty(){"/agents".into()}else{format!("/agents {id}")},true);}
                    Input::Submit(text,preserve) if !submission && !text.trim().is_empty()=>{
                        submission=true;
                        if !preserve{screen.editor.borrow_mut().editor_mut().add_to_history(history_input(&text));}
                        submit_task(context.clone(),events.clone(),text,preserve);
                    }
                    Input::Submit(text,false) if !text.trim().is_empty()=>screen.set_draft(&text),
                    _=>(),
                }
            }
            Ok(())=updates.changed()=>{
                latest_prompts=pending_interactions(controller);
                crate::agents::refresh_rail(screen, &executions.borrow());
                redraw=true;
            }
            Ok(())=local_changes.changed()=>{latest_prompts=pending_interactions(controller);redraw=true;}
            ()=local.wake.notified()=>(),
            ()=poll_fn(|cx|{let _=screen.editor.borrow_mut().editor_mut().poll_autocomplete(cx);Poll::Pending})=>(),
        }
        let values = context.preferences.borrow();
        if redraw {
            controller.refresh();
            if !view_dirty.replace(true) {
                local.tui.borrow().request_render();
            }
            controller.with_snapshot(|snapshot| {
                let current = snapshot.map(|s| (string(&s["title"]), string(&s["cwd"])));
                let previous = title
                    .as_ref()
                    .map(|(name, cwd): &(String, String)| (name.as_str(), cwd.as_str()));
                if current != previous {
                    if let Some((name, cwd)) = current {
                        let folder = std::path::Path::new(cwd)
                            .file_name()
                            .and_then(|s| s.to_str())
                            .unwrap_or(cwd);
                        let text = if name.is_empty() {
                            format!("Felan · {folder}")
                        } else {
                            format!("Felan - {name} · {folder}")
                        };
                        let _ = local.tui.borrow_mut().terminal_mut().set_title(&text);
                    }
                    title = current.map(|(name, cwd)| (name.to_owned(), cwd.to_owned()));
                }
            });
        }
        if let Some(herdr) = &herdr {
            controller.with_snapshot(|s| {
                if let Some(s) = s {
                    herdr.update(s, controller.session_entry(), &latest_prompts, &[]);
                }
            });
        }
        let update_catalog = controller.with_attachment(|attachment| {
            if attachment
                .is_some_and(|a| a.state.status != felan_client::reducer::SessionStatus::Live)
            {
                return None;
            }
            let current = attachment.and_then(|attachment| {
                let snapshot = attachment.state.snapshot.as_ref()?;
                Some((
                    string(&snapshot["session"]),
                    string(&snapshot["executionsGeneration"]),
                ))
            });
            let previous = executions_key
                .as_ref()
                .map(|(session, generation)| (session.as_str(), generation.as_str()));
            (current != previous).then(|| {
                current.map(|(session, generation)| (session.to_owned(), generation.to_owned()))
            })
        });
        if let Some(catalog) = update_catalog {
            if catalog.as_ref().map(|(session, _)| session)
                != executions_key.as_ref().map(|(session, _)| session)
            {
                executions.borrow_mut().clear();
                screen.set_executions(&[]);
                rail_attachments.reconcile(&[], &children);
            }
            executions_key = catalog.clone();
            if let Some(key) = catalog {
                let (client, events) = (controller.client.clone(), events.clone());
                tokio::task::spawn_local(async move {
                    let result = felan_client::agent_host::ClientAgentHost::new(&client, &key.0)
                        .list()
                        .await;
                    let _ = events.send(Event::Executions(key, result));
                });
            }
        }
        let blocked =
            startup_running || context.setup.busy() || local.dialogs.borrow().secret_input_active();
        if let Some((item, signal)) = interactions.reconcile(&latest_prompts, blocked) {
            if let Some(element) = &open_element {
                element.signal.cancel();
            }
            let context = context.clone();
            let events = events.clone();
            let config = serde_json::from_value(values.values()["presentation"]["askUser"].clone())
                .unwrap_or_default();
            tokio::task::spawn_local(async move {
                let screen = &context.screen;
                let result = present_interaction(
                    &screen.controller,
                    &screen.dialogs,
                    &context.form_host,
                    &item,
                    &signal,
                    config,
                )
                .await;
                if let Err(err) = result
                    && !signal.is_cancelled()
                {
                    screen.controller.set_notice(err.message);
                }
                let _ = events.send(Event::Interaction(!signal.is_cancelled()));
            });
        }
        if let Some(active) = &open_element {
            if redraw {
                active.reconcile(controller, || local.tui.borrow_mut().request_render());
            }
        } else if !blocked && latest_prompts.is_empty() {
            let candidate = controller.with_snapshot(|snapshot| {
                let snapshot = snapshot?;
                let session = string(&snapshot["session"]);
                let items = rows(&snapshot["presentation"]);
                seen_elements.retain(|(owner, id), _| {
                    owner == session && items.iter().any(|item| item["id"] == *id)
                });
                let item = items.iter().find(|item| {
                    matches!(item["kind"].as_str(), Some("view" | "document"))
                        && !rows(&item["actions"]).is_empty()
                        && !felan_tui_view::client::powerline_presenter::is_powerline_presentation(
                            item,
                        )
                        && !seen_elements.iter().any(|((_, id), revision)| {
                            *id == item["id"] && *revision == item["revision"].as_u64()
                        })
                })?;
                Some((
                    session.to_owned(),
                    string(&item["id"]).to_owned(),
                    item.clone(),
                ))
            });
            if let Some((session, id, item)) = candidate {
                let active = Rc::new(crate::panels::ActiveElement::new(
                    session,
                    id,
                    item,
                    context.signal.child_token(),
                ));
                open_element = Some(active.clone());
                let context = context.clone();
                let events = events.clone();
                tokio::task::spawn_local(async move {
                    if let Err(error) = crate::panels::present_active(&context, &active).await
                        && !active.signal.is_cancelled()
                    {
                        context.screen.controller.set_notice(error.message);
                    }
                    let _ = events.send(Event::Element);
                });
            }
        }
    }
    Ok(None)
}

fn submit_task(
    context: Rc<CommandContext>,
    events: mpsc::UnboundedSender<Event>,
    text: String,
    preserve: bool,
) {
    tokio::task::spawn_local(async move {
        let result = context.submit(&text).await;
        let _ = events.send(Event::Submitted(text, preserve, result));
    });
}

async fn startup(context: &CommandContext, message: Option<&str>) -> Result<bool> {
    let controller = &context.screen.controller;
    controller.client.connect().await?;
    let host = controller
        .request(Operation::HostStatus, json!({}), None)
        .await?;
    let status = &host["result"];
    for need in rows(&status["setupNeeds"])
        .iter()
        .filter(|need| need["code"] == "remote")
    {
        controller.announce(string(&need["message"]), NoteLevel::Warning);
    }
    let blocked = status["state"] == "blocked";
    let needs_provider = rows(&status["setupNeeds"])
        .iter()
        .any(|need| need["code"] == "provider");
    if !blocked && let Err(error) = context.setup.run("dependencies", "", true).await {
        controller.set_notice(error.message);
    }
    if blocked || needs_provider {
        if let Some(message) = message
            && context.screen.draft().is_empty()
        {
            context.screen.set_draft(message);
        }
        let notice = if blocked {
            let info = status
                .get("blocked")
                .and_then(|v| serde_json::from_value(v.clone()).ok());
            format_host_blocked(
                info.as_ref(),
                DaemonRecovery {
                    tui: true,
                    ..Default::default()
                },
            )
        } else {
            "No model is available. Use /login, then /new. Your input is retained in the editor/history and was not sent.".into()
        };
        controller.set_notice(notice);
        return Ok(true);
    }
    if context.options.resume {
        if !context.sessions(false).await? {
            return Ok(false);
        }
        controller.apply_resume_options(&context.options).await?;
    } else {
        controller.open_session(&context.options).await?;
    }
    if let Some(message) = message {
        context.submit(message).await?;
    }
    Ok(true)
}

async fn lifecycle(
    context: &CommandContext,
    action: DaemonAction,
    force: bool,
) -> Result<Option<DaemonIdentity>> {
    let controller = &context.screen.controller;
    let client = &controller.client;
    let identity = client.identity().ok_or_else(|| {
        Error::new(
            "target_mismatch",
            "Connect to a verified daemon before using lifecycle controls.",
        )
    })?;
    let mode = if force {
        HostMode::Force
    } else {
        HostMode::Drain
    };
    let stop = action == DaemonAction::Stop;
    let command = if stop {
        ControlOperation::Stop(mode)
    } else {
        ControlOperation::Restart(mode)
    };
    let response = client.control(command).await?;
    if response.outcome != ControlResponseOutcome::Accepted {
        return Err(Error::new(
            "unavailable",
            "Daemon control was not accepted. Inspect status before retrying.",
        ));
    }
    if !stop {
        controller.set_notice("Daemon restarting…");
    }
    wait_for_daemon_stop(
        client,
        DaemonRecovery {
            tui: true,
            stop,
            daemon_runtime: None,
        },
    )
    .await?;
    if action == DaemonAction::Relaunch {
        controller.set_notice("Restarting Felan Code…");
        return Ok(Some(identity));
    }
    if !stop {
        client.connect_replacing(Some(identity)).await?;
        controller.reconnect().await?;
        controller.set_notice("Daemon restarted");
    }
    Ok(None)
}

async fn wait_for(deadline: Option<Instant>) {
    if let Some(deadline) = deadline {
        sleep_until(deadline).await;
    } else {
        pending::<()>().await;
    }
}

struct ThemedTerminal {
    terminal: ProcessTerminal,
    theme: ThemeSource,
}
impl Terminal for ThemedTerminal {
    fn start(&mut self) -> io::Result<()> {
        self.terminal.start()
    }
    fn stop(&mut self) -> io::Result<()> {
        let stop = self.terminal.stop();
        stop.and(self.terminal.write("\x1b[0m"))
    }
    fn write(&mut self, data: &str) -> io::Result<()> {
        self.terminal.write(&(self.theme)().terminal_write(data))
    }
    fn columns(&self) -> usize {
        self.terminal.columns()
    }
    fn rows(&self) -> usize {
        self.terminal.rows()
    }
    fn resize(&mut self) -> io::Result<()> {
        self.terminal.resize()
    }
    fn feed_input(&mut self, bytes: &[u8]) -> io::Result<Vec<String>> {
        self.terminal.feed_input(bytes)
    }
    fn end_input(&mut self) -> io::Result<Vec<String>> {
        self.terminal.end_input()
    }
    fn next_deadline(&self) -> Option<StdInstant> {
        self.terminal.next_deadline()
    }
    fn service_timeout(&mut self, now: StdInstant) -> io::Result<Vec<String>> {
        self.terminal.service_timeout(now)
    }
    fn set_title(&mut self, title: &str) -> io::Result<()> {
        self.terminal.set_title(title)
    }
    fn set_program_status(&mut self, status: ProgramStatus) -> io::Result<()> {
        self.terminal.set_program_status(status)
    }
    fn set_progress(&mut self, active: bool) -> io::Result<()> {
        self.terminal.set_progress(active)
    }
}
