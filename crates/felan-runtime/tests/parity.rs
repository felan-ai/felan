#![cfg(unix)]
use felan_runtime::*;
use nix::{
    errno::Errno,
    sys::signal::{Signal, kill},
    unistd::Pid,
};
use serde_json::{Value, json};
use std::{
    io::Write,
    os::unix::fs::{PermissionsExt, symlink},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::time::{sleep, timeout};
fn path(s: &str) -> &Path {
    Path::new(s)
}
fn number(o: &Value, k: &str) -> Option<usize> {
    o[k].as_u64().map(|n| n as usize)
}
fn flag(o: &Value, k: &str) -> bool {
    o[k].as_bool() == Some(true)
}
fn strings(v: &Value) -> Vec<String> {
    v.as_array()
        .into_iter()
        .flatten()
        .map(|s| s.as_str().unwrap().to_owned())
        .collect()
}
fn bytes(v: &Value) -> Vec<u8> {
    v.as_array()
        .into_iter()
        .flatten()
        .map(|b| b.as_u64().unwrap() as u8)
        .collect()
}
fn fields(v: Value) -> LoggerFields {
    v.as_object().unwrap().clone()
}
fn env(o: &Value) -> Environment {
    o["env"]
        .as_object()
        .into_iter()
        .flatten()
        .map(|(k, v)| (k.clone(), v.as_str().unwrap().into()))
        .collect()
}
async fn logs() -> Value {
    let records = Arc::new(Mutex::new(Vec::new()));
    let output = records.clone();
    let logger = create_logger(LoggerOptions {
        destination: Some(Arc::new(move |r| {
            output.lock().unwrap().push(r);
            Err(Error::message("sink failed"))
        })),
        bindings: fields(json!({"component":"core"})),
        now: Some(Arc::new(|| time::OffsetDateTime::UNIX_EPOCH)),
        ..Default::default()
    });
    create_silent_logger().error(Default::default(), Some("nope"));
    logger.debug(Default::default(), Some("hidden"));
    logger.info(fields(json!({"count":2})), Some("kept"));
    logger
        .child(fields(json!({"request":"prune"})))
        .warn(Default::default(), Some("child"));
    logger.error(
        fields(json!({"ok":true,"err":{"name":"Error","message":"boom"}})),
        None,
    );
    let done = Arc::new(tokio::sync::Notify::new());
    let sent = done.clone();
    let dest = async_logger_destination(tokio::runtime::Handle::current(), move |_| {
        let sent = sent.clone();
        async move {
            sent.notify_one();
            Err(Error::message("async sink failed"))
        }
    });
    create_logger(LoggerOptions {
        destination: Some(dest),
        ..Default::default()
    })
    .warn(Default::default(), Some("still ok"));
    let called = timeout(Duration::from_secs(10), done.notified())
        .await
        .is_ok();
    json!([
        called,
        LOG_LEVELS,
        is_log_level("debug"),
        is_logger_level("off"),
        is_logger_level("trace"),
        *records.lock().unwrap()
    ])
}
struct FixtureClassifier;
#[async_trait::async_trait]
impl Classifier for FixtureClassifier {
    async fn classify(
        &self,
        _: &Value,
        _: &ClassifierQuestions,
        _: Option<&CancellationToken>,
    ) -> Result<ClassifierEvaluation> {
        Ok(ClassifierEvaluation::default())
    }
}
async fn until(handle: &dyn AgentRuntimeProcess, marker: Option<&str>) -> Result<()> {
    timeout(Duration::from_secs(15), async {
        let mut offset = 0;
        let mut output = vec![];
        loop {
            let snapshot = handle
                .read(
                    offset,
                    &ProcessReadOptions {
                        wait_ms: 500,
                        ..Default::default()
                    },
                )
                .await?;
            offset = snapshot.next_offset;
            if let Some(marker) = marker {
                output.extend_from_slice(&snapshot.output);
                if String::from_utf8_lossy(&output).contains(marker) {
                    break;
                }
                if !snapshot.running {
                    return Err(Error::message("exited before marker"));
                }
            } else if !snapshot.running {
                break;
            }
        }
        Ok(())
    })
    .await
    .map_err(|_| Error::message("timed out waiting for child"))?
}
fn snap(s: ProcessSnapshot) -> Value {
    let output = String::from_utf8_lossy(&s.output).into_owned();
    let mut v = json!(s);
    v["output"] = output.into();
    v
}
async fn process_case(r: &HostAgentRuntime, kind: &str, command: &str, o: &Value) -> Result<Value> {
    let cwd = o["cwd"].as_str().map(PathBuf::from);
    let shell = ShellProcessOptions {
        shell_flavor: if o["shellFlavor"] == "default" {
            ShellFlavor::Default
        } else {
            ShellFlavor::Posix
        },
        shell: o["shell"].as_str().map(str::to_owned),
        login: Some(false),
        cwd: cwd.clone(),
        env: env(o),
        stdin: flag(o, "stdin"),
    };
    let stdio = if kind == "stdio" {
        Some(
            r.processes()
                .unwrap()
                .start_stdio(
                    command,
                    &strings(&o["args"]),
                    &StdioProcessOptions {
                        cwd,
                        env: env(o),
                        unlisted: false,
                    },
                )
                .await?,
        )
    } else {
        None
    };
    let h: Arc<dyn AgentRuntimeProcess> = match &stdio {
        Some(handle) => handle.clone(),
        None if kind == "pty" => {
            r.terminals()
                .unwrap()
                .start_shell(
                    command,
                    &TerminalOptions {
                        process: shell,
                        id: None,
                    },
                )
                .await?
        }
        None => r.processes().unwrap().start_shell(command, &shell).await?,
    };
    let mut cleanup_group = flag(o, "killGroup");
    let result = async {
        if let Some(marker) = o["ready"].as_str() {
            until(&*h, Some(marker)).await?
        }
        if let Some(data) = o["input"].as_str() {
            h.write(data.as_bytes()).await?
        }
        if flag(o, "interrupt") {
            h.interrupt().await?
        }
        if let Some(s) = o["terminate"].as_str() {
            h.terminate(if s == "SIGKILL" {
                TerminationSignal::Kill
            } else {
                TerminationSignal::Term
            })
            .await?;
            cleanup_group = false;
        }
        if flag(o, "closeInput") {
            stdio.as_ref().unwrap().close_input().await?
        }
        until(&*h, None).await?;
        let opt = ProcessReadOptions {
            max_bytes: number(o, "maxBytes"),
            ..Default::default()
        };
        let mut results = vec![snap(
            h.read(o["afterOffset"].as_u64().unwrap_or(0), &opt).await?,
        )];
        if let Some(s) = &stdio {
            results.extend([
                snap(s.read_stdout(0, &opt).await?),
                snap(s.read_stderr(0, &opt).await?),
            ])
        }
        if let Some(name) = o["afterExit"].as_str() {
            if flag(o, "disposeBefore") {
                h.dispose().await?
            }
            tokio::fs::write(r.cwd().join(format!("{name}.go")), b"").await?;
            let done = timeout(Duration::from_secs(10), async {
                let file = r.cwd().join(format!("{name}.done"));
                while tokio::fs::read(&file).await.ok().as_deref() != Some(b"done") {
                    sleep(Duration::from_millis(10)).await
                }
            })
            .await
            .is_ok();
            if !done {
                return Err(Error::message("timed out waiting for late descendant"));
            }
            cleanup_group = false;
            results.push(done.into());
            let offset = if flag(o, "disposeBefore") {
                0
            } else {
                results[0]["nextOffset"].as_u64().unwrap()
            };
            results.push(snap(h.read(offset, &Default::default()).await?));
        }
        h.dispose().await?;
        h.dispose().await?;
        results.push(snap(h.read(0, &Default::default()).await?));
        Ok(json!(results))
    }
    .await;
    if cleanup_group && let Some(pid) = h.pid() {
        let _ = kill(Pid::from_raw(-(pid as i32)), Signal::SIGKILL);
    }
    h.dispose().await?;
    result
}
async fn group_cancel(r: &HostAgentRuntime) -> Result<Value> {
    let token = CancellationToken::new();
    let opt = ShellOptions {
        exec: ExecOptions {
            signal: Some(token.clone()),
            ..Default::default()
        },
        ..Default::default()
    };
    let run = r.shell("sleep 30 & echo $! > child.pid; wait", &opt);
    let (result, pid) = tokio::join!(run, async {
        let pid = timeout(Duration::from_secs(10), async {
            loop {
                if let Ok(bytes) = tokio::fs::read_to_string(r.cwd().join("child.pid")).await
                    && let Ok(pid) = bytes.trim().parse::<i32>()
                    && pid > 1
                {
                    break pid;
                }
                sleep(Duration::from_millis(10)).await
            }
        })
        .await;
        token.cancel();
        pid
    });
    let pid = Pid::from_raw(pid.map_err(|_| Error::message("missing child pid"))?);
    let gone = timeout(Duration::from_secs(10), async {
        while kill(pid, None) != Err(Errno::ESRCH) {
            sleep(Duration::from_millis(10)).await
        }
    })
    .await
    .is_ok();
    if !gone {
        let _ = kill(pid, Signal::SIGKILL);
    }
    Ok(json!([result?, gone]))
}
async fn step(
    r: &HostAgentRuntime,
    v: &Value,
    before: &mut Option<RuntimeFileInfo>,
) -> Result<Value> {
    let action = v[0].as_str().unwrap();
    let s = v.get(1).and_then(Value::as_str).unwrap_or("");
    let p = path(s);
    let o = v.get(2).unwrap_or(&Value::Null);
    let scope = o["scope"].as_str().map(|s| {
        r.storage(if s == "agent" {
            StorageScope::Agent
        } else {
            StorageScope::Session
        })
    });
    let read = FileReadOptions {
        max_bytes: number(o, "maxBytes"),
    };
    let write = FileWriteOptions {
        exclusive: flag(o, "exclusive"),
        no_follow: flag(o, "noFollow"),
        read_only: flag(o, "readOnly"),
    };
    let signal = flag(o, "aborted").then(|| {
        let c = CancellationToken::new();
        c.cancel();
        c
    });
    let listing = ListFilesOptions {
        recursive: flag(o, "recursive"),
        include_directories: flag(o, "includeDirectories"),
        include_other: flag(o, "includeOther"),
        limit: number(o, "limit"),
        max_depth: number(o, "maxDepth"),
        pattern: o["pattern"].as_str().map(str::to_owned),
        ignore: strings(&o["ignore"]),
        signal: signal.clone(),
    };
    let exec = ExecOptions {
        cwd: o["cwd"].as_str().map(PathBuf::from),
        max_buffer: number(o, "maxBuffer"),
        max_output_bytes: number(o, "maxOutputBytes"),
        timeout: o["timeout"].as_u64(),
        signal,
    };
    let f = r.files().unwrap();
    match action {
        "meta" => {
            return Ok(json!([
                "host",
                r.cwd(),
                r.host(),
                r.user_home().is_some(),
                r.classifier().is_some(),
                r.logger().level(),
                std::ptr::eq(
                    r.storage(Default::default()),
                    r.storage(StorageScope::Session)
                )
            ]));
        }
        "env" => return Ok(json!(r.get_environment_variable(s)?)),
        "log" => return Ok(logs().await),
        "link" => symlink(o["target"].as_str().unwrap(), r.cwd().join(p))?,
        "read" => {
            return Ok(json!(if let Some(st) = scope {
                st.read_file(p, &read).await?
            } else {
                r.read_file(p, &read).await?
            }));
        }
        "readAgent" => return Ok(json!(r.read_agent_file(p).await?)),
        "write" => {
            if let Some(st) = scope {
                st.write_file(p, &bytes(&o["bytes"])).await?
            } else {
                r.write_file(p, &bytes(&o["bytes"]), &write).await?
            }
        }
        "append" => scope.unwrap().append_file(p, &bytes(&o["bytes"])).await?,
        "mkdir" => {
            if let Some(st) = scope {
                st.mkdir(p, listing.recursive).await?
            } else {
                r.mkdir(p, listing.recursive).await?
            }
        }
        "remove" => {
            if let Some(st) = scope {
                st.remove(p, listing.recursive).await?
            } else {
                r.remove(p, listing.recursive).await?
            }
        }
        "list" => {
            return Ok(json!(if let Some(st) = scope {
                st.list_files(p, &listing).await?
            } else {
                r.list_files(p, &listing).await?
            }));
        }
        "inspect" => {
            let i = f.inspect(p).await?;
            let k = i.kind;
            *before = Some(i);
            return Ok(json!(k));
        }
        "info" => return Ok(json!(f.inspect(p).await?)),
        "snapshot" => {
            let snap = f.snapshot(p, read.max_bytes.unwrap()).await?;
            return Ok(json!([
                snap.info.kind,
                before
                    .as_ref()
                    .is_some_and(|b| b.identity == snap.info.identity),
                snap.content,
                snap.truncated
            ]));
        }
        "move" => f.move_file(p, path(o["target"].as_str().unwrap())).await?,
        "privateDir" => f.ensure_private_directory(p, listing.recursive).await?,
        "rmdir" => f.remove_empty_directory(p).await?,
        "conditional" => {
            f.append(
                p,
                &bytes(&o["bytes"]),
                if flag(o, "expected") {
                    before.as_ref()
                } else {
                    None
                },
            )
            .await?
        }
        "private" => {
            let api = r.private_runtime().unwrap();
            let dir = api.ensure_directory(s).await?;
            let probe = async {
                let perm = tokio::fs::metadata(&dir).await?.permissions();
                tokio::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).await?;
                Ok(json!([
                    perm.mode() & 0o7777,
                    api.ensure_directory(s).await.unwrap_err().to_string()
                ]))
            }
            .await;
            tokio::fs::remove_dir_all(&dir).await?;
            return probe;
        }
        "piShell" => return Ok(json!(get_shell_config((!s.is_empty()).then_some(p)).await?)),
        "touch" => {
            f.touch(p, o["time"].as_f64().unwrap()).await?;
            return Ok(json!(f.inspect(p).await?.modified_at));
        }
        "canonical" => return Ok(json!(f.canonical_path(p).await?)),
        "combined" => {
            let v=r.exec("node",&["-e".into(),"process.stdout.write('x'.repeat(768)); process.stderr.write('y'.repeat(768))".into()],&ExecOptions{max_buffer:Some(1024),..Default::default()}).await?;
            return Ok(json!([
                v.killed,
                v.code != 0,
                v.truncated,
                v.stdout.len() + v.stderr.len(),
                v.stdout.bytes().all(|c| c == b'x'),
                v.stderr.bytes().all(|c| c == b'y')
            ]));
        }
        "inheritedOverflow" => {
            let v = r
                .exec(
                    "node",
                    &["-e".into(), o["script"].as_str().unwrap().into()],
                    &ExecOptions {
                        max_buffer: Some(1024),
                        timeout: Some(3000),
                        ..Default::default()
                    },
                )
                .await;
            let pid = tokio::fs::read_to_string(r.cwd().join("detached.pid"))
                .await?
                .parse::<i32>()
                .unwrap();
            assert!(pid > 1);
            let _ = kill(Pid::from_raw(pid), Signal::SIGKILL);
            return Ok(json!(v?));
        }
        "shell" => {
            return Ok(json!(
                r.shell(
                    s,
                    &ShellOptions {
                        exec,
                        env: env(o),
                        shell_flavor: if o["shellFlavor"] == "posix" {
                            ShellFlavor::Posix
                        } else {
                            ShellFlavor::Default
                        }
                    }
                )
                .await?
            ));
        }
        "exec" => return Ok(json!(r.exec(s, &strings(&o["args"]), &exec).await?)),
        "pipe" | "pty" | "stdio" => return process_case(r, action, s, o).await,
        "cancel" => return group_cancel(r).await,
        "writeFixture" => tokio::fs::write(r.cwd().join(p), bytes(&o["bytes"])).await?,
        _ => panic!("unknown test operation {action}"),
    };
    Ok(Value::Null)
}
fn fixture(root: &Path) {
    for name in [
        "workspace",
        "agent",
        "session",
        "outside",
        "home",
        "agent-dir",
    ] {
        std::fs::create_dir_all(root.join(name)).unwrap()
    }
}
async fn compare(settings: Value, steps: Value) {
    let manifest = path(env!("CARGO_MANIFEST_DIR"));
    if !manifest
        .join("../../original/packages/agent-core/dist/host-agent-runtime.js")
        .is_file()
    {
        eprintln!("skipping runtime comparison: agent-core dist is missing");
        return;
    }
    let temp = tempfile::Builder::new()
        .prefix("felan-runtime-parity-")
        .tempdir_in("/tmp")
        .unwrap();
    let base = temp.path().canonicalize().unwrap();
    std::fs::write(base.join("shared.file"), "shared stat").unwrap();
    let expand = |v: &Value, r: &Path| {
        felan_json::parse(
            &felan_json::to_string(v)
                .replace("$ROOT", r.to_str().unwrap())
                .replace("$SHARED", base.join("shared.file").to_str().unwrap())
                .replace(
                    "$NS",
                    &format!(
                        "felan-runtime-test-{}-{}",
                        std::process::id(),
                        base.file_name().unwrap().to_string_lossy()
                    ),
                ),
        )
        .unwrap()
    };
    let js = base.join("node");
    fixture(&js);
    let mut child = match Command::new("node")
        .arg(manifest.join("tests/reference.mjs"))
        .current_dir(&js)
        .env("HOME", js.join("home"))
        .env("FELAN_AGENT_DIR", js.join("agent-dir"))
        .env("TMPDIR", &js)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
    {
        Ok(c) => c,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            eprintln!("skipping runtime comparison: node is missing");
            return;
        }
        Err(e) => panic!("{e}"),
    };
    child
        .stdin
        .take()
        .unwrap()
        .write_all(
            felan_json::to_string(&json!([js, expand(&settings, &js), expand(&steps, &js)]))
                .as_bytes(),
        )
        .unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let expected = felan_json::parse(std::str::from_utf8(&out.stdout).unwrap()).unwrap();
    assert_eq!(
        expected.as_array().unwrap().len(),
        steps.as_array().unwrap().len()
    );
    let rs = base.join("rust");
    fixture(&rs);
    let settings = expand(&settings, &rs);
    let mut opt = HostAgentRuntimeOptions::new(rs.join("session"), rs.join("agent"));
    opt.host = Some(Host {
        name: "Felan".into(),
        version: "1.2.3".into(),
    });
    opt.classifier =
        flag(&settings, "classifier").then(|| Arc::new(FixtureClassifier) as Arc<dyn Classifier>);
    opt.agent_dir = settings["agentDir"].as_str().map(PathBuf::from);
    opt.posix_shell = settings["posixShell"].as_str().map(str::to_owned);
    if settings["pathAccess"] == "host" {
        opt.path_access = PathAccess::Host
    }
    let r = HostAgentRuntime::new(rs.join("workspace"), opt).unwrap();
    let mut before = None;
    let cases = expand(&steps, &rs);
    for (idx, v) in cases.as_array().unwrap().iter().enumerate() {
        let actual = step(&r, v, &mut before)
            .await
            .unwrap_or_else(|e| json!({"error":e.to_string(),"code":e.code()}));
        assert_eq!(
            felan_json::to_string(&actual).replace(rs.to_str().unwrap(), "$ROOT"),
            felan_json::to_string(&expected[idx]).replace(js.to_str().unwrap(), "$ROOT"),
            "reference mismatch for {}",
            steps[idx]
        );
    }
}
#[tokio::test]
#[cfg_attr(not(feature = "migration"), ignore = "needs the TypeScript original")]
async fn host_metadata_environment_classifier_and_scopes() {
    compare(json!({"classifier":true}),json!([["meta"],["env","FELAN_RUNTIME_NO_SUCH_ENV_TEST"],["env","PATH"],["env","INVALID-NAME"],["exec","pwd",{"cwd":".."}],["readAgent","codex.json"],["log"]])).await;
    compare(json!({"agentDir":"$ROOT/agent-dir"}),json!([["meta"],["writeFixture","../agent-dir/codex.json",{"bytes":[1,2,3]}],["readAgent","codex.json"],["readAgent","../outside"]])).await;
}
#[tokio::test]
#[cfg_attr(not(feature = "migration"), ignore = "needs the TypeScript original")]
async fn scoped_storage_contains_lexical_and_symlink_paths() {
    compare(json!({}),json!([
 ["mkdir","jobs",{"scope":"session","recursive":true}],["write","jobs/state",{"scope":"session","bytes":[1,2,3]}],["write","state",{"scope":"agent","bytes":[0,255]}],["append","state",{"scope":"agent","bytes":[128]}],["read","state",{"scope":"agent"}],["read","jobs/state",{"scope":"session","maxBytes":3}],["list",".",{"scope":"session","recursive":true}],["read","$ROOT/session/jobs/state"],["list","$ROOT/session",{"recursive":true}],["read","$ROOT/agent/state"],["list","$ROOT/agent"],["write","$ROOT/session/ordinary"],["remove",".",{"scope":"session","recursive":true}],["remove",".",{"scope":"agent","recursive":true}],["link","../session/escape",{"target":"$ROOT/outside"}],["read","escape/new",{"scope":"session"}],["write","escape/new",{"scope":"session"}],["list","escape",{"scope":"session"}],["read","../outside",{"scope":"session"}],["link","../agent/inner",{"target":"$ROOT/outside/missing"}],["link","../agent/outer",{"target":"inner"}],["write","outer",{"scope":"agent"}],["link","../agent/loop",{"target":"loop"}],["write","loop",{"scope":"agent"}],["link","../agent/pending",{"target":"missing"}],["write","pending",{"scope":"agent","bytes":[2]}],["read","missing",{"scope":"agent"}]
 ])).await;
}
#[tokio::test]
#[cfg_attr(not(feature = "migration"), ignore = "needs the TypeScript original")]
async fn workspace_root_and_host_path_access() {
    let cases = json!([["meta"],["link","escape",{"target":"$ROOT/outside"}],["writeFixture","../outside/secret",{"bytes":[5,2]}],["read","../outside/secret"],["read","$ROOT/outside/secret"],["read","bad\u{0}path"],["read","escape/secret"],["write","escape/new"],["mkdir","escape/newdir"],["list","escape"],["exec","pwd",{"cwd":"escape"}],["pipe","pwd",{"cwd":"../outside"}],["pty","pwd",{"cwd":"../outside"}],["remove","escape",{"recursive":true}]]);
    compare(json!({}), cases.clone()).await;
    compare(json!({"pathAccess":"host"}), cases).await;
    compare(json!({}), json!([["remove",".",{"recursive":true}]])).await;
}
#[tokio::test]
#[cfg_attr(not(feature = "migration"), ignore = "needs the TypeScript original")]
async fn binary_io_bounded_reads_and_exclusive_creation() {
    compare(json!({}),json!([["mkdir","nested/deep",{"recursive":true}],["write","nested/top.bin",{"bytes":[0,255,128,13,10],"exclusive":true}],["write","nested/top.bin",{"bytes":[3],"exclusive":true}],["read","nested/top.bin",{"maxBytes":5}],["read","nested/top.bin",{"maxBytes":4}],["write","nested/deep/data"],["list","nested"],["list","nested",{"recursive":true}],["remove","nested"],["remove","nested",{"recursive":true}],["read","nested/top.bin"]])).await;
}
#[tokio::test]
#[cfg_attr(not(feature = "migration"), ignore = "needs the TypeScript original")]
async fn listing_bounds_depth_ignore_newlines_directories_and_utf16_order() {
    compare(json!({}),json!([["mkdir","src/nested",{"recursive":true}],["mkdir","node_modules/pkg",{"recursive":true}],["mkdir",".git/objects",{"recursive":true}],["write","root.ts"],["write","src/nested/deep.ts"],["write","src/app.ts"],["write","node_modules/pkg/no.ts"],["write",".git/objects/no.ts"],["write","src/readme.md"],["write","line\nbreak.ts"],["write","🐈.ts"],["write","\u{e000}.ts"],["link","link",{"target":"src"}],["list",".",{"recursive":true,"pattern":"**/*.ts","limit":2,"ignore":["**/node_modules/**","**/.git/**"]}],["list",".",{"recursive":true,"maxDepth":2,"pattern":"**/*.ts"}],["list",".",{"recursive":true,"maxDepth":1,"pattern":"**/*.ts"}],["list",".",{"pattern":"?.ts"}],["list",".",{"pattern":"??.ts"}],["list",".",{"includeDirectories":true}],["list",".",{"includeDirectories":true,"includeOther":true,"recursive":true,"maxDepth":3}],["list",".",{"aborted":true}],["list","root.ts",{"limit":0}],["list",".",{"limit":9007199254740992_u64}],["list",".",{"maxDepth":9007199254740992_u64}]])).await;
}
#[tokio::test]
#[cfg_attr(not(feature = "migration"), ignore = "needs the TypeScript original")]
async fn runtime_files_move_nofollow_snapshot_conditional_append_and_private_directory() {
    compare(json!({}),json!([["write","temporary",{"bytes":[109,101,109,111,114,121],"exclusive":true,"noFollow":true}],["write","temporary",{"exclusive":true,"noFollow":true}],["inspect","temporary"],["move","temporary",{"target":"current"}],["snapshot","current",{"maxBytes":3}],["conditional","current",{"bytes":[4],"expected":true}],["conditional","current",{"bytes":[5],"expected":true}],["link","link",{"target":"current"}],["inspect","link"],["snapshot","link",{"maxBytes":3}],["conditional","link",{"bytes":[3]}],["write","link",{"noFollow":true}],["link","dangling",{"target":"missing"}],["conditional","dangling",{"bytes":[4]}],["write","dangling",{"noFollow":true}],["read","missing"],["snapshot","current",{"maxBytes":50}],["privateDir","empty"],["rmdir","empty"],["list","."],["inspect","../outside"],["move","current",{"target":"../outside/no"}],["write","../outside/no",{"noFollow":true}],["private","../bad"],["private","$NS"]])).await;
    compare(json!({"pathAccess":"host"}), json!([["info", "$SHARED"]])).await;
}
#[tokio::test]
#[cfg_attr(not(feature = "migration"), ignore = "needs the TypeScript original")]
async fn exec_literal_argv_nonzero_shell_selection_and_cancellation() {
    compare(json!({}),json!([["exec","node",{"args":["-e","process.stdout.write(JSON.stringify(process.argv.slice(1)))","--","plain","two words","\"quoted\"","'single'","$HOME","semi;colon","","--flag=value"]}],["exec","/bin/sh",{"args":["-c","printf 'expected failure' >&2; exit 17"]}],["exec","definitely-not-a-felan-runtime-command"],["exec","sleep",{"args":["30"],"timeout":30}],["exec","false",{"aborted":true}],["shell","printf %s \"$HOST_RUNTIME_LITERAL\"",{"env":{"HOST_RUNTIME_LITERAL":"literal value; $HOME"}}],["shell","printf %s \"$FELAN_POSIX_TEST\"",{"shellFlavor":"posix","env":{"FELAN_POSIX_TEST":"posix works"}}],["pipe","printf %s \"$FELAN_POSIX_TEST\"",{"env":{"FELAN_POSIX_TEST":"process works"}}],["cancel"]])).await;
    compare(
        json!({"posixShell":"/missing/felan-posix-shell"}),
        json!([["shell","echo nope",{"shellFlavor":"posix"}],["shell","printf default"]]),
    )
    .await;
}
#[tokio::test]
#[cfg_attr(not(feature = "migration"), ignore = "needs the TypeScript original")]
async fn combined_capture_limits_and_utf8_suffixes() {
    let mut cases = vec![
        json!(["exec", ""]),
        json!(["shell", ""]),
        json!(["shell","",{"shellFlavor":"posix"}]),
        json!(["exec", "x\0y"]),
        json!(["exec","/bin/sh",{"args":["text\0value"]}]),
        json!(["shell","true",{"env":{"name":"x\0y"}}]),
    ];
    for (options, command) in [
        (json!({"maxOutputBytes":1024}), "printf '%02048d' 0"),
        (json!({"maxOutputBytes":5}), "printf 😀😀"),
        (json!({"maxOutputBytes":5}), "printf 😀😀 >&2"),
        (json!({"maxBuffer":5}), "printf 😀😀"),
        (
            json!({"maxBuffer":1024,"maxOutputBytes":16}),
            "printf '%02048d' 0",
        ),
        (
            json!({"maxBuffer":16,"maxOutputBytes":1024}),
            "printf '%02048d' 0",
        ),
        (
            json!({"maxBuffer":128,"maxOutputBytes":16}),
            "printf '%064d' 0",
        ),
        (json!({"maxBuffer":0}), ":"),
        (json!({"maxBuffer":0}), "printf x"),
        (json!({"maxBuffer":6}), "printf abc; printf def >&2"),
        (json!({"maxBuffer":7}), "printf abc; printf def >&2"),
        (json!({"maxBuffer":536870889}), ":"),
        (json!({"maxOutputBytes":9007199254740992_u64}), ":"),
    ] {
        cases.push(json!(["shell", command, options]));
    }
    compare(json!({}), Value::Array(cases)).await;
}
#[tokio::test]
#[cfg_attr(not(feature = "migration"), ignore = "needs the TypeScript original")]
async fn persistent_shell_and_literal_stdio_poll_input_drain_and_termination() {
    compare(json!({}),json!([["pipe","read line; printf 'got:%s' \"$line\"",{"stdin":true,"input":"input\n"}],["pipe","(sleep 30) & echo started",{"killGroup":true}],["pipe","exec node -e \"process.stdout.write('x'.repeat(200000))\"",{"maxBytes":200000}],["pipe","exec node -e \"process.stdout.write('x'.repeat(8*1024*1024)+'last')\"",{"maxBytes":16}],["pipe","exec sleep 30",{"terminate":"SIGKILL"}],["pipe","trap 'echo interrupted; exit 0' INT; echo ready; read line",{"stdin":true,"ready":"ready","interrupt":true}],["stdio","/bin/sh",{"args":["-c","printf out; printf err >&2; cat; printf done"],"input":"input","closeInput":true,"maxBytes":6}],["stdio","no-felan-test-binary"]])).await;
}
#[tokio::test]
#[cfg_attr(not(feature = "migration"), ignore = "needs the TypeScript original")]
async fn real_pty_io_unicode_ctrl_c_and_cwd_containment() {
    compare(json!({}),json!([["pty","if test -t 0 && test -t 1; then echo tty; fi; read line; printf 'got:%s' \"$line\"",{"ready":"tty","input":"hello\n"}],["pty","printf 'snowman:☃\\n'"],["pty","stty raw -echo; printf ready; dd bs=1 count=30 of=received 2>/dev/null",{"ready":"ready","input":"Здравей, 世界 🐈\n\r\n"}],["read","received"],["pty","echo ready; exec sleep 30",{"ready":"ready","input":"\u{3}"}],["pty","pwd",{"cwd":".."}],["pty","printf unexpected",{"cwd":"missing"}],["pty","printf unexpected",{"shell":"/definitely-no-felan-runtime-shell","shellFlavor":"default"}],["pty","printf %s \"$HOME\"",{"env":{"HOME":"$ROOT/home"}}]])).await;
}

#[tokio::test]
#[cfg_attr(not(feature = "migration"), ignore = "needs the TypeScript original")]
async fn shell_selection_capture_overflow_and_file_metadata() {
    let script = "const c=require('node:child_process').spawn(process.execPath,['-e','setTimeout(()=>{},5000)'],{detached:true,stdio:['ignore',1,2]});require('node:fs').writeFileSync('detached.pid',String(c.pid));c.unref();process.stdout.write('x'.repeat(2048))";
    compare(json!({"posixShell":" /bin/sh "}),json!([["piShell"],["piShell","/bin/sh"],["piShell","/no-such-felan-test-shell"],["shell","printf configured",{"shellFlavor":"posix"}],["combined"],["inheritedOverflow","",{"script":script}],["write","mark",{"readOnly":true}],["touch","mark",{"time":1770000000456_i64}],["link","alias",{"target":"mark"}],["canonical","alias"]])).await;
}
#[tokio::test]
#[cfg_attr(not(feature = "migration"), ignore = "needs the TypeScript original")]
async fn discards_late_descendant_output_without_closing_pipes_and_escalates() {
    let mut cases = Vec::new();
    for (i, (stream, dispose)) in [("stdout", false), ("stderr", false), ("stdout", true)]
        .into_iter()
        .enumerate()
    {
        let key = format!("desc{i}");
        let redirect = if stream == "stderr" { " >&2" } else { "" };
        let cmd = format!(
            "(while ! test -f {key}.go; do sleep 0.02; done; printf '%02048d' 0{redirect} && printf done > {key}.done) & echo ready; read release; exit 0"
        );
        cases.push(json!(["pipe",cmd,{"ready":"ready","stdin":true,"input":"release\n","afterExit":key,"disposeBefore":dispose,"killGroup":true}]));
    }
    let term = "trap '' TERM; (trap '' TERM; echo ready; exec sleep 30) & read release; exit 0";
    cases.push(json!(["pipe",term,{"ready":"ready","stdin":true,"input":"release\n","terminate":"SIGTERM","killGroup":true}]));
    compare(json!({}), Value::Array(cases)).await;
}
