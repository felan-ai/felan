use std::{
    cell::{Cell, RefCell},
    collections::BTreeMap,
    future::{Future, pending, poll_fn},
    io,
    path::PathBuf,
    pin::Pin,
    rc::Rc,
    sync::{Arc, RwLock},
    task::Poll,
    time::{Duration, Instant as StdInstant},
};

use felan_client::{
    ConnectionStatus, ControlOperation, DaemonRecovery, Error, SessionClient,
    daemon_matches_installed_build, diagnostics::ClientDiagnosticsLog, format_host_blocked,
    host_blocked_rejection, wait_for_daemon_stop, watch_daemon_build_mismatch,
};
use felan_protocol::{ControlResponseOutcome, DaemonIdentity, HostMode, Operation};
use felan_tui_core::{terminal_colors::TerminalColors, terminal_image::get_terminal_color_mode};
use felan_tui_dialogs::{
    dialogs::{DialogId, DialogOptions, DialogTimer, ThemeSource},
    keybindings::{create_client_keybindings, parse_client_keybindings},
};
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
    sync::{broadcast::error::RecvError, mpsc},
    task::LocalSet,
    time::{Instant, sleep_until},
};
use tokio_util::sync::CancellationToken;

mod terminal_updates;
use terminal_updates::{TitleSync, watch_colors};

const BUILD_RECOVERY: &str = "Run /restart to apply the new build.";
const RELAUNCH_WAIT: &str = "The daemon now runs the installed build. Felan Code restarts to load it once the editor is empty and no dialog is open.";

pub type InstalledBuildProbe =
    Rc<dyn Fn() -> Pin<Box<dyn Future<Output = Option<felan_client::InstalledClientBuild>>>>>;

pub enum TerminalRelaunch {
    ClientOnly,
    ReplaceDaemon(DaemonIdentity),
}

use crate::{
    commands::{CommandContext, DaemonAction, Outcome},
    controller::{Result, SessionEntry, TuiSessionController, TuiSessionOptions, rows, string},
    interactions::{
        TerminalFormHost, TerminalInteractions, handle_form_request,
        pending as pending_interactions, present_interaction,
    },
    preferences::{ClientPreferences, theme_files},
    screen::{DaemonTuiScreen, Input, label_keys},
    setup::TerminalSetup,
};

pub struct VoiceOptions {
    pub target: felan_voice_runtime::endpoint::ControlTarget,
    pub launcher: Arc<dyn felan_voice_runtime::control::Launcher>,
}

#[derive(Default)]
pub struct TerminalOptions {
    pub voice: Option<VoiceOptions>,
    pub session: TuiSessionOptions,
    pub initial_message: Option<String>,
    pub initial_draft: String,
    pub version: String,
    pub trial: bool,
    pub config_root: Option<PathBuf>,
    pub presentation: Value,
    pub verbose: bool,
    pub installed_build: Option<InstalledBuildProbe>,
}

#[derive(Default)]
pub struct TerminalExit {
    pub session: Option<String>,
    pub draft: String,
    pub cwd: String,
    pub relaunch: Option<TerminalRelaunch>,
}

pub async fn run_daemon_terminal(
    client: SessionClient,
    options: TerminalOptions,
) -> std::result::Result<TerminalExit, String> {
    let root = options.config_root.clone().unwrap_or_else(|| {
        if options.trial {
            client.target().agent_dir().to_owned()
        } else {
            client.target().directory().join("client")
        }
    });
    let log = ClientDiagnosticsLog::new(root.join("storage/agent/logs"), None);
    let mut diagnostics = client.subscribe_diagnostics();
    let finished = CancellationToken::new();
    let (result, ()) = tokio::join!(
        async {
            let result = LocalSet::new().run_until(run(client, options)).await;
            finished.cancel();
            result
        },
        async {
            loop {
                let event = tokio::select! {
                    biased;
                    () = finished.cancelled() => {
                        while !diagnostics.is_empty() {
                            if let Ok(event) = diagnostics.try_recv() {
                                log.write(event).await;
                            }
                        }
                        break;
                    }
                    event = diagnostics.recv() => event,
                };
                match event {
                    Ok(event) => log.write(event).await,
                    Err(RecvError::Lagged(_)) => continue,
                    Err(RecvError::Closed) => break,
                }
            }
            log.flush().await;
        }
    );
    result
}

async fn run(
    client: SessionClient,
    options: TerminalOptions,
) -> std::result::Result<TerminalExit, String> {
    let preferences = ClientPreferences::load(options.config_root.clone())
        .await?
        .with_presentation_overrides(options.presentation)?;
    let capabilities = crate::terminal_capabilities::terminal_capabilities().await;
    let mode = get_terminal_color_mode(capabilities);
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
    let mut warnings = themes.warnings().to_vec();
    if let Err(message) = themes.validate(themes.value()) {
        warnings.push(format!(
            "{message} The saved name is retained; displaying felan-dark until corrected."
        ));
    }
    warnings.extend_from_slice(&preferences.warnings);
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
        AltScreenOptions {
            capabilities: Some(capabilities),
            ..Default::default()
        },
    )));
    let input = UnixInput::open().map_err(|error| error.to_string())?;
    let controller = TuiSessionController::new(client);
    let (screen, inputs) = DaemonTuiScreen::new(
        controller.clone(),
        tui.clone(),
        theme,
        keys,
        options.version.into(),
        options.session.cwd.clone(),
        options.trial,
    );
    let screen = Rc::new(screen);
    let voice = options.voice.map(|options| {
        crate::voice::TerminalVoice::new(
            controller.clone(),
            options.target,
            options.launcher,
            Rc::new({
                let host = tui.borrow().host();
                move || host.request_render()
            }),
        )
    });
    let (form_sender, forms) = mpsc::unbounded_channel();
    let signal = CancellationToken::new();
    let context = Rc::new(CommandContext {
        setup: TerminalSetup::new(controller.clone(), &screen),
        startup_login_draft: RefCell::default(),
        screen: screen.clone(),
        options: options.session,
        signal: signal.clone(),
        form_host: TerminalFormHost(form_sender),
        preferences,
        themes,
        appearance,
        config_root: options.config_root,
        panel_state: Default::default(),
        voice,
    });
    if !options.initial_draft.is_empty() {
        screen.set_draft(&options.initial_draft);
    }
    if !warnings.is_empty() {
        controller.set_notice(warnings.join("\n"));
    }
    screen.apply_preferences(context.preferences.borrow().values())?;
    screen.update(context.preferences.borrow().values());
    let view_dirty = Cell::new(false);
    match drive_unix_with_prepare(
        tui,
        input,
        || {
            if let Some(voice) = &context.voice {
                screen.set_voice_status(voice.status_text());
            }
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
                options.installed_build,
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
    relaunch: std::result::Result<Option<TerminalRelaunch>, String>,
) -> std::result::Result<TerminalExit, String> {
    let screen = &context.screen;
    let controller = &screen.controller;
    context.signal.cancel();
    context.setup.dispose();
    if let Some(voice) = &context.voice {
        voice.close().await;
    }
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
    Startup(Result<StartupOutcome>),
    Interaction(bool),
    Element,
    Submitted(String, Submission, Result<Outcome>),
    QueueRestored(Result<Arc<Value>>),
    Lifecycle(Result<Option<DaemonIdentity>>, bool),
    BuildMismatch(String, bool),
    Colors(Box<TerminalColors>),
    Appearance(Appearance),
    AgentsClosed,
    Executions((String, String), Result<Vec<felan_protocol::Execution>>),
    HerdrExecutions(String, Result<Vec<Value>>),
}

#[derive(Clone, Copy)]
enum Submission {
    Input,
    Shortcut,
    FollowUp,
}

#[derive(Default, PartialEq, Eq)]
enum QueueRestore {
    #[default]
    Idle,
    Requested,
    Pending,
}

async fn event_loop(
    context: Rc<CommandContext>,
    mut inputs: mpsc::UnboundedReceiver<Input>,
    mut forms: mpsc::UnboundedReceiver<crate::interactions::FormRequest>,
    initial_message: Option<String>,
    verbose: bool,
    installed_build: Option<InstalledBuildProbe>,
    view_dirty: &Cell<bool>,
) -> std::result::Result<Option<TerminalRelaunch>, String> {
    let mut int = signal(SignalKind::interrupt()).map_err(|err| err.to_string())?;
    let mut term = signal(SignalKind::terminate()).map_err(|err| err.to_string())?;
    let mut hup = signal(SignalKind::hangup()).map_err(|err| err.to_string())?;
    let (events, mut incoming) = mpsc::unbounded_channel();
    let screen = &context.screen;
    let local = &screen.dialogs;
    let controller = &screen.controller;
    let mut title = TitleSync::default();
    sync_title(&context, &mut title);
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
        watch_colors(&mut tui, Duration::from_secs(1), move |colors| {
            let _ = events.send(Event::Colors(Box::new(colors)));
        });
    }
    let mut updates = controller.client.subscribe();
    let mut local_changes = controller.subscribe();
    let mut interactions = TerminalInteractions::default();
    let mut timers = BTreeMap::new();
    let mut autocomplete_timer = None;
    let mut last_clear = None::<Instant>;
    let mut submission = false;
    let mut queued_submit = None::<String>;
    let mut restore = QueueRestore::Idle;
    let mut interrupts = 0;
    let mut startup_running = true;
    let mut relaunch_deadline = None;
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
    let mut herdr_reports = crate::herdr::ExecutionReports::default();
    tokio::task::spawn_local({
        let context = context.clone();
        let events = events.clone();
        async move {
            let controller = &context.screen.controller;
            tokio::select! {
                () = context.signal.cancelled() => (),
                () = watch_daemon_build_mismatch(&controller.client, BUILD_RECOVERY, |message| {
                    let mismatch = controller.client.build_mismatch();
                    let probe = installed_build.clone();
                    let events = events.clone();
                    let stopped = context.signal.clone();
                    let message = message.to_owned();
                    tokio::task::spawn_local(async move {
                        let stale = async {
                            if let (Some(probe), Some(mismatch)) = (probe, mismatch) {
                                probe().await.is_some_and(|build| daemon_matches_installed_build(&mismatch, &build))
                            } else { false }
                        };
                        tokio::select! {
                            () = stopped.cancelled() => (),
                            stale = stale => { let _ = events.send(Event::BuildMismatch(message, stale)); }
                        }
                    });
                }) => (),
            }
        }
    });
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
            ()=wait_for(relaunch_deadline)=>{
                if relaunch_idle(screen, context.setup.busy(), interactions.busy()) {
                    controller.set_notice("Restarting Felan Code to load the new build…");
                    return Ok(Some(TerminalRelaunch::ClientOnly));
                }
                relaunch_deadline=Some(Instant::now()+Duration::from_secs(1));
            }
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
                    Event::BuildMismatch(message,stale)=>{
                        if relaunch_deadline.is_none() {
                            if !stale { controller.announce(message,NoteLevel::Warning); }
                            else if relaunch_idle(screen,context.setup.busy(),interactions.busy()) {
                                controller.set_notice("Restarting Felan Code to load the new build…");
                                return Ok(Some(TerminalRelaunch::ClientOnly));
                            } else {
                                controller.announce(RELAUNCH_WAIT,NoteLevel::Warning);
                                relaunch_deadline=Some(Instant::now()+Duration::from_secs(1));
                            }
                        }
                    }
                    Event::Startup(result)=>{
                        redraw=true;
                        startup_running=false;
                        screen.set_startup_complete();
                        match result {
                            Ok(StartupOutcome::Exit)=>break,
                            Ok(StartupOutcome::Deferred)=>(),
                            Ok(StartupOutcome::Ready)=>{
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
                    Event::HerdrExecutions(session,result)=>herdr_reports.complete(session,result),
                    Event::Submitted(text,kind,result)=>{
                        submission=false;
                        match result {
                            Ok(Outcome::Exit)=>break,
                            Ok(Outcome::Accepted)=>{if matches!(kind,Submission::Input){screen.scroll.borrow_mut().scroll_to_end();}}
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
                            result @ (Ok(Outcome::Ignored) | Err(_))=>{
                                let restore_draft=matches!(kind,Submission::FollowUp)
                                    || (matches!(kind,Submission::Input) && !text.trim_start().starts_with('/'));
                                if restore_draft && screen.draft().is_empty(){screen.set_draft(&text);}
                                if let Err(error)=result && !matches!(kind,Submission::FollowUp){controller.set_notice(error.message);}
                            }
                        }
                    }
                    Event::QueueRestored(result)=>{
                        restore=QueueRestore::Idle;
                        match result {
                            Ok(response)=>restore_editor(screen,&response["result"]),
                            Err(error)=>controller.set_notice(error.message),
                        }
                    }
                    Event::Lifecycle(result,stop)=>{submission=false;match result{Ok(Some(identity))=>return Ok(Some(TerminalRelaunch::ReplaceDaemon(identity))),Ok(None) if stop=>break,Ok(None)=>(),Err(error)=>controller.set_notice(error.message)}},
                    Event::Colors(colors)=>{redraw=true;context.themes.borrow_mut().set_terminal_colors(*colors);let _=screen.apply_preferences(context.preferences.borrow().values());}
                    Event::Appearance(appearance)=>{redraw=true;context.appearance.set(appearance);context.themes.borrow_mut().set_appearance(appearance);let _=screen.apply_preferences(context.preferences.borrow().values());}
                }
            }
            Some(input)=inputs.recv()=>{
                let root=screen.focus_is_editor();
                match input {
                    Input::Exit if root=>break,
                    Input::Clear if root=>{
                        queued_submit=None;
                        let now=Instant::now();if last_clear.is_some_and(|last|now.duration_since(last)<Duration::from_millis(500)){break;}last_clear=Some(now);screen.set_draft("");
                    }
                    Input::Interrupt if root=>{
                        interrupts+=1;
                        if restore==QueueRestore::Idle && (submission || has_queue(controller)) && controller.supports(Operation::QueueClear){
                            restore=QueueRestore::Requested;
                        }
                    }
                    Input::Expanded if root=>{
                        let keys=local.keys.read().unwrap_or_else(std::sync::PoisonError::into_inner);
                        let inspect=label_keys(keys.get_keys("app.tools.inspect"));
                        let state=if screen.tools_expanded(){"expanded"}else{"collapsed"};
                        controller.set_notice(format!("Tool output: {state}{}",if inspect.is_empty(){String::new()}else{format!(" · {inspect} full details")}));
                    }
                    Input::Dequeue if root && restore==QueueRestore::Idle=>{
                        restore=QueueRestore::Requested;
                    }
                    Input::FollowUp if root && !submission && restore==QueueRestore::Idle=>{
                        let text=screen.draft();
                        if !text.is_empty(){
                            screen.remember_input(&text);screen.set_draft("");submission=true;
                            submit_task(context.clone(),events.clone(),text,Submission::FollowUp);
                        }
                    }
                    Input::Agent(id) if root && !submission && restore==QueueRestore::Idle=>{
                        submission=true;submit_task(context.clone(),events.clone(),if id.is_empty(){"/agents".into()}else{format!("/agents {id}")},Submission::Shortcut);
                    }
                    Input::Submit(text,true) if !submission && restore==QueueRestore::Idle=>{
                        submission=true;submit_task(context.clone(),events.clone(),text,Submission::Shortcut);
                    }
                    Input::Submit(text,false) if restore!=QueueRestore::Idle=>screen.set_draft(&text),
                    Input::Submit(text,false) if !text.is_empty()=>{
                        screen.remember_input(&text);
                        if submission{queued_submit=Some(text);}
                        else{submission=true;submit_task(context.clone(),events.clone(),text,Submission::Input);}
                    }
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
        if !submission {
            if let Some(text) = queued_submit.take() {
                let draft = screen.draft();
                if restore != QueueRestore::Idle {
                    screen.set_draft(&join_drafts([text.as_str(), &draft]));
                } else if draft.is_empty() {
                    screen.remember_input(&text);
                    submission = true;
                    submit_task(context.clone(), events.clone(), text, Submission::Input);
                }
            }
            if restore == QueueRestore::Requested {
                if has_queue(controller) {
                    restore = QueueRestore::Pending;
                    let (controller, events) = (controller.clone(), events.clone());
                    tokio::task::spawn_local(async move {
                        let result = if let Some(session) = controller.session_id() {
                            controller
                                .request(Operation::QueueClear, json!({}), Some(session))
                                .await
                        } else {
                            Err(Error::new("not_found", "No session is attached."))
                        };
                        let _ = events.send(Event::QueueRestored(result));
                    });
                } else {
                    restore = QueueRestore::Idle;
                    controller.set_notice("No queued messages to restore");
                }
            }
        }
        if restore == QueueRestore::Idle {
            for _ in 0..std::mem::take(&mut interrupts) {
                let controller = controller.clone();
                tokio::task::spawn_local(async move {
                    if let Err(error) = controller.cancel().await
                        && controller.session_id().is_none()
                    {
                        controller.set_notice(error.message);
                    }
                });
            }
        }
        screen.set_submit_disabled(controller.busy() || restore != QueueRestore::Idle);
        let values = context.preferences.borrow();
        if redraw {
            controller.refresh();
            if !view_dirty.replace(true) {
                local.tui.borrow().request_render();
            }
            sync_title(&context, &mut title);
        }
        if let Some(herdr) = &herdr
            && let Some(session) = herdr_reports.update(controller, herdr, &latest_prompts)
        {
            let (controller, events) = (controller.clone(), events.clone());
            tokio::task::spawn_local(async move {
                let result = crate::herdr::list_executions(&controller, &session).await;
                let _ = events.send(Event::HerdrExecutions(session, result));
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

fn relaunch_idle(screen: &DaemonTuiScreen, setup_busy: bool, interaction_busy: bool) -> bool {
    client_relaunch_idle(
        &screen.draft(),
        screen.dialogs.dialogs.borrow().open(),
        setup_busy,
        interaction_busy,
    )
}

fn client_relaunch_idle(
    draft: &str,
    dialogs_open: bool,
    setup_busy: bool,
    interaction_busy: bool,
) -> bool {
    draft.is_empty() && !dialogs_open && !setup_busy && !interaction_busy
}

fn submit_task(
    context: Rc<CommandContext>,
    events: mpsc::UnboundedSender<Event>,
    text: String,
    kind: Submission,
) {
    tokio::task::spawn_local(async move {
        let result = if matches!(kind, Submission::FollowUp) {
            context
                .screen
                .controller
                .submit(&text, Some(Operation::FollowUp))
                .await
                .map(|accepted| {
                    if accepted {
                        Outcome::Accepted
                    } else {
                        Outcome::Ignored
                    }
                })
        } else {
            context.submit(&text).await
        };
        let _ = events.send(Event::Submitted(text, kind, result));
    });
}

fn sync_title(context: &CommandContext, title: &mut TitleSync) {
    context.screen.controller.with_snapshot(|snapshot| {
        let (name, cwd) = snapshot.map_or(("", context.options.cwd.as_str()), |s| {
            (
                string(&s["title"]),
                s["cwd"].as_str().unwrap_or(&context.options.cwd),
            )
        });
        title.update(name, cwd, |text| {
            let _ = context
                .screen
                .dialogs
                .tui
                .borrow_mut()
                .terminal_mut()
                .set_title(text);
        });
    });
}

fn has_queue(controller: &TuiSessionController) -> bool {
    controller.with_snapshot(|snapshot| snapshot.is_some_and(|s| !rows(&s["queue"]).is_empty()))
}

fn join_drafts<'a>(drafts: impl IntoIterator<Item = &'a str>) -> String {
    drafts
        .into_iter()
        .filter(|text| !text.trim().is_empty())
        .collect::<Vec<_>>()
        .join("\n\n")
}

fn restore_editor(screen: &DaemonTuiScreen, result: &Value) {
    let steering = rows(&result["steering"]);
    let follow_up = rows(&result["followUp"]);
    let count = steering.len() + follow_up.len();
    if count == 0 {
        screen
            .controller
            .set_notice("No queued messages to restore");
        return;
    }
    let draft = screen.draft();
    let input = steering.iter().chain(follow_up).filter_map(Value::as_str);
    screen.set_draft(&join_drafts(input.chain([draft.as_str()])));
    let suffix = if count == 1 { "" } else { "s" };
    screen
        .controller
        .set_notice(format!("Restored {count} queued message{suffix} to editor"));
}

enum StartupOutcome {
    Exit,
    Deferred,
    Ready,
}

async fn startup(context: &CommandContext, message: Option<&str>) -> Result<StartupOutcome> {
    let controller = &context.screen.controller;
    let client = &controller.client;
    if let Err(error) = client.connect().await {
        if client.status() != ConnectionStatus::Incompatible {
            return Err(error);
        }
        if !context
            .screen
            .dialogs
            .confirm(
                "Restart daemon",
                &incompatible_restart_message(client.incompatible_active_work()),
                DialogOptions::default(),
                &context.signal,
            )
            .await?
        {
            return Ok(StartupOutcome::Exit);
        }
        let identity = stop_daemon(controller, DaemonAction::Restart, true, false).await?;
        client.connect_replacing(Some(identity)).await?;
    }
    let host = if controller.supports(Operation::HostStatus) {
        Some(
            controller
                .request(Operation::HostStatus, json!({}), None)
                .await?,
        )
    } else {
        None
    };
    let status = host.as_ref().map_or(&Value::Null, |reply| &reply["result"]);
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
    if blocked || needs_provider {
        let draft = context.screen.draft();
        if !draft.is_empty() {
            context.screen.remember_input(&draft);
        }
        if let Some(message) = message.filter(|message| !message.is_empty() && *message != draft) {
            context.screen.remember_input(message);
            if draft.is_empty() {
                context.screen.set_draft(message);
            }
        }
        if blocked {
            let info = status
                .get("blocked")
                .and_then(|v| serde_json::from_value(v.clone()).ok());
            controller.set_notice(format_host_blocked(
                info.as_ref(),
                DaemonRecovery {
                    tui: true,
                    ..Default::default()
                },
            ));
        } else if !controller.has_session() {
            context
                .startup_login_draft
                .replace(Some(if draft.is_empty() {
                    message.unwrap_or_default().into()
                } else {
                    draft
                }));
            context.setup_action("login", "").await;
        }
        return Ok(StartupOutcome::Deferred);
    }
    if context.options.resume {
        if !context.sessions(false).await? {
            return Ok(StartupOutcome::Exit);
        }
        controller.apply_resume_options(&context.options).await?;
    } else {
        controller.open_session(&context.options).await?;
    }
    if let Some(message) = message {
        context.submit(message).await?;
    }
    Ok(StartupOutcome::Ready)
}

async fn lifecycle(
    context: &CommandContext,
    action: DaemonAction,
    force: bool,
) -> Result<Option<DaemonIdentity>> {
    let controller = &context.screen.controller;
    let client = &controller.client;
    let identity = stop_daemon(controller, action, force, true).await?;
    if action == DaemonAction::Relaunch {
        controller.set_notice("Restarting Felan Code…");
        return Ok(Some(identity));
    }
    if action != DaemonAction::Stop {
        client.connect_replacing(Some(identity)).await?;
        controller.reconnect().await?;
        controller.set_notice("Daemon restarted");
    }
    Ok(None)
}

fn incompatible_restart_message(work: Option<u64>) -> String {
    let interrupted = work.map_or_else(
        || "Active work may be interrupted.".into(),
        |count| {
            format!(
                "{count} active task{} will be interrupted.",
                if count == 1 { "" } else { "s" }
            )
        },
    );
    format!(
        "The running daemon has an incompatible protocol or provider configuration. Restart it now? {interrupted}"
    )
}

async fn stop_daemon(
    controller: &TuiSessionController,
    action: DaemonAction,
    force: bool,
    announce: bool,
) -> Result<DaemonIdentity> {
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
    let recovery = DaemonRecovery {
        tui: true,
        stop,
        daemon_runtime: None,
    };
    let response = if stop {
        client.control(ControlOperation::Stop(mode)).await?
    } else {
        client
            .request_daemon_restart(force, None, || {
                controller.set_notice("Waiting for running steps to finish before restarting…");
            })
            .await?
    };
    if response.outcome != ControlResponseOutcome::Accepted {
        if !stop {
            if let Some(error) = response
                .error
                .as_ref()
                .filter(|error| error.code == "host_blocked")
            {
                return Err(Error::new(
                    "host_blocked",
                    host_blocked_rejection(&error.message, response.blocked.as_ref(), recovery),
                ));
            }
            if let Some(message) = recovery.hold_refusal(&response) {
                return Err(Error::new("unavailable", message));
            }
        }
        return Err(Error::new(
            "unavailable",
            "Daemon control was not accepted. Inspect status before retrying.",
        ));
    }
    if !stop && announce {
        controller.set_notice("Daemon restarting…");
    }
    wait_for_daemon_stop(client, recovery).await?;
    Ok(identity)
}

async fn wait_for(deadline: Option<Instant>) {
    if let Some(deadline) = deadline {
        sleep_until(deadline).await;
    } else {
        pending::<()>().await;
    }
}

pub(crate) struct ThemedTerminal {
    pub(crate) terminal: ProcessTerminal,
    pub(crate) theme: ThemeSource,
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

#[cfg(test)]
mod tests {
    use felan_client::{DaemonBuildMismatch, format_daemon_build_mismatch};

    use super::{BUILD_RECOVERY, client_relaunch_idle, incompatible_restart_message};

    #[test]
    fn client_relaunch_waits_for_drafts_dialogs_setup_and_interactions() {
        for draft in ["", "draft", " ", "[paste #1]"] {
            for dialogs in [false, true] {
                for setup in [false, true] {
                    for interaction in [false, true] {
                        assert_eq!(
                            client_relaunch_idle(draft, dialogs, setup, interaction),
                            draft.is_empty() && !dialogs && !setup && !interaction
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn build_mismatch_suggests_restart() {
        let mismatch = DaemonBuildMismatch {
            daemon_version: "1.0.0".into(),
            expected_daemon_version: Some("2.0.0".into()),
            composition: None,
            expected_composition: None,
            active_work: Some(1),
        };
        assert_eq!(
            format_daemon_build_mismatch(&mismatch, BUILD_RECOVERY),
            "Daemon 1.0.0 is running; this installation expects 2.0.0. Run /restart to apply the new build.",
            "apps/felan/src/client/build-mismatch.ts:3-7 and apps/felan/src/tui/run.ts:105-106"
        );
    }

    #[test]
    fn incompatible_connection_warns_about_active_work_in_restart_dialog() {
        let prefix = "The running daemon has an incompatible protocol or provider configuration. Restart it now?";
        for (work, suffix) in [
            (None, "Active work may be interrupted."),
            (Some(1), "1 active task will be interrupted."),
            (Some(2), "2 active tasks will be interrupted."),
        ] {
            assert_eq!(
                incompatible_restart_message(work),
                format!("{prefix} {suffix}"),
                "apps/felan/src/tui/run.ts:204-210"
            );
        }
    }
}
