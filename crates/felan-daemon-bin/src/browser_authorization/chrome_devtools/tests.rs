use super::*;
use std::{fs, os::unix::fs::symlink, sync::Mutex};

struct Fixture {
    root: PathBuf,
    home: tempfile::TempDir,
    uid: u32,
    list: String,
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
        inspect(
            &CancellationToken::new(),
            Discovery {
                os: "darwin",
                uid: Some(self.uid),
                home: self.home.path(),
                environment_keys: &[],
                run: Some(&|command, args, _| {
                    self.calls.lock().unwrap().push(command.into());
                    let output = match (command, args.last().copied()) {
                        ("/bin/ps", Some("pid=,uid=,comm=")) => &self.list,
                        ("/bin/ps", Some("command=")) => &self.command,
                        ("/usr/sbin/lsof", _) => self.listeners,
                        ("/usr/bin/plutil", _) => self.version,
                        _ => panic!("Unexpected discovery input: {command} {args:?}"),
                    }
                    .to_owned();
                    Box::pin(async move { Ok(output) })
                }),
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
        ["/bin/ps", "/bin/ps", "/usr/bin/plutil", "/usr/sbin/lsof"]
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
