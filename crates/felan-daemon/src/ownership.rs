use crate::{
    Error, Result,
    native_ownership::{assert_private, lock_file, try_lock},
    target::{
        self, DaemonTarget, PathIdentity, ResolvedDaemonTarget, check, overlap, pins, private_dir,
        store_dir,
    },
};
use felan_protocol::DaemonIdentity;
use nix::libc;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, HashSet},
    fs::{self, File, FileTimes, OpenOptions},
    io::{Read, Write},
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, Weak},
    thread,
    time::{Duration, Instant, SystemTime},
};
use tokio::sync::watch;
use uuid::Uuid;
const STORE_LOCK: &str = ".felan-store.lock";
const KNOWN: &str = "daemon-store-roots.json";
pub fn namespace_lock_name(ns: &str) -> String {
    format!(
        "isolated-{}.lock",
        hex::encode(Sha256::digest(ns.as_bytes()))
    )
}
fn root_conflict() -> Error {
    Error::new(
        "root_conflict",
        "Another daemon owns an overlapping canonical store root.",
    )
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq, Hash)]
struct Node {
    dev: String,
    ino: String,
}
impl From<&PathIdentity> for Node {
    fn from(p: &PathIdentity) -> Self {
        Self {
            dev: p.dev.to_string(),
            ino: p.ino.to_string(),
        }
    }
}
impl Node {
    fn valid(&self) -> bool {
        [&self.dev, &self.ino]
            .iter()
            .all(|s| !s.is_empty() && s.len() <= 32 && s.bytes().all(|b| b.is_ascii_digit()))
    }
}
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Claim {
    kind: String,
    namespace_id: String,
    instance_id: String,
    lock: String,
    lock_node: Node,
    roots: Vec<PathBuf>,
    nodes: Vec<Node>,
    ancestors: Vec<Node>,
}
impl Claim {
    fn valid(&self) -> bool {
        let lock = &self.lock;
        matches!(self.kind.as_str(), "production" | "isolated")
            && (lock == "production.lock"
                || lock
                    .strip_prefix("isolated-")
                    .and_then(|s| s.strip_suffix(".lock"))
                    .is_some_and(|s| {
                        s.len() == 64
                            && s.bytes()
                                .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
                    }))
            && self.lock_node.valid()
            && self.nodes.len() == self.roots.len()
            && self
                .roots
                .iter()
                .all(|r| r.is_absolute() && !r.as_os_str().as_encoded_bytes().contains(&0))
            && self.nodes.iter().chain(&self.ancestors).all(Node::valid)
    }
}
fn read_json(path: &Path) -> Option<Value> {
    let mut text = String::new();
    OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
        .ok()?
        .read_to_string(&mut text)
        .ok()?;
    felan_json::parse(&text).ok()
}
fn ledger(dir: &Path) -> Vec<Claim> {
    let Some(v) = read_json(&dir.join("claims.json")) else {
        return vec![];
    };
    if v["version"] != 1 {
        return vec![];
    }
    v["claims"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|v| serde_json::from_value::<Claim>(v.clone()).ok())
        .filter(Claim::valid)
        .collect()
}
fn active(
    t: &ResolvedDaemonTarget,
    c: &Claim,
    probe: impl FnOnce(&File) -> Result<bool>,
) -> Result<bool> {
    let p = t.coordinator.join(&c.lock);
    let Ok(f) = OpenOptions::new()
        .read(true)
        .write(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open(&p)
    else {
        return Ok(false);
    };
    Ok(Node::from(&PathIdentity::read(&p)?) == c.lock_node && !probe(&f)?)
}
fn write_atomic(path: &Path, tmp: &Path, data: &Value, uid: Option<u32>) -> Result<()> {
    let mut f = OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(tmp)?;
    let result = (|| {
        f.write_all(felan_json::to_string(data).as_bytes())?;
        let parent = path.parent().unwrap();
        if let Some(uid) = uid {
            f.sync_all()?;
            assert_private(&parent.symlink_metadata()?, uid, true)?;
        }
        fs::rename(tmp, path)?;
        if uid.is_some() {
            OpenOptions::new()
                .read(true)
                .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
                .open(parent)?
                .sync_all()?;
        }
        Ok(())
    })();
    let _ = fs::remove_file(tmp);
    result
}
fn save(t: &ResolvedDaemonTarget, claims: &[Claim]) -> Result<()> {
    write_atomic(
        &t.coordinator.join("claims.json"),
        &t.coordinator.join(format!("claims-{}.tmp", Uuid::new_v4())),
        &json!({"version":1,"claims":claims}),
        Some(t.uid),
    )
}
fn coordination(t: &ResolvedDaemonTarget) -> Result<(File, Vec<PathIdentity>)> {
    private_dir(&t.coordinator, t.uid)?;
    let mut pins = pins(&t.coordinator, Some(t.uid))?;
    let path = t.coordinator.join("claims.lock");
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut pinned = false;
    loop {
        let fd = lock_file(&path, Some(t.uid))?;
        if !pinned {
            pins.push(PathIdentity::read(&path)?);
            pinned = true;
        }
        check(&pins)?;
        if let Some(fd) = fd {
            return Ok((fd, pins));
        }
        if Instant::now() >= deadline {
            return Err(Error::new(
                "ownership_busy",
                "Account claim coordinator is busy; retry without removing its lock.",
            ));
        }
        thread::sleep(Duration::from_millis(10));
        check(&pins)?;
    }
}
fn lock_root(root: &Path) -> Result<File> {
    lock_file(&root.join(STORE_LOCK), None)?.ok_or_else(|| {
        Error::new(
            "root_conflict",
            "The canonical store has a live kernel ownership lock.",
        )
    })
}
fn allowed(t: &ResolvedDaemonTarget, p: &Path) -> bool {
    (t.namespace_id() == "production" || p.starts_with(&t.directory))
        && !overlap(p, &t.runtime)
        && !overlap(p, &t.coordinator)
}
fn load_known_roots(t: &ResolvedDaemonTarget, locked: &[PathBuf]) {
    if let Some(Value::Array(known)) = read_json(&t.agent.join(KNOWN)) {
        for v in known {
            if let Some(s) = v.as_str()
                && let Ok(p) = t.canonical(Path::new(s))
                && allowed(t, &p)
                && !locked.iter().any(|r| p.starts_with(r))
            {
                t.add_root(p);
            }
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OwnershipStatus {
    Current,
    Lost,
    Released,
}
struct HeldLocks(Vec<File>);
impl HeldLocks {
    fn close(&mut self) {
        while self.0.pop().is_some() {}
    }
}
impl Drop for HeldLocks {
    fn drop(&mut self) {
        self.close();
    }
}
struct State {
    held: HeldLocks,
    release_error: Option<Error>,
    pins: Vec<PathIdentity>,
    extra: HashMap<Uuid, PathIdentity>,
    locked: Vec<PathBuf>,
    status: OwnershipStatus,
    runtime_removed: bool,
    refreshed: Option<SystemTime>,
}
struct Inner {
    target: ResolvedDaemonTarget,
    identity: DaemonIdentity,
    state: Mutex<State>,
    signal: watch::Sender<OwnershipStatus>,
    removed: watch::Sender<bool>,
}
fn runtime_gone(inner: &Inner) -> bool {
    inner
        .target
        .runtime_directory()
        .symlink_metadata()
        .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
}
#[derive(Clone)]
pub struct DaemonOwnership(Arc<Inner>);
fn inspect(inner: &Inner, s: &mut State) -> Result<()> {
    let lost = || {
        Error::new(
            "ownership_lost",
            "Daemon lock or path identity changed; admission is permanently fenced for this instance.",
        )
    };
    match s.status {
        OwnershipStatus::Lost => return Err(lost()),
        OwnershipStatus::Released => {
            return Err(Error::new(
                "ownership_lost",
                "Daemon ownership has been released.",
            ));
        }
        _ => (),
    };
    if s.pins
        .iter()
        .chain(s.extra.values())
        .any(|p| p.check().is_err())
        || s.held.0.iter().any(|f| !try_lock(f).unwrap_or(false))
    {
        s.runtime_removed = runtime_gone(inner);
        inner.removed.send_replace(s.runtime_removed);
        s.status = OwnershipStatus::Lost;
        inner.signal.send_replace(s.status);
        return Err(lost());
    }
    Ok(())
}
fn refresh_timestamps(t: &ResolvedDaemonTarget, s: &mut State, now: SystemTime) -> Result<()> {
    if s.refreshed
        .and_then(|ts| now.duration_since(ts).ok())
        .is_some_and(|elapsed| elapsed < Duration::from_secs(3600))
    {
        return Ok(());
    }
    s.refreshed = Some(now);
    let times = FileTimes::new().set_accessed(now).set_modified(now);
    for f in &s.held.0 {
        f.set_times(times)?;
    }
    let f = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open(t.coordinator.join("claims.lock"))?;
    f.set_times(times)?;
    Ok(())
}
impl DaemonOwnership {
    pub fn acquire(input: &DaemonTarget, coordinator: &Path) -> Result<Self> {
        let mut t = target::resolve_daemon_target(input, coordinator)?;
        check(&t.pins)?;
        let (_coord, mut all_pins) = coordination(&t)?;
        let locked = t.root_set();
        let mut guarded = locked.clone();
        guarded.push(t.directory.clone());
        let mut candidate = vec![];
        for r in &guarded {
            if crate::native_ownership::exists(r)? {
                candidate.push(Node::from(&PathIdentity::read(r)?));
            }
        }
        let before: Vec<_> = t.pins.iter().map(Node::from).collect();
        let lock = namespace_lock_name(&t.namespace_id);
        let lock_path = t.coordinator.join(&lock);
        let file=lock_file(&lock_path,Some(t.uid))?.ok_or_else(|| {
            Error::new("owner_running","This OS account/namespace already has a daemon. Attach using its pinned roots; do not delete locks.")
        })?;
        let mut held = HeldLocks(vec![file]);
        let mut live = vec![];
        for c in ledger(&t.coordinator) {
            if c.lock == lock || !active(&t, &c, try_lock)? {
                continue;
            }
            if c.roots
                .iter()
                .any(|r| guarded.iter().any(|g| overlap(r, g)))
                || c.nodes.iter().any(|n| before.contains(n))
                || candidate.iter().any(|n| c.ancestors.contains(n))
            {
                return Err(root_conflict());
            }
            live.push(c);
        }
        target::prepare(&mut t)?;
        let mut nodes = vec![];
        let mut ancestors = vec![];
        let mut seen = HashSet::new();
        for r in &guarded {
            nodes.push(Node::from(&PathIdentity::read(r)?));
            for p in pins(r, None)? {
                let n = Node::from(&p);
                if seen.insert(n.clone()) {
                    ancestors.push(n);
                }
            }
        }
        if live.iter().any(|c| {
            c.nodes.iter().any(|n| ancestors.contains(n))
                || nodes.iter().any(|n| c.ancestors.contains(n))
        }) {
            return Err(Error::new(
                "root_conflict",
                "A store inode or ancestor is already registered under another path.",
            ));
        }
        for r in &locked {
            held.0.push(lock_root(r)?);
        }
        let id = Uuid::new_v4().to_string();
        let pin = PathIdentity::read(&lock_path)?;
        check(&all_pins)?;
        live.push(Claim {
            kind: "isolated".into(),
            namespace_id: t.namespace_id.clone(),
            instance_id: id.clone(),
            lock,
            lock_node: Node::from(&pin),
            roots: guarded,
            nodes,
            ancestors,
        });
        save(&t, &live)?;
        all_pins.extend_from_slice(&t.pins);
        all_pins.push(pin);
        for r in &locked {
            all_pins.push(PathIdentity::read(&r.join(STORE_LOCK))?);
        }
        load_known_roots(&t, &locked);
        all_pins.sort_by_key(|pin| pin.path.components().count());
        let state = State {
            held,
            release_error: None,
            pins: all_pins,
            extra: HashMap::new(),
            locked,
            status: OwnershipStatus::Current,
            runtime_removed: false,
            refreshed: None,
        };
        let inner = Arc::new(Inner {
            identity: t.identity(&id),
            target: t,
            state: Mutex::new(state),
            signal: watch::channel(OwnershipStatus::Current).0,
            removed: watch::channel(false).0,
        });
        let weak = Arc::downgrade(&inner);
        thread::Builder::new()
            .name("felan-ownership".into())
            .spawn(move || {
                loop {
                    thread::sleep(Duration::from_millis(25));
                    let Some(i) = weak.upgrade() else { break };
                    let mut s = i.state.lock().unwrap();
                    if inspect(&i, &mut s).is_err() {
                        if s.status != OwnershipStatus::Lost || s.runtime_removed {
                            return;
                        }
                        break;
                    }
                    let _ = refresh_timestamps(&i.target, &mut s, SystemTime::now());
                }
                // A recursive removal deletes a pinned file before the runtime directory, so the
                // directory can still exist at the moment ownership is lost.
                loop {
                    thread::sleep(Duration::from_millis(25));
                    let Some(i) = weak.upgrade() else { break };
                    if runtime_gone(&i) {
                        i.state.lock().unwrap().runtime_removed = true;
                        i.removed.send_replace(true);
                        break;
                    }
                }
            })?;
        Ok(Self(inner))
    }
    pub fn target(&self) -> &ResolvedDaemonTarget {
        &self.0.target
    }
    pub fn identity(&self) -> &DaemonIdentity {
        &self.0.identity
    }
    pub fn roots(&self) -> Vec<PathBuf> {
        self.target().root_set()
    }
    pub fn subscribe(&self) -> watch::Receiver<OwnershipStatus> {
        self.0.signal.subscribe()
    }
    pub(crate) fn runtime_removed(&self) -> bool {
        self.0.state.lock().unwrap().runtime_removed
    }
    /// Turns true when the runtime directory disappears at or after the loss of ownership.
    pub(crate) fn runtime_removal(&self) -> watch::Receiver<bool> {
        self.0.removed.subscribe()
    }
    pub fn assert_current(&self) -> Result<()> {
        inspect(&self.0, &mut self.0.state.lock().unwrap())
    }
    pub fn watch_path(&self, path: &Path) -> Result<PathWatch> {
        let mut s = self.0.state.lock().unwrap();
        inspect(&self.0, &mut s)?;
        let path = self.target().canonical_leaf(path)?;
        let id = Uuid::new_v4();
        s.extra.insert(id, PathIdentity::read(&path)?);
        Ok(PathWatch {
            inner: Arc::downgrade(&self.0),
            id,
        })
    }
    pub fn assert_owns_path(&self, p: &Path) -> Result<PathBuf> {
        self.assert_current()?;
        let p = self
            .target()
            .canonical_store(p, "This path is outside the daemon store roots.")?;
        if !self.roots().iter().any(|r| p.starts_with(r)) {
            return Err(Error::new(
                "root_not_owned",
                "This path is outside the daemon store roots.",
            ));
        }
        self.assert_current()?;
        Ok(p)
    }
    pub fn own_root(&self, p: &Path) -> Result<()> {
        let mut s = self.0.state.lock().unwrap();
        inspect(&self.0, &mut s)?;
        let t = self.target();
        let p = t.canonical_store(
            p,
            "Session stores cannot use daemon runtime paths or leave an isolated fixture.",
        )?;
        if s.locked.iter().any(|r| p.starts_with(r)) {
            return Ok(());
        }
        if !allowed(t, &p) {
            return Err(Error::new(
                "root_not_owned",
                "Session stores cannot use daemon runtime paths or leave an isolated fixture.",
            ));
        }
        store_dir(&p)?;
        let (_coord, _) = coordination(t)?;
        inspect(&self.0, &mut s)?;
        let mut claims = ledger(&t.coordinator);
        let id = &self.identity().instance_id;
        for c in &claims {
            if &c.instance_id != id
                && c.roots.iter().any(|r| overlap(r, &p))
                && active(t, c, try_lock)?
            {
                return Err(root_conflict());
            }
        }
        s.held.0.push(lock_root(&p)?);
        s.locked.push(p.clone());
        if let Some(c) = claims.iter_mut().find(|c| &c.instance_id == id) {
            c.roots.push(p.clone());
            c.nodes.push(Node::from(&PathIdentity::read(&p)?));
            save(t, &claims)?;
        }
        if t.add_root(p) {
            write_atomic(
                &t.agent.join(KNOWN),
                &t.agent.join(format!("{KNOWN}.{}.tmp", Uuid::new_v4())),
                &json!(
                    t.root_set()
                        .iter()
                        .filter(|r| r != &&t.agent)
                        .collect::<Vec<_>>()
                ),
                None,
            )?;
        }
        Ok(())
    }
    pub fn release(&self) -> Result<()> {
        let mut s = self.0.state.lock().unwrap();
        if s.status == OwnershipStatus::Released {
            return s.release_error.clone().map_or(Ok(()), Err);
        }
        s.status = OwnershipStatus::Released;
        let t = self.target();
        let result = (|| {
            for p in &s.pins {
                if overlap(&p.path, &t.coordinator) {
                    p.check()?;
                }
            }
            let (_coord, _) = coordination(t)?;
            let mut claims = ledger(&t.coordinator);
            claims.retain(|c| c.instance_id != self.identity().instance_id);
            save(t, &claims)
        })();
        s.held.close();
        s.release_error = result.as_ref().err().cloned();
        self.0.signal.send_replace(s.status);
        result
    }
}
pub struct PathWatch {
    inner: Weak<Inner>,
    id: Uuid,
}
impl Drop for PathWatch {
    fn drop(&mut self) {
        if let Some(i) = self.inner.upgrade() {
            i.state.lock().unwrap().extra.remove(&self.id);
        }
    }
}
impl felan_store::Ownership for DaemonOwnership {
    fn namespace_id(&self) -> &str {
        self.target().namespace_id()
    }
    fn agent_dir(&self) -> &Path {
        self.target().agent_dir()
    }
    fn roots(&self) -> Vec<PathBuf> {
        self.roots()
    }
    fn assert_current(&self) -> felan_store::Result<()> {
        Ok(self.assert_current()?)
    }
    fn watch_path(&self, path: &Path) -> felan_store::Result<Box<dyn Send + Sync>> {
        Ok(Box::new(self.watch_path(path)?))
    }
    fn canonical_path(&self, p: &Path) -> felan_store::Result<PathBuf> {
        Ok(self.target().canonical(p)?)
    }
    fn assert_owns_path(&self, p: &Path) -> felan_store::Result<PathBuf> {
        Ok(self.assert_owns_path(p)?)
    }
    fn own_root(&self, p: &Path) -> felan_store::Result<()> {
        Ok(self.own_root(p)?)
    }
}

#[cfg(test)]
#[path = "../tests/support/ownership_checks.rs"]
mod tests;
