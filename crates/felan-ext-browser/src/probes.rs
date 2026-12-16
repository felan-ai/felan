use super::{
    cli::{self, Options, Scope},
    image,
    installer::{self, Environment, Invocation},
};
use async_trait::async_trait;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use felan_runtime::{self as rt, *};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

struct Store {
    root: &'static str,
    files: Mutex<BTreeMap<PathBuf, Vec<u8>>>,
    on_write: Mutex<Option<CancellationToken>>,
}
impl Store {
    fn new(root: &'static str) -> Self {
        Self {
            root,
            files: Default::default(),
            on_write: Default::default(),
        }
    }
    fn put(&self, p: &str, b: &[u8]) {
        self.files.lock().unwrap().insert(p.into(), b.to_vec());
    }
}
#[async_trait]
impl AgentRuntimeStorage for Store {
    fn root(&self) -> &Path {
        Path::new(self.root)
    }
    async fn read_file(&self, p: &Path, _: &FileReadOptions) -> rt::Result<Vec<u8>> {
        self.files
            .lock()
            .unwrap()
            .get(p)
            .cloned()
            .ok_or_else(|| Error::message("Missing fixture file"))
    }
    async fn write_file(&self, p: &Path, b: &[u8]) -> rt::Result<()> {
        self.files.lock().unwrap().insert(p.into(), b.into());
        if let Some(token) = self.on_write.lock().unwrap().take() {
            token.cancel();
        }
        Ok(())
    }
    async fn append_file(&self, _: &Path, _: &[u8]) -> rt::Result<()> {
        unreachable!()
    }
    async fn list_files(&self, p: &Path, _: &ListFilesOptions) -> rt::Result<Vec<PathBuf>> {
        Ok(self
            .files
            .lock()
            .unwrap()
            .keys()
            .filter_map(|k| k.strip_prefix(p).ok().map(Path::to_owned))
            .collect())
    }
    async fn remove(&self, p: &Path, recursive: bool) -> rt::Result<()> {
        self.files
            .lock()
            .unwrap()
            .retain(|k, _| k != p && (!recursive || !k.starts_with(p)));
        Ok(())
    }
    async fn mkdir(&self, _: &Path, _: bool) -> rt::Result<()> {
        Ok(())
    }
}
type Handler = dyn Fn(&Fake, &str, &[String], &ExecOptions) -> rt::Result<ExecResult> + Send + Sync;
pub(super) struct Fake {
    kind: RuntimeKind,
    agent: Store,
    session: Store,
    handler: Box<Handler>,
    gate: Mutex<Option<(String, Arc<Gate>)>>,
    calls: Mutex<Vec<(String, Vec<String>)>>,
    reads: Mutex<Vec<Value>>,
    log: Arc<dyn Logger>,
}
impl Fake {
    pub(super) fn idle() -> Arc<Self> {
        Arc::new(Self::new(|_, _, _, _| panic!("unexpected exec")))
    }
    fn new(
        f: impl Fn(&Fake, &str, &[String], &ExecOptions) -> rt::Result<ExecResult>
        + Send
        + Sync
        + 'static,
    ) -> Self {
        Self {
            kind: RuntimeKind::Host,
            agent: Store::new("/agent"),
            session: Store::new("/session"),
            handler: Box::new(f),
            gate: Default::default(),
            calls: Default::default(),
            reads: Default::default(),
            log: create_silent_logger(),
        }
    }
}
#[async_trait]
impl AgentRuntime for Fake {
    fn kind(&self) -> RuntimeKind {
        self.kind
    }
    fn cwd(&self) -> &Path {
        Path::new("/workspace")
    }
    fn logger(&self) -> &dyn Logger {
        self.log.as_ref()
    }
    fn storage(&self, s: StorageScope) -> &dyn AgentRuntimeStorage {
        match s {
            StorageScope::Agent => &self.agent,
            StorageScope::Session => &self.session,
        }
    }
    async fn exec(&self, c: &str, a: &[String], o: &ExecOptions) -> rt::Result<ExecResult> {
        self.calls.lock().unwrap().push((c.into(), a.to_vec()));
        let block = {
            let mut g = self.gate.lock().unwrap();
            if g.as_ref().is_some_and(|(k, _)| a.first() == Some(k)) {
                g.take().map(|(_, gate)| gate)
            } else {
                None
            }
        };
        if let Some(gate) = block {
            *gate.signal.lock().unwrap() = o.signal.clone();
            gate.pause().await;
        }
        (self.handler)(self, c, a, o)
    }
    async fn read_file(&self, p: &Path, o: &FileReadOptions) -> rt::Result<Vec<u8>> {
        self.reads
            .lock()
            .unwrap()
            .push(json!([p,{"maxBytes":o.max_bytes}]));
        self.session.read_file(p, o).await
    }
    async fn shell(&self, _: &str, _: &ShellOptions) -> rt::Result<ExecResult> {
        unreachable!()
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
fn data() -> Value {
    felan_json::parse(include_str!("../tests/helpers.json")).unwrap()
}
fn ok(stdout: &str) -> ExecResult {
    ExecResult {
        stdout: stdout.into(),
        stderr: String::new(),
        code: 0,
        killed: false,
        truncated: None,
    }
}
fn inv() -> Invocation {
    Invocation {
        command: "agent-browser".into(),
        source: "path".into(),
        version: "0.45.1".into(),
    }
}
#[tokio::test]
async fn screenshot_cases() {
    for v in data()["images"].as_array().unwrap() {
        let rt = Fake::idle();
        if let Some(b) = v["bytes"].as_str() {
            rt.session.put("shot.png", &STANDARD.decode(b).unwrap());
        }
        let (details, content) = image::read(
            rt.as_ref(),
            v["path"].as_str().unwrap(),
            v["supports"].as_bool().unwrap(),
        )
        .await;
        assert_eq!(details, v["details"]);
        assert_eq!(json!(content), v["image"]);
        assert_eq!(json!(*rt.reads.lock().unwrap()), v["reads"]);
    }
}
#[tokio::test]
async fn resized_screenshot() {
    let rt = Fake::idle();
    let mut b = std::io::Cursor::new(Vec::new());
    ::image::DynamicImage::new_rgb8(3000, 60)
        .write_to(&mut b, ::image::ImageOutputFormat::Png)
        .unwrap();
    rt.session.put("img.png", &b.into_inner());
    let (d, content) = image::read(rt.as_ref(), "img.png", true).await;
    assert_eq!(d["width"], 2000);
    assert_eq!(d["height"], 40);
    assert_eq!(d["wasResized"], true);
    let bytes = STANDARD
        .decode(content.unwrap()["data"].as_str().unwrap())
        .unwrap();
    assert_eq!(::image::load_from_memory(&bytes).unwrap().width(), 2000);
}
#[tokio::test]
async fn asset_and_detection_cases() {
    let rows = data();
    for v in rows["assets"].as_array().unwrap() {
        let asset = installer::reviewed_asset(
            v["platform"].as_str().unwrap(),
            v["arch"].as_str().unwrap(),
            v["musl"].as_bool().unwrap(),
        );
        assert_eq!(
            json!(asset.map(|a| json!({"name":a.name,"sha256":a.sha256,"archiveUrl":a.archive_url,"archiveSha512":a.archive_sha512,"executableName":a.executable_name}))),
            v["asset"]
        );
    }
    for v in rows["detect"].as_array().unwrap() {
        let reply = v["reply"].clone();
        let mut rt = Fake::new(move |_, c, a, _| {
            assert_eq!(c, "agent-browser");
            assert_eq!(a, ["--version"]);
            Ok(serde_json::from_value(reply.clone()).unwrap())
        });
        let env = if v["kind"] == "docker" {
            rt.kind = RuntimeKind::Docker;
            Environment::default()
        } else {
            Environment {
                platform: Some("darwin"),
                arch: Some("arm64"),
                musl: None,
            }
        };
        let d = match installer::inspect_with_env(&rt, &env, None).await {
            Ok(i) => {
                json!({"available":true,"invocation":{"command":i.command,"source":i.source,"version":i.version}})
            }
            Err(e) => json!({"available":false,"reason":e}),
        };
        assert_eq!(d, v["detection"]);
    }
}
#[tokio::test]
async fn negative_cache_and_invalidation() {
    let mut f = Fake::new(|_, _, _, _| Ok(ok("mismatch")));
    f.kind = RuntimeKind::Docker;
    let rt = Arc::new(f);
    let dyn_rt: Arc<dyn AgentRuntime> = rt.clone();
    for _ in 0..2 {
        assert!(installer::inspect(&dyn_rt, None).await.is_err());
    }
    assert_eq!(rt.calls.lock().unwrap().len(), 1);
    installer::invalidate_agent_browser_runtime_cache(&dyn_rt);
    assert!(installer::inspect(&dyn_rt, None).await.is_err());
    assert_eq!(rt.calls.lock().unwrap().len(), 2);
}
#[tokio::test]
async fn cli_configs_and_output_limits() {
    let scope = Scope {
        namespace: "../skills".into(),
        session: "../../../other".into(),
    };
    let r = data();
    let i = inv();
    for (mode, expected) in r["configs"].as_object().unwrap() {
        let rt = Fake::new(|_, _, _, _| Ok(ok("")));
        if mode == "skills" {
            cli::skill(&rt, &i, "core", false, None, None)
                .await
                .unwrap();
        } else {
            cli::run(
                &rt,
                &i,
                &["close".into()],
                &scope,
                Options {
                    attached: mode == "attached",
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        }
        let map = rt.session.files.lock().unwrap();
        let (path, bytes) = map.iter().next().unwrap();
        assert!(!path.to_string_lossy().contains(".."));
        assert_eq!(
            std::str::from_utf8(bytes).unwrap(),
            expected.as_str().unwrap()
        );
    }
    for row in r["cli"].as_array().unwrap() {
        let what = row["what"].as_str().unwrap().to_string();
        let setup = what == "abortSetup";
        let rt = Fake::new(move |_, _, _, o| match what.as_str() {
            "throws" => Err(Error::message("x".repeat(200000))),
            "large" => Ok(ExecResult {
                stdout: "x".repeat(200000),
                stderr: "y".repeat(200000),
                ..ok("")
            }),
            "abortExec" => {
                o.signal.as_ref().unwrap().cancel();
                Ok(ok("out"))
            }
            "abortThenThrow" => {
                o.signal.as_ref().unwrap().cancel();
                Err(Error::message("interrupted"))
            }
            "truncated" => Ok(ExecResult {
                truncated: Some(true),
                ..ok("out")
            }),
            "fileFromCLI" => Ok(ok(r#"{"success":true,"data":{"path":"/secret.png"}}"#)),
            _ => panic!("unexpected exec"),
        });
        let sig = CancellationToken::new();
        if setup {
            *rt.session.on_write.lock().unwrap() = Some(sig.clone());
        }
        let res = if row["mode"] == "skills" {
            cli::skill(&rt, &i, "core", true, Some(&sig), None).await
        } else {
            cli::run(
                &rt,
                &i,
                &["snapshot".into()],
                &scope,
                Options {
                    signal: Some(&sig),
                    ..Default::default()
                },
            )
            .await
        }
        .unwrap();
        assert_eq!(json!(rt.calls.lock().unwrap().len()), row["calls"]);
        assert_eq!(hex::encode(Sha256::digest(res.stdout)), row["stdout"]);
        assert_eq!(hex::encode(Sha256::digest(res.stderr)), row["stderr"]);
        assert_eq!(res.killed, row["killed"]);
        assert_eq!(res.code, row["code"]);
        assert_eq!(res.output_truncated, row["outputTruncated"]);
        assert!(res.generated_screenshot_path.is_none());
    }
}
#[tokio::test]
async fn cli_rejects_before_writing_controls() {
    let rt = Fake::idle();
    let s = cli::scope(rt.as_ref(), "test");
    let i = inv();
    for options in [
        Options {
            attached: true,
            ..Default::default()
        },
        Options {
            skip_screenshot: true,
            ..Default::default()
        },
    ] {
        let args = if options.attached {
            vec!["get".into(), "title".into()]
        } else {
            vec!["screenshot".into(), "--invalid".into()]
        };
        assert!(cli::run(rt.as_ref(), &i, &args, &s, options).await.is_err());
    }
    for skill in [
        "../core",
        "--cdp",
        "--config=other",
        "core --full",
        "Core",
        " core",
        "core\0",
    ] {
        assert!(
            cli::skill(rt.as_ref(), &i, skill, true, None, None)
                .await
                .is_err()
        );
    }
    let token = CancellationToken::new();
    token.cancel();
    assert!(
        cli::skill(rt.as_ref(), &i, "core", true, Some(&token), None)
            .await
            .is_err()
    );
    assert!(
        cli::run(
            rt.as_ref(),
            &i,
            &["screenshot".into()],
            &s,
            Options {
                signal: Some(&token),
                ..Default::default()
            }
        )
        .await
        .is_err()
    );
    assert!(rt.session.files.lock().unwrap().is_empty());
}

#[derive(Default)]
struct Gate {
    entered: CancellationToken,
    release: CancellationToken,
    signal: Mutex<Option<CancellationToken>>,
}
impl Gate {
    async fn pause(&self) {
        self.entered.cancel();
        self.release.cancelled().await;
    }
}
#[path = "../tests/installer/replay.rs"]
mod installer_replay;
#[path = "races.rs"]
mod races;
#[tokio::test]
async fn managed_install_integrity_and_isolation() {
    use sha2::Sha512;
    const BINARY: &[u8] = b"fake binary";
    let digest = STANDARD.encode(Sha512::digest(b"fake archive"));
    let asset = installer::Asset {
        name: "fixture",
        sha256: "17a815baf7efd5341b39e803d557cea4b127e125af8a5f92f0edd6322a0c38e5",
        archive_url: "https://registry.npmjs.org/agent-browser/-/agent-browser-0.45.1.tgz",
        archive_sha512: Box::leak(digest.clone().into_boxed_str()),
        executable_name: "agent-browser",
    };
    let flags = |fail_extract| {
        Fake::new(move |rt, cmd, args, o| {
            assert_eq!(o.cwd.as_deref(), Some(rt.cwd()));
            match cmd {
                "curl" => {
                    assert_eq!(o.timeout, Some(120000));
                    assert_eq!(
                        &args[..11],
                        [
                            "--proto",
                            "=https",
                            "--tlsv1.2",
                            "--fail",
                            "--silent",
                            "--show-error",
                            "--location",
                            "--max-filesize",
                            "100663296",
                            "https://registry.npmjs.org/agent-browser/-/agent-browser-0.45.1.tgz",
                            "--output"
                        ]
                    );
                    rt.session
                        .put(args[11].strip_prefix("/session/").unwrap(), b"fake archive");
                    Ok(ok(""))
                }
                "tar" => {
                    assert_eq!(o.timeout, Some(120000));
                    assert_eq!(args[0], "-xzf");
                    assert_eq!(args[2], "-C");
                    let dir = args[3].strip_prefix("/agent/").unwrap();
                    if args[4] == "--strip-components=2" {
                        assert_eq!(args[5], "package/bin/agent-browser");
                        rt.agent.put(&format!("{dir}/agent-browser"), BINARY);
                        return Ok(ok(""));
                    }
                    assert_eq!(args[4..], ["--strip-components=1"]);
                    rt.agent
                        .put(&format!("{dir}/package.json"), br#"{"version":"0.45.1"}"#);
                    if fail_extract {
                        return Ok(ExecResult {
                            code: 1,
                            stderr: "extract failed".into(),
                            ..ok("")
                        });
                    }
                    rt.agent
                        .put(&format!("{dir}/skill-data/core/SKILL.md"), b"fixture");
                    Ok(ok(""))
                }
                "chmod" => {
                    assert_eq!(args[0], "755");
                    assert!(args[1].ends_with("/bin/agent-browser"));
                    Ok(ok(""))
                }
                c if c.ends_with("/bin/agent-browser") => {
                    assert_eq!(args, ["--version"]);
                    Ok(ok("agent-browser 0.45.1"))
                }
                _ => panic!("Unexpected command {cmd}"),
            }
        })
    };
    let rt = Arc::new(flags(false));
    let log = Mutex::new(Vec::new());
    let status = |s: &str| log.lock().unwrap().push(s.to_owned());
    let a = installer::install_reviewed(rt.as_ref(), &status, asset, &digest);
    let b = installer::install_reviewed(rt.as_ref(), &status, asset, &digest);
    let (a, b) = tokio::join!(a, b);
    let (a, b) = (a.unwrap(), b.unwrap());
    assert_ne!(a.command, b.command);
    assert_eq!(a.source, "managed");
    assert_eq!(log.lock().unwrap().len(), 8);
    assert!(rt.session.files.lock().unwrap().is_empty());
    let first = installer::managed(rt.as_ref(), asset).await.unwrap();
    assert_eq!(first, a.command.min(b.command));
    {
        let mut files = rt.agent.files.lock().unwrap();
        for (path, bytes) in files.iter_mut() {
            if path.ends_with("agent-browser") {
                *bytes = b"corrupt".to_vec()
            }
        }
    }
    assert!(
        installer::managed(rt.as_ref(), asset)
            .await
            .unwrap_err()
            .contains("SHA-256")
    );
    rt.agent
        .files
        .lock()
        .unwrap()
        .retain(|k, _| !k.ends_with(".felan-install.json"));
    assert!(installer::managed(rt.as_ref(), asset).await.is_err());
    let failed = flags(true);
    assert!(
        installer::install_reviewed(&failed, &|_| {}, asset, &digest)
            .await
            .unwrap_err()
            .contains("extract failed")
    );
    assert!(failed.agent.files.lock().unwrap().is_empty());
    assert!(failed.session.files.lock().unwrap().is_empty());
    let rt = Arc::new(flags(false));
    let dyn_rt: Arc<dyn AgentRuntime> = rt.clone();
    let err = installer::install_managed_agent_browser(
        &dyn_rt,
        &Environment {
            platform: Some("darwin"),
            arch: Some("arm64"),
            musl: None,
        },
        &|_| {},
    )
    .await
    .unwrap_err();
    assert!(err.contains("SHA-512"));
    assert_eq!(rt.calls.lock().unwrap().len(), 1);
    assert!(rt.session.files.lock().unwrap().is_empty());
    assert!(
        installer::install_managed_agent_browser(
            &dyn_rt,
            &Environment {
                platform: Some("freebsd"),
                arch: Some("x64"),
                musl: None
            },
            &|_| {}
        )
        .await
        .unwrap_err()
        .contains("freebsd-x64")
    );
    let mut f = flags(false);
    f.kind = RuntimeKind::Docker;
    let dyn_rt: Arc<dyn AgentRuntime> = Arc::new(f);
    assert!(
        installer::install_managed_agent_browser(&dyn_rt, &Environment::default(), &|_| {})
            .await
            .unwrap_err()
            .contains("host runtimes")
    );
}
