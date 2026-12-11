use felan_runtime::{
    AgentRuntime, AgentRuntimeStorage, Error, FileReadOptions, ListFilesOptions, Result,
    StorageScope,
};
use regex::Regex;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{Arc, LazyLock, Mutex, Weak},
};
use time::{OffsetDateTime, macros::format_description};
use tokio::sync::{Mutex as AsyncMutex, OwnedMutexGuard};

pub(crate) fn now() -> i64 {
    (OffsetDateTime::now_utc().unix_timestamp_nanos() / 1_000_000) as i64
}
pub(crate) fn token() -> String {
    hex::encode(rand::random::<[u8; 16]>())
}
pub(crate) static PROCESS_INSTANCE: LazyLock<String> = LazyLock::new(token);
pub fn valid_id(id: &str) -> bool {
    static RE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^bash-[0-9]{14}-[a-f0-9]{6}$").unwrap());
    RE.is_match(id)
}
pub fn workspace_key(cwd: &Path) -> String {
    static RE: LazyLock<Regex> = LazyLock::new(|| Regex::new("[^a-z0-9._-]+").unwrap());
    let base = cwd
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .to_lowercase();
    let clean = RE.replace_all(&base, "-");
    let label = clean.trim_matches('-');
    let label = if label.is_empty() {
        "workspace"
    } else {
        &label[..label.len().min(48)]
    };
    format!(
        "{label}-{}",
        &hex::encode(Sha256::digest(cwd.to_string_lossy().as_bytes()))[..12]
    )
}
fn new_id() -> String {
    format!(
        "bash-{}-{}",
        OffsetDateTime::now_utc()
            .format(format_description!(
                "[year][month][day][hour][minute][second]"
            ))
            .unwrap(),
        hex::encode(rand::random::<[u8; 3]>())
    )
}
pub(crate) fn text<'a>(v: &'a Value, k: &str) -> &'a str {
    v[k].as_str().unwrap_or_default()
}
pub(crate) fn select(v: &Value, keys: &[&str]) -> Value {
    let mut o = json!({});
    copy(&mut o, v, keys);
    o
}
pub(crate) fn copy(o: &mut Value, v: &Value, keys: &[&str]) {
    for &k in keys {
        if let Some(x) = v.get(k) {
            o[k] = x.clone()
        }
    }
}
pub(crate) fn terminal(v: &Value) -> bool {
    matches!(
        v["status"].as_str(),
        Some("completed" | "failed" | "unknown" | "killed")
    )
}
const STATUS: &[&str] = &[
    "id",
    "status",
    "startedAt",
    "updatedAt",
    "pid",
    "exitCode",
    "signal",
    "completedAt",
    "error",
    "executionMode",
    "promotedAt",
    "outputTruncated",
];
pub(crate) fn job(v: &Value) -> Value {
    json!({"info":v,"meta":select(v,&["id","command","cwd","jobDir","logPath","infoPath","completionPath","commandPath","runnerPath","shell","shellArgs","startedAt","creatorPid","executionMode","promotedAt","outputTruncated","foreground","notice","noticeSession","pid","processGroupId","processToken"]),"status":select(v,STATUS)})
}
fn mode(v: &Value) -> &str {
    match v["executionMode"].as_str() {
        Some("pty") => "pty",
        Some("attached") => "attached",
        _ => "detached",
    }
}
fn paths(id: &str, cmd: &str, cwd: &str, dir: &Path) -> Value {
    json!({"id":id,"command":cmd,"cwd":cwd,"jobDir":dir,"logPath":dir.join("output.log"),"infoPath":dir.join("info.json"),"completionPath":dir.join("completion.json"),"commandPath":dir.join("command.sh"),"runnerPath":dir.join("runner.sh"),"shell":"sh","shellArgs":[]})
}
fn normalize(v: &Value, id: &str, dir: &Path) -> Option<Value> {
    if v["id"] != id || !(terminal(v) || v["status"] == "running") {
        return None;
    };
    let start = v["startedAt"].as_number()?;
    let mut r = paths(id, v["command"].as_str()?, text(v, "cwd"), dir);
    if v["shell"].is_string() {
        r["shell"] = v["shell"].clone()
    };
    if let Some(a) = v["shellArgs"].as_array() {
        r["shellArgs"] = json!(a.iter().filter(|x| x.is_string()).collect::<Vec<_>>())
    };
    r["startedAt"] = json!(start);
    r["updatedAt"] = json!(v["updatedAt"].as_number().unwrap_or(start));
    r["status"] = v["status"].clone();
    r["creatorPid"] = v
        .get("creatorPid")
        .filter(|x| x.is_number())
        .cloned()
        .unwrap_or(json!(0));
    if v["pid"].is_number() {
        r["pid"] = v["pid"].clone()
    };
    if v["processGroupId"].is_number() {
        r["processGroupId"] = v["processGroupId"].clone()
    } else if v["processGroup"] == true && v["pid"].is_number() {
        r["processGroupId"] = v["pid"].clone()
    };
    let t = text(v, "processToken");
    if t.len() == 32
        && t.bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
    {
        r["processToken"] = json!(t)
    };
    merge_status(&mut r, v);
    r["executionMode"] = json!(mode(v));
    for k in ["foreground", "notice", "noticeSession"] {
        if !text(v, k).is_empty()
            && (k != "notice" || matches!(text(v, k), "pending" | "delivered"))
        {
            r[k] = v[k].clone()
        }
    }
    Some(r)
}
pub(crate) fn merge_status(r: &mut Value, s: &Value) {
    for &k in &STATUS[1..] {
        if let Some(x) = s.get(k) {
            let valid = match k {
                "startedAt" => false,
                "status" => x.is_string(),
                "pid" | "completedAt" | "updatedAt" | "promotedAt" => x.is_number(),
                "exitCode" => x.is_number() || x.is_null(),
                "signal" => x.is_string() || x.is_null(),
                "error" => x.is_string(),
                "executionMode" => true,
                "outputTruncated" => x.is_boolean(),
                _ => false,
            };
            if valid {
                r[k] = if k == "executionMode" {
                    json!(mode(s))
                } else {
                    x.clone()
                }
            }
        }
    }
}
#[derive(Clone)]
pub(crate) struct Store {
    pub rt: Arc<dyn AgentRuntime>,
    pub retention: Arc<crate::retention::Retention>,
    pub jobs: PathBuf,
    pub notices: PathBuf,
}
impl Store {
    pub fn new(rt: Arc<dyn AgentRuntime>) -> Self {
        let root = rt
            .storage(StorageScope::Session)
            .root()
            .join("background-bash")
            .join(workspace_key(rt.cwd()));
        Self {
            jobs: root.join("jobs"),
            notices: root.join("notices"),
            retention: crate::retention::Retention::shared(root),
            rt,
        }
    }
    pub fn storage(&self) -> &dyn AgentRuntimeStorage {
        self.rt.storage(StorageScope::Session)
    }
    pub async fn lock(&self, id: &str) -> OwnedMutexGuard<()> {
        type Locks = HashMap<PathBuf, Weak<AsyncMutex<()>>>;
        static LOCKS: LazyLock<Mutex<Locks>> = LazyLock::new(Default::default);
        let l = {
            let mut locks = LOCKS.lock().unwrap();
            locks.retain(|_, l| l.strong_count() > 0);
            let w = locks.entry(self.jobs.join(id)).or_default();
            w.upgrade().unwrap_or_else(|| {
                let l = Arc::new(AsyncMutex::new(()));
                *w = Arc::downgrade(&l);
                l
            })
        };
        l.lock_owned().await
    }
    pub async fn json(&self, path: &Path, limit: Option<usize>) -> Option<Value> {
        let raw = self
            .storage()
            .read_file(path, &FileReadOptions { max_bytes: limit })
            .await
            .ok()?;
        felan_json::parse(&String::from_utf8_lossy(&raw)).ok()
    }
    pub async fn save(&self, v: &Value) -> Result<()> {
        self.write(Path::new(text(v, "infoPath")), v).await
    }
    async fn write(&self, path: &Path, v: &Value) -> Result<()> {
        self.storage()
            .replace_file(
                path,
                format!("{}\n", felan_json::to_string_pretty(v)).as_bytes(),
                // Retention recognizes this prefix even when replacing info.json.
                "completion.json.daemon",
            )
            .await
    }
    pub async fn read(&self, id: &str) -> Result<Value> {
        if !valid_id(id) {
            return Err(missing(id));
        };
        let dir = self.jobs.join(id);
        let raw = self
            .json(&dir.join("info.json"), None)
            .await
            .unwrap_or_default();
        let Some(mut v) = normalize(&raw, id, &dir) else {
            return self.legacy(id, &dir).await;
        };
        if let Some(s) = self
            .json(&dir.join("completion.json"), None)
            .await
            .filter(|s| s["id"] == id && terminal(s))
        {
            let running = v["status"] == "running";
            merge_status(&mut v, &s);
            if running {
                self.save(&v).await?
            }
        }
        Ok(v)
    }
    async fn legacy(&self, id: &str, dir: &Path) -> Result<Value> {
        let m = self
            .json(&dir.join("meta.json"), None)
            .await
            .filter(|v| v["id"] == id && v["command"].is_string())
            .ok_or_else(|| missing(id))?;
        let mut v = paths(
            id,
            text(&m, "command"),
            m["cwd"]
                .as_str()
                .unwrap_or(&self.rt.cwd().to_string_lossy()),
            dir,
        );
        if let Some(shell) = m["shell"].as_str() {
            v["shell"] = json!(shell)
        }
        if let Some(a) = m["shellArgs"].as_array() {
            v["shellArgs"] = json!(a.iter().filter(|v| v.is_string()).collect::<Vec<_>>())
        }
        let start = m
            .get("startedAt")
            .filter(|v| v.is_number())
            .cloned()
            .unwrap_or_else(|| json!(now()));
        v["startedAt"] = json!(start);
        v["updatedAt"] = json!(start);
        v["status"] = json!("unknown");
        v["executionMode"] = json!(mode(&m));
        if m["promotedAt"].is_number() {
            v["promotedAt"] = m["promotedAt"].clone()
        }
        if m["outputTruncated"].is_boolean() {
            v["outputTruncated"] = m["outputTruncated"].clone()
        }
        v["creatorPid"] = m
            .get("creatorPid")
            .filter(|v| v.is_number())
            .cloned()
            .unwrap_or(json!(0));
        if m["pid"].is_number() {
            v["pid"] = m["pid"].clone()
        }
        if let Some(s) = self
            .json(&dir.join("status.json"), None)
            .await
            .filter(|s| s["id"] == id && (terminal(s) || s["status"] == "running"))
        {
            merge_status(&mut v, &s)
        } else {
            v["updatedAt"] = json!(now());
            v["error"] = json!("Missing status.json")
        };
        self.save(&v).await?;
        Ok(v)
    }
    pub fn prepare(&self, cmd: &str, pty: bool, fg: bool, session: Option<&str>) -> Value {
        let id = new_id();
        let mut v = paths(
            &id,
            cmd,
            &self.rt.cwd().to_string_lossy(),
            &self.jobs.join(&id),
        );
        let t = now();
        v["startedAt"] = json!(t);
        v["updatedAt"] = json!(t);
        v["status"] = json!("running");
        v["executionMode"] = json!(if pty { "pty" } else { "detached" });
        v["creatorPid"] = json!(std::process::id());
        v["processToken"] = json!(token());
        if fg {
            v["foreground"] = json!(*PROCESS_INSTANCE)
        }
        if let Some(s) = session {
            v["notice"] = json!("pending");
            v["noticeSession"] = json!(s)
        }
        v
    }
    pub async fn create(&self, v: &Value) -> Result<()> {
        self.storage().mkdir(&self.jobs, true).await?;
        self.storage()
            .mkdir(Path::new(text(v, "jobDir")), false)
            .await?;
        if v["notice"] == "pending" {
            self.storage().mkdir(&self.notices, true).await?;
            self.storage()
                .write_file(&self.notices.join(text(v, "id")), b"")
                .await?
        }
        self.save(v).await?;
        self.retention.mutation();
        Ok(())
    }
    pub async fn list(&self, dir: &Path, dirs: bool) -> Result<Vec<String>> {
        self.storage().mkdir(dir, true).await?;
        let mut ids: Vec<_> = self
            .storage()
            .list_files(
                dir,
                &ListFilesOptions {
                    include_directories: dirs,
                    ..Default::default()
                },
            )
            .await?
            .into_iter()
            .filter_map(|p| p.to_str().filter(|s| valid_id(s)).map(str::to_owned))
            .collect();
        ids.sort_unstable_by(|a, b| b.cmp(a));
        ids.dedup();
        Ok(ids)
    }
    pub async fn promote(&self, id: &str) -> Result<Value> {
        let _l = self.lock(id).await;
        let mut v = self.read(id).await?;
        if !terminal(&v) || v.get("foreground").is_some() {
            v.as_object_mut().unwrap().shift_remove("foreground");
            if !terminal(&v) {
                let t = now();
                v["promotedAt"] = json!(t);
                v["updatedAt"] = json!(t)
            }
            self.save(&v).await?
        }
        Ok(v)
    }
    pub async fn settle(&self, id: &str, session: &str) -> Result<bool> {
        let _l = self.lock(id).await;
        let mut v = self.read(id).await?;
        if v["notice"] != "pending" || v["noticeSession"] != session {
            return Ok(false);
        }
        v["notice"] = json!("delivered");
        self.save(&v).await?;
        let _ = self.storage().remove(&self.notices.join(id), false).await;
        Ok(true)
    }
    pub async fn remove(&self, id: &str) -> Result<()> {
        if !valid_id(id) {
            return Ok(());
        }
        let _l = self.lock(id).await;
        let _ = self.storage().remove(&self.notices.join(id), false).await;
        self.storage().remove(&self.jobs.join(id), true).await
    }
    pub async fn mark(&self, id: &str, patch: Value) -> Result<Value> {
        let mut v = self.read(id).await?;
        if terminal(&v) {
            return Ok(v);
        }
        let mut status = select(&v, STATUS);
        status
            .as_object_mut()
            .unwrap()
            .extend(patch.as_object().unwrap().clone());
        let t = now();
        status["updatedAt"] = json!(t);
        if terminal(&status) {
            status["completedAt"] = json!(t)
        }
        merge_status(&mut v, &status);
        self.write(Path::new(text(&v, "completionPath")), &status)
            .await?;
        self.save(&v).await?;
        self.retention.mutation();
        Ok(v)
    }
}
pub(crate) fn missing(id: &str) -> Error {
    Error::message(format!("Background process not found: {id}"))
}
