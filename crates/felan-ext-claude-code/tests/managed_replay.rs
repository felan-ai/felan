#![cfg(any(target_os = "macos", target_os = "linux"))]

use async_trait::async_trait;
use felan_ext_claude_code::ClaudeCodeExtension;
use felan_runtime as rt;
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicBool, Ordering},
    },
    time::{SystemTime, UNIX_EPOCH},
};

const LOCK: &str = include_str!("../src/agent-sdk-package-lock.json");
const SDK: &str = "@anthropic-ai/claude-agent-sdk";
const WORKSPACE: &str = "/workspace";

struct Replay<'a> {
    case: &'a Value,
    steps: Mutex<std::vec::IntoIter<Value>>,
    root: PathBuf,
    staging: OnceLock<String>,
    used_storage: AtomicBool,
    platform: String,
    wrong_platform: String,
    host: String,
}

impl<'a> Replay<'a> {
    fn new(case: &'a Value) -> Self {
        let os = if cfg!(target_os = "macos") {
            "darwin"
        } else {
            "linux"
        };
        let arch = match std::env::consts::ARCH {
            "aarch64" => "arm64",
            "x86_64" => "x64",
            other => other,
        };
        let wrong_arch = if arch == "arm64" { "x64" } else { "arm64" };
        let suffix = if cfg!(all(target_os = "linux", target_env = "musl")) {
            "-musl"
        } else {
            ""
        };
        Self {
            case,
            steps: Mutex::new(case["trace"].as_array().unwrap().clone().into_iter()),
            root: case["root"].as_str().unwrap().into(),
            staging: OnceLock::new(),
            used_storage: AtomicBool::new(false),
            platform: format!("{SDK}-{os}-{arch}{suffix}"),
            wrong_platform: format!("{SDK}-{os}-{wrong_arch}{suffix}"),
            host: format!("{os}/{arch}{suffix}"),
        }
    }

    fn normalize(&self, value: &Value) -> Value {
        let value = felan_json::to_string(value)
            .replace(&self.wrong_platform, "$wrong-platform")
            .replace(&self.platform, "$platform")
            .replace(&format!("for {}:", self.host), "for $host:");
        let value = match self.staging.get() {
            Some(path) => value
                .replace(path, "$staging")
                .replace(path.strip_prefix("claude-code/").unwrap(), "$staging-name"),
            None => value,
        };
        felan_json::parse(&value).unwrap()
    }

    fn expand(&self, value: &str) -> String {
        let value = value
            .replace("$wrong-platform", &self.wrong_platform)
            .replace("$platform", &self.platform)
            .replace("$host", &self.host);
        match self.staging.get() {
            Some(path) => value
                .replace("$staging-name", path.strip_prefix("claude-code/").unwrap())
                .replace("$staging", path),
            None => value,
        }
    }

    fn step(&self, request: Value) -> rt::Result<Value> {
        let step = self.steps.lock().unwrap().next();
        let expected = step
            .unwrap_or_else(|| panic!("{} made an extra request: {request}", self.case["name"]));
        assert_eq!(
            self.normalize(&request),
            expected[0],
            "{}",
            self.case["name"]
        );
        if let Some(error) = expected.get(1).and_then(|v| v.get("error")) {
            let message = self.expand(error["message"].as_str().unwrap());
            return match error["code"].as_str() {
                Some(code) => Err(rt::Error::System {
                    code: code.into(),
                    message,
                }),
                None => Err(rt::Error::message(message)),
            };
        }
        Ok(expected[1].clone())
    }

    fn relative<'p>(&self, path: &'p Path) -> &'p Path {
        path.strip_prefix(&self.root).unwrap_or_else(|_| {
            panic!(
                "{} used a path outside agent storage: {}",
                self.case["name"],
                path.display()
            )
        })
    }

    fn compare_result(&self, result: Result<PathBuf, String>, expected: &Value) {
        match result {
            Ok(path) => {
                let entry = self.relative(&path);
                let dir = entry
                    .parent()
                    .unwrap()
                    .file_name()
                    .unwrap()
                    .to_str()
                    .unwrap();
                let actual = json!({
                    "available": true,
                    "version": dir.strip_prefix("agent-sdk-").unwrap(),
                    "entryPath": entry,
                });
                assert_eq!(actual, *expected, "{}", self.case["name"]);
            }
            Err(reason) => {
                assert_eq!(expected["available"], false, "{}", self.case["name"]);
                let actual = self.normalize(&json!(reason));
                if self.case["name"] == "manifest not json" {
                    let prefix = "Claude Agent SDK is not installed or is incomplete; run /claude-code install. ";
                    assert!(expected["reason"].as_str().unwrap().starts_with(prefix));
                    let diagnostic = actual.as_str().unwrap().strip_prefix(prefix).unwrap();
                    assert!(diagnostic.contains("line 1 column"), "{diagnostic}");
                } else {
                    assert_eq!(actual, expected["reason"], "{}", self.case["name"]);
                }
            }
        }
    }

    fn finish(&self) {
        assert_eq!(
            !self.used_storage.load(Ordering::Relaxed),
            self.case["passive"].as_bool().unwrap(),
            "{} accessed agent storage",
            self.case["name"]
        );
        let remaining = self.steps.lock().unwrap().next();
        assert_eq!(remaining, None, "{} missed a request", self.case["name"]);
    }
}

#[async_trait]
impl rt::AgentRuntime for Replay<'_> {
    fn kind(&self) -> rt::RuntimeKind {
        match self.case["kind"].as_str().unwrap() {
            "host" => rt::RuntimeKind::Host,
            "docker" => rt::RuntimeKind::Docker,
            "daytona" => rt::RuntimeKind::Daytona,
            name => panic!("unknown runtime {name}"),
        }
    }

    fn cwd(&self) -> &Path {
        Path::new(WORKSPACE)
    }

    fn logger(&self) -> &dyn rt::Logger {
        self
    }

    fn files(&self) -> Option<&dyn rt::RuntimeFiles> {
        (!self.case["noMove"].as_bool().unwrap()).then_some(self)
    }

    fn storage(&self, scope: rt::StorageScope) -> &dyn rt::AgentRuntimeStorage {
        assert_eq!(scope, rt::StorageScope::Agent, "{}", self.case["name"]);
        self.used_storage.store(true, Ordering::Relaxed);
        self
    }

    async fn exec(
        &self,
        command: &str,
        args: &[String],
        opts: &rt::ExecOptions,
    ) -> rt::Result<rt::ExecResult> {
        let cwd = opts.cwd.as_deref().unwrap();
        let cwd = if cwd == self.cwd() {
            cwd
        } else {
            self.relative(cwd)
        };
        let result = self.step(json!(["exec", command, args, cwd, opts.timeout]))?;
        Ok(serde_json::from_value(result).unwrap())
    }

    async fn shell(&self, _: &str, _: &rt::ShellOptions) -> rt::Result<rt::ExecResult> {
        unreachable!()
    }
    async fn read_file(&self, _: &Path, _: &rt::FileReadOptions) -> rt::Result<Vec<u8>> {
        unreachable!()
    }
    async fn write_file(&self, _: &Path, _: &[u8], _: &rt::FileWriteOptions) -> rt::Result<()> {
        unreachable!()
    }
    async fn list_files(&self, _: &Path, _: &rt::ListFilesOptions) -> rt::Result<Vec<PathBuf>> {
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
        unreachable!()
    }
}

#[async_trait]
impl rt::AgentRuntimeStorage for Replay<'_> {
    fn root(&self) -> &Path {
        &self.root
    }

    async fn read_file(&self, path: &Path, _: &rt::FileReadOptions) -> rt::Result<Vec<u8>> {
        let result = self.step(json!(["read", path]))?;
        Ok(self.expand(result.as_str().unwrap()).into_bytes())
    }

    async fn write_file(&self, path: &Path, content: &[u8]) -> rt::Result<()> {
        let request = if path.ends_with("package-lock.json") {
            assert_eq!(content, LOCK.as_bytes());
            json!(["write-lock", path])
        } else {
            json!(["write", path, std::str::from_utf8(content).unwrap()])
        };
        self.step(request)?;
        Ok(())
    }

    async fn list_files(
        &self,
        path: &Path,
        opts: &rt::ListFilesOptions,
    ) -> rt::Result<Vec<PathBuf>> {
        let result = self.step(json!([
            "list",
            path,
            opts.pattern,
            opts.include_directories,
            opts.recursive,
            opts.limit
        ]))?;
        Ok(result
            .as_array()
            .unwrap()
            .iter()
            .map(|p| self.expand(p.as_str().unwrap()).into())
            .collect())
    }

    async fn mkdir(&self, path: &Path, recursive: bool) -> rt::Result<()> {
        let stage = path.to_str().unwrap();
        let (target, uuid) = stage.split_once(".staging-").unwrap();
        assert_eq!(
            target,
            format!("claude-code/agent-sdk-{}", pinned_version())
        );
        assert_eq!(uuid::Uuid::parse_str(uuid).unwrap().get_version_num(), 4);
        self.staging.set(stage.into()).unwrap();
        self.step(json!(["mkdir", path, recursive]))?;
        Ok(())
    }

    async fn remove(&self, path: &Path, recursive: bool) -> rt::Result<()> {
        self.step(json!(["remove", path, recursive]))?;
        Ok(())
    }

    async fn append_file(&self, _: &Path, _: &[u8]) -> rt::Result<()> {
        unreachable!()
    }
}

#[async_trait]
impl rt::RuntimeFiles for Replay<'_> {
    async fn inspect(&self, path: &Path) -> rt::Result<rt::RuntimeFileInfo> {
        let path = self.relative(path);
        let info = self.step(json!(["inspect", path]))?;
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_millis() as f64;
        let modified_at = info["age"].as_f64().map_or_else(
            || {
                assert_eq!(info["age"], "non-finite");
                f64::NEG_INFINITY
            },
            |age| now - age,
        );
        Ok(rt::RuntimeFileInfo {
            kind: serde_json::from_value(info["kind"].clone()).unwrap(),
            identity: path.to_str().unwrap().into(),
            size: 0,
            modified_at,
        })
    }

    async fn move_file(&self, source: &Path, target: &Path) -> rt::Result<()> {
        self.step(json!([
            "move",
            self.relative(source),
            self.relative(target)
        ]))?;
        Ok(())
    }

    async fn canonical_path(&self, _: &Path) -> rt::Result<PathBuf> {
        unreachable!()
    }
    async fn remove_empty_directory(&self, _: &Path) -> rt::Result<()> {
        unreachable!()
    }
    async fn touch(&self, _: &Path, _: f64) -> rt::Result<()> {
        unreachable!()
    }
    async fn ensure_private_directory(&self, _: &Path, _: bool) -> rt::Result<()> {
        unreachable!()
    }
    async fn snapshot(&self, _: &Path, _: usize) -> rt::Result<rt::RuntimeFileSnapshot> {
        unreachable!()
    }
    async fn append(&self, _: &Path, _: &[u8], _: Option<&rt::RuntimeFileInfo>) -> rt::Result<()> {
        unreachable!()
    }
}

impl rt::Logger for Replay<'_> {
    fn level(&self) -> rt::LoggerLevel {
        rt::LoggerLevel::Warn
    }
    fn child(&self, _: rt::LoggerFields) -> Arc<dyn rt::Logger> {
        unreachable!()
    }
    fn emit(&self, level: rt::LoggerLevel, fields: rt::LoggerFields, message: Option<&str>) {
        assert_eq!(level, rt::LoggerLevel::Warn);
        assert!(fields.is_empty());
        self.step(json!(["warn", message])).unwrap();
    }
}

fn pinned_version() -> String {
    felan_json::parse(LOCK).unwrap()["packages"][""]["dependencies"][SDK]
        .as_str()
        .unwrap()
        .into()
}

#[test]
#[cfg_attr(not(feature = "migration"), ignore = "needs the TypeScript original")]
fn reviewed_lockfile_matches_original_bytes_and_pins() {
    fn repository_text(path: &str) -> &'static str {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .join(path);
        Box::leak(std::fs::read_to_string(path).unwrap().into_boxed_str())
    }
    fn original() -> &'static str {
        repository_text("packages/ext-claude-code/src/managed/agent-sdk-package-lock.json")
    }
    assert_eq!(LOCK, original());
    let lock = felan_json::parse(LOCK).unwrap();
    assert_eq!(lock["lockfileVersion"], 3);
    let packages = lock["packages"].as_object().unwrap();
    assert_eq!(packages.len() - 1, 111);
    for (name, entry) in packages.iter().filter(|(name, _)| !name.is_empty()) {
        assert!(
            entry["integrity"].as_str().unwrap().starts_with("sha512-"),
            "{name}"
        );
        assert!(
            entry["resolved"]
                .as_str()
                .unwrap()
                .starts_with("https://registry.npmjs.org/"),
            "{name}"
        );
    }
    let deps = packages[""]["dependencies"].as_object().unwrap();
    let mut names: Vec<_> = deps.keys().map(String::as_str).collect();
    names.sort_unstable();
    assert_eq!(
        names,
        [SDK, "@anthropic-ai/sdk", "@modelcontextprotocol/sdk", "zod"]
    );
    for (name, pin) in deps {
        assert_eq!(packages[&format!("node_modules/{name}")]["version"], *pin);
    }
    let platforms = packages[&format!("node_modules/{SDK}")]["optionalDependencies"]
        .as_object()
        .unwrap();
    assert_eq!(platforms.len(), 8);
    for (name, version) in platforms {
        assert_eq!(*version, deps[SDK]);
        assert_eq!(
            packages[&format!("node_modules/{name}")]["version"],
            *version
        );
    }
}

#[tokio::test]
async fn original_managed_install_traces() {
    let cases = felan_json::parse(include_str!("managed.json")).unwrap();
    for group in cases.as_array().unwrap() {
        for case in group["replay"].as_array().unwrap() {
            let runtime = Replay::new(case);
            let result = ClaudeCodeExtension::install(&runtime, |message| {
                runtime.step(json!(["status", message])).unwrap();
            })
            .await;
            runtime.compare_result(result, &case["result"]);
            if let Some(followup) = case.get("followup") {
                runtime.compare_result(ClaudeCodeExtension::inspect(&runtime).await, followup);
            }
            runtime.finish();
        }
    }
}

#[tokio::test]
async fn original_managed_inspection_traces() {
    let cases = felan_json::parse(include_str!("inspect.json")).unwrap();
    for case in cases["replay"].as_array().unwrap() {
        let runtime = Replay::new(case);
        runtime.compare_result(
            ClaudeCodeExtension::inspect(&runtime).await,
            &case["result"],
        );
        runtime.finish();
    }
}
