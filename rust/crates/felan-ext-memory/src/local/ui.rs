use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

use felan_agent::CancellationToken;
use felan_extension::{
    Result,
    services::SessionsHistory,
    ui::{
        ActionContext, Audience, ExtensionUi, PresentOptions, RequestOptions, UiForm,
        UiRequestResult, UiStatusSeverity,
    },
};
use felan_protocol::{UiActionRequest, UiActionRequestOutcome, UiValuesEntry};
use felan_runtime::AgentRuntime;
use futures::future::BoxFuture;
use serde_json::{Map, Value, json};
use tokio::sync::{Mutex as AsyncMutex, oneshot};
use uuid::Uuid;

use super::{
    history::{
        LocalSessionHistory, MemoryHistoryOptions, MemoryHistorySession,
        list_local_session_history, read_memory_history_snapshot,
    },
    transcript_pages::{MemoryTranscriptPage, memory_transcript_pages},
};
use crate::schema::js_trim;

pub async fn open_directory(
    ui: &dyn ExtensionUi,
    runtime: &dyn AgentRuntime,
    directory: &Path,
    signal: Option<CancellationToken>,
) -> Result<()> {
    let form = UiForm::from_wire(json!({
        "title":"Open memory directory",
        "fallback":format!("Open {} on this host?", directory.display()),
        "input":{"fields":[]},
        "actions":[
            {"id":"open","label":"Open directory","target":"element","outcome":"submit"},
            {"id":"close","label":"Close","target":"element","outcome":"cancel"}
        ]
    }))
    .map_err(|error| error.to_string())?;
    let result = ui
        .request(
            form,
            RequestOptions {
                signal: signal.clone(),
                audience: Some(Audience::Host),
                ..Default::default()
            },
        )
        .await?;
    if !matches!(result, UiRequestResult::Answered { answer } if answer.action_id == "open") {
        return Ok(());
    }
    if signal.as_ref().is_some_and(CancellationToken::is_cancelled) {
        return Err("This operation was aborted".into());
    }
    let command = if cfg!(target_os = "macos") {
        "open"
    } else if cfg!(windows) {
        "explorer.exe"
    } else {
        "xdg-open"
    };
    let output = runtime
        .exec(
            command,
            &[directory.to_string_lossy().into_owned()],
            &Default::default(),
        )
        .await
        .map_err(|error| error.to_string())?;
    if output.code != 0
        && !(cfg!(windows) && output.code == 1 && !output.killed && output.stderr.is_empty())
    {
        return Err("Memory directory could not be opened.".into());
    }
    Ok(())
}

pub struct MemoryHistoryView {
    runtime: Arc<dyn AgentRuntime>,
    sessions: Arc<dyn SessionsHistory>,
    ui: Arc<dyn ExtensionUi>,
    agent_dir: PathBuf,
    lifetime: CancellationToken,
    active: AsyncMutex<()>,
}

impl MemoryHistoryView {
    pub fn new(
        runtime: Arc<dyn AgentRuntime>,
        sessions: Arc<dyn SessionsHistory>,
        ui: Arc<dyn ExtensionUi>,
        agent_dir: PathBuf,
    ) -> Self {
        Self {
            runtime,
            sessions,
            ui,
            agent_dir,
            lifetime: CancellationToken::new(),
            active: AsyncMutex::new(()),
        }
    }

    pub async fn shutdown(&self) {
        self.lifetime.cancel();
        let _drained = self.active.lock().await;
    }

    pub async fn show_history(
        self: &Arc<Self>,
        cwd: PathBuf,
        session_dir: PathBuf,
        status: &str,
    ) -> Result<()> {
        let Ok(_active) = self.active.try_lock() else {
            return self
                .ui
                .notify(
                    UiStatusSeverity::Warning,
                    "A memory view is already open for this session.",
                )
                .await;
        };
        let path = Arc::new(HistoryPath { cwd, session_dir });
        let recent = tokio::select! {
            biased;
            _ = self.lifetime.cancelled() => return Ok(()),
            value = self.load(&path, Some(PAGE_SIZE)) => value?,
        };
        let state = Arc::new(AsyncMutex::new(ViewState {
            recent,
            all: None,
            query: String::new(),
            page: 0,
            detail: None,
        }));
        while !self.lifetime.is_cancelled() {
            let (element, selected) = state.lock().await.render(status);
            let (send, receive) = oneshot::channel();
            let send = Arc::new(Mutex::new(Some(send)));
            let on_action = {
                let history = self.clone();
                let path = path.clone();
                let state = state.clone();
                let selected = Arc::new(selected);
                Arc::new(move |action: UiActionRequest, _: ActionContext| {
                    let send = send.lock().ok().and_then(|mut slot| slot.take());
                    let history = history.clone();
                    let path = path.clone();
                    let state = state.clone();
                    let selected = selected.clone();
                    Box::pin(async move {
                        let send = send.ok_or("This memory view is no longer active.")?;
                        let result = if action.outcome == UiActionRequestOutcome::Cancel {
                            Ok(false)
                        } else {
                            tokio::select! {
                                biased;
                                _ = history.lifetime.cancelled() => Ok(false),
                                result = async {
                                    state.lock().await.apply(&history, &path, &selected, &action).await
                                } => result.map(|()| true),
                            }
                        };
                        let _ = send.send(result.clone());
                        result.map(|_| ())
                    }) as BoxFuture<'static, Result<()>>
                })
            };
            let handle = self
                .ui
                .present_wire(
                    element,
                    PresentOptions {
                        signal: Some(self.lifetime.clone()),
                        on_action: Some(on_action),
                    },
                )
                .await?;
            let next = tokio::select! {
                biased;
                _ = self.lifetime.cancelled() => Ok(false),
                answer = receive => answer.unwrap_or(Ok(false)),
            };
            let closed = handle.close().await;
            if !next? {
                return closed;
            }
            closed?;
        }
        Ok(())
    }

    async fn load(
        &self,
        path: &HistoryPath,
        memory_limit: Option<usize>,
    ) -> Result<LocalSessionHistory> {
        list_local_session_history(
            self.runtime.as_ref(),
            self.sessions.as_ref(),
            MemoryHistoryOptions {
                cwd: &path.cwd,
                agent_dir: &self.agent_dir,
                session_dir: &path.session_dir,
                memory_limit,
                memory_only: true,
            },
        )
        .await
    }
}

const PAGE_SIZE: usize = 40;
const HINT: &str = "felan.memory-history";
const UNAVAILABLE_RUN: &str = "The selected memory run is unavailable.";

struct HistoryPath {
    cwd: PathBuf,
    session_dir: PathBuf,
}

struct Detail {
    title: String,
    pages: Vec<MemoryTranscriptPage>,
    page: usize,
}

struct ViewState {
    recent: LocalSessionHistory,
    all: Option<LocalSessionHistory>,
    query: String,
    page: usize,
    detail: Option<Detail>,
}

type Selection = HashMap<String, Arc<MemoryHistorySession>>;

impl ViewState {
    fn render(&mut self, status: &str) -> (Value, Selection) {
        let id = format!("memory-{}", Uuid::new_v4());
        let close = json!({"id":"close","label":"Close","target":"element","outcome":"cancel"});
        let mut selected = Selection::new();
        if let Some(detail) = &self.detail {
            let mut actions = vec![action("back", "Back to runs")];
            if detail.page > 0 {
                actions.push(action("previous", "Previous page"));
            }
            if detail.page + 1 < detail.pages.len() {
                actions.push(action("next", "Next page"));
            }
            actions.push(close);
            let page = &detail.pages[detail.page];
            return (
                json!({"id":id,"kind":"document","revision":1,"title":detail.title,
                "hint":{"id":HINT,"version":"1","data":page.data},"markdown":page.markdown,
                "actions":actions,"fallback":detail.title}),
                selected,
            );
        }
        let source = if self.query.is_empty() {
            None
        } else {
            self.all.as_ref()
        };
        let query = self.query.to_lowercase();
        let rows: Vec<_> = source
            .unwrap_or(&self.recent)
            .memory_sessions
            .iter()
            .filter(|row| {
                if source.is_none() {
                    return true;
                }
                let row = &row.session;
                format!(
                    "{} {} {} {}",
                    row.name.as_deref().unwrap_or_default(),
                    row.id,
                    row.cwd,
                    row.first_message
                )
                .to_lowercase()
                .contains(&query)
            })
            .collect();
        self.page = self
            .page
            .min(rows.len().div_ceil(PAGE_SIZE).saturating_sub(1));
        let mut actions = Vec::new();
        if !rows.is_empty() {
            actions.push(
                json!({"id":"inspect","label":"Inspect run","target":"item","outcome":"submit"}),
            );
        }
        let mut search = action("query", "Search runs");
        search["input"] = json!({"fields":[{"id":"query","kind":"string","label":"Search","required":false,"maxLength":1024}],"defaults":{"query":self.query}});
        actions.extend([search, action("refresh", "Refresh")]);
        let mut paging = Map::new();
        if self.page > 0 {
            actions.push(action("previous", "Previous page"));
            paging.insert("previousActionId".into(), json!("previous"));
        }
        if (self.page + 1) * PAGE_SIZE < rows.len() {
            actions.push(action("next", "Next page"));
            paging.insert("nextActionId".into(), json!("next"));
        }
        actions.push(close);
        let status = if status.is_empty() {
            "Memory history"
        } else {
            status
        };
        let fallback = if self.query.is_empty() && self.recent.memory_sessions_truncated {
            format!(
                "{status} · Showing the {PAGE_SIZE} most recent runs. Search to include older runs."
            )
        } else {
            status.to_owned()
        };
        let items: Vec<_> = rows.into_iter().skip(self.page * PAGE_SIZE).take(PAGE_SIZE).map(|retained| {
            let key = Uuid::new_v4().to_string();
            selected.insert(key.clone(), retained.clone());
            let row = &retained.session;
            let name = row_label(retained);
            json!({"id":key,"values":{"run":name,"project":label(&row.cwd),"updated":row.modified,"messages":row.message_count},"fallback":name})
        }).collect();
        let mut element = json!({"id":id,"kind":"view","revision":1,"title":"Memory history","fallback":fallback,
            "hint":{"id":HINT,"version":"1"},
            "fields":[{"id":"run","label":"Run","valueKind":"text"},{"id":"project","label":"Project","valueKind":"text"},
                {"id":"updated","label":"Updated","valueKind":"date"},{"id":"messages","label":"Messages","valueKind":"number"}],
            "items":items,"actions":actions,"query":{"actionId":"query","values":{"query":self.query}}});
        if !paging.is_empty() {
            element["paging"] = Value::Object(paging);
        }
        (element, selected)
    }

    async fn apply(
        &mut self,
        history: &MemoryHistoryView,
        path: &HistoryPath,
        selected: &Selection,
        action: &UiActionRequest,
    ) -> Result<()> {
        if let Some(detail) = &mut self.detail {
            match action.action_id.as_str() {
                "back" => self.detail = None,
                "previous" if detail.page > 0 => detail.page -= 1,
                "next" if detail.page + 1 < detail.pages.len() => detail.page += 1,
                _ => return Err("Invalid memory history action.".into()),
            }
            return Ok(());
        }
        match action.action_id.as_str() {
            "query" => {
                self.query = match action.values.get("query") {
                    Some(UiValuesEntry::String(query)) => js_trim(query).to_owned(),
                    _ => String::new(),
                };
                self.page = 0;
                if !self.query.is_empty() && self.all.is_none() {
                    self.all = Some(history.load(path, None).await?);
                }
            }
            "refresh" => {
                self.recent = history.load(path, Some(PAGE_SIZE)).await?;
                self.all = if self.query.is_empty() {
                    None
                } else {
                    Some(history.load(path, None).await?)
                };
            }
            "next" => self.page += 1,
            "previous" => self.page = self.page.saturating_sub(1),
            "inspect" => {
                let row = action
                    .item_id
                    .as_ref()
                    .and_then(|key| selected.get(key))
                    .ok_or(UNAVAILABLE_RUN)?;
                let snapshot =
                    read_memory_history_snapshot(history.runtime.as_ref(), row.clone()).await?;
                self.detail = Some(Detail {
                    title: row_label(row),
                    pages: memory_transcript_pages(snapshot),
                    page: 0,
                });
            }
            _ => return Err("Invalid memory history action.".into()),
        }
        Ok(())
    }
}

fn action(id: &str, label: &str) -> Value {
    json!({"id":id,"label":label,"target":"element","outcome":"submit"})
}

fn label(text: &str) -> String {
    text.chars().take(250).collect()
}

fn row_label(row: &MemoryHistorySession) -> String {
    label(row.session.name.as_deref().unwrap_or(&row.session.id))
}
