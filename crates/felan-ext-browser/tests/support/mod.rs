use async_trait::async_trait;
use felan_ext_browser::{BrowserLiveViewService, attachment::*};
use felan_extension::services::{InstallResult, RuntimeDependenciesService};
use felan_extension::{self as ext, ExtensionContext, HostActions, MessageOptions, hooks};
use felan_runtime::{self as rt, *};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, VecDeque},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};
use uuid::Uuid;

pub struct Storage(pub &'static str, pub Mutex<HashMap<PathBuf, Vec<u8>>>);
#[async_trait]
impl AgentRuntimeStorage for Storage {
    fn root(&self) -> &Path {
        Path::new(self.0)
    }
    async fn read_file(&self, p: &Path, _: &FileReadOptions) -> rt::Result<Vec<u8>> {
        self.1
            .lock()
            .unwrap()
            .get(p)
            .cloned()
            .ok_or_else(|| Error::message("Missing fixture file"))
    }
    async fn write_file(&self, p: &Path, data: &[u8]) -> rt::Result<()> {
        self.1.lock().unwrap().insert(p.into(), data.to_vec());
        Ok(())
    }
    async fn mkdir(&self, _: &Path, _: bool) -> rt::Result<()> {
        Ok(())
    }
    async fn append_file(&self, _: &Path, _: &[u8]) -> rt::Result<()> {
        unreachable!()
    }
    async fn list_files(&self, _: &Path, _: &ListFilesOptions) -> rt::Result<Vec<PathBuf>> {
        Ok(vec![])
    }
    async fn remove(&self, _: &Path, _: bool) -> rt::Result<()> {
        Ok(())
    }
}
pub struct Fixture {
    pub mode: String,
    setup: String,
    host_message: Option<String>,
    pub session: Storage,
    pub agent: Storage,
    pub step: Mutex<Value>,
    pub calls: Mutex<VecDeque<Value>>,
    pub host_events: Arc<Mutex<Vec<Value>>>,
    pub lease: Mutex<Option<CancellationToken>>,
    pub ids: Mutex<HashMap<String, String>>,
    pub token: Mutex<CancellationToken>,
    log: Arc<dyn Logger>,
    #[cfg(unix)]
    executable: Option<tempfile::TempDir>,
}
impl Fixture {
    pub fn new(c: &Value) -> Self {
        Self {
            setup: c["setup"].as_str().unwrap_or_default().into(),
            mode: c["auth"].as_str().unwrap_or("").into(),
            host_message: c["hostMessage"].as_str().map(str::to_owned),
            session: Storage("/session", Default::default()),
            agent: Storage("/agent", Default::default()),
            step: Default::default(),
            calls: Mutex::new(
                c["rows"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .flat_map(|r| r["events"].as_array().unwrap())
                    .filter(|e| e.get("exec").is_some())
                    .cloned()
                    .collect(),
            ),
            host_events: Default::default(),
            lease: Default::default(),
            ids: Default::default(),
            token: Default::default(),
            log: create_silent_logger(),
            #[cfg(unix)]
            executable: (c["name"] == "isolated skill, args, image fallback and shutdown").then(
                || {
                    use std::os::unix::fs::PermissionsExt;
                    let root = tempfile::Builder::new()
                        .prefix("felan-browser-fake-")
                        .tempdir_in("/tmp")
                        .unwrap();
                    let path = root.path().join("agent-browser");
                    std::fs::write(&path, include_bytes!("agent-browser.sh")).unwrap();
                    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700)).unwrap();
                    root
                },
            ),
        }
    }
    pub fn event(&self, v: Value) {
        self.host_events.lock().unwrap().push(v)
    }
    pub fn normalize(&self, s: &str) -> String {
        let mut s = s.to_string();
        for (k, v) in self.ids.lock().unwrap().iter() {
            s = s.replace(k, v)
        }
        s
    }
    fn map_id(&self, current: &str, recorded: &str) {
        let mut ids = self.ids.lock().unwrap();
        assert!(!ids.iter().any(|(k, v)| v == recorded && k != current));
        assert!(
            ids.insert(current.into(), recorded.into())
                .is_none_or(|v| v == recorded)
        );
    }
}
#[async_trait]
impl AgentRuntime for Fixture {
    fn kind(&self) -> RuntimeKind {
        RuntimeKind::Host
    }
    fn cwd(&self) -> &Path {
        Path::new("/workspace")
    }
    fn logger(&self) -> &dyn Logger {
        self.log.as_ref()
    }
    fn storage(&self, scope: StorageScope) -> &dyn AgentRuntimeStorage {
        match scope {
            StorageScope::Agent => &self.agent,
            StorageScope::Session => &self.session,
        }
    }
    async fn exec(&self, cmd: &str, args: &[String], opt: &ExecOptions) -> rt::Result<ExecResult> {
        if cfg!(target_os = "linux") && cmd == "ldd" {
            assert_eq!(args, ["--version"]);
            return Ok(ExecResult {
                code: 0,
                killed: false,
                truncated: None,
                stdout: "glibc".into(),
                stderr: String::new(),
            });
        }
        let row = self
            .calls
            .lock()
            .unwrap()
            .pop_front()
            .expect("unexpected fixture exec");
        assert_eq!(cmd, row["exec"]);
        let recorded = row["args"].as_array().unwrap();
        assert_eq!(
            args.len(),
            recorded.len(),
            "args: {args:?}, recorded: {recorded:?}"
        );
        let val = |name: &str| {
            args.iter()
                .position(|v| v == name)
                .map(|i| (args[i + 1].as_str(), recorded[i + 1].as_str().unwrap()))
        };
        if let Some((s, t)) = val("--session")
            && t.starts_with("f-aabbccdd")
        {
            assert_eq!(s.len(), 18);
            assert!(s.starts_with("f-") && s[2..].bytes().all(|c| c.is_ascii_hexdigit()));
            self.map_id(s, t);
            let (n, _) = val("--namespace").unwrap();
            let (path, reference) = val("--config").unwrap();
            let dir = |s| {
                let digest = hex::encode(Sha256::digest(felan_json::to_string(&json!([n, s]))));
                format!(
                    "/session/browser/controls/attached/{}/agent-browser.json",
                    &digest[..32]
                )
            };
            assert_eq!(path, dir(s));
            assert_eq!(reference, dir(t));
            self.map_id(path, reference);
        }
        if args.first().is_some_and(|s| s == "screenshot") {
            for (i, p) in args.iter().enumerate() {
                if let Some(uuid) = p
                    .strip_prefix("/session/browser/screenshots/screenshot-")
                    .and_then(|s| s.strip_suffix(".png").or_else(|| s.strip_suffix(".jpeg")))
                {
                    Uuid::parse_str(uuid).unwrap();
                    self.map_id(p, recorded[i].as_str().unwrap());
                }
            }
        }
        assert_eq!(
            json!(args.iter().map(|s| self.normalize(s)).collect::<Vec<_>>()),
            row["args"]
        );
        assert_eq!(json!(opt.cwd), row["cwd"]);
        assert_eq!(json!(opt.timeout), row["timeout"]);
        assert_eq!(json!(opt.max_output_bytes), row["maxOutputBytes"]);
        if let Some((path, _)) = val("--config") {
            let actual = self
                .session
                .1
                .lock()
                .unwrap()
                .get(Path::new(path.strip_prefix("/session/").unwrap()))
                .unwrap()
                .clone();
            let config = felan_json::parse(std::str::from_utf8(&actual).unwrap()).unwrap();
            assert_eq!(config["pinTab"], path.contains("/attached/"));
            assert_eq!(config["autoConnect"], false);
        }
        if self.step.lock().unwrap()["abortAt"].as_str() == args.first().map(String::as_str) {
            self.token.lock().unwrap().cancel();
        }
        let result: ExecResult = serde_json::from_value(row["result"].clone()).unwrap();
        #[cfg(unix)]
        if let Some(dir) = &self.executable {
            let root = dir.path();
            for (file, data) in [
                ("stdout", result.stdout),
                ("stderr", result.stderr),
                ("code", result.code.to_string()),
            ] {
                std::fs::write(root.join(file), data).unwrap();
            }
            let host = HostAgentRuntime::new(
                root,
                HostAgentRuntimeOptions::new(root.join("session"), root.join("agent")),
            )?;
            let output = host
                .exec(
                    root.join("agent-browser").to_str().unwrap(),
                    args,
                    &ExecOptions {
                        cwd: Some(root.into()),
                        ..opt.clone()
                    },
                )
                .await?;
            let argv = std::fs::read(root.join("arguments")).unwrap();
            assert_eq!(argv, format!("{}\0", args.join("\0")).as_bytes());
            return Ok(output);
        }
        Ok(result)
    }
    async fn shell(&self, _: &str, _: &ShellOptions) -> rt::Result<ExecResult> {
        unreachable!()
    }
    async fn read_file(&self, p: &Path, options: &FileReadOptions) -> rt::Result<Vec<u8>> {
        use base64::{Engine as _, engine::general_purpose::STANDARD};
        assert_eq!(options.max_bytes, Some(20 * 1024 * 1024));
        assert!(p.starts_with("/session/browser/screenshots"));
        Ok(STANDARD.decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAIAAACQd1PeAAAADElEQVR4nGOor68HAAL+AX66JXAlAAAAAElFTkSuQmCC").unwrap())
    }
    async fn write_file(&self, _: &Path, _: &[u8], _: &FileWriteOptions) -> rt::Result<()> {
        unreachable!()
    }
    async fn list_files(&self, _: &Path, _: &ListFilesOptions) -> rt::Result<Vec<PathBuf>> {
        unreachable!()
    }
    async fn mkdir(&self, _: &Path, _: bool) -> rt::Result<()> {
        unreachable!()
    }
    async fn remove(&self, _: &Path, _: bool) -> rt::Result<()> {
        unreachable!()
    }
    async fn read_agent_file(&self, _: &Path) -> rt::Result<Vec<u8>> {
        unreachable!()
    }
    fn get_environment_variable(&self, _: &str) -> rt::Result<Option<String>> {
        Ok(None)
    }
}
#[async_trait]
impl HostActions for Fixture {
    fn context(&self) -> ExtensionContext {
        let step = self.step.lock().unwrap();
        ExtensionContext {
            model: (step["image"]==true).then(||serde_json::from_value(json!({"provider":"fixture","api":"fixture","id":"fixture","name":"Fixture","baseUrl":"","reasoning":false,"input":["text","image"],"cost":{"input":0,"output":0,"cacheRead":0,"cacheWrite":0},"contextWindow":10000,"maxTokens":1024})).unwrap()),
            session_id: step["session"]
                .as_str()
                .unwrap_or("session-1")
                .into(),
            ..Default::default()
        }
    }
    fn send_message(&self, _: hooks::CustomMessage, _: MessageOptions) -> ext::Result<()> {
        unreachable!()
    }
    fn get_active_tools(&self) -> ext::Result<Vec<String>> {
        unreachable!()
    }
    fn set_active_tools(&self, _: Vec<String>) -> ext::Result<()> {
        unreachable!()
    }
    fn refresh_tools(&self) -> ext::Result<()> {
        Ok(())
    }
    async fn set_model(&self, _: felan_models::Model, _: bool) -> ext::Result<bool> {
        unreachable!()
    }
    fn set_thinking_level(&self, _: &str, _: bool) -> ext::Result<()> {
        unreachable!()
    }
}
struct LocalLease(CancellationToken, Arc<Mutex<Vec<Value>>>);
#[async_trait]
impl Lease for LocalLease {
    fn signal(&self) -> CancellationToken {
        self.0.clone()
    }
    async fn close(&self) -> ext::Result<()> {
        self.1.lock().unwrap().push(json!({"leaseClose":true}));
        self.0.cancel();
        Ok(())
    }
}
#[async_trait]
impl BrowserAuthorizationService for Fixture {
    async fn check_execution(&self) -> ext::Result<()> {
        self.event(json!({"check":true}));
        if self.mode == "denied" {
            Err("Browser execution denied".into())
        } else {
            Ok(())
        }
    }
    async fn authorize(&self, r: Request) -> ext::Result<HostOutcome> {
        self.event(json!({"request":{"origin":r.origin,"reason":r.reason,"authorizationPolicy":r.authorization_policy,"sessionId":r.context.session_id}}));
        match self.mode.as_str() {
            "throw" => return Err("host failed".into()),
            "spurious" => return Ok(HostOutcome::Authorized),
            "cancelled" => return Ok(HostOutcome::Cancelled),
            "unavailable" => return Ok(HostOutcome::Unavailable(self.host_message.clone())),
            _ => {}
        }
        let sig = CancellationToken::new();
        *self.lease.lock().unwrap() = Some(sig.clone());
        if self.mode == "deadLease" {
            sig.cancel();
        }
        let l: Arc<dyn Lease> = Arc::new(LocalLease(sig, self.host_events.clone()));
        let connection = || Connection {
            port: 9222,
            web_socket_path: if self.mode == "badConnection" {
                "/invalid"
            } else {
                "/devtools/browser/test"
            }
            .into(),
        };
        let a = (r.attach)(connection(), (self.mode != "noLease").then(|| l.clone())).await;
        self.event(json!({"attach":a}));
        if self.mode == "duplicate" {
            self.event(json!({"attach":(r.attach)(connection(),Some(l)).await}));
        }
        Ok(if a.ready {
            HostOutcome::Authorized
        } else {
            HostOutcome::Unavailable(None)
        })
    }
}
#[async_trait]
impl BrowserLiveViewService for Fixture {
    async fn report(&self, id: &str, port: u16) -> ext::Result<()> {
        self.event(json!({"report":{"sessionId":id,"port":port}}));
        if self.step.lock().unwrap()["reportFails"] == true {
            Err("report failed".into())
        } else {
            Ok(())
        }
    }
    async fn withdraw(&self, id: &str) -> ext::Result<()> {
        self.event(json!({"withdraw":{"sessionId":id}}));
        Ok(())
    }
}

#[async_trait]
impl RuntimeDependenciesService for Fixture {
    async fn install(
        &self,
        id: &str,
        signal: Option<&CancellationToken>,
    ) -> felan_extension::Result<InstallResult> {
        self.event(json!({"install":id,"hasSignal":signal.is_some()}));
        let answer = match self.setup.as_str() {
            "installed" => InstallResult::Installed,
            "cancelled" => InstallResult::Cancelled(" No\u{7}\u{200d} setup allowed. ".into()),
            "unavailable" => InstallResult::Unavailable(" No\u{7}\u{200d} setup allowed. ".into()),
            "abort" => {
                self.token.lock().unwrap().cancel();
                signal.unwrap().cancelled().await;
                InstallResult::Cancelled("Caller cancelled.".into())
            }
            other => panic!("unexpected setup: {other}"),
        };
        Ok(answer)
    }
}
