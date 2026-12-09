use super::*;
use crate::browser_authorization::exec;
use async_trait::async_trait;
use felan_runtime::{
    AgentRuntime, AgentRuntimeStorage, ExecOptions, ExecResult, FileReadOptions, FileWriteOptions,
    ListFilesOptions, Logger, Result as RuntimeResult, RuntimeKind, ShellOptions, StorageScope,
};
use std::{
    fs,
    os::unix::fs::symlink,
    sync::{Arc, Mutex},
};

struct Fixture {
    root: PathBuf,
    home: tempfile::TempDir,
    uid: u32,
    list: String,
    pids: Option<&'static str>,
    command: String,
    version: &'static str,
    listeners: &'static str,
    calls: Mutex<Vec<String>>,
}

impl Fixture {
    fn new() -> Self {
        let home = tempfile::tempdir().unwrap();
        let root = home
            .path()
            .join("Library/Application Support/Google/Chrome");
        fs::create_dir_all(&root).unwrap();
        let uid = fs::metadata(&root).unwrap().uid();
        let fixture = Self {
            root,
            home,
            uid,
            list: format!("123 {uid} /{CHROME}"),
            pids: None,
            command: format!("/{CHROME}"),
            version: "152.0.0.0",
            listeners: "p123\nn127.0.0.1:4141",
            calls: Mutex::default(),
        };
        fixture.set_state(r#"{"devtools":{"remote_debugging":{"user-enabled":true}}}"#);
        fixture
    }

    fn set_state(&self, state: &str) {
        fs::write(self.root.join("Local State"), state).unwrap();
    }

    async fn inspect(&self) -> Preflight {
        self.inspect_with(&|command, args, _| {
            self.calls.lock().unwrap().push(command.into());
            let output = match (command, args.last().copied()) {
                ("/usr/bin/pgrep", _) => {
                    assert_eq!(args, ["-x", "-U", &self.uid.to_string(), "Google Chrome"]);
                    self.pids.map_or_else(
                        || {
                            self.list
                                .lines()
                                .filter_map(|line| word(line).map(|(pid, _)| pid))
                                .collect::<Vec<_>>()
                                .join("\n")
                        },
                        str::to_owned,
                    )
                }
                ("/bin/ps", Some("pid=,uid=,comm=")) => self.list.clone(),
                ("/bin/ps", Some("command=")) => self.command.clone(),
                ("/usr/sbin/lsof", _) => self.listeners.into(),
                ("/usr/bin/plutil", _) => self.version.into(),
                _ => panic!("Unexpected discovery input: {command} {args:?}"),
            };
            Box::pin(async move { Ok(output) })
        })
        .await
    }

    async fn inspect_with(&self, run: &RunCommand<'_>) -> Preflight {
        inspect(
            &CancellationToken::new(),
            Discovery {
                os: "darwin",
                uid: Some(self.uid),
                home: self.home.path(),
                environment_keys: &[],
                run: Some(run),
            },
        )
        .await
        .unwrap()
    }
}

fn assert_ready(result: Preflight, expected: &str) {
    let Preflight::Ready(123, connection) = result else {
        panic!("expected a ready endpoint");
    };
    assert_eq!(connection.port, 4141);
    assert_eq!(connection.web_socket_path, expected);
}

fn assert_unavailable(result: Preflight, substring: &str) {
    let Preflight::Unavailable(reason) = result else {
        panic!("expected an unavailable endpoint");
    };
    assert!(reason.contains(substring), "{reason}");
}

#[test]
fn active_port_accepts_only_the_browser_path() {
    for path in ["/devtools/browser", "/devtools/browser/test-id"] {
        assert_eq!(
            parse_active_port(format!("9222\n{path}\n").as_bytes()),
            Some((9222, path.into()))
        );
    }
    for value in [
        "",
        "0\n/devtools/browser/id",
        "65536\n/devtools/browser/id",
        "9222x\n/devtools/browser/id",
        "9222\n/devtools/page/id",
        "9222\n/devtools/browser/id\nextra",
        "9222\n/devtools/browser/id?secret=x",
        "9222\n/devtools/browser/..",
        "9222\n/devtools/browser/.",
    ] {
        assert_eq!(parse_active_port(value.as_bytes()), None, "{value}");
    }
}

#[tokio::test]
async fn verified_listener_uses_only_matching_root_hint() {
    let fixture = Fixture::new();
    assert_ready(fixture.inspect().await, "/devtools/browser");
    assert_eq!(
        *fixture.calls.lock().unwrap(),
        [
            "/usr/bin/pgrep",
            "/bin/ps",
            "/bin/ps",
            "/usr/bin/plutil",
            "/usr/sbin/lsof"
        ]
    );
    let hint = fixture.root.join("DevToolsActivePort");
    fs::write(&hint, "4141\n/devtools/browser/live\n").unwrap();
    assert_ready(fixture.inspect().await, "/devtools/browser/live");
    fs::write(&hint, "5151\n/devtools/browser/stale\n").unwrap();
    let profile = fixture.root.join("Default");
    fs::create_dir(&profile).unwrap();
    let profile_hint = profile.join("DevToolsActivePort");
    fs::write(&profile_hint, "6161\n/devtools/browser/profile\n").unwrap();
    assert_ready(fixture.inspect().await, "/devtools/browser");
    assert!(fs::read_to_string(hint).unwrap().contains("5151"));
    assert!(fs::read_to_string(profile_hint).unwrap().contains("6161"));
}

#[tokio::test]
async fn distinguishes_disabled_from_listener_errors() {
    let mut fixture = Fixture::new();
    fixture.listeners = "";
    assert_unavailable(fixture.inspect().await, "enabled");
    fixture.set_state(r#"{"devtools":{"remote_debugging":{"user-enabled":false}}}"#);
    let Preflight::Disabled(123, path) = fixture.inspect().await else {
        panic!("expected disabled");
    };
    assert_eq!(path, Path::new("/Applications/Google Chrome.app"));
    fixture.listeners = "p123\nn127.0.0.1:4141";
    assert_unavailable(fixture.inspect().await, "disagree");
    fixture.set_state(r#"{"devtools":{"remote_debugging":{"user-enabled":true}}}"#);
    fixture.listeners = "p123\nn127.0.0.1:4141\nn127.0.0.1:4242";
    assert_unavailable(fixture.inspect().await, "multiple");
    fixture.listeners = "p999\nn127.0.0.1:4141\np123";
    assert_unavailable(fixture.inspect().await, "loopback listener is unavailable");
}

#[tokio::test]
async fn validates_process_owner_command_and_version() {
    let mut fixture = Fixture::new();
    let initial = std::mem::take(&mut fixture.list);
    assert_unavailable(fixture.inspect().await, "not running");
    fixture.list = format!("{initial}\n{}", initial.replacen("123", "124", 1));
    assert_unavailable(fixture.inspect().await, "More than one");
    for invalid in [
        "123\nnot-a-pid",
        "0",
        "0123",
        "+123",
        "123\r\n",
        "１２３",
        " ",
    ] {
        fixture.pids = Some(invalid);
        fixture.calls.lock().unwrap().clear();
        assert_unavailable(fixture.inspect().await, "ownership");
        assert_eq!(*fixture.calls.lock().unwrap(), ["/usr/bin/pgrep"]);
    }
    fixture.pids = None;
    fixture.list = format!("123 {} /{CHROME}", fixture.uid + 1);
    assert_unavailable(fixture.inspect().await, "not running");
    fixture.list = initial;
    fixture.command = format!("/{CHROME} --user-data-dir=/not-the-personal-profile");
    assert_unavailable(fixture.inspect().await, "Custom");
    fixture.command = format!("/{CHROME} --remote-debugging-port=9222");
    assert_unavailable(fixture.inspect().await, "permission-based");
    fixture.command = format!("/{CHROME}");
    fixture.version = "143.0.0.0";
    assert_unavailable(fixture.inspect().await, "144 or later");
}

struct ProcessTable {
    rows: Vec<String>,
    calls: Mutex<Vec<(String, Vec<String>)>>,
}

impl ProcessTable {
    async fn inspect(self: &Arc<Self>, fixture: &Fixture) -> Preflight {
        fixture
            .inspect_with(&|command, args, signal| {
                let runtime = self.clone();
                let command = command.to_owned();
                let args = args.iter().map(|arg| (*arg).into()).collect();
                let signal = signal.clone();
                Box::pin(async move {
                    exec(runtime.as_ref(), &command, args, &signal, 3000, 65_536).await
                })
            })
            .await
    }
}

#[async_trait]
impl AgentRuntime for ProcessTable {
    fn kind(&self) -> RuntimeKind {
        RuntimeKind::Host
    }
    fn cwd(&self) -> &Path {
        unreachable!()
    }
    fn logger(&self) -> &dyn Logger {
        unreachable!()
    }
    fn storage(&self, _: StorageScope) -> &dyn AgentRuntimeStorage {
        unreachable!()
    }
    async fn exec(
        &self,
        command: &str,
        args: &[String],
        options: &ExecOptions,
    ) -> RuntimeResult<ExecResult> {
        self.calls
            .lock()
            .unwrap()
            .push((command.into(), args.to_vec()));
        let mut stdout = match command {
            "/usr/bin/pgrep" => self
                .rows
                .iter()
                .filter(|row| row.ends_with("/Google Chrome"))
                .map(|row| row.split_once(' ').unwrap().0)
                .collect::<Vec<_>>()
                .join("\n"),
            "/bin/ps" if args.iter().any(|arg| arg == "-u") => self.rows.join("\n"),
            "/bin/ps" if args.last().is_some_and(|arg| arg == "command=") => format!("/{CHROME}"),
            "/bin/ps" => self
                .rows
                .iter()
                .filter(|row| {
                    let (pid, _) = row.split_once(' ').unwrap();
                    args[2].split(',').any(|id| id == pid)
                })
                .cloned()
                .collect::<Vec<_>>()
                .join("\n"),
            "/usr/bin/plutil" => "152.0.0.0".into(),
            "/usr/sbin/lsof" => "p123\nn127.0.0.1:4141".into(),
            _ => panic!("Unexpected discovery input: {command} {args:?}"),
        };
        let code = i32::from(command == "/usr/bin/pgrep" && stdout.is_empty());
        assert_eq!(options.max_output_bytes, Some(65_536));
        let limit = options.max_output_bytes.unwrap();
        let truncated = (stdout.len() > limit).then_some(true);
        if truncated.is_some() {
            stdout.truncate(limit);
        }
        Ok(ExecResult {
            stdout,
            stderr: String::new(),
            code,
            killed: false,
            truncated,
        })
    }
    async fn shell(&self, _: &str, _: &ShellOptions) -> RuntimeResult<ExecResult> {
        unreachable!()
    }
    async fn read_file(&self, _: &Path, _: &FileReadOptions) -> RuntimeResult<Vec<u8>> {
        unreachable!()
    }
    async fn write_file(&self, _: &Path, _: &[u8], _: &FileWriteOptions) -> RuntimeResult<()> {
        unreachable!()
    }
    async fn list_files(&self, _: &Path, _: &ListFilesOptions) -> RuntimeResult<Vec<PathBuf>> {
        unreachable!()
    }
    async fn mkdir(&self, _: &Path, _: bool) -> RuntimeResult<()> {
        unreachable!()
    }
    async fn remove(&self, _: &Path, _: bool) -> RuntimeResult<()> {
        unreachable!()
    }
    async fn read_agent_file(&self, _: &Path) -> RuntimeResult<Vec<u8>> {
        unreachable!()
    }
    fn get_environment_variable(&self, _: &str) -> RuntimeResult<Option<String>> {
        unreachable!()
    }
}

#[tokio::test]
async fn finds_chrome_without_exceeding_the_process_output_limit() {
    let fixture = Fixture::new();
    let uid = fixture.uid;
    let helpers = (1_000..3_000).map(|pid| format!("{pid} {uid} /Applications/Google Chrome.app/Contents/Frameworks/Google Chrome Framework.framework/Versions/152.0.0.0/Helpers/Google Chrome Helper (Renderer).app/Contents/MacOS/Google Chrome Helper (Renderer)"));
    let rows = std::iter::once(fixture.list.clone())
        .chain(helpers)
        .collect::<Vec<_>>();
    assert!(rows.join("\n").len() > 65_536);
    let runtime = Arc::new(ProcessTable {
        rows,
        calls: Mutex::default(),
    });
    assert_ready(runtime.inspect(&fixture).await, "/devtools/browser");
    let calls = runtime.calls.lock().unwrap();
    assert_eq!(calls.len(), 5);
    assert_eq!(calls[0].0, "/usr/bin/pgrep");
    assert_eq!(calls[0].1, ["-x", "-U", &uid.to_string(), "Google Chrome"]);
    assert_eq!(calls[1].0, "/bin/ps");
    assert_eq!(calls[1].1, ["-ww", "-p", "123", "-o", "pid=,uid=,comm="]);
    assert!(
        !calls
            .iter()
            .any(|(command, args)| command == "/bin/ps" && args.iter().any(|arg| arg == "-u"))
    );
}

#[tokio::test]
async fn no_matching_chrome_stops_after_pgrep() {
    let fixture = Fixture::new();
    let runtime = Arc::new(ProcessTable {
        rows: Vec::new(),
        calls: Mutex::default(),
    });
    assert_unavailable(runtime.inspect(&fixture).await, "not running");
    let calls = runtime.calls.lock().unwrap();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].0, "/usr/bin/pgrep");
}

#[tokio::test]
async fn rejects_links_in_metadata_and_root() {
    let fixture = Fixture::new();
    let outside = fixture.home.path().join("outside-port");
    let hint = fixture.root.join("DevToolsActivePort");
    fs::write(&outside, "4141\n/devtools/browser/linked\n").unwrap();
    fs::hard_link(&outside, &hint).unwrap();
    assert_unavailable(fixture.inspect().await, "readiness could not be verified");
    fs::remove_file(&hint).unwrap();
    symlink(&outside, &hint).unwrap();
    assert_unavailable(fixture.inspect().await, "readiness could not be verified");
    let alternate = fixture.home.path().join("alternate");
    fs::rename(&fixture.root, &alternate).unwrap();
    symlink(&alternate, &fixture.root).unwrap();
    assert_unavailable(fixture.inspect().await, "ownership or location");
    fs::remove_file(&fixture.root).unwrap();
    fs::rename(&alternate, &fixture.root).unwrap();
    let parent = fixture.root.parent().unwrap();
    fs::rename(parent, &alternate).unwrap();
    symlink(&alternate, parent).unwrap();
    assert_unavailable(fixture.inspect().await, "ownership or location");
}

#[tokio::test]
async fn rejects_bad_settings_and_policy() {
    let fixture = Fixture::new();
    for content in [
        "null",
        "[]",
        r#"{"devtools":"invalid"}"#,
        r#"{"devtools":{"remote_debugging":{"user-enabled":"yes"}}}"#,
    ] {
        fixture.set_state(content);
        assert_unavailable(fixture.inspect().await, "settings are invalid");
    }
    fixture.set_state("not json");
    assert_unavailable(fixture.inspect().await, "readiness could not be verified");
    fixture.set_state(r#"{"devtools":{"remote_debugging":{"allowed":false,"user-enabled":true}}}"#);
    assert_unavailable(fixture.inspect().await, "disabled by policy");
}

#[tokio::test]
async fn unsupported_host_environment_and_cancellation_do_not_inspect() {
    let fixture = Fixture::new();
    let signal = CancellationToken::new();
    let options = |os, keys| Discovery {
        os,
        uid: Some(fixture.uid),
        home: fixture.home.path(),
        environment_keys: keys,
        run: Some(&|_, _, _| panic!("unexpected inspection")),
    };
    let keys = ["AGENT_BROWSER_AUTO_CONNECT".into()];

    for os in ["linux", "win32"] {
        assert_unavailable(
            inspect(&signal, options(os, &[])).await.unwrap(),
            "only on macOS",
        );
    }
    assert_unavailable(
        inspect(&signal, options("darwin", &keys)).await.unwrap(),
        "inherited agent-browser configuration",
    );
    signal.cancel();
    assert!(inspect(&signal, options("darwin", &[])).await.is_err());
}
