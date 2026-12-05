use crate::{
    manager::BackgroundBashManager,
    store::{now, text, valid_id},
};
use felan_runtime::{ExecOptions, Result};
use serde_json::Value;
use std::{
    collections::{BTreeSet, HashMap},
    path::PathBuf,
    sync::{
        Arc, LazyLock, Mutex,
        atomic::{AtomicU64, Ordering},
    },
};
use tokio::sync::Mutex as AsyncMutex;
#[derive(Default)]
pub(crate) struct Retention {
    mutations: AtomicU64,
    batch: AsyncMutex<Batch>,
}
#[derive(Default)]
struct Batch {
    cursor: Option<String>,
    retained: usize,
    finished: u64,
}
impl Retention {
    pub fn shared(path: PathBuf) -> Arc<Self> {
        static STATES: LazyLock<Mutex<HashMap<PathBuf, Arc<Retention>>>> =
            LazyLock::new(Default::default);
        STATES.lock().unwrap().entry(path).or_default().clone()
    }
    pub fn mutation(&self) {
        self.mutations.fetch_add(1, Ordering::Relaxed);
    }
    pub async fn drain(&self, m: &BackgroundBashManager) {
        let due = self.mutations.load(Ordering::Relaxed) / 32;
        if due == 0 {
            return;
        }
        let mut b = self.batch.lock().await;
        while b.finished < due {
            if b.step(m).await.is_err() {
                b.cursor = None;
                b.retained = 0
            }
            b.finished += 1
        }
    }
}
impl Batch {
    async fn step(&mut self, m: &BackgroundBashManager) -> Result<()> {
        let store = &m.store;
        let ids = store.list(&store.jobs, true).await?;
        let candidates: Vec<_> = ids
            .iter()
            .filter(|id| self.cursor.as_ref().is_none_or(|c| *id < c))
            .take(32)
            .collect();
        for &id in &candidates {
            let _l = store.lock(id).await;
            let dir = store.jobs.join(id);
            let Some(v) = store.json(&dir.join("info.json"), Some(65536)).await else {
                continue;
            };
            let Some(c) = store.json(&dir.join("completion.json"), Some(65536)).await else {
                continue;
            };
            let Some(start) = timestamp(&v["startedAt"]) else {
                continue;
            };
            let Some(end) = timestamp(&c["completedAt"]) else {
                continue;
            };
            if v["id"] != *id
                || c["id"] != *id
                || v["cwd"] != store.rt.cwd().to_string_lossy().as_ref()
                || !v["command"].is_string()
                || !matches!(text(&v, "status"), "completed" | "failed" | "killed")
                || v["status"] != c["status"]
                || v["completedAt"] != c["completedAt"]
                || end < (start / 1000) * 1000
                || end > now()
            {
                continue;
            }
            self.retained += 1;
            let age = now() - end;
            if self.retained <= 1000 && age <= 7 * 24 * 3600000 || age < 5 * 60000 {
                continue;
            }
            if !absent(m, &v, &c).await? {
                continue;
            }
            let root = store.storage().root();
            let Ok(rel) = dir.strip_prefix(root) else {
                continue;
            };
            let rel = rel.to_string_lossy().replace('\\', "/");
            let parts: Vec<_> = rel.split('/').collect();
            if parts.len() != 4
                || parts[0] != "background-bash"
                || parts[2] != "jobs"
                || !valid_id(parts[3])
                || !parts[1]
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"._-".contains(&b))
                || matches!(parts[1], "" | "." | "..")
            {
                continue;
            }
            let _ = store
                .rt
                .exec(
                    "python3",
                    &[
                        "-c".into(),
                        include_str!("scripts/remove-job.py").into(),
                        root.to_string_lossy().into(),
                        rel,
                    ],
                    &ExecOptions::default(),
                )
                .await;
        }
        if let Some(&last) = candidates.last()
            && ids.last().is_some_and(|id| id < last)
        {
            self.cursor = Some(last.clone())
        } else {
            self.cursor = None;
            self.retained = 0
        }
        Ok(())
    }
}
fn timestamp(v: &Value) -> Option<i64> {
    v.as_i64()
        .filter(|n| (0..=9_007_199_254_740_991).contains(n))
}
async fn absent(m: &BackgroundBashManager, v: &Value, c: &Value) -> Result<bool> {
    let mut pids = BTreeSet::new();
    for record in [v, c] {
        if let Some(pid) = record.get("pid") {
            let Some(pid) = timestamp(pid).filter(|n| *n > 0) else {
                return Ok(false);
            };
            pids.insert(pid);
        }
    }
    let has = !pids.is_empty();
    for pid in pids {
        let r = m
            .shell(&format!("ps -p '{pid}' -o pid="), None, None)
            .await?;
        if r.code != 1 || r.killed || !r.stdout.trim().is_empty() || !r.stderr.trim().is_empty() {
            return Ok(false);
        }
    }
    if let Some(pg) = v.get("processGroupId") {
        let Some(pg) = timestamp(pg).filter(|n| *n > 0) else {
            return Ok(false);
        };
        let r = m.shell("ps -eo pgid=", None, None).await?;
        if r.code != 0
            || r.killed
            || !r.stderr.trim().is_empty()
            || r.stdout.trim().is_empty()
            || r.stdout
                .split_whitespace()
                .any(|s| s.parse::<i64>().ok().is_none_or(|n| n == pg))
        {
            return Ok(false);
        }
    } else if has {
        return Ok(false);
    }
    Ok(true)
}
