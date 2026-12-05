use super::*;
use async_trait::async_trait;
use felan_ext_prompt_history::{
    PROMPT_HISTORY_HINT, PROMPT_HISTORY_SCOPES, PromptHistoryExtension,
    create_prompt_history_extension,
};
use felan_extension::{hooks::*, session::*, ui::*, *};
use felan_models::Model;
use felan_protocol::wire::parse_ui_presentation;
use felan_runtime::{HostAgentRuntime, HostAgentRuntimeOptions};
use felan_session::{SystemSources, Transcript};
use std::{
    path::Path,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
};
use tokio::sync::{Notify, Semaphore, watch};
use tokio_util::sync::CancellationToken;

struct Host;
#[async_trait]
impl HostActions for Host {
    fn context(&self) -> ExtensionContext {
        unreachable!()
    }
    fn send_message(&self, _: CustomMessage, _: MessageOptions) -> Result<()> {
        unreachable!()
    }
    fn get_active_tools(&self) -> Result<Vec<String>> {
        unreachable!()
    }
    fn set_active_tools(&self, _: Vec<String>) -> Result<()> {
        unreachable!()
    }
    fn refresh_tools(&self) -> Result<()> {
        unreachable!()
    }
    async fn set_model(&self, _: Model, _: bool) -> Result<bool> {
        unreachable!()
    }
    fn set_thinking_level(&self, _: &str, _: bool) -> Result<()> {
        unreachable!()
    }
}

struct Live(Mutex<Transcript>);
fn transcript(entries: Vec<Value>) -> Transcript {
    let mut list = vec![
        json!({"type":"session","version":3,"id":"current","timestamp":"2026-01-01T00:00:00Z","cwd":"/project"}),
        json!({"type":"session_info","id":"info","parentId":null,"timestamp":"2026-01-01T00:00:00Z","name":"Live"}),
    ];
    list.extend(entries);
    Transcript::in_memory_with(
        Path::new("/project"),
        Default::default(),
        list,
        Box::new(SystemSources),
    )
    .unwrap()
}
#[async_trait]
impl SessionAccess for Live {
    fn visit_transcript(&self, read: &mut (dyn FnMut(&Transcript) + Send)) -> Result<()> {
        read(&self.0.lock().unwrap());
        Ok(())
    }
    fn scoped_models(&self) -> Result<Vec<ScopedModel>> {
        unreachable!()
    }
    fn all_tools(&self) -> Result<Vec<RegisteredTool>> {
        unreachable!()
    }
    fn commands(&self) -> Result<Vec<CommandInfo>> {
        unreachable!()
    }
    fn settings(&self) -> Result<Value> {
        unreachable!()
    }
    fn system_prompt_options(&self) -> Result<PromptOptions> {
        unreachable!()
    }
    fn context_usage(&self) -> Result<Option<ContextUsage>> {
        unreachable!()
    }
    fn is_idle(&self) -> Result<bool> {
        unreachable!()
    }
    fn has_pending_messages(&self) -> Result<bool> {
        unreachable!()
    }
    async fn wait_for_idle(&self) -> Result<()> {
        unreachable!()
    }
    async fn send_user_message(&self, _: UserMessage) -> Result<()> {
        panic!("prompt history must not submit prompts")
    }
    fn append_entry(&self, _: &str, _: Option<Value>) -> Result<()> {
        unreachable!()
    }
    async fn set_session_name(&self, _: &str) -> Result<()> {
        unreachable!()
    }
    fn set_label(&self, _: &str, _: Option<&str>) -> Result<()> {
        unreachable!()
    }
}

fn binding() -> Binding {
    let runtime = HostAgentRuntime::new(
        "/project",
        HostAgentRuntimeOptions::new(
            "/tmp/felan-prompt-history-test/session",
            "/tmp/felan-prompt-history-test/agent",
        ),
    )
    .unwrap();
    Binding::new(Arc::new(runtime), Arc::new(Host))
}

struct Gate {
    target: usize,
    count: AtomicUsize,
    entered: Notify,
    release: Semaphore,
}
impl Gate {
    fn new(target: usize) -> Arc<Self> {
        Arc::new(Self {
            target,
            count: AtomicUsize::new(0),
            entered: Notify::new(),
            release: Semaphore::new(0),
        })
    }
    async fn wait(&self) {
        if self.count.fetch_add(1, Ordering::Relaxed) + 1 == self.target {
            self.entered.notify_one();
        }
        self.release.acquire().await.unwrap().forget();
    }
    fn release(&self) {
        self.release.add_permits(self.target);
    }
}

#[derive(Default)]
struct UiState {
    trace: Mutex<Vec<Value>>,
    closed: Mutex<Vec<Value>>,
    changed: watch::Sender<()>,
    pause_present: Mutex<Option<Arc<Gate>>>,
    pause_update: Mutex<Option<Arc<Gate>>>,
    close_failed: bool,
    signal: Mutex<Option<CancellationToken>>,
    handles: Mutex<Vec<Arc<Handle>>>,
}
struct FakeUi(Arc<UiState>);
struct Handle {
    wire: Mutex<Value>,
    on_action: OnAction,
    owner: std::sync::Weak<UiState>,
}
#[async_trait]
impl ElementHandle for Handle {
    async fn update(&self, _: UiActionSource) -> Result<()> {
        unreachable!()
    }
    async fn update_wire(&self, value: Value) -> Result<()> {
        let owner = self.owner.upgrade().unwrap();
        parse_ui_presentation(&value).unwrap();
        let pause = owner.pause_update.lock().unwrap().take();
        if let Some(gate) = pause {
            gate.wait().await;
        }
        let mut wire = self.wire.lock().unwrap();
        assert_eq!(wire["id"], value["id"]);
        assert!(n(&wire["revision"]) < n(&value["revision"]));
        owner.trace.lock().unwrap().push(value.clone());
        *wire = value;
        owner.changed.send_replace(());
        Ok(())
    }
    async fn close(&self) -> Result<()> {
        let owner = self.owner.upgrade().unwrap();
        if owner.close_failed {
            return Err("private close failure".into());
        }
        owner
            .closed
            .lock()
            .unwrap()
            .push(self.wire.lock().unwrap()["kind"].clone());
        owner.changed.send_replace(());
        Ok(())
    }
}
#[async_trait]
impl ExtensionUi for FakeUi {
    fn can_request(&self, _: &UiForm, _: Option<Audience>) -> bool {
        unreachable!()
    }
    async fn notify(&self, _: UiStatusSeverity, _: &str) -> Result<()> {
        unreachable!()
    }
    async fn status(&self, _: UiStatus) -> Result<()> {
        unreachable!()
    }
    async fn remove_status(&self, _: &str) -> Result<()> {
        unreachable!()
    }
    async fn request(&self, _: UiForm, _: RequestOptions) -> Result<UiRequestResult> {
        unreachable!()
    }
    async fn present(
        &self,
        _: UiActionSource,
        _: PresentOptions,
    ) -> Result<Arc<dyn ElementHandle>> {
        unreachable!()
    }
    async fn present_wire(
        &self,
        value: Value,
        options: PresentOptions,
    ) -> Result<Arc<dyn ElementHandle>> {
        parse_ui_presentation(&value).unwrap();
        *self.0.signal.lock().unwrap() = options.signal;
        let pause = self.0.pause_present.lock().unwrap().take();
        if let Some(gate) = pause {
            gate.wait().await;
        }
        let handle = Arc::new(Handle {
            wire: Mutex::new(value.clone()),
            on_action: options.on_action.unwrap(),
            owner: Arc::downgrade(&self.0),
        });
        self.0.handles.lock().unwrap().push(handle.clone());
        self.0.trace.lock().unwrap().push(value);
        self.0.changed.send_replace(());
        Ok(handle)
    }
}

struct UiProvider {
    saved: Vec<Value>,
    calls: Mutex<Vec<Value>>,
    gate: Option<Arc<Gate>>,
}
fn at(id: &str) -> Revision {
    Revision {
        session_id: id.into(),
        revision: format!("revision-{id}"),
        branch: None,
    }
}
#[async_trait]
impl SessionsHistory for UiProvider {
    fn current(&self) -> SessionRef {
        session_ref("current")
    }
    async fn list(&self, scope: HistoryScope, _: PageOptions) -> SessionResult<Page<HistoryInfo>> {
        assert!(matches!(scope, HistoryScope::Visible));
        self.calls.lock().unwrap().push(json!(["list", "visible"]));
        Ok(Page {
            items: self.saved.iter().map(info).collect(),
            next_cursor: None,
        })
    }
    async fn checkpoint(
        &self,
        id: &str,
        _: Option<&CancellationToken>,
    ) -> SessionResult<Checkpoint> {
        self.calls.lock().unwrap().push(json!(["checkpoint", id]));
        Ok(Checkpoint {
            at: at(id),
            byte_length: 4096,
            transcript_digest: "digest".into(),
        })
    }
    async fn history(
        &self,
        id: &str,
        pin: Option<&Revision>,
        _: PageOptions,
    ) -> SessionResult<HistoryPage> {
        assert_eq!(wire_revision(pin.unwrap()), wire_revision(&at(id)));
        self.calls.lock().unwrap().push(json!(["history", id]));
        if let Some(gate) = &self.gate {
            gate.wait().await;
        }
        let row = self.saved.iter().find(|row| row["id"] == id).unwrap();
        Ok(HistoryPage {
            at: at(id),
            entries: rows(&row["entries"]).to_vec(),
            started_at: None,
            next_cursor: None,
        })
    }
}

struct Fixture {
    ui: Arc<UiState>,
    provider: Arc<UiProvider>,
    live: Arc<Live>,
    errors: Arc<Mutex<Vec<HookError>>>,
    runner: Runner,
    ctx: ExtensionContext,
}
impl Fixture {
    async fn new(
        entries: &[Value],
        saved: &[Value],
        gate: Option<Arc<Gate>>,
        initial: Option<Arc<Gate>>,
        close_failed: bool,
        direct: bool,
    ) -> Arc<Self> {
        let ui = Arc::new(UiState {
            pause_present: Mutex::new(initial),
            close_failed,
            ..Default::default()
        });
        let provider = Arc::new(UiProvider {
            saved: saved.to_vec(),
            calls: Mutex::default(),
            gate,
        });
        let errors = Arc::new(Mutex::new(Vec::new()));
        let mut runner = Runner::new({
            let errors = errors.clone();
            move |error| errors.lock().unwrap().push(error)
        });
        let mut binding = binding();
        binding.ui = Arc::new(FakeUi(ui.clone()));
        let result = if direct {
            let host = Arc::new(crate::Scans {
                input: &oracle()["scans"][0]["input"],
                calls: Mutex::default(),
            });
            runner
                .load(&create_prompt_history_extension(host), &[], binding)
                .await
        } else {
            binding
                .services
                .set(&SESSIONS_HISTORY_SERVICE, provider.clone())
                .unwrap();
            runner.load(&PromptHistoryExtension, &[], binding).await
        };
        assert!(matches!(result.unwrap(), LoadResult::Loaded));
        let live = Arc::new(Live(Mutex::new(transcript(entries.to_vec()))));
        let ctx = ExtensionContext {
            cwd: "/project".into(),
            session_id: "current".into(),
            has_ui: false,
            session_access: Some(live.clone()),
            ..Default::default()
        };
        Arc::new(Self {
            ui,
            provider,
            live,
            errors,
            runner,
            ctx,
        })
    }

    async fn open(&self, shortcut: Option<&str>) -> Result<()> {
        if let Some(key) = shortcut {
            let handler = self.runner.shortcuts(&Default::default()).keys[key]
                .1
                .handler
                .clone();
            handler(&self.ctx).await
        } else {
            let cmd = self.runner.commands().remove(0);
            (cmd.command.handler)("ignored", &self.ctx).await
        }
    }
    async fn shutdown(&self) -> Value {
        let before = self.errors.lock().unwrap().len();
        self.runner
            .notify(
                &mut SessionShutdown {
                    reason: ShutdownReason::Quit,
                    target_session_file: None,
                },
                &self.ctx,
            )
            .await;
        let errors = self.errors.lock().unwrap();
        if let Some(e) = errors.get(before) {
            assert_eq!(e.event, "session_shutdown");
            json!(e.error)
        } else {
            Value::Null
        }
    }
    fn element(&self, kind: &str) -> Value {
        self.ui
            .trace
            .lock()
            .unwrap()
            .iter()
            .rfind(|row| row["kind"] == kind)
            .unwrap()
            .clone()
    }
    fn view(&self) -> Value {
        self.element("view")
    }
    fn doc(&self) -> Value {
        self.element("document")
    }
    fn titles(&self) -> Value {
        json!(
            self.ui
                .trace
                .lock()
                .unwrap()
                .iter()
                .map(|row| &row["title"])
                .collect::<Vec<_>>()
        )
    }
    fn closed(&self) -> Value {
        json!(*self.ui.closed.lock().unwrap())
    }
    fn set_entries(&self, entries: Vec<Value>) {
        *self.live.0.lock().unwrap() = transcript(entries);
    }

    async fn settled(&self) {
        let mut changes = self.ui.changed.subscribe();
        tokio::time::timeout(std::time::Duration::from_secs(30), async {
            loop {
                if !has_action(&self.view(), "cancel-search") {
                    return;
                }
                changes.changed().await.unwrap();
            }
        })
        .await
        .unwrap_or_else(|_| panic!("history did not settle: {}", self.titles()));
    }
    fn signal(&self) -> CancellationToken {
        self.ui.signal.lock().unwrap().as_ref().unwrap().clone()
    }
    fn action(
        &self,
        on: &Value,
        id: &str,
        patch: &Value,
    ) -> futures::future::BoxFuture<'static, Result<()>> {
        let source = self
            .ui
            .handles
            .lock()
            .unwrap()
            .iter()
            .rev()
            .find(|h| h.wire.lock().unwrap()["id"] == on["id"])
            .unwrap()
            .on_action
            .clone();
        let action = rows(&on["actions"]).iter().find(|a| a["id"] == id);
        let mut req = json!({"elementId":on["id"],"revision":on["revision"],"actionId":id,"outcome":action.map_or("submit", |a| s(&a["outcome"])),"values":{}});
        for (key, value) in patch.as_object().unwrap() {
            match key.as_str() {
                "stale" | "signalAborted" => (),
                "longQuery" => req["values"] = json!({"query":materialize(value),"scope":"all"}),
                _ => req[key] = value.clone(),
            }
        }
        let signal = if patch["signalAborted"] == true {
            let signal = CancellationToken::new();
            signal.cancel();
            signal
        } else {
            self.signal()
        };
        source(
            serde_json::from_value(req).unwrap(),
            ActionContext {
                request_id: "action".into(),
                signal,
            },
        )
    }
    async fn search(&self, scope: &str, query: &str) {
        self.action(
            &self.view(),
            "search",
            &json!({"values":{"query":query,"scope":scope}}),
        )
        .await
        .unwrap();
        self.settled().await;
    }
    async fn detail(&self) {
        let view = self.view();
        self.action(&view, "detail", &json!({"itemId":view["items"][0]["id"]}))
            .await
            .unwrap();
    }
}
fn has_action(view: &Value, name: &str) -> bool {
    rows(&view["actions"]).iter().any(|a| a["id"] == name)
}
fn message(result: Result<()>) -> Value {
    json!(result.err())
}

#[tokio::test]
async fn registration_requires_only_read_only_history() {
    let reg = &oracle()["registration"];
    let missing = Runner::default()
        .load(&PromptHistoryExtension, &[], binding())
        .await
        .unwrap();
    let LoadResult::MissingService(key) = missing else {
        panic!("missing service was accepted")
    };
    assert_eq!(
        format!("Required service {key} has no configured provider."),
        s(&reg["missing"]["error"])
    );
    let req = PromptHistoryExtension.service_requirements();
    assert_eq!(
        json!(
            req.required
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
        ),
        reg["required"]
    );
    assert!(req.optional.is_empty());
    assert!(PromptHistoryExtension.config_definition().is_none());
    same(&json!(PROMPT_HISTORY_HINT), &reg["hint"]);
    same(&json!(PROMPT_HISTORY_SCOPES), &reg["scopes"]);
    for (name, direct) in [("default", false), ("named", true)] {
        let binding = binding();
        let mut runner = Runner::default();
        let loaded = if direct {
            let host = Arc::new(crate::Scans {
                input: &oracle()["scans"][0]["input"],
                calls: Mutex::default(),
            });
            let extension = create_prompt_history_extension(host);
            assert!(extension.service_requirements().required.is_empty());
            runner.load(&extension, &[], binding).await.unwrap()
        } else {
            binding
                .services
                .set(&SESSIONS_HISTORY_SERVICE, Arc::new(EmptyHistory))
                .unwrap();
            runner
                .load(&PromptHistoryExtension, &[], binding)
                .await
                .unwrap()
        };
        assert!(matches!(loaded, LoadResult::Loaded));
        let commands = runner
            .commands()
            .into_iter()
            .map(|c| json!([c.invocation_name, c.command.description]))
            .collect::<Vec<_>>();
        let shortcuts = runner
            .shortcuts(&Default::default())
            .keys
            .into_iter()
            .map(|(key, (_, shortcut))| json!([key, shortcut.description]))
            .collect::<Vec<_>>();
        same(&json!(commands), &reg[name]["commands"]);
        same(&json!(shortcuts), &reg[name]["shortcuts"]);
        assert!(runner.has_handlers::<SessionShutdown>());
        assert!(runner.tools().is_empty());
        assert!(runner.capabilities().is_empty());
    }
}

fn normalize(value: &Value, id: &str) -> Value {
    match value {
        Value::Array(children) => json!(
            children
                .iter()
                .map(|v| normalize(v, id))
                .collect::<Vec<_>>()
        ),
        Value::Object(object) => Value::Object(
            object
                .iter()
                .map(|(k, v)| {
                    let data = if k == "markdown" && s(v).len() > 256 {
                        json!({"bytes":s(v).len(),"sha256":digest(s(v))})
                    } else {
                        normalize(v, id)
                    };
                    (k.clone(), data)
                })
                .collect(),
        ),
        Value::String(value) => value
            .strip_prefix(id)
            .map_or_else(|| json!(value), |tail| json!(format!("$VIEW{tail}"))),
        _ => value.clone(),
    }
}
fn calls_of(calls: &[Value], method: &str) -> Value {
    json!(
        calls
            .iter()
            .filter(|row| row[0] == method)
            .collect::<Vec<_>>()
    )
}

#[tokio::test]
async fn portable_view_document_and_action_transcript() {
    let case = &oracle()["ui"]["flow"];
    let f = Fixture::new(
        rows(&case["live"]),
        rows(&case["saved"]),
        None,
        None,
        false,
        false,
    )
    .await;
    f.open(None).await.unwrap();
    f.settled().await;
    same(
        &message(f.open(Some("ctrl+r")).await),
        &case["duplicateOpen"],
    );
    let old = f.view();
    f.set_entries(rows(&case["fresh"]).to_vec());
    f.search("session", "").await;
    let mut invalid = Vec::new();
    for row in rows(&case["invalidActions"]) {
        let current = if row[1]["stale"] == true {
            old.clone()
        } else {
            f.view()
        };
        invalid.push(message(f.action(&current, s(&row[0]), &row[1]).await));
    }
    same(&json!(invalid), &case["invalid"]);
    f.detail().await;
    f.action(&f.doc(), "back", &json!({})).await.unwrap();
    f.search("project", "").await;
    f.search("all", "").await;
    f.search("all", "ndl oth").await;
    f.set_entries(vec![entry("long", &materialize(&case["long"]))]);
    f.search("session", "").await;
    f.detail().await;
    while has_action(&f.doc(), "next") {
        f.action(&f.doc(), "next", &json!({})).await.unwrap();
    }
    f.action(&f.doc(), "previous", &json!({})).await.unwrap();
    f.action(&f.doc(), "back", &json!({})).await.unwrap();
    f.action(&f.view(), "close", &json!({})).await.unwrap();
    let view = f.view();
    same(
        &message(
            f.action(&view, "detail", &json!({"itemId":view["items"][0]["id"]}))
                .await,
        ),
        &case["afterClose"],
    );
    assert!(f.shutdown().await.is_null());
    let trace = json!(*f.ui.trace.lock().unwrap());
    let id = s(&old["id"]);
    let uuid = id
        .strip_prefix("prompt-history-")
        .unwrap()
        .parse::<uuid::Uuid>()
        .unwrap();
    assert_eq!(uuid.get_version_num(), 7);
    same(&normalize(&trace, id), &case["history"]);
    same(&f.closed(), &case["closed"]);
    let calls = f.provider.calls.lock().unwrap();
    for method in ["list", "checkpoint", "history"] {
        same(
            &calls_of(&calls, method),
            &calls_of(rows(&case["calls"]), method),
        );
    }
}

#[tokio::test]
async fn portable_batch_progress_and_result_bound() {
    let live = rows(&oracle()["ui"]["flow"]["live"]);
    for case in rows(&oracle()["ui"]["progress"]) {
        let f = Fixture::new(live, rows(&case["saved"]), None, None, false, false).await;
        f.open(Some("super+r")).await.unwrap();
        f.settled().await;
        f.search("all", "").await;
        assert!(f.shutdown().await.is_null());
        same(&f.titles(), &case["titles"]);
        assert_eq!(
            rows(&calls_of(&f.provider.calls.lock().unwrap(), "history")).len(),
            n(&case["readCount"])
        );
    }
}

#[tokio::test]
async fn cancel_supersede_and_shutdown_join_inflight_batch() {
    let live = rows(&oracle()["ui"]["flow"]["live"]);
    for case in rows(&oracle()["ui"]["races"]) {
        let gate = Gate::new(4);
        let f = Fixture::new(
            live,
            rows(&case["saved"]),
            Some(gate.clone()),
            None,
            false,
            false,
        )
        .await;
        f.open(None).await.unwrap();
        f.settled().await;
        f.action(
            &f.view(),
            "search",
            &json!({"values":{"query":"","scope":"all"}}),
        )
        .await
        .unwrap();
        gate.entered.notified().await;
        if case["cancel"] == true {
            f.action(&f.view(), "cancel-search", &json!({}))
                .await
                .unwrap();
            f.search("session", "").await;
        }
        let past = f.clone();
        let shutdown = tokio::spawn(async move { past.shutdown().await });
        f.signal().cancelled().await;
        same(
            &json!({"done":shutdown.is_finished(),"closed":f.closed()}),
            &case["whileBlocked"],
        );
        gate.release();
        assert!(shutdown.await.unwrap().is_null());
        same(&f.titles(), &case["titles"]);
        same(
            &calls_of(&f.provider.calls.lock().unwrap(), "history"),
            &case["calls"],
        );
        same(&f.closed(), &case["closed"]);
    }
}

#[tokio::test]
async fn queued_action_uses_latest_revision() {
    let case = &oracle()["ui"]["queued"];
    let f = Fixture::new(
        rows(&oracle()["ui"]["flow"]["live"]),
        &[],
        None,
        None,
        false,
        false,
    )
    .await;
    f.open(None).await.unwrap();
    f.settled().await;
    let gate = Gate::new(1);
    *f.ui.pause_update.lock().unwrap() = Some(gate.clone());
    let before = f.view();
    let first = tokio::spawn(f.action(
        &before,
        "search",
        &json!({"values":{"query":"hello","scope":"session"}}),
    ));
    gate.entered.notified().await;
    let mut second = f.action(
        &before,
        "search",
        &json!({"values":{"query":"","scope":"all"}}),
    );
    assert!(futures::poll!(&mut second).is_pending());
    gate.release();
    first.await.unwrap().unwrap();
    same(&message(second.await), &case["rejected"]);
    f.settled().await;
    assert!(f.shutdown().await.is_null());
    same(&json!(*f.provider.calls.lock().unwrap()), &case["calls"]);
}

#[tokio::test]
async fn late_handle_is_closed_and_cleanup_failure_is_retained() {
    let ui = &oracle()["ui"];
    let live = rows(&ui["flow"]["live"]);
    for case in rows(&ui["late"]) {
        let gate = Gate::new(1);
        let f = Fixture::new(
            live,
            &[],
            None,
            Some(gate.clone()),
            false,
            case["direct"] == true,
        )
        .await;
        let opening = tokio::spawn({
            let f = f.clone();
            async move { f.open(None).await }
        });
        gate.entered.notified().await;
        let shutdown = tokio::spawn({
            let f = f.clone();
            async move { f.shutdown().await }
        });
        f.signal().cancelled().await;
        assert!(!shutdown.is_finished());
        gate.release();
        same(&message(opening.await.unwrap()), &case["error"]);
        same(&shutdown.await.unwrap(), &case["shutdown"]);
        same(&f.closed(), &case["closed"]);
    }
    let f = Fixture::new(live, &[], None, None, true, false).await;
    f.open(None).await.unwrap();
    f.settled().await;
    same(
        &json!([f.shutdown().await, f.shutdown().await]),
        &ui["cleanup"],
    );
}
