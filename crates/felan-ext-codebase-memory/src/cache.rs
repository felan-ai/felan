use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{Arc, LazyLock, Mutex, PoisonError, Weak},
};

use felan_runtime::{
    AgentRuntime, AgentRuntimeStorage, CancellationToken, FileReadOptions, StorageScope,
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::sync::Mutex as AsyncMutex;

use crate::{
    Telemetry,
    client::Client,
    recovery::now_ms,
    runtime_path::{CACHE_PATH, cache_scope},
};

const MAX_MANIFEST_BYTES: usize = 1024 * 1024;
const MANIFEST: &str = "codebase-memory/lru.json";
const MAX_SAFE_INTEGER: f64 = 9_007_199_254_740_991.0;

type CacheControls = HashMap<(bool, PathBuf), Weak<AsyncMutex<()>>>;
static CONTROLS: LazyLock<Mutex<CacheControls>> = LazyLock::new(Mutex::default);

pub(crate) struct CacheManager {
    runtime: Arc<dyn AgentRuntime>,
    max_bytes: u64,
    scope: StorageScope,
    control: Arc<AsyncMutex<()>>,
    telemetry: Telemetry,
}

impl CacheManager {
    pub fn new(
        runtime: Arc<dyn AgentRuntime>,
        max_bytes: Option<u64>,
        telemetry: Telemetry,
    ) -> Self {
        let scope = cache_scope(runtime.as_ref());
        let host = scope == StorageScope::Agent;
        let key = (host, runtime.storage(scope).root().to_path_buf());
        let control = {
            let mut controls = CONTROLS.lock().unwrap_or_else(PoisonError::into_inner);
            controls.retain(|_, control| control.strong_count() > 0);
            controls
                .get(&key)
                .and_then(Weak::upgrade)
                .unwrap_or_else(|| {
                    let control = Arc::default();
                    controls.insert(key, Arc::downgrade(&control));
                    control
                })
        };
        Self {
            runtime,
            max_bytes: max_bytes.unwrap_or(if host {
                2 * 1024 * 1024 * 1024
            } else {
                500 * 1024 * 1024
            }),
            scope,
            control,
            telemetry,
        }
    }

    pub fn max_bytes(&self) -> u64 {
        self.max_bytes
    }

    pub async fn record(&self, project: &str, bytes: u64, client: &Client) -> Result<(), String> {
        let last_accessed_at = now_ms();
        let _guard = self.control.lock().await;
        let storage = self.runtime.storage(self.scope);
        let mut entries = read_entries(storage).await;
        entries.retain(|entry| entry["project"] != project);
        entries
            .push(json!({"project": project, "bytes": bytes, "lastAccessedAt": last_accessed_at}));
        entries.sort_by_key(|entry| entry["lastAccessedAt"].as_f64().unwrap_or_default() as u64);
        let mut total = measure_bytes(client).await?;
        let mut remaining = entries.as_slice();
        while total > self.max_bytes as f64 {
            let Some((oldest, others)) = remaining.split_first() else {
                break;
            };
            remaining = others;
            let Some(name) = oldest["project"].as_str() else {
                continue;
            };
            let _ = client
                .call(
                    "delete_project",
                    json!({"project": name}),
                    CancellationToken::new(),
                )
                .await;
            let key = project_storage_key(name);
            let _ = storage
                .remove(&Path::new(CACHE_PATH).join(&key), true)
                .await;
            total = measure_bytes(client).await?;
            (self.telemetry)(
                "cache_eviction",
                json!({
                    "projectKey": key, "bytes": oldest["bytes"], "maxBytes": self.max_bytes,
                }),
            );
        }

        storage
            .mkdir(Path::new("codebase-memory"), true)
            .await
            .map_err(|error| error.to_string())?;
        if remaining.iter().any(|entry| entry["project"] == project) {
            let directory = Path::new(CACHE_PATH).join(project_storage_key(project));
            storage
                .mkdir(&directory, true)
                .await
                .map_err(|error| error.to_string())?;
            storage
                .write_file(
                    &directory.join(".felan-lru"),
                    last_accessed_at.to_string().as_bytes(),
                )
                .await
                .map_err(|error| error.to_string())?;
        }
        let manifest = felan_json::to_string(&json!({"version": 1, "entries": remaining}));
        storage
            .write_file(Path::new(MANIFEST), manifest.as_bytes())
            .await
            .map_err(|error| error.to_string())?;
        (self.telemetry)(
            "cache_size",
            json!({"bytes": total, "maxBytes": self.max_bytes, "projects": remaining.len()}),
        );
        Ok(())
    }
}

async fn measure_bytes(client: &Client) -> Result<f64, String> {
    let data = client
        .call(
            "list_projects",
            json!({"format": "json", "detail": "stats"}),
            CancellationToken::new(),
        )
        .await?;
    Ok(data["projects"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|project| {
            project["size_bytes"]
                .as_f64()
                .filter(|bytes| bytes.is_finite() && *bytes >= 0.0)
        })
        .sum())
}

async fn read_entries(storage: &dyn AgentRuntimeStorage) -> Vec<Value> {
    let Ok(bytes) = storage
        .read_file(
            Path::new(MANIFEST),
            &FileReadOptions {
                max_bytes: Some(MAX_MANIFEST_BYTES),
            },
        )
        .await
    else {
        return Vec::new();
    };
    let text = String::from_utf8_lossy(&bytes);
    let Ok(mut manifest) = felan_json::parse(text.strip_prefix('\u{feff}').unwrap_or(&text)) else {
        return Vec::new();
    };
    if manifest["version"].as_f64() != Some(1.0) {
        return Vec::new();
    }
    let Value::Array(mut entries) = manifest["entries"].take() else {
        return Vec::new();
    };
    entries.retain(|entry| {
        entry["project"]
            .as_str()
            .is_some_and(|name| !name.is_empty())
            && is_nonnegative_integer(&entry["bytes"])
            && is_nonnegative_integer(&entry["lastAccessedAt"])
    });
    entries
}

fn is_nonnegative_integer(value: &Value) -> bool {
    value
        .as_f64()
        .is_some_and(|n| (0.0..=MAX_SAFE_INTEGER).contains(&n) && n.fract() == 0.0)
}

fn project_storage_key(project: &str) -> String {
    hex::encode(Sha256::digest(project))
}
