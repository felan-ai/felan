use crate::{
    dashboard::{self, LoadedSession},
    data, ensure_active, markdown, open_report,
};
use felan_extension::{
    Result,
    ui::{
        Audience, ElementHandle, ExtensionUi, OnAction, PresentOptions, RequestOptions,
        UiActionRequest,
    },
};
use felan_protocol::UiValuesEntry;
use felan_runtime::AgentRuntime;
use serde_json::{Value, json};
use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
};
use tokio::sync::Mutex;
use tokio_util::{sync::CancellationToken, task::TaskTracker};

const ID: &str = "insights-report";
const UNAVAILABLE: &str = "Insights action is unavailable.";
const QUERY_BYTES: usize = 1024;

pub(crate) struct Report {
    pub path: String,
    pub generated_at: String,
    pub loaded: Vec<LoadedSession>,
}

pub(crate) struct Presentation {
    ui: Arc<dyn ExtensionUi>,
    runtime: Arc<dyn AgentRuntime>,
    lifetime: CancellationToken,
    shown: Mutex<Option<Arc<Shown>>>,
    revision: AtomicU64,
    confirmations: TaskTracker,
}

struct Shown {
    report: Report,
    range_options: Vec<String>,
    lifetime: CancellationToken,
    context: Option<CancellationToken>,
    state: Mutex<State>,
}

struct State {
    view: dashboard::View,
    document: Value,
    handle: Option<Arc<dyn ElementHandle>>,
}

impl Presentation {
    pub(crate) fn new(
        ui: Arc<dyn ExtensionUi>,
        runtime: Arc<dyn AgentRuntime>,
        lifetime: CancellationToken,
    ) -> Self {
        Self {
            ui,
            runtime,
            lifetime,
            shown: Mutex::new(None),
            revision: AtomicU64::new(0),
            confirmations: TaskTracker::new(),
        }
    }

    pub(crate) async fn show(
        self: &Arc<Self>,
        report: Report,
        range: String,
        signal: CancellationToken,
        context: Option<CancellationToken>,
    ) -> Result<()> {
        ensure_active(&signal)?;
        let mut current = self.shown.lock().await;
        if let Some(previous) = current.take() {
            previous.close().await?;
        }
        ensure_active(&signal)?;
        let range_options = dashboard::range_options(&range);
        let view = dashboard::View {
            range,
            query: String::new(),
            page: 0,
            notice: None,
        };
        let document = self
            .document(&report, &view, &range_options)
            .map_err(|_| "Insights session operation failed.")?;
        let shown = Arc::new(Shown {
            report,
            range_options,
            context,
            lifetime: self.lifetime.child_token(),
            state: Mutex::new(State {
                view,
                document: document.clone(),
                handle: None,
            }),
        });
        *current = Some(shown.clone());
        let on_action: OnAction = Arc::new({
            let presentation = Arc::downgrade(self);
            let shown = Arc::downgrade(&shown);
            move |action, context| {
                let presentation = presentation.clone();
                let shown = shown.clone();
                Box::pin(async move {
                    let presentation = presentation.upgrade().ok_or(UNAVAILABLE)?;
                    let shown = shown.upgrade().ok_or(UNAVAILABLE)?;
                    presentation
                        .act(shown, action, &context.signal)
                        .await
                        .map_err(|error| {
                            if error == "Insights request cancelled." {
                                error
                            } else {
                                "Insights session operation failed.".into()
                            }
                        })
                })
            }
        });
        let handle = self
            .ui
            .present_wire(
                document,
                PresentOptions {
                    on_action: Some(on_action),
                    signal: Some(signal.clone()),
                },
            )
            .await
            .map_err(|_| "Insights session operation failed.")?;
        shown.state.lock().await.handle = Some(handle);
        ensure_active(&signal)
    }

    async fn act(
        self: &Arc<Self>,
        shown: Arc<Shown>,
        action: UiActionRequest,
        signal: &CancellationToken,
    ) -> Result<()> {
        ensure_active(&self.lifetime)?;
        ensure_active(signal)?;
        if let Some(context) = &shown.context {
            ensure_active(context)?;
        }
        let mut state = shown.state.lock().await;
        ensure_active(signal)?;
        if let Some(context) = &shown.context {
            ensure_active(context)?;
        }
        if shown.lifetime.is_cancelled()
            || action.element_id != ID
            || action.item_id.is_some()
            || state.document["revision"].as_u64() != Some(action.revision)
            || !state.document["actions"].as_array().is_some_and(|actions| {
                actions.iter().any(|a| {
                    a["id"] == action.action_id
                        && a["outcome"].as_str() == Some(action.outcome.as_str())
                })
            })
        {
            return Err(UNAVAILABLE.into());
        }
        if action.action_id == "close" {
            shown.lifetime.cancel();
            return state.close().await;
        }
        let mut view = dashboard::View {
            range: state.view.range.clone(),
            query: state.view.query.clone(),
            page: state.view.page,
            notice: None,
        };
        let single_string = |key| -> Result<&str> {
            match (action.values.len(), action.values.get(key)) {
                (1, Some(UiValuesEntry::String(value))) => Ok(value),
                _ => Err(UNAVAILABLE.into()),
            }
        };
        match action.action_id.as_str() {
            "range" => {
                let range = single_string("range")?;
                if !shown.range_options.iter().any(|option| option == range) {
                    return Err(UNAVAILABLE.into());
                }
                view.range = range.into();
                view.page = 0;
            }
            "sessions-search" => {
                let query = single_string("query")?;
                if query.len() > QUERY_BYTES {
                    return Err(UNAVAILABLE.into());
                }
                view.query = query.into();
                view.page = 0;
            }
            "sessions-previous" if action.values.is_empty() => view.page -= 1,
            "sessions-next" if action.values.is_empty() => view.page += 1,
            "open-browser" if action.values.is_empty() => {
                view.notice = Some(
                    json!({"level":"info","text":"Confirm on this host to open the HTML report."}),
                )
            }
            _ => return Err(UNAVAILABLE.into()),
        }
        state.view = view;
        self.refresh(&shown, &mut state).await?;
        if action.action_id == "open-browser" {
            let form = open_report::confirmation(&shown.report.path)?;
            if !self.ui.can_request(&form, Some(Audience::Host)) {
                state.view.notice = Some(open_report::unavailable_notice(&shown.report.path));
                return self.refresh(&shown, &mut state).await;
            }
            let answer = self
                .ui
                .start_request(
                    form,
                    RequestOptions {
                        signal: Some(shown.lifetime.clone()),
                        audience: Some(Audience::Host),
                        ..Default::default()
                    },
                )
                .await?;
            let presentation = self.clone();
            let shown = shown.clone();
            self.confirmations.spawn(async move {
                let result = open_report::request(
                    answer,
                    &*presentation.runtime,
                    &shown.report.path,
                    shown.lifetime.clone(),
                )
                .await;
                if let Ok(notice) = result {
                    let mut state = shown.state.lock().await;
                    if !shown.lifetime.is_cancelled() {
                        state.view.notice = Some(notice);
                        let _ = presentation.refresh(&shown, &mut state).await;
                    }
                }
            });
        }
        Ok(())
    }

    async fn refresh(&self, shown: &Shown, state: &mut State) -> Result<()> {
        let document = self.document(&shown.report, &state.view, &shown.range_options)?;
        let handle = state.handle.as_ref().ok_or(UNAVAILABLE)?;
        if handle.update_wire(document.clone()).await.is_err() {
            shown.lifetime.cancel();
            return Err("Insights session operation failed.".into());
        }
        state.document = document;
        Ok(())
    }

    fn document(
        &self,
        report: &Report,
        view: &dashboard::View,
        range_options: &[String],
    ) -> Result<Value> {
        let dashboard =
            dashboard::build_dashboard(&report.loaded, &report.path, &report.generated_at, view);
        let revision = self.revision.fetch_add(1, Ordering::Relaxed) + 1;
        let label = dashboard["range"]["label"].as_str().unwrap_or_default();
        let mut document = json!({
            "id":ID, "kind":"document", "revision":revision,
            "title":format!("Session insights ({label})"), "fallback":format!("Session insights, {label}"),
            "markdown":markdown::generate_dashboard_markdown(&dashboard)
        });
        if let Some(data) = data::encode_dashboard(&dashboard)? {
            document["data"] = data;
            document["hint"] = json!({"id":"felan.insights-report","version":"2"});
        }
        document["actions"] = dashboard_actions(&dashboard, range_options);
        Ok(document)
    }

    pub(crate) async fn dispose(&self) -> Result<()> {
        self.lifetime.cancel();
        let result = if let Some(shown) = self.shown.lock().await.take() {
            shown.close().await
        } else {
            Ok(())
        };
        self.confirmations.close();
        self.confirmations.wait().await;
        result
    }
}

impl Shown {
    async fn close(&self) -> Result<()> {
        self.lifetime.cancel();
        self.state.lock().await.close().await
    }
}

impl State {
    async fn close(&mut self) -> Result<()> {
        if let Some(handle) = self.handle.as_ref() {
            handle.close().await?;
        }
        Ok(())
    }
}

fn dashboard_actions(dashboard: &Value, options: &[String]) -> Value {
    let sessions = &dashboard["sessions"];
    let page = sessions["page"].as_u64().unwrap_or_default();
    let pages = sessions["pageCount"].as_u64().unwrap_or_default();
    let opts = options
        .iter()
        .map(|id| json!({"id":id,"label":data::range_label(id)}))
        .collect::<Vec<_>>();
    let mut actions = vec![
        json!({"id":"range","label":"Range","target":"element","outcome":"submit","input":{
            "fields":[{"id":"range","kind":"enum","label":"Range","required":true,"options":opts}],
            "defaults":{"range":dashboard["range"]["id"]}
        }}),
        json!({"id":"sessions-search","label":"Search sessions","target":"element","outcome":"submit","input":{
            "fields":[{"id":"query","kind":"string","label":"Search","required":false,"maxLength":QUERY_BYTES,"placeholder":"Project, model or start date"}],
            "defaults":{"query":sessions["query"]}
        }}),
    ];
    let action =
        |id, label, outcome| json!({"id":id,"label":label,"target":"element","outcome":outcome});
    if page > 0 {
        actions.push(action("sessions-previous", "Previous sessions", "submit"));
    }
    if page + 1 < pages {
        actions.push(action("sessions-next", "Next sessions", "submit"));
    }
    actions.push(action("open-browser", "Open in browser", "submit"));
    actions.push(action("close", "Close", "cancel"));
    Value::Array(actions)
}
