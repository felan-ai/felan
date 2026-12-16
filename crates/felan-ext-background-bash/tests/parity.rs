#![cfg(unix)]
#[path = "support/runtime.rs"]
mod runtime;
use async_trait::async_trait;
use felan_ext_background_bash::BackgroundBashExtension;
use felan_ext_background_bash::{
    BackgroundBashManager, data, inspect_background_bash_runtime, normalize_background_command,
    supports_background_bash_model, valid_id, workspace_key,
};
use felan_extension::ui::*;
use felan_extension::{hooks::*, *};
use felan_models::Model;
use felan_runtime::AgentRuntime;
use felan_runtime::{CancellationToken, HostAgentRuntime, HostAgentRuntimeOptions};
use runtime::{Runtime, WriteGate};
use serde_json::{Value, json};
use std::{
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{Arc, Mutex},
    time::Duration,
};
use tempfile::TempDir;

#[derive(Default, Clone)]
struct TestUi(Arc<Mutex<std::collections::BTreeMap<String, UiRow>>>);
struct UiRow {
    element: Value,
    action: OnAction,
    closed: bool,
}
struct Handle(TestUi, String);
#[async_trait]
impl ElementHandle for Handle {
    async fn update(&self, v: UiActionSource) -> Result<()> {
        self.0.0.lock().unwrap().get_mut(&self.1).unwrap().element = json!(v);
        Ok(())
    }
    async fn close(&self) -> Result<()> {
        self.0.0.lock().unwrap().get_mut(&self.1).unwrap().closed = true;
        Ok(())
    }
}
#[async_trait]
impl ExtensionUi for TestUi {
    fn can_request(&self, _: &UiForm, _: Option<Audience>) -> bool {
        false
    }
    async fn notify(&self, _: UiStatusSeverity, _: &str) -> Result<()> {
        Ok(())
    }
    async fn status(&self, _: UiStatus) -> Result<()> {
        Ok(())
    }
    async fn remove_status(&self, _: &str) -> Result<()> {
        Ok(())
    }
    async fn request(&self, _: UiForm, _: RequestOptions) -> Result<UiRequestResult> {
        Err("unused".into())
    }
    async fn present(
        &self,
        element: UiActionSource,
        opts: PresentOptions,
    ) -> Result<Arc<dyn ElementHandle>> {
        let element = json!(element);
        let kind = element["kind"].as_str().unwrap().to_string();
        self.0.lock().unwrap().insert(
            kind.clone(),
            UiRow {
                element,
                action: opts.on_action.unwrap(),
                closed: false,
            },
        );
        Ok(Arc::new(Handle(self.clone(), kind)))
    }
}

#[derive(Default)]
struct Host {
    active: Mutex<Vec<String>>,
    messages: Mutex<Vec<Value>>,
}
#[async_trait]
impl HostActions for Host {
    fn context(&self) -> ExtensionContext {
        ExtensionContext {
            session_id: "session-1".into(),
            ..Default::default()
        }
    }
    fn send_message(&self, m: CustomMessage, o: MessageOptions) -> Result<()> {
        self.messages.lock().unwrap().push(json!({"m":m,"o":{"triggerTurn":o.trigger_turn,"deliverAs":match o.deliver_as {Some(Delivery::Steer)=>"steer",Some(Delivery::FollowUp)=>"followUp",_=>"nextTurn"}}}));
        Ok(())
    }
    fn get_active_tools(&self) -> Result<Vec<String>> {
        Ok(self.active.lock().unwrap().clone())
    }
    fn set_active_tools(&self, n: Vec<String>) -> Result<()> {
        *self.active.lock().unwrap() = n;
        Ok(())
    }
    fn refresh_tools(&self) -> Result<()> {
        Ok(())
    }
    async fn set_model(&self, _: Model, _: bool) -> Result<bool> {
        Ok(false)
    }
    fn set_thinking_level(&self, _: &str, _: bool) -> Result<()> {
        Ok(())
    }
}
struct Fixture {
    _dir: Arc<TempDir>,
    rt: Arc<Runtime>,
    ui: TestUi,
    r: Runner,
    h: Arc<Host>,
}
impl Fixture {
    async fn new() -> Self {
        let dir = tempfile::Builder::new()
            .prefix("felan-bash-port-")
            .tempdir_in("/tmp")
            .unwrap();
        Self::load(Arc::new(dir)).await
    }
    async fn load(dir: Arc<TempDir>) -> Self {
        let root = dir.path().canonicalize().unwrap();
        let cwd = root.join("workspace");
        std::fs::create_dir_all(&cwd).unwrap();
        for name in ["session", "agent"] {
            std::fs::create_dir_all(dir.path().join(name)).unwrap();
        }
        let rt = Arc::new(Runtime::new(
            HostAgentRuntime::new(
                cwd,
                HostAgentRuntimeOptions::new(root.join("session"), root.join("agent")),
            )
            .unwrap(),
        ));
        let mut r = Runner::new(|e| panic!("{}: {}", e.event, e.error));
        let h = Arc::new(Host::default());
        let ui = TestUi::default();
        let mut binding = Binding::new(rt.clone(), h.clone());
        binding.ui = Arc::new(ui.clone());
        r.load(&BackgroundBashExtension, &[], binding)
            .await
            .unwrap();
        r.notify(
            &mut SessionStart {
                reason: StartReason::Startup,
                previous_session_file: None,
            },
            &h.context(),
        )
        .await;
        Self {
            _dir: dir,
            rt,
            ui,
            r,
            h,
        }
    }
    async fn call(&self, name: &str, a: Value) -> Value {
        let tool = &self.r.tools()[name].tool;
        match tool
            .execute("case", a, &CancellationToken::new(), &|_| {})
            .await
        {
            Ok(m) => Value::Object(m),
            Err(e) => json!({"error":e}),
        }
    }
    async fn step(&mut self, name: &str, a: Value) -> Result<Value> {
        let m = BackgroundBashManager::new(self.rt.clone());
        let cwd = self.rt.cwd();
        let jobs = self
            ._dir
            .path()
            .join("session/background-bash")
            .join(workspace_key(cwd))
            .join("jobs");
        let id = a["id"].as_str().unwrap_or_default();
        let string = |k: &str| a[k].as_str().unwrap();
        match name {
            "$reload" => {
                self.r
                    .notify(
                        &mut SessionShutdown {
                            reason: if a["reason"] == "shutdown" {
                                ShutdownReason::Quit
                            } else {
                                ShutdownReason::Reload
                            },
                            target_session_file: None,
                        },
                        &self.h.context(),
                    )
                    .await;
                self.r = Runner::new(|e| panic!("{}: {}", e.event, e.error));
                self.h.messages.lock().unwrap().clear();
                *self.h.active.lock().unwrap() = vec!["bash".into()];
                let mut binding = Binding::new(self.rt.clone(), self.h.clone());
                binding.ui = Arc::new(self.ui.clone());
                let config = a["config"].as_object().map(|o| config::ConfigOverride {
                    extension_id: "backgroundBash".into(),
                    values: o.clone(),
                    source: "fixture".into(),
                });
                self.r
                    .load(&BackgroundBashExtension, config.as_slice(), binding)
                    .await?;
                self.r
                    .notify(
                        &mut SessionStart {
                            reason: StartReason::Reload,
                            previous_session_file: None,
                        },
                        &self.h.context(),
                    )
                    .await;
                Ok(json!(self.r.tools().keys().collect::<Vec<_>>()))
            }
            "$passive" => {
                use std::sync::atomic::Ordering::Relaxed;
                let prev = self.rt.passive_calls.load(Relaxed);
                let fg = self.rt.calls.load(Relaxed);
                let end = tokio::time::Instant::now() + std::time::Duration::from_secs(10);
                while self.rt.passive_calls.load(Relaxed) == prev
                    && tokio::time::Instant::now() < end
                {
                    tokio::time::sleep(std::time::Duration::from_millis(20)).await;
                }
                Ok(
                    json!({"polled":self.rt.passive_calls.load(Relaxed)>prev,"active":self.rt.calls.load(Relaxed)!=fg}),
                )
            }
            "$fault" => {
                *self.rt.fault.lock().unwrap() = a;
                Ok(Value::Null)
            }
            "$reset" => {
                self.rt.reset();
                Ok(Value::Null)
            }
            "$budget" => Ok(self.rt.budget()),
            "$seed" => {
                for row in a["rows"].as_array().unwrap() {
                    let id = row["id"].as_str().unwrap();
                    assert!(valid_id(id));
                    let dir = jobs.join(id);
                    std::fs::create_dir_all(&dir).unwrap();
                    for key in ["info", "completion", "status", "meta"] {
                        if let Some(obj) = row.get(key) {
                            let mut v = json!({"id":id});
                            v.as_object_mut()
                                .unwrap()
                                .extend(obj.as_object().unwrap().clone());
                            if v["cwd"] == "$cwd" {
                                v["cwd"] = json!(cwd)
                            }
                            std::fs::write(
                                dir.join(format!("{key}.json")),
                                felan_json::to_string(&v),
                            )
                            .unwrap();
                        }
                    }
                    if let Some(log) = row["log"].as_str() {
                        std::fs::write(dir.join("output.log"), log).unwrap()
                    }
                    if row["foreignFile"] == true {
                        std::fs::write(dir.join("unrelated"), b"keep").unwrap()
                    }
                    if row["link"] == true {
                        std::os::unix::fs::symlink(cwd, dir.join("output.log")).unwrap()
                    }
                    if row["marker"] == true {
                        let notices = jobs.parent().unwrap().join("notices");
                        std::fs::create_dir_all(&notices).unwrap();
                        std::fs::write(notices.join(id), b"").unwrap()
                    }
                }
                Ok(Value::Null)
            }
            "$screen" => {
                let mut v = json!({});
                for (k, row) in self.ui.0.lock().unwrap().iter() {
                    v[k] = if row.closed {
                        Value::Null
                    } else {
                        row.element.clone()
                    }
                }
                Ok(v)
            }
            "$remove" => {
                assert!(valid_id(id));
                std::fs::remove_dir_all(jobs.join(id)).unwrap();
                Ok(Value::Null)
            }
            "$files" => {
                let mut files: Vec<_> = std::fs::read_dir(jobs)
                    .unwrap()
                    .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
                    .collect();
                files.sort();
                Ok(json!(files))
            }
            "$get" => {
                let job = m.get(id).await.map_err(|e| e.to_string())?;
                Ok(job)
            }
            "$list" => Ok(json!(
                m.list(string("status")).await.map_err(|e| e.to_string())?
            )),
            "$sessionStart" => {
                self.r
                    .notify(
                        &mut SessionStart {
                            reason: StartReason::Resume,
                            previous_session_file: None,
                        },
                        &self.h.context(),
                    )
                    .await;
                Ok(Value::Null)
            }
            "$notice" => {
                let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(10);
                loop {
                    if let Some(msg) = self.h.messages.lock().unwrap().last() {
                        return Ok(msg.clone());
                    }
                    if tokio::time::Instant::now() > deadline {
                        return Ok(Value::Null);
                    }
                    tokio::time::sleep(std::time::Duration::from_millis(20)).await
                }
            }
            "$storeNotice" => {
                let msg = self.store_notice().await;
                self.r
                    .notify(
                        &mut MessageStart {
                            message: msg.clone(),
                        },
                        &self.h.context(),
                    )
                    .await;
                let id = msg["details"]["job"]["id"].as_str().unwrap();
                let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
                loop {
                    let value = m.get(id).await.unwrap()["info"]["notice"].clone();
                    if value != "pending" || tokio::time::Instant::now() >= deadline {
                        break Ok(value);
                    }
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
            }
            "$open" => {
                (self.r.commands()[0].command.handler)("", &self.h.context()).await?;
                Ok(self.ui.0.lock().unwrap()["view"].element.clone())
            }
            "$action" => {
                let (handler, raw) = {
                    let ui = self.ui.0.lock().unwrap();
                    let row = &ui[string("kind")];
                    let mut req = json!({"elementId":row.element["id"],"revision":row.element["revision"],"outcome":"submit","values":{}});
                    req.as_object_mut()
                        .unwrap()
                        .extend(a["request"].as_object().unwrap().clone());
                    (row.action.clone(), req)
                };
                handler(
                    serde_json::from_value(raw).unwrap(),
                    ActionContext {
                        request_id: "test".into(),
                        signal: CancellationToken::new(),
                    },
                )
                .await?;
                if a["request"]["actionId"] == "close" {
                    let end = tokio::time::Instant::now() + std::time::Duration::from_secs(10);
                    while !self.ui.0.lock().unwrap()[string("kind")].closed
                        && tokio::time::Instant::now() < end
                    {
                        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
                    }
                }
                let mut v = json!({});
                for (k, row) in self.ui.0.lock().unwrap().iter() {
                    v[k] = if row.closed {
                        Value::Null
                    } else {
                        row.element.clone()
                    };
                }
                Ok(v)
            }
            "$normalize" => {
                let cmd = string("command");
                Ok(if let Some(s) = normalize_background_command(cmd) {
                    json!({"command":s,"originalCommand":cmd,"rtkRewriteRemoved":true})
                } else {
                    json!({"command":cmd,"rtkRewriteRemoved":false})
                })
            }
            "$model" => Ok(json!(supports_background_bash_model(a.get("model")))),
            "$probe" => {
                let probe = inspect_background_bash_runtime(self.rt.as_ref()).await;
                Ok(match probe {
                    Ok(()) => json!({"available":true}),
                    Err(reason) => json!({"available":false,"reason":reason}),
                })
            }
            "$clip" => Ok(json!(data::clip_process_text(
                string("text"),
                a["max"].as_u64().unwrap() as usize
            ))),
            "$chunks" => Ok(json!(data::split_process_log(string("text")))),
            "$viewJob" => Ok(data::process_view_job(&a["job"])),
            "$request" => Ok(data::parse_process_view_request(&a["request"])?),
            "$viewAction" => Ok(data::parse_process_view_action(
                &a["action"],
                &a["request"],
            )?),
            "$awaitReady" => {
                let end = tokio::time::Instant::now() + std::time::Duration::from_secs(10);
                while !cwd.join("ready").is_file() {
                    if tokio::time::Instant::now() >= end {
                        return Err("ready file not written".into());
                    }
                    tokio::time::sleep(std::time::Duration::from_millis(5)).await;
                }
                Ok(Value::Null)
            }
            "$release" => {
                std::fs::write(cwd.join("release"), b"").unwrap();
                Ok(Value::Null)
            }
            "$cancelRunning" => {
                let token = CancellationToken::new();
                let c = token.clone();
                let dir = cwd.to_path_buf();
                let task = tokio::spawn(async move {
                    let end = tokio::time::Instant::now() + std::time::Duration::from_secs(10);
                    while !dir.join("ready").is_file() && tokio::time::Instant::now() < end {
                        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
                    }
                    c.cancel()
                });
                let value = self.r.tools()["bash"]
                    .tool
                    .execute("case", a, &token, &|_| {})
                    .await;
                task.await.unwrap();
                let _ = std::fs::remove_file(cwd.join("ready"));
                value.map(Value::Object)
            }
            "$cancelled" => {
                let t = CancellationToken::new();
                t.cancel();
                self.r.tools()["bash"]
                    .tool
                    .execute("case", a, &t, &|_| {})
                    .await
                    .map(Value::Object)
            }
            _ => Ok(self.call(name, a).await),
        }
    }
    async fn store_notice(&self) -> Value {
        let mut message = self.h.messages.lock().unwrap().last().unwrap()["m"].clone();
        message["role"] = json!("custom");
        self.r
            .message_end(
                MessageEnd {
                    message: message.clone(),
                },
                &self.h.context(),
            )
            .await;
        message
    }
    async fn shutdown(&self) {
        self.r
            .notify(
                &mut SessionShutdown {
                    reason: ShutdownReason::Quit,
                    target_session_file: None,
                },
                &self.h.context(),
            )
            .await;
    }
}
fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}
fn oracle(mode: &str, input: &Value) -> Option<Value> {
    if !root()
        .join("original/packages/ext-background-bash/dist/index.js")
        .is_file()
        || Command::new("node").arg("--version").output().is_err()
    {
        eprintln!(
            "Skipping live TypeScript comparison: node or built ext-background-bash/dist is missing."
        );
        return None;
    }
    let mut child = Command::new("node")
        .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/reference.mjs"))
        .arg(mode)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(felan_json::to_string(input).as_bytes())
        .unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    Some(felan_json::parse(std::str::from_utf8(&out.stdout).unwrap()).unwrap())
}
fn recorded(case: &str, file: &str) -> Vec<Value> {
    std::fs::read_to_string(
        root()
            .join("migration/session-cases/reference")
            .join(case)
            .join(file),
    )
    .unwrap()
    .lines()
    .map(|l| felan_json::parse(l).unwrap())
    .collect()
}
#[tokio::test]
#[cfg_attr(not(feature = "migration"), ignore = "needs the TypeScript original")]
async fn definitions_and_violet_match_provider_requests() {
    let mut f = Fixture::new().await;
    let tools = f.r.tools();
    let request = felan_json::parse(
        recorded("s01", "provider-requests.jsonl")[0]["body"]
            .as_str()
            .unwrap(),
    )
    .unwrap();
    let expect: Vec<_> = request["tools"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|v| {
            v["function"]["name"]
                .as_str()
                .is_some_and(|s| s == "bash" || s.ends_with("_background_bash"))
        })
        .collect();
    let actual: Vec<_> = tools
        .values()
        .map(|r| json!({"type":"function","function":r.tool.declaration()}))
        .collect();
    assert_eq!(
        felan_json::to_string(&json!(actual)),
        felan_json::to_string(&json!(expect))
    );
    check_declarations(&f, &Value::Null);
    let req = felan_json::parse(
        recorded("s03", "provider-requests.jsonl")[1]["body"]
            .as_str()
            .unwrap(),
    )
    .unwrap();
    let result = f.call("bash", json!({"command":"printf violet"})).await;
    let frames = recorded("s03", "server-frames.jsonl");
    let frame = frames
        .iter()
        .filter_map(|v| v.pointer("/frame/change/tool"))
        .find(|v| v["state"] == "completed")
        .unwrap();
    assert_eq!(
        result["content"][0]["text"],
        req["messages"].as_array().unwrap().last().unwrap()["content"]
    );
    assert_eq!(result["content"][0]["text"], frame["output"]);
    assert_eq!(result["details"]["truncated"], frame["truncated"]);
    let config = json!({"foregroundTimeoutSeconds":7.25});
    f.step("$reload", json!({"config":config})).await.unwrap();
    check_declarations(&f, &config);
    f.shutdown().await;
}
fn check_declarations(f: &Fixture, config: &Value) {
    if let Some(definitions) = oracle("definitions", config) {
        let tools = f.r.tools();
        let declarations: Vec<_> = tools
            .values()
            .map(|actual| {
                let tool = actual.tool.declaration();
                let mut declaration = json!({
                    "name":tool.name,
                    "label":actual.tool.label(),
                    "description":tool.description,
                    "parameters":tool.parameters,
                    "promptSnippet":actual.metadata.prompt_snippet,
                });
                if !actual.metadata.prompt_guidelines.is_empty() {
                    declaration["promptGuidelines"] = json!(actual.metadata.prompt_guidelines);
                }
                declaration
            })
            .collect();
        assert_eq!(
            felan_json::to_string(&json!(declarations)),
            felan_json::to_string(&definitions)
        );
    }
}
fn normalize(v: &mut Value) {
    use regex::Regex;
    use std::sync::LazyLock;
    static RE: LazyLock<Vec<(Regex, &str)>> = LazyLock::new(|| {
        vec![
            (
                r"(?:/private)?/tmp/felan-bash-(?:oracle|port)-[A-Za-z0-9]+",
                "<root>",
            ),
            (r"processes-[a-f0-9-]{36}", "processes-<uuid>"),
            (r"bash-20[0-9]{12}-[a-f0-9]{6}", "<id>"),
            (r"workspace-[a-f0-9]{12}", "<workspace>"),
            (r"\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d\.\d{3}Z", "<time>"),
            (r"PID: [0-9]+", "PID: <pid>"),
            (r"pid=\d+", "pid=<pid>"),
            (r"Duration: \d+s", "Duration: <elapsed>"),
        ]
        .into_iter()
        .map(|(r, s)| (Regex::new(r).unwrap(), s))
        .collect()
    });
    match v {
        Value::Array(a) => a.iter_mut().for_each(normalize),
        Value::Object(o) => {
            for (k, v) in o {
                match k.as_str() {
                    "processToken" | "pid" | "creatorPid" | "processGroupId" | "startedAt"
                    | "updatedAt" | "completedAt" | "promotedAt" => *v = json!(format!("<{k}>")),
                    _ => normalize(v),
                }
            }
        }
        Value::String(s) => {
            for (re, rep) in RE.iter() {
                *s = re.replace_all(s, *rep).into_owned()
            }
        }
        _ => {}
    }
}
async fn compare(steps: Value) {
    let Some(mut expected) = oracle("matrix", &steps) else {
        return;
    };
    let mut f = Fixture::new().await;
    let mut results = vec![];
    let mut id = Value::Null;
    let mut cursor = Value::Null;
    let mut spawned = vec![];
    for step in steps.as_array().unwrap() {
        let mut a = step[1].clone();
        if a["id"] == "$id" {
            a["id"] = id.clone()
        }
        if a["cursor"] == "$cursor" {
            a["cursor"] = cursor.clone()
        }
        let r = f
            .step(step[0].as_str().unwrap(), a)
            .await
            .unwrap_or_else(|e| json!({"error":e}));
        cursor = r["details"]["nextCursor"].clone();
        if r["details"]["background"] == true {
            id = r["details"]["id"].clone();
            spawned.push(id.clone())
        }
        results.push(r)
    }
    for id in spawned {
        f.call("stop_background_bash", json!({"id":id,"signal":"SIGKILL"}))
            .await;
    }
    f.shutdown().await;
    f.rt.dispose_shared().await;
    let mut actual = json!(results);
    for responses in [&mut expected, &mut actual] {
        for response in responses.as_array_mut().unwrap() {
            let info = &response["details"]["job"]["info"];
            if info["status"] != "unknown" || info["executionMode"] != "attached" {
                continue;
            }
            let started = info["startedAt"].as_u64().unwrap();
            let completed = info["completedAt"].as_u64().unwrap();
            let seconds = (completed.checked_sub(started).unwrap() + 500) / 1000;
            let duration = if seconds < 60 {
                format!("Duration: {seconds}s")
            } else {
                format!("Duration: {}m{}s", seconds / 60, seconds % 60)
            };
            let text = response["content"][0]["text"].as_str().unwrap();
            assert!(text.lines().any(|line| line == duration), "{text}");
            response["content"][0]["text"] = text.replace(&duration, "Duration: <elapsed>").into();
        }
    }
    normalize(&mut expected);
    normalize(&mut actual);
    for (i, (a, e)) in actual
        .as_array()
        .unwrap()
        .iter()
        .zip(expected.as_array().unwrap())
        .enumerate()
    {
        if matches!(steps[i][0].as_str(), Some("$open" | "$action" | "$screen")) {
            assert_eq!(
                felan_json::parse(&felan_json::to_string(a)).unwrap(),
                e.clone(),
                "UI step {i}"
            );
            continue;
        }
        assert_eq!(
            felan_json::to_string(a),
            felan_json::to_string(e),
            "step {i}: {}",
            steps[i]
        );
    }
}
#[tokio::test]
#[cfg_attr(not(feature = "migration"), ignore = "needs the TypeScript original")]
async fn foreground_and_log_matrix() {
    compare(json!([["bash",{"command":"printf violet"}],["bash",{"command":"true"}],["bash",{"command":"printf 'a\\r\\nb\\n'; printf err >&2; exit 17"}],["bash",{"command":"printf '\\357\\273\\277☕\\n\\n'"}],["bash",{"command":"printf '\\377'"}],["bash",{"command":"awk 'BEGIN { for (i=1;i<=2004;i++) print i }'"}],["bash",{"command":"awk 'BEGIN { for (i=0;i<15000;i++) printf \"🟣\" }'"}],["list_background_bash",{}],["read_background_bash",{"id":"../not-a-job"}],["stop_background_bash",{"id":"missing"}],["wait_background_bash",{"id":"abc","timeout":0}],["write_background_bash",{"id":"missing","chars":"abcd"}],["list_background_bash",{"limit":101}],["list_background_bash",{"cursor":"invalid"}],["list_background_bash",{"status":"other"}]] )).await;
}
#[tokio::test]
#[cfg_attr(not(feature = "migration"), ignore = "needs the TypeScript original")]
async fn detached_tool_matrix() {
    compare(json!([["bash",{"command":"export RTK_DB_PATH='/tmp/oracle'; rtk sh -c 'while [ ! -f release ]; do sleep 0.05; done; printf \"alpha\\nbeta\\n\"'","background":true}],["wait_background_bash",{"id":"$id","timeout":0}],["list_background_bash",{"status":"running"}],["$release",{}],["wait_background_bash",{"id":"$id","timeout":12}],["read_background_bash",{"id":"$id","lines":1}],["list_background_bash",{"search":"ALPHA"}],["stop_background_bash",{"id":"$id"}]] )).await;
}
#[tokio::test]
#[cfg_attr(not(feature = "migration"), ignore = "needs the TypeScript original")]
async fn promotion_and_pty_matrix() {
    compare(json!([["bash",{"command":"sleep 1; printf promoted","timeout":0.01}],["wait_background_bash",{"id":"$id","timeout":10}],["read_background_bash",{"id":"$id"}],["bash",{"command":"printf terminal","tty":true}],["bash",{"command":"sleep 1; exit 2","timeout":0}],["wait_background_bash",{"id":"$id","timeout":10}]] )).await;
}

#[tokio::test]
#[cfg_attr(not(feature = "migration"), ignore = "needs the TypeScript original")]
async fn configured_cap_leaves_zero_pty_and_job_waits_unchanged() {
    compare(json!([
        ["$reload",{"config":{"foregroundTimeoutSeconds":0}}],
        ["bash",{"command":"while [ ! -f release ]; do sleep 0.05; done","timeout":0}],
        ["wait_background_bash",{"id":"$id","timeout":0}],
        ["$release",{}],
        ["wait_background_bash",{"id":"$id","timeout":10}],
        ["bash",{"command":"sleep 0.5; printf terminal","tty":true,"timeout":10}],
        ["bash",{"command":"sleep 0.5; printf detached","background":true,"timeout":10}],
        ["wait_background_bash",{"id":"$id","timeout":10}],
    ]))
    .await;
}

#[tokio::test]
#[cfg_attr(not(feature = "migration"), ignore = "needs the TypeScript original")]
async fn model_policy_and_command_normalizer() {
    compare(json!([["$probe",{}],["$model",{}],["$model",{"model":{"provider":"custom-provider"}}],["$normalize",{"command":"export RTK_DB_PATH=\"/tmp/rtk db\"; CI=1 rtk pnpm test"}],["$normalize",{"command":"pnpm dev"}],["$normalize",{"command":"export RTK_DB_PATH='a'; rtk"}],["$cancelled",{"command":"true"}],["$files",{}]])).await;
}
#[test]
#[cfg_attr(not(feature = "migration"), ignore = "needs the TypeScript original")]
fn package_attribution_and_name() {
    let ts = std::fs::read(root().join("original/packages/ext-background-bash/NOTICE")).unwrap();
    assert_eq!(include_bytes!("../NOTICE").as_slice(), ts);
    let manifest = felan_json::parse(
        &std::fs::read_to_string(root().join("original/packages/ext-background-bash/package.json"))
            .unwrap(),
    )
    .unwrap();
    assert_eq!(BackgroundBashExtension.name(), manifest["name"]);
    assert_eq!(env!("CARGO_PKG_LICENSE"), manifest["license"]);
}
fn fixed(n: usize) -> String {
    format!("bash-19991231235959-{n:06x}")
}
fn record(n: usize) -> Value {
    json!({"id":fixed(n),"info":{"command":format!("command {n}"),"cwd":"$cwd","startedAt":100+n,"updatedAt":200+n,"completedAt":200+n,"status":"completed","exitCode":0}})
}
#[test]
fn background_jobs_launch_on_two_session_runtimes_with_shared_storage() {
    let dir = Arc::new(tempfile::tempdir_in("/tmp").unwrap());
    let both_writing = Arc::new(tokio::sync::Barrier::new(2));
    let threads = ["printf violet", "printf green"].map(|command| {
        let dir = dir.clone();
        let both_writing = both_writing.clone();
        std::thread::spawn(move || {
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap()
                .block_on(async {
                    tokio::time::timeout(Duration::from_secs(15), async {
                        let f = Fixture::load(dir).await;
                        let gate = Arc::new(WriteGate::default());
                        *f.rt.write_gate.lock().unwrap() = Some(("output.log", gate.clone()));
                        let (result, ()) = tokio::join!(
                            f.call(
                                "bash",
                                json!({"command":command,"tty":true,"background":true})
                            ),
                            async {
                                gate.started.notified().await;
                                both_writing.wait().await;
                                gate.resume.notify_one();
                            }
                        );
                        f.shutdown().await;
                        let id = result["details"]["id"].as_str().expect("job id");
                        assert!(valid_id(id));
                        let paths =
                            f.rt.storage(felan_runtime::StorageScope::Session)
                                .root()
                                .join("background-bash")
                                .join(workspace_key(f.rt.cwd()))
                                .join("jobs")
                                .join(id);
                        assert_eq!(
                            std::fs::read_to_string(paths.join("command.sh"))
                                .unwrap()
                                .trim_end(),
                            command
                        );
                        id.to_owned()
                    })
                    .await
                    .expect("both jobs must pass the storage gate and launch")
                })
        })
    });
    let [a, b] = threads.map(|thread| thread.join().unwrap());
    assert_ne!(a, b);
}

#[tokio::test]
async fn notice_hooks_start_writes_and_shutdown_drains_them() {
    for agent_end in [false, true] {
        let mut f = Fixture::new().await;
        let mut row = record(1);
        row["marker"] = json!(true);
        row["info"]["notice"] = json!("pending");
        row["info"]["noticeSession"] = json!("session-1");
        f.step("$seed", json!({"rows":[row]})).await.unwrap();
        f.step("$sessionStart", Value::Null).await.unwrap();
        assert!(!f.step("$notice", Value::Null).await.unwrap().is_null());
        let message = f.store_notice().await;
        let gate = Arc::new(WriteGate::default());
        *f.rt.write_gate.lock().unwrap() = Some(("info.json", gate.clone()));
        let ctx = f.h.context();
        let time_limit = Duration::from_secs(10);
        tokio::time::timeout(time_limit, async {
            if agent_end {
                f.r.notify(&mut AgentEnd { messages: vec![] }, &ctx).await;
            } else {
                f.r.notify(&mut MessageStart { message }, &ctx).await;
            }
            gate.started.notified().await;
        })
        .await
        .expect("the hook must return while the notice write is blocked");

        let shutdown = f.shutdown();
        tokio::pin!(shutdown);
        tokio::select! {
            biased;
            _ = &mut shutdown => panic!("shutdown returned while the write was blocked"),
            _ = tokio::time::sleep(Duration::from_millis(100)) => gate.resume.notify_one(),
        }
        tokio::time::timeout(time_limit, shutdown).await.unwrap();
        let key = workspace_key(f.rt.cwd());
        let root = f._dir.path().join("session/background-bash").join(key);
        let id = fixed(1);
        let raw = std::fs::read_to_string(root.join("jobs").join(&id).join("info.json")).unwrap();
        assert_eq!(felan_json::parse(&raw).unwrap()["notice"], "delivered");
        assert!(!root.join("notices").join(id).exists());
    }
}
#[tokio::test]
#[cfg_attr(not(feature = "migration"), ignore = "needs the TypeScript original")]
async fn persisted_query_pages_and_logs() {
    let mut rows = (0..205).map(record).collect::<Vec<_>>();
    rows[0]["log"] = json!("🙂".repeat(40000) + "FINAL 🌍\r\n");
    rows[1]["log"] = json!("a\r\nb\r\nc\r\n");
    rows[2]["log"] = json!("");
    rows[204]["info"]["command"] = json!("\0\\\n🌍".repeat(3000));
    compare(json!([["$seed",{"rows":rows}],["list_background_bash",{}],["list_background_bash",{"limit":5,"cursor":"$cursor"}],["list_background_bash",{"search":"command 0"}],["list_background_bash",{"search":"command 0","cursor":"$cursor"}],["list_background_bash",{"search":"command 0","cursor":"$cursor"}],["read_background_bash",{"id":fixed(0),"lines":1}],["read_background_bash",{"id":fixed(1),"lines":2}],["read_background_bash",{"id":fixed(2)}],["read_background_bash",{"id":fixed(3)}],["list_background_bash",{"search":"x".repeat(257)}]])).await;
}
#[tokio::test]
#[cfg_attr(not(feature = "migration"), ignore = "needs the TypeScript original")]
async fn legacy_records_and_completion_index() {
    let id = fixed(1);
    let mut pending = record(2);
    let info = pending["info"].as_object_mut().unwrap();
    info.insert("foreground".into(), json!("other process"));
    info.insert("notice".into(), json!("pending"));
    info.insert("noticeSession".into(), json!("session-1"));
    pending["marker"] = json!(true);
    let mut other = pending.clone();
    other["id"] = json!(fixed(3));
    other["info"]["noticeSession"] = json!("other-session");
    let legacy = json!({"id":id,"meta":{"command":"legacy","startedAt":100,"pid":5,"shell":"sh","shellArgs":["-c"]},"status":{"status":"completed","updatedAt":120,"exitCode":0,"completedAt":120}});
    compare(json!([["$seed",{"rows":[legacy,pending,other]}],["$get",{"id":id}],["$get",{"id":id}],["list_background_bash",{}],["$sessionStart",{}],["$notice",{}],["$storeNotice",{}],["$get",{"id":fixed(2)}],["$get",{"id":fixed(3)}],["$list",{"status":"all"}]] )).await;
}
#[tokio::test]
#[cfg_attr(not(feature = "migration"), ignore = "needs the TypeScript original")]
async fn interactive_stdin_and_signals() {
    compare(json!([["bash",{"tty":true,"background":true,"command":"stty -echo; : > ready; IFS= read -r line; while [ ! -f release ]; do sleep 0.05; done; printf 'got:%s' \"$line\""}],["$awaitReady",{}],["wait_background_bash",{"id":"$id","timeout":0.3}],["write_background_bash",{"id":"$id","chars":"hello\n"}],["$release",{}],["wait_background_bash",{"id":"$id","timeout":5}],["read_background_bash",{"id":"$id"}],["bash",{"command":"sleep 20","background":true}],["stop_background_bash",{"id":"$id","signal":"SIGTERM"}]] )).await;
}
#[tokio::test]
#[cfg_attr(not(feature = "migration"), ignore = "needs the TypeScript original")]
async fn view_data_and_action_validation() {
    let job = json!({"meta":{"id":"job-1","command":"\0".repeat(2000),"startedAt":1,"pid":999,"processToken":"private"},"status":{"status":"running","updatedAt":1}});
    let page = json!({"viewId":"view","sequence":1,"offset":0,"total":1,"running":1,"selectedId":"job-1","jobs":[{"id":"job-1","command":"echo test","commandTruncated":false,"status":"running","startedAt":1,"updatedAt":1}]});
    let mut steps = vec![
        json!(["$viewJob",{"job":job}]),
        json!(["$request",{"request":page}]),
    ];
    for s in [
        "x".repeat(131072),
        "\0".repeat(131072),
        "💚".repeat(100000),
        "\\\"\n".repeat(20000),
    ] {
        steps.push(json!(["$chunks",{"text":s}]));
        steps.push(json!(["$clip",{"text":s,"max":512}]));
    }
    for patch in [
        json!({"offset":-1}),
        json!({"offset":1}),
        json!({"total":0}),
        json!({"running":2}),
        json!({"running":0}),
        json!({"sequence":0}),
        json!({"pid":1}),
        json!({"selectedId":"missing"}),
        json!({"detail":{"id":"missing","index":0,"chunks":1,"text":""}}),
    ] {
        let mut p = page.clone();
        p.as_object_mut()
            .unwrap()
            .extend(patch.as_object().unwrap().clone());
        steps.push(json!(["$request",{"request":p}]))
    }
    let action =
        json!({"viewId":"view","sequence":1,"action":"signal","id":"job-1","signal":"SIGTERM"});
    for p in [
        json!({}),
        json!({"viewId":"other"}),
        json!({"sequence":2}),
        json!({"id":"outside"}),
        json!({"signal":"SIGSTOP"}),
        json!({"pid":5}),
    ] {
        let mut a = action.clone();
        a.as_object_mut()
            .unwrap()
            .extend(p.as_object().unwrap().clone());
        steps.push(json!(["$viewAction",{"request":page,"action":a}]))
    }
    compare(json!(steps)).await;
}
#[tokio::test]
#[cfg_attr(not(feature = "migration"), ignore = "needs the TypeScript original")]
async fn process_command_paging_and_stale_controls() {
    let mut rows = (0..14).map(record).collect::<Vec<_>>();
    rows[13]["log"] = json!("x".repeat(25000) + "\n<script>[link](path)\n");
    compare(json!([["$seed",{"rows":rows}],["$open",{}],["$open",{}],["$action",{"kind":"view","request":{"actionId":"history"}}],["$action",{"kind":"view","request":{"actionId":"next"}}],["$action",{"kind":"view","request":{"actionId":"previous"}}],["$action",{"kind":"view","request":{"actionId":"search","values":{"query":"command 13"}}}],["$action",{"kind":"view","request":{"actionId":"read","itemId":fixed(13)}}],["$action",{"kind":"document","request":{"actionId":"previous-output"}}],["$action",{"kind":"document","request":{"actionId":"next-output"}}],["$action",{"kind":"document","request":{"actionId":"kill"}}],["$action",{"kind":"document","request":{"actionId":"list"}}],["$action",{"kind":"view","request":{"actionId":"close","outcome":"cancel"}}]] )).await;
}

#[tokio::test]
#[cfg_attr(not(feature = "migration"), ignore = "needs the TypeScript original")]
async fn cancel_foreground_and_stop_ignoring_term() {
    compare(json!([["$cancelRunning",{"command":": > ready; exec sleep 15"}],["$files",{}],["$cancelRunning",{"command":"trap '' TERM; : > ready; exec sleep 15"}],["$files",{}],["$cancelRunning",{"tty":true,"command":": > ready; exec sleep 15"}]] )).await;
}

#[tokio::test]
#[cfg_attr(not(feature = "migration"), ignore = "needs the TypeScript original")]
async fn retention_keeps_unverified_directories() {
    let mut rows = (0..8).map(record).collect::<Vec<_>>();
    for r in &mut rows {
        r["completion"] = json!({"status":"completed","completedAt":r["info"]["completedAt"]});
    }
    rows[1]["info"]["status"] = json!("unknown");
    rows[2]["info"]["cwd"] = json!("/other");
    rows[3].as_object_mut().unwrap().shift_remove("completion");
    rows[4]["info"]["pid"] = json!(-1);
    rows[5]["link"] = json!(true);
    rows[6]["foreignFile"] = json!(true);
    rows[7]["info"]["startedAt"] = json!(2000);
    let mut steps = vec![json!(["$seed",{"rows":rows}])];
    for _ in 0..31 {
        steps.push(json!(["bash",{"command":"true"}]))
    }
    steps.push(json!(["$files", {}]));
    steps.push(json!(["bash",{"command":"true"}]));
    steps.push(json!(["$files", {}]));
    compare(json!(steps)).await;
}

#[tokio::test]
#[cfg_attr(not(feature = "migration"), ignore = "needs the TypeScript original")]
async fn foreground_remote_call_budget_and_cutoff() {
    compare(json!([["$reset",{}],["bash",{"command":"printf quick"}],["$budget",{}],["$reset",{}],["bash",{"command":"sleep 0.3; printf two"}],["$budget",{}],["$reset",{}],["bash",{"command":format!(": {}; printf long","x".repeat(70000))}],["$budget",{}],["$fault",{"omitWaitFlag":true}],["bash",{"command":"printf 'kept\\n'"}],["$files",{}],["bash",{"command":"sleep 0.3 & printf foreground"}],["bash",{"command":"printf overflow","timeout":1e308}]] )).await;
}
#[tokio::test]
#[cfg_attr(not(feature = "migration"), ignore = "needs the TypeScript original")]
async fn probe_messages_and_guarded_log_access() {
    let mut steps = vec![];
    for (stderr, killed) in [
        ("\u{1b}[31m missing\n\ttools\u{1b}[0m", false),
        ("", true),
        ("", false),
    ] {
        steps.push(
            json!(["$fault",{"probe":{"code":1,"killed":killed,"stdout":"","stderr":stderr}}]),
        );
        steps.push(json!(["$probe", {}]));
    }
    steps.extend([
        json!(["$fault",{"noProcess":true}]),
        json!(["$probe",{"missing":true}]),
        json!(["$fault",{"readLog":true}]),
        json!(["$seed",{"rows":[record(0)]}]),
        json!(["read_background_bash",{"id":fixed(0)}]),
    ]);
    compare(json!(steps)).await;
}
#[tokio::test]
#[cfg_attr(not(feature = "migration"), ignore = "needs the TypeScript original")]
async fn startup_write_failures_and_pid_cleanup() {
    let mut steps = vec![];
    for pty in [true, false] {
        for file in ["output.log", "command.sh", "runner.sh", "info.json"] {
            if pty && file == "runner.sh" {
                continue;
            }
            let cmd = if file == "info.json" {
                "exec sleep 10"
            } else {
                "true"
            };
            steps.push(json!(["$fault",{"file":file,"pid":file=="info.json","message":if file=="info.json"{"metadata write failed"}else{"pre-launch write failed"}}]));
            steps.push(json!(["bash",{"tty":pty,"background":true,"command":cmd}]));
        }
    }
    compare(json!(steps)).await;
}

#[tokio::test]
#[cfg_attr(not(feature = "migration"), ignore = "needs the TypeScript original")]
async fn configured_promotion_recovery_and_notice_replay() {
    compare(json!([["$reload",{"config":{"foregroundTimeoutSeconds":0.01}}],["bash",{"command":"while [ ! -f release ]; do sleep 0.05; done; printf done"}],["$passive",{}],["$reload",{"reason":"shutdown"}],["$passive",{}],["$release",{}],["$notice",{}],["$get",{"id":"$id"}],["$reload",{}],["$notice",{}],["$storeNotice",{}],["$get",{"id":"$id"}]] )).await;
}

#[tokio::test]
#[cfg_attr(not(feature = "migration"), ignore = "needs the TypeScript original")]
async fn host_owned_pty_survives_session_shutdown() {
    compare(json!([["$fault",{"shared":true}],["bash",{"command":"stty -echo; : > ready; IFS= read -r line; while [ ! -f release ]; do sleep 0.05; done; printf '%s' \"$line\"; exit 7","tty":true,"background":true}],["$awaitReady",{}],["$reload",{"reason":"shutdown"}],["write_background_bash",{"id":"$id","chars":"café ☕\n"}],["$release",{}],["wait_background_bash",{"id":"$id","timeout":10}],["read_background_bash",{"id":"$id"}]] )).await;
}
#[tokio::test]
#[cfg_attr(not(feature = "migration"), ignore = "needs the TypeScript original")]
async fn detached_signal_fallback_and_stale_record() {
    let stale = json!({"id":fixed(1),"info":{"command":"old pty","status":"running","startedAt":1,"executionMode":"pty","pid":77}});
    let attached = json!({"id":fixed(2),"info":{"command":"old attached","status":"running","startedAt":1,"executionMode":"attached","pid":77}});
    compare(json!([["$seed",{"rows":[stale,attached]}],["$get",{"id":fixed(1)}],["stop_background_bash",{"id":fixed(2)}],["$fault",{"groupFailure":true}],["bash",{"command":"exec sleep 12","background":true}],["stop_background_bash",{"id":"$id","signal":"SIGTERM"}]] )).await;
}

#[tokio::test]
#[cfg_attr(not(feature = "migration"), ignore = "needs the TypeScript original")]
async fn query_failure_retry_and_stale_ui_actions() {
    let id = fixed(0);
    let r = record(0);
    let mut steps = vec![
        json!(["$seed",{"rows":[r]}]),
        json!(["$open", {}]),
        json!(["$fault",{"query":true}]),
        json!(["$action",{"kind":"view","request":{"actionId":"history"}}]),
        json!(["$screen", {}]),
        json!(["$fault", {}]),
    ];
    for req in [
        json!({"actionId":"refresh"}),
        json!({"actionId":"search","values":{"query":1}}),
        json!({"actionId":"read","itemId":"foreign"}),
        json!({"actionId":"read","itemId":id,"revision":1}),
        json!({"actionId":"noSuchAction"}),
        json!({"actionId":"refresh","elementId":"foreign"}),
        json!({"actionId":"read","itemId":id}),
    ] {
        steps.push(json!(["$action",{"kind":"view","request":req}]))
    }
    steps.push(json!(["$remove",{"id":id}]));
    steps.push(json!(["$action",{"kind":"document","request":{"actionId":"refresh"}}]));
    steps
        .push(json!(["$action",{"kind":"view","request":{"actionId":"close","outcome":"cancel"}}]));
    steps.push(json!(["$action",{"kind":"view","request":{"actionId":"history"}}]));
    compare(json!(steps)).await;
}
#[tokio::test]
#[cfg_attr(not(feature = "migration"), ignore = "needs the TypeScript original")]
async fn log_tail_errors_and_utf8_boundaries() {
    let mut steps = vec![];
    for i in 0..4 {
        let mut r = record(i);
        r["log"] = json!("😀".repeat(40000) + &"x".repeat(i) + "FINAL 🌍\n");
        steps.push(json!(["$seed",{"rows":[r]}]));
        steps.push(json!(["read_background_bash",{"id":fixed(i),"lines":1}]))
    }
    let mut lines = record(4);
    lines["log"] = json!("old line\n".repeat(40000) + "FINAL\n");
    steps.push(json!(["$seed",{"rows":[lines]}]));
    steps.push(json!(["read_background_bash",{"id":fixed(4),"lines":2000}]));
    for f in [
        json!({"code":1,"killed":false,"stderr":"read failed","stdout":""}),
        json!({"code":4,"killed":false,"stderr":"","stdout":""}),
        json!({"code":0,"killed":true,"stderr":"","stdout":""}),
        json!({"code":0,"killed":false,"truncated":true,"stderr":"","stdout":"over"}),
    ] {
        steps.push(json!(["$fault",{"tail":f}]));
        steps.push(json!(["read_background_bash",{"id":fixed(4)}]))
    }
    compare(json!(steps)).await;
}
