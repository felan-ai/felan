use super::*;
use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader, Write},
    path::{Path, PathBuf},
    process::{Child, ChildStdout, Command, Stdio},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicI64, Ordering::SeqCst},
    },
};
use tempfile::TempDir;

fn canonical(path: &Path) -> std::io::Result<PathBuf> {
    let p = path.canonicalize()?;
    #[cfg(windows)]
    {
        if let Some(text) = p.to_str().and_then(|p| p.strip_prefix(r"\\?\")) {
            return Ok(PathBuf::from(
                text.strip_prefix(r"UNC\")
                    .map_or_else(|| text.to_owned(), |path| format!(r"\\{path}")),
            ));
        }
    }
    Ok(p)
}
struct Owner {
    root: PathBuf,
    agent: PathBuf,
    owned: Mutex<Vec<PathBuf>>,
    live: AtomicBool,
    pins: Mutex<Vec<std::sync::Weak<paths::Pin>>>,
}
impl Ownership for Owner {
    fn namespace_id(&self) -> &str {
        "b4"
    }
    fn agent_dir(&self) -> &Path {
        &self.agent
    }
    fn roots(&self) -> Vec<PathBuf> {
        self.owned.lock().unwrap().clone()
    }
    fn assert_current(&self) -> Result<()> {
        if self.live.load(SeqCst) {
            for pin in self.pins.lock().unwrap().iter().filter_map(|p| p.upgrade()) {
                pin.check()?;
            }
            Ok(())
        } else {
            Err(StoreError::new("ownership_lost", "Ownership lost"))
        }
    }
    fn watch_path(&self, path: &Path) -> Result<Box<dyn Send + Sync>> {
        let p = Arc::new(paths::Pin::new(path)?);
        self.pins.lock().unwrap().push(Arc::downgrade(&p));
        Ok(Box::new(p))
    }
    fn canonical_path(&self, p: &Path) -> Result<PathBuf> {
        if !p.is_absolute() {
            return Err(invalid("Invalid path"));
        }
        for a in p.ancestors() {
            match a.symlink_metadata() {
                Ok(_) if a == p => return Ok(canonical(a)?),
                Ok(_) => return Ok(canonical(a)?.join(p.strip_prefix(a).unwrap())),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
                Err(e) => return Err(e.into()),
            }
        }
        Err(invalid("Invalid path"))
    }
    fn assert_owns_path(&self, p: &Path) -> Result<PathBuf> {
        self.assert_current()?;
        let a = self.canonical_path(p)?;
        if self.roots().iter().any(|r| a.starts_with(r)) {
            Ok(a)
        } else {
            Err(invalid("Outside fixture"))
        }
    }
    fn own_root(&self, p: &Path) -> Result<()> {
        if !p.starts_with(&self.root) || !p.exists() {
            return Err(invalid("Outside fixture"));
        }
        self.owned.lock().unwrap().push(p.to_owned());
        Ok(())
    }
    #[cfg(windows)]
    fn assert_owned_file(&self, p: &Path, _: &std::fs::File) -> Result<()> {
        self.assert_owns_path(p).map(|_| ())
    }
    #[cfg(windows)]
    fn create_store_directory(&self, p: &Path) -> Result<()> {
        std::fs::create_dir_all(self.assert_owns_path(p)?)?;
        Ok(())
    }
}
struct Node(Mutex<(Child, BufReader<ChildStdout>)>);
impl Drop for Node {
    fn drop(&mut self) {
        let (child, _) = self.0.get_mut().unwrap();
        drop(child.stdin.take());
        let _ = child.wait();
    }
}
impl Node {
    fn call(&self, args: Value) -> Result<Value> {
        let mut guard = self.0.lock().unwrap();
        let (child, output) = &mut *guard;
        writeln!(
            child.stdin.as_mut().unwrap(),
            "{}",
            felan_json::to_string(&args)
        )?;
        let mut s = String::new();
        output.read_line(&mut s)?;
        let v = felan_json::parse(&s).expect("protocol reference response");
        if let Some(e) = v["error"].as_str() {
            return Err(StoreError::new("invalid_request", e));
        }
        Ok(v["value"].clone())
    }
}
impl Protocol for Node {
    fn client_envelope(&self, v: &Value) -> Result<Value> {
        self.call(json!(["client", v]))
    }
    fn response(&self, op: &str, v: &Value) -> Result<Value> {
        self.call(json!(["response", v, op]))
    }
    fn interaction(&self, v: &Value) -> Result<Value> {
        self.call(json!(["interaction", v]))
    }
    fn interaction_answer(&self, i: &Value, v: &Value) -> Result<Value> {
        self.call(json!(["answer", i, v]))
    }
}
struct Fixture {
    _dir: TempDir,
    owner: Arc<Owner>,
    p: Arc<Node>,
    now: Arc<AtomicI64>,
}
const NOW: i64 = 1_800_000_000_000;
fn node(root: &Path, script: &str) -> Command {
    let mut cmd = Command::new("node");
    cmd.arg(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests")
            .join(script),
    )
    .arg(root)
    .env("HOME", root.join("home"))
    .env("FELAN_AGENT_DIR", root.join("agent"))
    .env("TMPDIR", root.join("tmp"));
    cmd
}
fn sandbox() -> (TempDir, Arc<Owner>) {
    let parent = if cfg!(windows) {
        std::env::temp_dir()
    } else {
        PathBuf::from("/tmp")
    };
    let dir = tempfile::Builder::new()
        .prefix("b4-")
        .tempdir_in(parent)
        .unwrap();
    let root = canonical(dir.path()).unwrap();
    for name in ["home", "tmp", "agent", "runtime"] {
        std::fs::create_dir(root.join(name)).unwrap();
    }
    let agent = root.join("agent");
    let owner = Arc::new(Owner {
        root: root.clone(),
        agent: agent.clone(),
        owned: Mutex::new(vec![agent]),
        live: AtomicBool::new(true),
        pins: Mutex::default(),
    });
    (dir, owner)
}
impl Fixture {
    fn new() -> Option<Self> {
        if Command::new("node").arg("--version").output().is_err()
            || ![
                "original/apps/daemon/dist/daemon/control-store.js",
                "original/packages/session-protocol/dist/index.js",
            ]
            .iter()
            .all(|p| {
                Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join("../..")
                    .join(p)
                    .is_file()
            })
        {
            eprintln!(
                "Skipping control-store comparison: node or built TypeScript dist is missing."
            );
            return None;
        }
        let (dir, owner) = sandbox();
        let root = &owner.root;
        let mut child = node(root, "protocol.mjs")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let out = BufReader::new(child.stdout.take().unwrap());
        Some(Self {
            _dir: dir,
            owner,
            p: Arc::new(Node(Mutex::new((child, out)))),
            now: Arc::new(AtomicI64::new(NOW)),
        })
    }
    fn open(&self, fault: Option<Fault>) -> ControlStore {
        self.try_open(fault).unwrap()
    }
    fn try_open(&self, fault: Option<Fault>) -> Result<ControlStore> {
        let now = self.now.clone();
        ControlStore::open(
            self.owner.clone(),
            self.p.clone(),
            StoreOptions {
                fault,
                now: Arc::new(move || now.load(SeqCst)),
                ..StoreOptions::default()
            },
        )
    }
    fn script(&self, name: &str, args: &[&str], input: Option<&Value>) -> Value {
        let mut cmd = node(&self.owner.root, name);
        cmd.args(args).stdout(Stdio::piped()).stderr(Stdio::piped());
        if input.is_some() {
            cmd.stdin(Stdio::piped());
        }
        let mut child = cmd.spawn().unwrap();
        if let Some(input) = input {
            child
                .stdin
                .take()
                .unwrap()
                .write_all(felan_json::to_string(input).as_bytes())
                .unwrap();
        }
        let o = child.wait_with_output().unwrap();
        assert!(
            o.status.success(),
            "{name}: {}",
            String::from_utf8_lossy(&o.stderr)
        );
        felan_json::parse(std::str::from_utf8(&o.stdout).unwrap()).unwrap()
    }
}
fn inspect(s: &ControlStore) -> Value {
    let d = s.database();
    let db = d.connection();
    let schema = db
        .prepare("SELECT type, name, tbl_name, sql FROM sqlite_master ORDER BY type, name")
        .unwrap()
        .query_map([], |r| {
            Ok(json!([
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, Option<String>>(3)?
            ]))
        })
        .unwrap()
        .collect::<rusqlite::Result<Vec<_>>>()
        .unwrap();
    let mut pragmas = json!({});
    for k in [
        "journal_mode",
        "synchronous",
        "fullfsync",
        "checkpoint_fullfsync",
        "busy_timeout",
        "wal_autocheckpoint",
    ] {
        pragmas[k] = db
            .query_row(&format!("PRAGMA {k}"), [], |r| {
                if k == "journal_mode" {
                    Ok(json!(r.get::<_, String>(0)?))
                } else {
                    Ok(json!(r.get::<_, i64>(0)?))
                }
            })
            .unwrap();
    }
    let mut rows = json!({});
    for (t, r) in d.read().unwrap().unwrap().rows {
        rows[t.name()] = json!(r);
    }
    json!({"schema":schema,"pragmas":pragmas,"rows":rows,"snapshot":s.snapshot().unwrap(),"held":s.held_runs().unwrap(),"records":d.records("remote").unwrap().iter().map(|(id,data)|json!({"id":id,"data":data})).collect::<Vec<_>>(),"outbox":d.outbox("s",None,None).unwrap()})
}
#[test]
#[cfg_attr(not(feature = "migration"), ignore = "needs the TypeScript original")]
fn reads_typescript_and_typescript_reads_rust() {
    let Some(f) = Fixture::new() else { return };
    let original = f.script("create-store.mjs", &[], None);
    let mut s = f.open(None);
    assert_eq!(inspect(&s), original["initial"]);
    let held = s.held_runs().unwrap();
    assert_eq!(json!(s.recover(&held).unwrap()), original["recovery"]);
    assert_eq!(
        json!(s.update_session("s", json!({"title":"from Rust"})).unwrap()),
        original["change"]
    );
    assert_eq!(inspect(&s), original["expected"]);
    s.close();
    assert_eq!(
        f.script("read-store.mjs", &[], Some(&original["expected"])),
        original["expected"]
    );
}
#[test]
#[cfg_attr(not(feature = "migration"), ignore = "needs the TypeScript original")]
fn compares_schema_text_indexes_and_live_pragmas_on_independent_databases() {
    let Some(f) = Fixture::new() else { return };
    let reference = f.script("create-store.mjs", &[], None);
    let other = f.owner.agent.join("independent");
    let s = ControlStore::open(
        f.owner.clone(),
        f.p.clone(),
        StoreOptions {
            directory: Some(other),
            ..StoreOptions::default()
        },
    )
    .unwrap();
    let actual = inspect(&s);
    for k in ["schema", "pragmas"] {
        assert_eq!(actual[k], reference["initial"][k]);
    }
}
mod scenarios;
#[test]
fn remote_transactions_match_recorded_reference_without_node() {
    let (_dir, owner) = sandbox();
    let directory = owner.agent.join("daemon-control");
    let d = ControlDatabase::open(owner.clone(), &directory, None).unwrap();
    let expected = felan_json::parse(include_str!("../reference/remote.json")).unwrap();
    d.transaction(|d| {
        for id in ["z", "a", "é"] {
            d.put_record("remote", id, &format!("value:{id}"))?;
        }
        for n in [2, 3, 1] {
            d.insert_outbox("session", n, 3, &format!("item:{n}"))?;
        }
        d.delete_outbox("session", Some(1))
    })
    .unwrap();
    let err = d
        .transaction(|d| {
            d.delete_record("remote", "é")?;
            d.insert_outbox("session", 2, 5, "duplicate")
        })
        .unwrap_err();
    drop(d);
    let d = ControlDatabase::open(owner, &directory, None).unwrap();
    assert_eq!(
        json!({"records":d.records("remote").unwrap(),"outbox":d.outbox("session",None,None).unwrap(),"duplicate":{"message":err.message,"code":err.code},"after":d.record("remote","é").unwrap()}),
        expected
    );
}

mod commit_bench;
mod indexed_commit;
mod memory_bench;
mod reference_rows;
