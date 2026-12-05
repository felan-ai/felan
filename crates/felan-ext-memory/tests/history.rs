#![cfg(unix)]

use std::{
    fs::{self, File, FileTimes},
    io::ErrorKind,
    os::unix::fs::symlink,
    path::{Path, PathBuf},
    process::Command,
    sync::{Arc, Mutex},
    time::{Duration, UNIX_EPOCH},
};

use async_trait::async_trait;
use felan_agent::CancellationToken;
use felan_ext_memory::local::{
    history::{
        MemoryHistoryOptions, list_local_session_history, read_memory_history_snapshot,
        safe_memory_text,
    },
    transcript_pages::memory_transcript_pages,
    ui::MemoryHistoryView,
};
use felan_extension::{
    Result,
    services::{
        Checkpoint, HistoryInfo, HistoryPage, HistoryScope, HistoryState, Page, PageOptions,
        Revision, SessionRef, SessionResult, SessionsHistory,
    },
    ui::{
        ActionContext, Audience, ElementHandle, ExtensionUi, PresentOptions, RequestOptions,
        UiActionSource, UiForm, UiRequestResult, UiStatus, UiStatusSeverity,
    },
};
use felan_runtime::{HostAgentRuntime, HostAgentRuntimeOptions, PathAccess};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::sync::mpsc;

fn prefix() -> tempfile::TempDir {
    tempfile::Builder::new()
        .prefix("felan-memory-history-")
        .tempdir_in("/tmp")
        .unwrap()
}

fn rewrite(raw: &str, paths: &[(&str, &str)], keys: &[(&str, &str)]) -> String {
    paths
        .iter()
        .chain(keys)
        .fold(raw.to_owned(), |text, &(from, to)| text.replace(from, to))
}

fn walk(value: &Value, string: &impl Fn(&str) -> String, expand: bool) -> Value {
    if expand && let Some(repeat) = value.get("$repeat") {
        return json!(
            repeat[0]
                .as_str()
                .unwrap()
                .repeat(repeat[1].as_u64().unwrap() as usize)
        );
    }
    match value {
        Value::String(s) => json!(string(s)),
        Value::Array(values) => Value::Array(
            values
                .iter()
                .map(|value| walk(value, string, expand))
                .collect(),
        ),
        Value::Object(fields) => Value::Object(
            fields
                .iter()
                .map(|(key, value)| (key.to_owned(), walk(value, string, expand)))
                .collect(),
        ),
        _ => value.clone(),
    }
}

fn digest(value: &Value) -> String {
    hex::encode(Sha256::digest(felan_json::to_string(value)))
}

fn write(path: &Path, text: impl AsRef<[u8]>) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

struct Fixture {
    _dir: tempfile::TempDir,
    root: String,
    cwd: PathBuf,
    agent_dir: PathBuf,
    session_dir: PathBuf,
    workspace_key: String,
    other_key: String,
    input: Value,
    expanded: Value,
    runtime: Arc<HostAgentRuntime>,
    sessions: Arc<Sessions>,
}

impl Fixture {
    fn new() -> Self {
        let dir = prefix();
        let canonical = dir.path().canonicalize().unwrap();
        let root = canonical.to_str().unwrap().to_owned();
        let cwd = canonical.join("workspace");
        let other = canonical.join("other");
        let agent_dir = canonical.join("agent");
        let session_dir = canonical.join("sessions");
        for path in [&cwd, &other, &agent_dir] {
            fs::create_dir_all(path).unwrap();
        }
        let workspace_key = hex::encode(Sha256::digest(cwd.to_str().unwrap()));
        let other_key = hex::encode(Sha256::digest(other.to_str().unwrap()));
        let input = felan_json::parse(include_str!("history.json")).unwrap();
        let expanded = walk(
            &input,
            &|s| {
                rewrite(
                    s,
                    &[("$ROOT", &root)],
                    &[
                        ("$WORKSPACE_KEY", &workspace_key),
                        ("$OTHER_KEY", &other_key),
                    ],
                )
            },
            true,
        );
        for file in expanded["inputs"].as_array().unwrap() {
            let path = path(&file["path"]);
            let mut lines = file["entries"]
                .as_array()
                .unwrap()
                .iter()
                .map(|v| {
                    v.as_str()
                        .map_or_else(|| felan_json::to_string(v), str::to_owned)
                })
                .collect::<Vec<_>>()
                .join("\n");
            lines.push('\n');
            if let Some(tail) = file["tail"].as_u64() {
                lines.push_str(&"{".repeat(tail as usize));
            }
            write(path, lines);
            let modified = UNIX_EPOCH + Duration::from_millis(file["modifiedAt"].as_u64().unwrap());
            File::open(path)
                .unwrap()
                .set_times(FileTimes::new().set_modified(modified))
                .unwrap();
            let manifest = self::path(&file["manifestPath"]);
            if let Some(text) = file["malformedManifest"].as_str() {
                write(manifest, text);
            }
            if let Some(value) = file.get("manifest") {
                write(manifest, felan_json::to_string(value));
            }
        }
        for special in expanded["specials"].as_array().unwrap() {
            if let Some(link) = special.get("link") {
                symlink(path(&special["target"]), path(link)).unwrap();
            } else {
                assert!(
                    Command::new("mkfifo")
                        .arg(path(&special["fifo"]))
                        .status()
                        .unwrap()
                        .success()
                );
            }
        }
        let mut options = HostAgentRuntimeOptions::new(&session_dir, &agent_dir);
        options.path_access = PathAccess::Host;
        options.agent_dir = Some(agent_dir.clone());
        let runtime = Arc::new(HostAgentRuntime::new(&cwd, options).unwrap());
        let sessions = Arc::new(Sessions {
            cwd: cwd.to_string_lossy().into_owned(),
            calls: Mutex::new(Vec::new()),
        });
        Self {
            _dir: dir,
            root,
            cwd,
            agent_dir,
            session_dir,
            workspace_key,
            other_key,
            input,
            expanded,
            runtime,
            sessions,
        }
    }

    fn normalize(&self, value: &Value) -> Value {
        walk(
            value,
            &|s| {
                rewrite(
                    s,
                    &[(&self.root, "$ROOT")],
                    &[
                        (&self.workspace_key, "$WORKSPACE_KEY"),
                        (&self.other_key, "$OTHER_KEY"),
                    ],
                )
            },
            false,
        )
    }

    fn options<'a>(&'a self, variant: &'a Value) -> MemoryHistoryOptions<'a> {
        MemoryHistoryOptions {
            cwd: &self.cwd,
            agent_dir: &self.agent_dir,
            session_dir: variant.get("sessionDir").map_or(&self.session_dir, path),
            memory_only: variant["memoryOnly"] == true,
            memory_limit: variant["memoryLimit"].as_u64().map(|v| v as usize),
        }
    }
}

fn path(v: &Value) -> &Path {
    Path::new(v.as_str().unwrap())
}

struct Sessions {
    cwd: String,
    calls: Mutex<Vec<(String, Option<String>)>>,
}

#[async_trait]
impl SessionsHistory for Sessions {
    fn current(&self) -> SessionRef {
        SessionRef {
            id: "current".into(),
            root: "current".into(),
            parent: None,
        }
    }
    async fn list(
        &self,
        scope: HistoryScope,
        options: PageOptions,
    ) -> SessionResult<Page<HistoryInfo>> {
        let scope = match scope {
            HistoryScope::Root => "root",
            HistoryScope::Project => "project",
            HistoryScope::Visible => "visible",
        };
        let id = format!("{scope}-{}", options.cursor.as_deref().unwrap_or("first"));
        self.calls
            .lock()
            .unwrap()
            .push((scope.into(), options.cursor.clone()));
        Ok(Page {
            items: vec![HistoryInfo {
                session: SessionRef {
                    id: id.clone(),
                    root: id.clone(),
                    parent: None,
                },
                cwd: self.cwd.clone(),
                title: id,
                updated_at: 1_772_600_767_345,
                state: HistoryState::Closed,
                diagnostic: None,
            }],
            next_cursor: options.cursor.is_none().then(|| "second".into()),
        })
    }
    async fn history(
        &self,
        _: &str,
        _: Option<&Revision>,
        _: PageOptions,
    ) -> SessionResult<HistoryPage> {
        unreachable!()
    }
    async fn checkpoint(
        &self,
        _: &str,
        _: Option<&CancellationToken>,
    ) -> SessionResult<Checkpoint> {
        unreachable!()
    }
}

#[test]
#[cfg_attr(not(feature = "migration"), ignore = "needs the TypeScript original")]
fn history_node_recording_is_current() {
    match Command::new("node")
        .arg(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/history-oracle.mjs"
        ))
        .output()
    {
        Ok(result) if result.status.code() == Some(77) => {
            eprintln!("{}", String::from_utf8_lossy(&result.stdout))
        }
        Ok(result) => {
            assert!(
                result.status.success(),
                "{}",
                String::from_utf8_lossy(&result.stderr)
            );
            eprint!("{}", String::from_utf8_lossy(&result.stdout));
        }
        Err(error) if error.kind() == ErrorKind::NotFound => {
            eprintln!("SKIP: node missing; Rust replays history.json")
        }
        Err(error) => panic!("Node memory history oracle: {error}"),
    }
}

#[tokio::test]
async fn retained_catalog_and_previews_match_typescript() {
    let fixture = Fixture::new();
    let runtime = fixture.runtime.as_ref();
    let sessions = fixture.sessions.as_ref();
    for (index, case) in fixture.expanded["catalog"]
        .as_array()
        .unwrap()
        .iter()
        .enumerate()
    {
        let history =
            list_local_session_history(runtime, sessions, fixture.options(&case["variant"]))
                .await
                .unwrap();
        let mut memory = Vec::new();
        for row in &history.memory_sessions {
            let mut v = serde_json::to_value(row.as_ref()).unwrap();
            let all = v
                .as_object_mut()
                .unwrap()
                .shift_remove("allMessagesText")
                .unwrap();
            v["allMessagesTextDigest"] = json!(digest(&fixture.normalize(&all)));
            memory.push(v);
        }
        let observed = json!({
            "current":history.current_sessions.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(),
            "all":history.all_sessions.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(),
            "memory":memory, "truncated":history.memory_sessions_truncated,
        });
        assert_eq!(
            fixture.normalize(&observed),
            fixture.input["catalog"][index]["expected"],
            "catalog variant {index}"
        );
    }
    let history = list_local_session_history(runtime, sessions, fixture.options(&Value::Null))
        .await
        .unwrap();
    assert_eq!(sessions.calls.lock().unwrap().len(), 16);
    let mutations = &fixture.expanded["mutations"];
    fs::remove_file(path(&mutations["delete"])).unwrap();
    write(
        path(&mutations["replace"]["path"]),
        format!(
            "{}\n",
            felan_json::to_string(&mutations["replace"]["header"])
        ),
    );
    for expected in fixture.input["previews"].as_array().unwrap() {
        let run = history
            .memory_sessions
            .iter()
            .find(|r| expected["id"] == r.session.id)
            .unwrap();
        let before = fs::read(&run.session.path).ok();
        let snapshot = read_memory_history_snapshot(runtime, run.clone())
            .await
            .unwrap();
        let unchanged = before == fs::read(&run.session.path).ok();
        let mut actual = serde_json::to_value(&snapshot).unwrap();
        actual.as_object_mut().unwrap().shift_remove("session");
        assert_eq!(
            fixture.normalize(&actual),
            expected["snapshot"],
            "preview {}",
            run.session.id
        );
        assert_eq!(
            json!(unchanged),
            expected["unchanged"],
            "preview changed {}",
            run.session.id
        );
        let pages = memory_transcript_pages(snapshot);
        assert_eq!(
            fixture.normalize(&serde_json::to_value(&pages).unwrap()),
            expected["pages"],
            "pages {}",
            run.session.id
        );
    }
    let diagnostic = &fixture.input["diagnostic"];
    assert_eq!(
        json!(safe_memory_text(diagnostic["error"].as_str().unwrap())),
        diagnostic["safe"]
    );
}

struct TestUi {
    tx: mpsc::UnboundedSender<(Value, PresentOptions)>,
    closed: Arc<Mutex<Vec<String>>>,
    notices: Mutex<Vec<(UiStatusSeverity, String)>>,
}

struct Handle {
    id: String,
    closed: Arc<Mutex<Vec<String>>>,
}

#[async_trait]
impl ElementHandle for Handle {
    async fn update(&self, _: UiActionSource) -> Result<()> {
        unreachable!()
    }
    async fn close(&self) -> Result<()> {
        self.closed.lock().unwrap().push(self.id.clone());
        Ok(())
    }
}

#[async_trait]
impl ExtensionUi for TestUi {
    fn can_request(&self, _: &UiForm, _: Option<Audience>) -> bool {
        false
    }
    async fn notify(&self, level: UiStatusSeverity, message: &str) -> Result<()> {
        self.notices
            .lock()
            .unwrap()
            .push((level, message.to_owned()));
        Ok(())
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
        element: Value,
        options: PresentOptions,
    ) -> Result<Arc<dyn ElementHandle>> {
        felan_protocol::wire::parse_ui_presentation(&element).map_err(|e| e.message)?;
        let id = element["id"].as_str().unwrap().to_owned();
        self.tx
            .send((element, options))
            .map_err(|e| e.to_string())?;
        Ok(Arc::new(Handle {
            id,
            closed: self.closed.clone(),
        }))
    }
}

fn make_ui(
    fixture: &Fixture,
) -> (
    Arc<MemoryHistoryView>,
    Arc<TestUi>,
    mpsc::UnboundedReceiver<(Value, PresentOptions)>,
) {
    let (tx, rx) = mpsc::unbounded_channel();
    let ui = Arc::new(TestUi {
        tx,
        closed: Default::default(),
        notices: Default::default(),
    });
    let view = Arc::new(MemoryHistoryView::new(
        fixture.runtime.clone(),
        fixture.sessions.clone(),
        ui.clone(),
        fixture.agent_dir.clone(),
    ));
    (view, ui, rx)
}

#[tokio::test]
async fn memory_history_views_and_actions_match_typescript() {
    let fixture = Fixture::new();
    for case in fixture.input["ui"].as_array().unwrap() {
        let (view, ui, mut rx) = make_ui(&fixture);
        let session_dir = PathBuf::from(
            case["dir"]
                .as_str()
                .unwrap()
                .replace("$ROOT", &fixture.root),
        );
        let work = {
            let cwd = fixture.cwd.clone();
            tokio::spawn(async move { view.show_history(cwd, session_dir, "status fixture").await })
        };
        let expected = case["screens"].as_array().unwrap();
        for (index, step) in case["actions"].as_array().unwrap().iter().enumerate() {
            let (mut element, options) = tokio::select! {
                value = rx.recv() => value.expect("missing UI presentation"),
                _ = tokio::time::sleep(Duration::from_secs(30)) => panic!("missing UI presentation at action {index}"),
            };
            let mut action = json!({"elementId":element["id"],"revision":element["revision"],"actionId":step["id"],
                "outcome":if step["id"] == "close" { "cancel" } else { "submit" },"values":{}});
            if let Some(item) = step["item"].as_u64() {
                action["itemId"] = element["items"][item as usize]["id"].clone();
            }
            if let Some(query) = step.get("query") {
                action["values"]["query"] = query.clone();
            }
            let action =
                felan_protocol::validate_ui_action(&element, &action).expect("unexpected action");
            element["id"] = json!("$ELEMENT");
            if let Some(items) = element.get_mut("items").and_then(Value::as_array_mut) {
                for (i, item) in items.iter_mut().enumerate() {
                    item["id"] = json!(format!("$ITEM{i}"));
                }
            }
            if element["kind"] == "document" {
                let data = &element["hint"]["data"];
                assert!(felan_json::to_string(data).len() < 128 * 1024);
                let rows = data["transcript"]["messages"].as_array().unwrap();
                for (i, item) in rows
                    .iter()
                    .enumerate()
                    .filter(|(_, row)| row["role"] == "toolResult")
                {
                    assert!(i > 0);
                    let caller = &rows[i - 1];
                    assert_eq!(caller["role"], "assistant");
                    assert_eq!(caller["content"][1]["id"], item["toolCallId"]);
                }
                element["markdown"] = json!(digest(&fixture.normalize(&element["markdown"])));
                element["hint"]["data"] =
                    json!(digest(&fixture.normalize(&element["hint"]["data"])));
            }
            let normalized = fixture.normalize(&element);
            let observed = if element["kind"] == "document" {
                normalized
            } else {
                json!(digest(&normalized))
            };
            assert_eq!(observed, expected[index], "{} step {index}", case["name"]);
            options.on_action.unwrap()(
                action,
                ActionContext {
                    request_id: format!("step-{index}"),
                    signal: CancellationToken::new(),
                },
            )
            .await
            .unwrap();
        }
        work.await.unwrap().unwrap();
        assert_eq!(json!(ui.closed.lock().unwrap().len()), case["closes"]);
        assert!(ui.notices.lock().unwrap().is_empty());
    }
    assert!(fixture.sessions.calls.lock().unwrap().is_empty());
}

#[tokio::test]
async fn history_rejects_duplicate_and_shutdown_closes_pending_view() {
    let fixture = Fixture::new();
    let (view, ui, mut rx) = make_ui(&fixture);
    let opening = {
        let view = view.clone();
        let cwd = fixture.cwd.clone();
        let session_dir = fixture.session_dir.clone();
        tokio::spawn(async move { view.show_history(cwd, session_dir, "status fixture").await })
    };
    let (element, options) = tokio::time::timeout(Duration::from_secs(30), rx.recv())
        .await
        .unwrap()
        .unwrap();
    view.show_history(
        fixture.cwd.clone(),
        fixture.session_dir.clone(),
        "status fixture",
    )
    .await
    .unwrap();
    assert_eq!(
        ui.notices.lock().unwrap().as_slice(),
        &[(
            UiStatusSeverity::Warning,
            "A memory view is already open for this session.".into()
        )]
    );
    view.shutdown().await;
    assert!(options.signal.unwrap().is_cancelled());
    opening.await.unwrap().unwrap();
    assert_eq!(
        ui.closed.lock().unwrap().as_slice(),
        &[element["id"].as_str().unwrap()]
    );
    assert!(rx.try_recv().is_err());
}
