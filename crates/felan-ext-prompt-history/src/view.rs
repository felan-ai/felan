use crate::{
    PROMPT_HISTORY_HINT, PROMPT_HISTORY_SCOPES, PromptHistoryItem, PromptHistoryScope,
    PromptHistorySearchState,
    history::{MAX_PROMPT_HISTORY_RESULTS, PromptHistorySource, search_prompt_history},
    text::{clip, display_text, markdown_text, page_ranges},
};
use felan_extension::{
    Result,
    ui::{ActionContext, ElementHandle, ExtensionUi, OnAction, PresentOptions, UiActionRequest},
};
use felan_protocol::wire::{parse_ui_presentation, validate_ui_action};
use serde_json::{Value, json};
use std::{
    ops::Range,
    sync::{
        Arc, OnceLock,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
};
use tokio::sync::{Mutex, mpsc, watch};
use tokio_util::{sync::CancellationToken, task::TaskTracker};

pub(crate) struct Presentation {
    ui: Arc<dyn ExtensionUi>,
    pub(crate) signal: CancellationToken,
    active: Mutex<Option<Arc<HistoryView>>>,
}

impl Presentation {
    pub(crate) fn new(ui: Arc<dyn ExtensionUi>) -> Self {
        Self {
            ui,
            signal: CancellationToken::new(),
            active: Mutex::new(None),
        }
    }

    pub(crate) async fn show(&self, source: PromptHistorySource) -> Result<()> {
        if self.signal.is_cancelled() {
            return Err("Prompt history presentation is disposed.".into());
        }
        let mut active = self
            .active
            .try_lock()
            .map_err(|_| "Prompt history is already open.".to_owned())?;
        if let Some(view) = &*active {
            if !view.closed.load(Ordering::Acquire) {
                return Err("Prompt history is already open.".into());
            }
            view.dispose().await?;
        }
        if self.signal.is_cancelled() {
            return Err("Prompt history presentation is disposed.".into());
        }
        let view = Arc::new(HistoryView::new(
            self.ui.clone(),
            self.signal.clone(),
            source,
        ));
        *active = Some(view.clone());
        view.open().await
    }

    pub(crate) async fn dispose(&self) -> Result<()> {
        self.signal.cancel();
        let view = self.active.lock().await.clone();
        if let Some(view) = view {
            view.dispose().await?;
        }
        Ok(())
    }
}

struct HistoryView {
    ui: Arc<dyn ExtensionUi>,
    signal: CancellationToken,
    source: PromptHistorySource,
    id: String,
    text_id: String,
    closed: AtomicBool,
    generation: AtomicU64,
    state: Mutex<ViewState>,
    workers: TaskTracker,
    cleanup: OnceLock<watch::Receiver<Option<Result<()>>>>,
}

struct ViewState {
    scope: PromptHistoryScope,
    query: String,
    revision: u64,
    results: PromptHistorySearchState,
    selected: Option<Selection>,
    view: Element,
    text: Element,
    failed: bool,
}

struct Selection {
    item: Arc<PromptHistoryItem>,
    id: String,
    pages: Vec<Range<usize>>,
    page: usize,
}

#[derive(Default)]
struct Element {
    wire: Option<Value>,
    handle: Option<Arc<dyn ElementHandle>>,
}

fn loading() -> PromptHistorySearchState {
    PromptHistorySearchState {
        loading: true,
        ..Default::default()
    }
}

impl HistoryView {
    fn new(
        ui: Arc<dyn ExtensionUi>,
        signal: CancellationToken,
        source: PromptHistorySource,
    ) -> Self {
        let id = format!("prompt-history-{}", uuid::Uuid::now_v7());
        Self {
            text_id: format!("{id}-text"),
            id,
            ui,
            signal,
            source,
            closed: AtomicBool::new(false),
            generation: AtomicU64::new(0),
            state: Mutex::new(ViewState {
                scope: PromptHistoryScope::Session,
                query: String::new(),
                revision: 0,
                results: loading(),
                selected: None,
                view: Element::default(),
                text: Element::default(),
                failed: false,
            }),
            workers: TaskTracker::new(),
            cleanup: OnceLock::new(),
        }
    }

    async fn open(self: &Arc<Self>) -> Result<()> {
        let mut state = self.state.lock().await;
        let result = self.publish_view(&mut state, None).await;
        match result {
            Ok(()) => {
                self.start_search(&state);
                Ok(())
            }
            Err(error) => {
                drop(state);
                self.dispose().await?;
                Err(error)
            }
        }
    }

    fn is_closed(&self) -> bool {
        self.closed.load(Ordering::Acquire) || self.signal.is_cancelled()
    }

    fn assert_open(&self, context: Option<&ActionContext>) -> Result<()> {
        if self.is_closed() {
            return Err("Prompt history is closed.".into());
        }
        if context.is_some_and(|ctx| ctx.signal.is_cancelled()) {
            return Err("This operation was aborted".into());
        }
        Ok(())
    }

    fn fail(self: &Arc<Self>, state: &mut ViewState) {
        if !self.is_closed() {
            state.failed = true;
            self.close();
        }
    }

    fn close(self: &Arc<Self>) -> &watch::Receiver<Option<Result<()>>> {
        self.closed.store(true, Ordering::Release);
        self.cleanup.get_or_init(|| {
            let (send, receive) = watch::channel(None);
            let view = self.clone();
            tokio::spawn(async move {
                // Take the action lock before closing the tracker so the last in-flight action cannot add a worker later.
                let state = view.state.lock().await;
                view.workers.close();
                drop(state);
                view.workers.wait().await;
                let mut state = view.state.lock().await;
                let (list, detail, failed) = (
                    state.view.handle.take(),
                    state.text.handle.take(),
                    state.failed,
                );
                state.selected = None;
                state.results.items.clear();
                drop(state);
                let (list, detail) = tokio::join!(close_handle(list), close_handle(detail));
                let result = if failed || list.is_err() || detail.is_err() {
                    Err("Prompt history cleanup failed.".into())
                } else {
                    Ok(())
                };
                send.send_replace(Some(result));
            });
            receive
        })
    }

    async fn dispose(self: &Arc<Self>) -> Result<()> {
        let mut cleanup = self.close().clone();
        cleanup
            .wait_for(Option::is_some)
            .await
            .map_err(|_| "Prompt history cleanup failed.".to_owned())?
            .as_ref()
            .cloned()
            .unwrap_or_else(|| Err("Prompt history cleanup failed.".into()))
    }

    fn invalidate(&self) -> u64 {
        self.generation.fetch_add(1, Ordering::AcqRel) + 1
    }

    fn start_search(self: &Arc<Self>, state: &ViewState) {
        let generation = self.invalidate();
        let scope = state.scope;
        let query = state.query.clone();
        let view = self.clone();
        self.workers.spawn(async move {
            let current =
                || !view.is_closed() && view.generation.load(Ordering::Acquire) == generation;
            if !current() {
                return;
            }
            let (send, mut receive) = mpsc::unbounded_channel();
            let scan = async {
                let mut emitted_final = false;
                let result = search_prompt_history(
                    &view.source,
                    scope,
                    &query,
                    |results| {
                        emitted_final = !results.loading;
                        if current() {
                            let _ = send.send(results);
                        }
                    },
                    current,
                )
                .await;
                match result {
                    Ok(results) if !emitted_final && current() => {
                        let _ = send.send(results);
                    }
                    Err(_) => {
                        let mut state = view.state.lock().await;
                        view.fail(&mut state);
                    }
                    _ => (),
                }
                drop(send);
            };
            let publish = async {
                while let Some(results) = receive.recv().await {
                    if !current() {
                        return;
                    }
                    let mut state = view.state.lock().await;
                    if !current() {
                        return;
                    }
                    state.results = results;
                    if view.publish_view(&mut state, None).await.is_err() {
                        view.fail(&mut state);
                        return;
                    }
                }
            };
            tokio::join!(scan, publish);
        });
    }

    fn action_handler(self: &Arc<Self>) -> OnAction {
        let weak = Arc::downgrade(self);
        Arc::new(move |request, context| {
            let view = weak.upgrade();
            Box::pin(async move {
                view.ok_or_else(|| "Prompt history is closed.".to_owned())?
                    .dispatch(request, context)
                    .await
            })
        })
    }

    async fn dispatch(
        self: &Arc<Self>,
        request: UiActionRequest,
        context: ActionContext,
    ) -> Result<()> {
        let mut state = self.state.lock().await;
        self.assert_open(Some(&context))?;
        let source = if request.element_id == self.id {
            &state.view.wire
        } else if request.element_id == self.text_id {
            &state.text.wire
        } else {
            &None
        };
        let source = source
            .as_ref()
            .ok_or_else(|| "Unknown prompt history element.".to_owned())?;
        validate_ui_action(source, &json!(request)).map_err(|e| e.message)?;
        let context = Some(&context);
        match request.action_id.as_str() {
            "close" => {
                self.close();
            }
            "search" => {
                self.invalidate();
                let values = json!(request.values);
                state.scope = PROMPT_HISTORY_SCOPES
                    .into_iter()
                    .find(|scope| values["scope"] == scope.as_str())
                    .ok_or("Invalid UI option.")?;
                state.query = values["query"]
                    .as_str()
                    .ok_or("Invalid UI string value.")?
                    .to_owned();
                state.results = loading();
                self.publish_view(&mut state, context).await?;
                self.close_text(&mut state).await?;
                self.assert_open(context)?;
                self.start_search(&state);
            }
            "cancel-search" => {
                self.invalidate();
                state.results.loading = false;
                state.results.complete = false;
                self.publish_view(&mut state, context).await?;
            }
            "detail" => {
                let id = request
                    .item_id
                    .ok_or("Prompt history item is unavailable.")?;
                let index = source["items"]
                    .as_array()
                    .and_then(|rows| rows.iter().position(|row| row["id"] == id));
                let item = index
                    .and_then(|i| state.results.items.get(i))
                    .ok_or("Prompt history item is unavailable.")?;
                state.selected = Some(Selection {
                    id,
                    pages: page_ranges(&item.text)?,
                    item: item.clone(),
                    page: 0,
                });
                self.publish_text(&mut state, context).await?;
            }
            "back" => {
                self.publish_view(&mut state, context).await?;
                self.close_text(&mut state).await?;
            }
            "previous" | "next" => {
                let selection = state
                    .selected
                    .as_mut()
                    .ok_or("Prompt history item is unavailable.")?;
                if request.action_id == "previous" {
                    selection.page -= 1;
                } else {
                    selection.page += 1;
                }
                self.publish_text(&mut state, context).await?;
            }
            _ => return Err("UI action is undeclared or its element revision is stale.".into()),
        }
        Ok(())
    }

    async fn close_text(&self, state: &mut ViewState) -> Result<()> {
        state.text.wire = None;
        state.selected = None;
        if let Some(handle) = &state.text.handle {
            handle.close().await?;
            state.text.handle = None;
        }
        Ok(())
    }

    async fn publish_view(
        self: &Arc<Self>,
        state: &mut ViewState,
        context: Option<&ActionContext>,
    ) -> Result<()> {
        self.assert_open(context)?;
        if state.results.items.len() > MAX_PROMPT_HISTORY_RESULTS {
            return Err("Prompt history exceeds its 50-result bound.".into());
        }
        state.revision += 1;
        let value = build_view(&self.id, state);
        parse_ui_presentation(&value).map_err(|e| e.message)?;
        let result = self.publish(&mut state.view, value, context).await;
        if result.is_err() {
            self.fail(state);
        }
        result
    }

    async fn publish_text(
        self: &Arc<Self>,
        state: &mut ViewState,
        context: Option<&ActionContext>,
    ) -> Result<()> {
        self.assert_open(context)?;
        state.revision += 1;
        let selection = state
            .selected
            .as_ref()
            .ok_or("Prompt history item is unavailable.")?;
        let value = build_document(&self.text_id, state.revision, selection);
        parse_ui_presentation(&value).map_err(|e| e.message)?;
        let result = self.publish(&mut state.text, value, context).await;
        if result.is_err() {
            self.fail(state);
        }
        result
    }

    async fn publish(
        self: &Arc<Self>,
        element: &mut Element,
        value: Value,
        context: Option<&ActionContext>,
    ) -> Result<()> {
        element.wire = Some(value.clone());
        if let Some(handle) = &element.handle {
            handle.update_wire(value).await?;
        } else {
            element.handle = Some(
                self.ui
                    .present_wire(
                        value,
                        PresentOptions {
                            signal: Some(self.signal.clone()),
                            on_action: Some(self.action_handler()),
                        },
                    )
                    .await?,
            );
        }
        self.assert_open(context)
    }
}

async fn close_handle(handle: Option<Arc<dyn ElementHandle>>) -> Result<()> {
    if let Some(handle) = handle {
        handle.close().await?;
    }
    Ok(())
}

fn build_view(id: &str, state: &ViewState) -> Value {
    let results = &state.results;
    let (n, scanned) = (results.items.len(), results.scanned);
    let total = results.total.map_or_else(|| "?".into(), |n| n.to_string());
    let progress = if results.loading {
        format!("searching {scanned}/{total} sessions")
    } else if results.complete {
        "complete".into()
    } else {
        format!("partial ({scanned}/{total} sessions scanned)")
    };
    let scope = state.scope.as_str();
    let items = results.items.iter().enumerate().map(|(index, item)| {
        let preview = clip(&item.text, 512);
        json!({
            "id": format!("{id}:item-{index}"),
            "values": {
                "preview": display_text(preview), "clipped": preview != item.text,
                "project": display_text(clip(&item.cwd, 128)),
                "session": display_text(clip(item.session_name.as_deref().unwrap_or(&item.session_label), 128)),
                "timestamp": item.timestamp,
            },
            "fallback": format!("Prompt result {}; select to read its full text.", index + 1),
        })
    }).collect::<Vec<_>>();
    let options = PROMPT_HISTORY_SCOPES.map(|scope| json!({"id": scope, "label": scope}));
    let mut actions = vec![
        json!({"id": "search", "label": "Search history", "target": "element", "outcome": "submit", "input": {"fields": [
            {"id": "query", "kind": "string", "label": "Fuzzy search", "required": true, "maxLength": 4096},
            {"id": "scope", "kind": "enum", "label": "History scope", "required": true, "options": options},
        ]}}),
        json!({"id": "detail", "label": "Read full prompt", "target": "item", "outcome": "submit"}),
    ];
    if results.loading {
        actions.push(action("cancel-search", "Stop search", "cancel"));
    }
    actions.push(action("close", "Close history", "cancel"));
    json!({
        "id": id, "kind": "view", "hint": PROMPT_HISTORY_HINT, "revision": state.revision,
        "title": format!("Prompt history — {scope} — {n} results — {progress}"),
        "fallback": format!("Prompt history: {n} results. Search or read a prompt; no prompt will be submitted."),
        "fields": [
            {"id": "preview", "label": "Prompt preview", "valueKind": "text"},
            {"id": "clipped", "label": "Preview clipped", "valueKind": "boolean"},
            {"id": "project", "label": "Project", "valueKind": "text"},
            {"id": "session", "label": "Session", "valueKind": "text"},
            {"id": "timestamp", "label": "Time (epoch ms)", "valueKind": "number"},
        ],
        "items": items,
        "query": {"actionId": "search", "values": {"query": state.query, "scope": scope}},
        "actions": actions,
    })
}

fn build_document(id: &str, revision: u64, selection: &Selection) -> Value {
    let page = selection.page;
    let count = selection.pages.len();
    let number = page + 1;
    let bytes = selection.item.text.len();
    let text = &selection.item.text[selection.pages[page].clone()];
    let markdown = if text.is_empty() {
        "(empty prompt)".into()
    } else {
        markdown_text(text)
    };
    let mut actions = Vec::new();
    if page > 0 {
        actions.push(action("previous", "Previous text", "submit"));
    }
    if number < count {
        actions.push(action("next", "Next text", "submit"));
    }
    actions.push(action("back", "Back to results", "submit"));
    actions.push(action("close", "Close history", "cancel"));
    json!({
        "id": id, "kind": "document", "hint": PROMPT_HISTORY_HINT, "revision": revision,
        "title": format!("Full prompt — page {number} of {count}"),
        "fallback": format!("Full prompt, {bytes} UTF-8 bytes, page {number} of {count}. No prompt is submitted."),
        "markdown": markdown,
        "data": {"itemId": selection.id, "pageIndex": page, "pageCount": count},
        "actions": actions,
    })
}

fn action(id: &str, label: &str, outcome: &str) -> Value {
    json!({"id": id, "label": label, "target": "element", "outcome": outcome})
}
