use std::{cell::RefCell, rc::Rc};

use felan_client::{AttachOptions, Error, SessionClient, agent_host::ClientAgentHost};
use felan_protocol::Execution;
use felan_tui_agents::{
    AgentControl, AgentNavigator, AgentNavigatorOptions, NavigatorEvent, navigator_overlay_options,
};
use felan_tui_core::{component_handle, erase_component};
use felan_tui_dialogs::dialogs::{CustomOptions, DialogFinish};
use felan_tui_forms::ask_user_tool_presentation;
use felan_tui_panels::processes::completion_presentation;
use felan_tui_view::{
    renderers::tools::terminal_tool_presentation,
    subagents::{transcript_components::TranscriptStyle, types::MermaidMode},
    theme::client_markdown_theme,
    transcript::TranscriptProjector,
};
use serde_json::Value;
use tokio::sync::mpsc;

use crate::{
    commands::CommandContext,
    controller::{Result, now_ms, rows, string},
    screen::transcript_settings,
};

pub(crate) type ExecutionRecords = Rc<RefCell<Vec<Rc<Execution>>>>;

pub(crate) fn update_records(records: &ExecutionRecords, updated: Vec<Execution>) {
    let mut records = records.borrow_mut();
    let next = updated
        .into_iter()
        .map(|record| {
            records
                .iter()
                .find(|old| old.as_ref() == &record)
                .cloned()
                .unwrap_or_else(|| Rc::new(record))
        })
        .collect();
    *records = next;
}

pub(crate) async fn open(
    context: &CommandContext,
    records: ExecutionRecords,
    requested: &str,
) -> Result<()> {
    let controller = &context.screen.controller;
    let Some(parent) = controller.session_id() else {
        return Err(Error::new("not_found", "No session is attached."));
    };
    let client = controller.client.clone();
    let host = ClientAgentHost::new(&client, &parent);
    if records.borrow().is_empty() {
        update_records(&records, host.list().await?);
    }
    let local = &context.screen.dialogs;
    let (send, mut events) = mpsc::unbounded_channel();
    let dialog_finish = RefCell::new(None::<DialogFinish<()>>);
    let navigator = RefCell::new(None);
    let signal = context.signal.child_token();
    let mut closed = Box::pin(local.run(&signal, |dialogs, tui, done| {
        let options = CustomOptions {
            overlay: true,
            overlay_options: Some(Box::new(navigator_overlay_options)),
            ..Default::default()
        };
        let style = TranscriptStyle {
            theme: local.theme.clone(),
            markdown: Rc::new(client_markdown_theme({
                let theme = local.theme.clone();
                move || theme()
            })),
            padding: 1,
            mermaid: MermaidMode::Streaming,
            transform_mermaid: None,
        };
        let view = AgentNavigatorOptions {
            host: tui.host(),
            clock: Rc::new(|| now_ms() as i64),
            style,
            keybindings: local.keys.clone(),
            darwin: cfg!(target_os = "macos"),
            tool_presentation: Rc::new(|name| {
                ask_user_tool_presentation(name).or_else(|| terminal_tool_presentation(name))
            }),
            setup_transcript: Some(Rc::new(|transcript| {
                transcript.set_message_presentation(Some(completion_presentation()))
            })),
            on_event: Rc::new(move |event| {
                let _ = send.send(event);
            }),
        };
        dialogs.custom(tui, false, None, options, done, |finish| {
            dialog_finish.replace(Some(finish));
            let component = component_handle(AgentNavigator::new(
                view,
                &records.borrow(),
                (!requested.is_empty()).then_some(requested),
            ));
            navigator.replace(Some(component.clone()));
            erase_component(&component)
        })
    }));
    let mut updates = client.subscribe();
    let mut selected = None::<(String, Child)>;
    loop {
        tokio::select! {
            result=&mut closed=>{result?;break;}
            Some(event)=events.recv()=>{
                let Some(view)=navigator.borrow().clone() else {continue;};
                match event {
                    NavigatorEvent::Close=>{if let Some(finish)=dialog_finish.borrow().as_ref(){finish(Some(()));local.wake.notify_one();}},
                    NavigatorEvent::Select(id)=>{
                        if let Some((_,child))=selected.take(){child.detach(&client).await;}
                        if let Some(id)=id {
                            let session=records.borrow().iter().find(|row|row.id==id).and_then(|row|row.session.as_ref().map(|session|session.id.clone()));
                            if let Some(session)=session {
                                view.borrow_mut().set_transcript(&id,None,Some("Loading transcript…"));
                                match Child::load(&client,&host,session).await {
                                    Ok(child)=>selected=Some((id,child)),
                                    Err(error)=>view.borrow_mut().set_transcript(&id,None,Some(&error.message)),
                                }
                            }
                        }
                    }
                    NavigatorEvent::Control{token,execution_id,action}=>{
                        let result=match action{AgentControl::Cancel{reason}=>host.cancel(&execution_id,Some(reason)).await,AgentControl::Steer{message}=>host.steer(&execution_id,&message).await};
                        match result {
                            Ok(record)=>{
                                let mut records=records.borrow_mut();
                                if let Some(row)=records.iter_mut().find(|row|row.id==record.id){*row=Rc::new(record);}
                                view.borrow_mut().set_records(&records);
                                context.screen.set_executions(&records);
                                view.borrow_mut().complete_control(token,Ok(()));
                            }
                            Err(error)=>view.borrow_mut().complete_control(token,Err(&error.message)),
                        }
                    }
                }
            }
            Ok(())=updates.changed()=>{
                if controller.session_id().as_deref()!=Some(&parent){signal.cancel();}
                if let Some(view)=navigator.borrow().clone(){view.borrow_mut().set_records(&records.borrow());}
            }
        }
        if let (Some((id, child)), Some(view)) = (&mut selected, navigator.borrow().as_ref()) {
            client.with_attachment(&child.session, |attachment| {
                let Some(snapshot) = attachment.and_then(|a| a.state.snapshot.as_ref()) else {
                    return;
                };
                let revision = snapshot["revision"].as_u64().unwrap_or(0);
                let offsets = rows(&snapshot["activeStreams"])
                    .iter()
                    .map(|stream| stream["offset"].as_u64().unwrap_or(0))
                    .sum();
                if child.projected == Some((revision, offsets)) {
                    return;
                }
                let live = rows(&snapshot["history"]["entries"]);
                if let Some(last) = child
                    .history
                    .last()
                    .map(|value| &value["id"])
                    .and_then(|id| live.iter().position(|row| row["id"] == *id))
                {
                    child.history.extend_from_slice(&live[last + 1..]);
                }
                let history = if child.history.is_empty()
                    || child.history.last().map(|entry| &entry["id"])
                        != live.last().map(|entry| &entry["id"])
                {
                    live
                } else {
                    &child.history
                };
                let projection = child.projector.project(
                    snapshot,
                    history,
                    transcript_settings(context.preferences.borrow().values()),
                    &[],
                    &[],
                );
                let mut view = view.borrow_mut();
                view.set_activity(id, Some(child_activity(snapshot)));
                view.set_transcript(id, Some(Rc::new(projection)), None);
                child.projected = Some((revision, offsets));
            });
        }
    }
    if let Some((_, child)) = selected.take() {
        child.detach(&client).await;
    }
    drop(closed);
    if let Some(navigator) = navigator.into_inner() {
        navigator.borrow_mut().dispose();
    }
    Ok(())
}

fn child_activity(snapshot: &Value) -> Rc<str> {
    let mut running = rows(&snapshot["tools"])
        .iter()
        .filter(|tool| tool["state"] == "running")
        .map(|tool| string(&tool["name"]));
    if let Some(first) = running.next() {
        let names = std::iter::once(first)
            .chain(running)
            .collect::<Vec<_>>()
            .join(", ");
        return Rc::from(format!("using {names}…"));
    }
    let mut line = String::new();
    for text in rows(&snapshot["activeStreams"])
        .iter()
        .filter(|stream| stream["kind"] == "assistant")
        .map(|stream| string(&stream["text"]))
    {
        for (index, fragment) in text.split('\n').enumerate() {
            if index != 0 {
                if !line.trim().is_empty() {
                    return Rc::from(line);
                }
                line.clear();
            }
            line.push_str(fragment);
        }
    }
    if line.trim().is_empty() {
        Rc::from("thinking…")
    } else {
        Rc::from(line)
    }
}

struct Child {
    session: String,
    history: Vec<Value>,
    projector: TranscriptProjector,
    projected: Option<(u64, u64)>,
}
impl Child {
    async fn load(
        client: &SessionClient,
        host: &ClientAgentHost<'_>,
        session: String,
    ) -> Result<Self> {
        let response = client.attach(&session, AttachOptions::default()).await?;
        if response["outcome"] != "accepted" {
            return Err(Error::new(
                "unavailable",
                response["error"]["message"]
                    .as_str()
                    .unwrap_or("Could not attach to this agent."),
            ));
        }
        let history = if let Ok(Some(history)) = host.load_history(&session).await {
            history
                .into_iter()
                .map(serde_json::to_value)
                .collect::<std::result::Result<_, _>>()?
        } else {
            Vec::new()
        };
        Ok(Self {
            session,
            history,
            projector: TranscriptProjector::default(),
            projected: None,
        })
    }
    async fn detach(self, client: &SessionClient) {
        let _ = client.detach(self.session).await;
    }
}
