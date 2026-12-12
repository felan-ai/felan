use std::{fs, os::unix::fs::PermissionsExt, path::Path};

use async_trait::async_trait;
use felan_runtime::{
    AgentRuntimePrivateRuntime, AgentRuntimeProcess, AgentRuntimeProcesses, AgentRuntimeStorage,
    Error, FileReadOptions, FileWriteOptions, HostAgentRuntime, HostAgentRuntimeOptions,
    ListFilesOptions, Logger, Result as RuntimeResult, RuntimeKind, ShellProcessOptions,
};
use tempfile::TempDir;

use super::*;
use crate::{cache::CacheManager, installer::install_managed_codebase_memory};

const LIMIT: Duration = Duration::from_secs(30);

struct Fixture {
    runtime: Arc<FakeRuntime>,
    scratch: TempDir,
    program: PathBuf,
}

impl Fixture {
    fn new(stdio: bool) -> Self {
        let scratch = tempfile::tempdir_in("/tmp").unwrap();
        let root = scratch.path().canonicalize().unwrap();
        let session = root.join("session");
        let agent = root.join("agent");
        let private = root.join("private");
        let program = agent.join(BIN_PATH).join(BINARY);
        fs::create_dir(&session).unwrap();
        fs::create_dir_all(program.parent().unwrap()).unwrap();
        fs::create_dir(&private).unwrap();
        fs::write(&program, include_bytes!("frontend.sh")).unwrap();
        fs::set_permissions(&program, fs::Permissions::from_mode(0o700)).unwrap();
        let runtime = Arc::new(FakeRuntime {
            host: HostAgentRuntime::new(root, HostAgentRuntimeOptions::new(session, agent))
                .unwrap(),
            kind: if stdio {
                RuntimeKind::Host
            } else {
                RuntimeKind::Daytona
            },
            private,
            program: program.clone(),
            startup_gate: None,
        });
        Self {
            runtime,
            scratch,
            program,
        }
    }

    async fn acquire(&self) -> Lease {
        acquire(
            self.runtime.clone(),
            detect(self.runtime.as_ref()).await.unwrap(),
        )
        .await
    }

    fn events(&self) -> String {
        fs::read_to_string(self.scratch.path().join("private/events")).unwrap()
    }
}

#[tokio::test]
async fn negotiates_stdio_and_shares_only_the_same_root() {
    timeout(LIMIT, async {
        let first = Fixture::new(true);
        let other = Fixture::new(true);
        let root = first.acquire().await;
        let child = first.acquire().await;
        let isolated = other.acquire().await;
        assert!(Arc::ptr_eq(&root.client, &child.client));
        assert!(!Arc::ptr_eq(&root.client, &isolated.client));

        let call = || {
            root.client
                .call("hello", json!({}), CancellationToken::new())
        };
        assert_eq!(call().await.unwrap(), json!({"greeting": "répo"}));
        child.release().await;
        child.release().await;
        assert_eq!(call().await.unwrap(), json!({"greeting": "répo"}));
        assert_eq!(first.events(), "start\n");
        root.release().await;
        assert_eq!(first.events(), "start\nclose\n");
        assert_eq!(call().await.unwrap_err(), CLIENT_CLOSED);
        isolated.release().await;
    })
    .await
    .unwrap();
}

#[tokio::test(flavor = "current_thread")]
async fn cached_client_survives_frontend_runtime_shutdown() {
    timeout(LIMIT, async {
        let fixture = Arc::new(Fixture::new(true));
        let builder = fixture.clone();
        let (ready, built) = oneshot::channel();
        let (stop, keep_alive) = oneshot::channel();
        let owner = std::thread::spawn(move || {
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap()
                .block_on(async {
                    let lease = builder.acquire().await;
                    let greeting = lease
                        .client
                        .call("hello", json!({}), CancellationToken::new())
                        .await
                        .unwrap();
                    assert!(ready.send((lease.client.clone(), greeting)).is_ok());
                    keep_alive.await.unwrap();
                    lease
                })
        });
        let (original, greeting) = built.await.unwrap();
        let lease = fixture.acquire().await;
        let client = &lease.client;
        assert!(Arc::ptr_eq(&original, client));
        let call = |name| client.call(name, json!({}), CancellationToken::new());
        let started = fixture.events();
        assert_eq!(call("hello").await.unwrap(), greeting);
        assert_eq!(fixture.events(), started);

        let shutdown = async {
            call("await_hold").await.unwrap();
            stop.send(()).unwrap();
            let first_lease = owner.join().unwrap();
            (first_lease, call("hello").await)
        };
        let (held, (first_lease, afterwards)) = tokio::join!(biased; call("hold"), shutdown);
        assert_eq!(afterwards.unwrap(), greeting);
        assert_eq!(held.unwrap_err(), FRONTEND_RUNTIME_STOPPED);
        lease.release().await;
        first_lease.release().await;
        assert!(call("hello").await.is_err());
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn reacquisition_waits_for_shutdown_of_pending_startup() {
    timeout(LIMIT, async {
        let mut fixture = Fixture::new(true);
        let gate = StartupGate::default();
        Arc::get_mut(&mut fixture.runtime).unwrap().startup_gate = Some(gate.clone());
        let invocation = detect(fixture.runtime.as_ref()).await.unwrap();
        let lease = acquire(fixture.runtime.clone(), invocation.clone()).await;
        let request = lease
            .client
            .call("hello", json!({}), CancellationToken::new());
        let shutdown = async {
            gate.entered.cancelled().await;
            assert!(lease.client.busy());
            let replace = async {
                lease.client.closed.cancelled().await;
                let acquire = acquire(fixture.runtime.clone(), invocation);
                tokio::pin!(acquire);
                assert!(futures::poll!(&mut acquire).is_pending());
                gate.allowed.cancel();
                acquire.await
            };
            let ((), replacement) = tokio::join!(lease.release(), replace);
            replacement
        };
        let (result, replacement) = tokio::join!(request, shutdown);
        assert_eq!(result.unwrap_err(), CLIENT_CLOSED);
        assert!(!Arc::ptr_eq(&lease.client, &replacement.client));
        assert_eq!(fixture.events(), "start\nclose\n");
        assert_eq!(
            replacement
                .client
                .call("hello", json!({}), CancellationToken::new())
                .await
                .unwrap(),
            json!({"greeting": "répo"})
        );
        replacement.release().await;
        assert_eq!(fixture.events(), "start\nclose\nstart\nclose\n");
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn cancels_pending_request_and_ignores_its_late_reply() {
    timeout(LIMIT, async {
        let fixture = Fixture::new(true);
        let lease = fixture.acquire().await;
        let client = &lease.client;
        let hello = || client.call("hello", json!({}), CancellationToken::new());
        hello().await.unwrap();

        let signal = CancellationToken::new();
        let query = client.call("hold", json!({}), signal.clone());
        let control = async {
            assert_eq!(
                client
                    .call("await_hold", json!({}), CancellationToken::new())
                    .await
                    .unwrap(),
                "ready"
            );
            assert!(client.busy());
            signal.cancel();
            client.wait_idle().await;
            assert!(!client.busy());
        };
        let (cancelled, ()) = tokio::join!(biased; query, control);
        assert_eq!(
            cancelled.unwrap_err(),
            "tools/call timed out or was cancelled"
        );
        assert_eq!(hello().await.unwrap(), json!({"greeting": "répo"}));
        lease.release().await;
        let events = fixture.events();
        assert_eq!(events.matches("start\n").count(), 1);
        assert!(events.contains("\"method\":\"notifications/cancelled\""));
        assert!(events.contains("\"reason\":\"cancelled\""));
        assert!(events.ends_with("close\n"));
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn reports_rpc_and_tool_errors_and_reopens_after_exit() {
    timeout(LIMIT, async {
        let fixture = Fixture::new(true);
        let lease = fixture.acquire().await;
        let call = |name| lease.client.call(name, json!({}), CancellationToken::new());
        assert_eq!(
            call("rpc_error").await.unwrap_err(),
            r#"{"code":-32601,"message":"missing"}"#
        );
        assert_eq!(call("tool_error").await.unwrap_err(), "first second");
        assert_eq!(call("exit").await.unwrap_err(), FRONTEND_EXITED);
        assert_eq!(call("hello").await.unwrap(), json!({"greeting": "répo"}));
        lease.release().await;
        assert_eq!(fixture.events(), "start\nstart\nclose\n");
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn closes_frontend_before_recovering_and_retries_index() {
    timeout(LIMIT, async {
        let fixture = Fixture::new(true);
        let lease = fixture.acquire().await;
        let logs = fixture.runtime.storage(StorageScope::Agent).root().join(CACHE_PATH).join("logs");
        fs::create_dir_all(&logs).unwrap();
        fs::write(
            logs.join(".worker-log-Test"),
            "CBM index worker could not start: active daemon coordination could not be verified safely\n",
        ).unwrap();
        assert_eq!(lease.client.call("index_repository", json!({}), CancellationToken::new()).await.unwrap(), json!({"project": "indexed"}));
        lease.release().await;
        assert_eq!(fixture.events(), "start\nclose\nstop\nstart\nclose\n");
    }).await.unwrap();
}

#[tokio::test]
async fn uses_session_cache_and_quotes_one_shot_arguments() {
    timeout(LIMIT, async {
        let fixture = Fixture::new(false);
        let first = fixture.acquire().await;
        let second = fixture.acquire().await;
        assert!(!Arc::ptr_eq(&first.client, &second.client));
        assert_eq!(
            first
                .client
                .call(
                    "quote'name",
                    json!({"text": "a'b"}),
                    CancellationToken::new()
                )
                .await
                .unwrap(),
            json!({"oneShot": true})
        );
        first.release().await;
        second.release().await;
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn evicts_oldest_cache_using_fresh_upstream_sizes_and_hashed_paths() {
    timeout(LIMIT, async {
        let fixture = Fixture::new(true);
        let lease = fixture.acquire().await;
        let runtime = fixture.runtime.clone();
        let storage = runtime.storage(StorageScope::Agent);
        let reported = Arc::new(Mutex::new(Vec::new()));
        let reports = reported.clone();
        let telemetry = Arc::new(move |event: &str, fields| {
            reports.lock().unwrap().push((event.to_owned(), fields));
        });
        let cache = CacheManager::new(runtime.clone(), Some(9), telemetry);
        storage
            .write_file(
                Path::new("codebase-memory/lru.json"),
                br#"{"version":1,"entries":[{"project":"invalid","bytes":-1,"lastAccessedAt":0}]}"#,
            )
            .await
            .unwrap();
        cache.record("../outside", 0, &lease.client).await.unwrap();
        let marker = "codebase-memory/cache";
        let files = storage
            .list_files(
                Path::new(marker),
                &ListFilesOptions {
                    recursive: true,
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].components().count(), 2);
        assert_eq!(files[0].components().next().unwrap().as_os_str().len(), 64);
        assert!(files[0].ends_with(".felan-lru"));
        cache.record("new", 0, &lease.client).await.unwrap();
        let manifest = storage
            .read_file(
                Path::new("codebase-memory/lru.json"),
                &FileReadOptions::default(),
            )
            .await
            .unwrap();
        let manifest = felan_json::parse(std::str::from_utf8(&manifest).unwrap()).unwrap();
        let entries = manifest["entries"].as_array().unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0]["project"], "new");
        assert!(!storage.root().join(marker).join(&files[0]).exists());
        lease.release().await;
        assert_eq!(fixture.events(), "start\ndelete\nclose\n");
        let reported = reported.lock().unwrap();
        assert_eq!(
            reported
                .iter()
                .map(|(name, _)| name.as_str())
                .collect::<Vec<_>>(),
            ["cache_size", "cache_eviction", "cache_size"]
        );
        assert_eq!(
            reported[2].1,
            json!({"bytes": 6.0, "maxBytes": 9, "projects": 1})
        );
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn evicts_the_only_project_if_it_exceeds_the_cap() {
    timeout(LIMIT, async {
        let fixture = Fixture::new(true);
        let lease = fixture.acquire().await;
        let cache = CacheManager::new(fixture.runtime.clone(), Some(5), Arc::new(|_, _| {}));
        cache.record("oversized", 6, &lease.client).await.unwrap();
        let storage = fixture.runtime.storage(StorageScope::Agent);
        let manifest = storage
            .read_file(
                Path::new("codebase-memory/lru.json"),
                &FileReadOptions::default(),
            )
            .await
            .unwrap();
        assert_eq!(manifest.as_slice(), br#"{"version":1,"entries":[]}"#);
        assert!(!storage.root().join(CACHE_PATH).exists());
        lease.release().await;
        assert_eq!(fixture.events(), "start\ndelete oversized\nclose\n");
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn detection_prefers_the_reviewed_managed_binary_and_reports_incompatibility() {
    let fixture = Fixture::new(true);
    let runtime = fixture.runtime.as_ref();
    let invocation = detect(runtime).await.unwrap();
    assert_eq!(invocation.command, fixture.program.to_str().unwrap());
    assert_eq!(invocation.source, Source::Managed);
    assert_eq!(invocation.version, CODEBASE_MEMORY_VERSION);
    fs::write(
        &fixture.program,
        "#!/bin/sh\nprintf '%s\\n' 'binary 0.12.0' >&2\n",
    )
    .unwrap();
    assert_eq!(
        detect(runtime).await.unwrap_err(),
        "Installed codebase-memory-mcp 0.12.0, 0.10.0 is incompatible; reviewed version 0.11.0 is required."
    );
}

#[tokio::test]
async fn installer_rejects_bad_hash_without_executing_and_removes_staging() {
    let fixture = Fixture::new(false);
    let runtime = fixture.runtime.as_ref();
    let mut status = Vec::new();
    let error = install_managed_codebase_memory(runtime, |message| status.push(message.to_owned()))
        .await
        .unwrap_err();
    assert_eq!(
        error,
        "Managed Codebase Memory installation failed: Installer SHA-256 mismatch; refusing to execute it."
    );
    assert_eq!(
        status,
        ["Downloading the pinned Codebase Memory installer..."]
    );
    let mut staged = fs::read_dir(
        runtime
            .storage(StorageScope::Session)
            .root()
            .join("codebase-memory"),
    )
    .unwrap();
    assert!(staged.next().is_none());
}

struct FakeRuntime {
    host: HostAgentRuntime,
    kind: RuntimeKind,
    private: PathBuf,
    program: PathBuf,
    startup_gate: Option<StartupGate>,
}

#[derive(Clone, Default)]
struct StartupGate {
    entered: CancellationToken,
    allowed: CancellationToken,
}

#[async_trait]
impl AgentRuntimeProcesses for FakeRuntime {
    async fn start_shell(
        &self,
        _command: &str,
        _options: &ShellProcessOptions,
    ) -> RuntimeResult<Arc<dyn AgentRuntimeProcess>> {
        Err(Error::message("Unexpected fixture shell process"))
    }

    async fn start_stdio(
        &self,
        command: &str,
        args: &[String],
        options: &StdioProcessOptions,
    ) -> RuntimeResult<Arc<dyn AgentRuntimeStdioProcess>> {
        assert_eq!(Path::new(command), self.program);
        if args.is_empty() {
            if let Some(gate) = &self.startup_gate {
                gate.entered.cancel();
                gate.allowed.cancelled().await;
            }
        } else {
            assert_eq!(args, ["daemon", "stop"]);
        }
        self.host.start_stdio(command, args, options).await
    }
}

#[async_trait]
impl AgentRuntimePrivateRuntime for FakeRuntime {
    async fn ensure_directory(&self, namespace: &str) -> RuntimeResult<PathBuf> {
        assert!(namespace.starts_with("felan-cbm-"));
        Ok(self.private.clone())
    }
}

#[async_trait]
impl AgentRuntime for FakeRuntime {
    fn kind(&self) -> RuntimeKind {
        self.kind
    }
    fn cwd(&self) -> &Path {
        self.host.cwd()
    }
    fn logger(&self) -> &dyn Logger {
        self.host.logger()
    }
    fn processes(&self) -> Option<&dyn AgentRuntimeProcesses> {
        if self.kind == RuntimeKind::Host {
            Some(self)
        } else {
            None
        }
    }
    fn private_runtime(&self) -> Option<&dyn AgentRuntimePrivateRuntime> {
        Some(self)
    }
    fn storage(&self, scope: StorageScope) -> &dyn AgentRuntimeStorage {
        self.host.storage(scope)
    }

    async fn exec(
        &self,
        command: &str,
        args: &[String],
        options: &ExecOptions,
    ) -> RuntimeResult<ExecResult> {
        if Path::new(command) == self.program {
            assert_eq!(args, ["--version"]);
            return self.host.exec(command, args, options).await;
        }
        let stdout = match command {
            BINARY => "codebase-memory-mcp 0.10.0".into(),
            "curl" => {
                assert_eq!(
                    &args[..10],
                    [
                        "--proto",
                        "=https",
                        "--tlsv1.2",
                        "--fail",
                        "--silent",
                        "--show-error",
                        "--location",
                        "--max-filesize",
                        "131072",
                        "https://raw.githubusercontent.com/DeusData/codebase-memory-mcp/8972ea69c6ad94b1ef1d4ffbf0a92d78d2db1798/install.sh"
                    ]
                );
                assert_eq!(args[10], "--output");
                let session = self.storage(StorageScope::Session);
                let relative = Path::new(&args[11]).strip_prefix(session.root()).unwrap();
                session.write_file(relative, b"tampered installer").await?;
                String::new()
            }
            _ => return Err(Error::message("Unexpected fixture exec")),
        };
        Ok(ExecResult {
            stdout,
            stderr: String::new(),
            code: 0,
            killed: false,
            truncated: None,
        })
    }

    async fn shell(&self, command: &str, options: &ShellOptions) -> RuntimeResult<ExecResult> {
        let prefix = format!(
            "{} cli --json ",
            shell_quote(self.program.to_str().unwrap())
        );
        assert!(
            command.starts_with(&prefix),
            "Unexpected fixture shell command"
        );
        self.host.shell(command, options).await
    }

    async fn read_file(&self, path: &Path, options: &FileReadOptions) -> RuntimeResult<Vec<u8>> {
        self.host.read_file(path, options).await
    }
    async fn write_file(
        &self,
        path: &Path,
        bytes: &[u8],
        options: &FileWriteOptions,
    ) -> RuntimeResult<()> {
        self.host.write_file(path, bytes, options).await
    }
    async fn list_files(
        &self,
        path: &Path,
        options: &ListFilesOptions,
    ) -> RuntimeResult<Vec<PathBuf>> {
        self.host.list_files(path, options).await
    }
    async fn mkdir(&self, path: &Path, recursive: bool) -> RuntimeResult<()> {
        self.host.mkdir(path, recursive).await
    }
    async fn remove(&self, path: &Path, recursive: bool) -> RuntimeResult<()> {
        self.host.remove(path, recursive).await
    }
    async fn read_agent_file(&self, path: &Path) -> RuntimeResult<Vec<u8>> {
        self.host.read_agent_file(path).await
    }
    fn get_environment_variable(&self, name: &str) -> RuntimeResult<Option<String>> {
        self.host.get_environment_variable(name)
    }
}
