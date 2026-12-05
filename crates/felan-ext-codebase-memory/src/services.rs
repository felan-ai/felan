use std::{
    collections::{HashMap, HashSet},
    future::Future,
    path::PathBuf,
    sync::{Arc, LazyLock, Mutex, PoisonError},
};

use felan_extension::config::Config;
use felan_runtime::{AgentRuntime, CancellationToken, ExecOptions, RuntimeKind, StorageScope};
use futures::{
    FutureExt,
    future::{BoxFuture, Shared, try_join_all},
};
use serde_json::{Map, Value, json};

use crate::{
    auto_index_paths::{js_whitespace, validate_auto_index_path},
    cache::CacheManager,
    client::Client,
};

const GIT_TIMEOUT_MS: u64 = 10_000;

#[derive(Debug, PartialEq)]
pub(crate) enum IndexResult {
    Indexed(Value),
    Skipped(String),
}

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
struct IndexKey {
    frontend: usize,
    root: String,
}

type IndexRequest = Shared<BoxFuture<'static, Result<Value, String>>>;
static ACTIVE_INDEXES: LazyLock<Mutex<HashMap<IndexKey, IndexRequest>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

#[must_use]
struct ActiveIndex(IndexKey);

impl Drop for ActiveIndex {
    fn drop(&mut self) {
        ACTIVE_INDEXES
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&self.0);
    }
}

fn start_index(
    key: IndexKey,
    index: impl Future<Output = Result<Value, String>> + Send + 'static,
) -> IndexRequest {
    let mut requests = ACTIVE_INDEXES
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    if let Some(request) = requests.get(&key) {
        return request.clone();
    }
    let active = ActiveIndex(key.clone());
    let job = tokio::spawn(async move {
        let _active = active;
        index.await
    });
    let request = async move { job.await.map_err(|error| error.to_string())? }
        .boxed()
        .shared();
    requests.insert(key, request.clone());
    request
}

static CACHE_ACCOUNTS: LazyLock<Mutex<HashSet<PathBuf>>> =
    LazyLock::new(|| Mutex::new(HashSet::new()));

struct CacheAccount(PathBuf);

impl CacheAccount {
    fn begin(key: PathBuf) -> Option<Self> {
        let mut accounts = CACHE_ACCOUNTS
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if !accounts.insert(key.clone()) {
            return None;
        }
        Some(Self(key))
    }
}

impl Drop for CacheAccount {
    fn drop(&mut self) {
        CACHE_ACCOUNTS
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&self.0);
    }
}

#[derive(Default)]
struct ProjectState {
    project: Option<String>,
    skip_reason: Option<String>,
}

#[derive(Clone)]
pub(crate) struct Services {
    runtime: Arc<dyn AgentRuntime>,
    pub(crate) client: Arc<Client>,
    configured_root: Option<String>,
    cache: Arc<CacheManager>,
    telemetry: crate::Telemetry,
    state: Arc<Mutex<ProjectState>>,
}

impl Services {
    pub(crate) fn new(
        runtime: Arc<dyn AgentRuntime>,
        client: Arc<Client>,
        config: &Config,
        telemetry: crate::Telemetry,
    ) -> Self {
        let max_bytes = config
            .get("maxCacheBytes")
            .and_then(safe_integer)
            .filter(|number| *number > 0.0)
            .map(|number| number as u64);
        Self {
            cache: Arc::new(CacheManager::new(
                runtime.clone(),
                max_bytes,
                telemetry.clone(),
            )),
            telemetry,
            runtime,
            client,
            configured_root: config
                .get("autoIndexPath")
                .and_then(Value::as_str)
                .filter(|path| !path.is_empty())
                .map(str::to_owned),
            state: Arc::default(),
        }
    }

    pub(crate) async fn call(
        &self,
        command: &str,
        args: Value,
        signal: CancellationToken,
    ) -> Result<Value, String> {
        self.client.call(command, args, signal).await
    }

    pub(crate) fn telemetry(&self, event: &str, fields: Value) {
        (self.telemetry)(event, fields);
    }

    async fn root(
        &self,
        signal: CancellationToken,
        timeout_ms: Option<u64>,
    ) -> Result<String, String> {
        if let Some(root) = &self.configured_root {
            return Ok(root.clone());
        }
        let cwd = self.runtime.cwd();
        let result = self
            .runtime
            .exec(
                "git",
                &["rev-parse".into(), "--show-toplevel".into()],
                &ExecOptions {
                    cwd: Some(cwd.to_path_buf()),
                    signal: Some(signal),
                    timeout: Some(timeout_ms.unwrap_or(GIT_TIMEOUT_MS)),
                    max_output_bytes: Some(64 * 1024),
                    ..ExecOptions::default()
                },
            )
            .await
            .map_err(|error| error.to_string())?;
        let root = result.stdout.trim_matches(js_whitespace);
        if result.code == 0 && !result.killed && !root.is_empty() {
            Ok(root.to_owned())
        } else {
            Ok(cwd.to_string_lossy().into_owned())
        }
    }

    fn index_key(&self, root: String) -> IndexKey {
        IndexKey {
            frontend: Arc::as_ptr(&self.client) as usize,
            root,
        }
    }

    pub(crate) async fn index(&self, signal: CancellationToken) -> Result<Option<String>, String> {
        match self.index_repository(signal, None).await? {
            IndexResult::Indexed(_) => Ok(None),
            IndexResult::Skipped(reason) => Ok(Some(reason)),
        }
    }

    pub(crate) async fn index_repository(
        &self,
        signal: CancellationToken,
        repo_path: Option<&str>,
    ) -> Result<IndexResult, String> {
        let target_path = repo_path
            .map(|path| path.trim_matches(js_whitespace))
            .filter(|path| !path.is_empty());
        let root = match target_path {
            Some(path) => path.to_owned(),
            None => self.root(signal.clone(), None).await?,
        };
        if target_path.is_none()
            && let Err(reason) = validate_auto_index_path(&root)
        {
            self.state
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .skip_reason = Some(reason.clone());
            return Ok(IndexResult::Skipped(reason));
        }
        let state = self.clone();
        start_index(self.index_key(root.clone()), async move {
            let data = state
                .call(
                    "index_repository",
                    json!({"repo_path": root, "mode": "full"}),
                    signal,
                )
                .await?;
            let project = data["project"]
                .as_str()
                .map_or_else(|| project_name(&root), str::to_owned);
            {
                let mut current = state.state.lock().unwrap_or_else(PoisonError::into_inner);
                current.project = Some(project.clone());
                current.skip_reason = None;
            }
            state.record_index(&project).await?;
            Ok(data)
        })
        .await
        .map(IndexResult::Indexed)
    }

    async fn record_index(&self, project: &str) -> Result<(), String> {
        self.cache.record(project, 0, &self.client).await?;
        self.account_cache();
        Ok(())
    }

    fn account_cache(&self) {
        let scope = if self.runtime.kind() == RuntimeKind::Host {
            StorageScope::Agent
        } else {
            StorageScope::Session
        };
        let key = self
            .runtime
            .storage(scope)
            .root()
            .join("codebase-memory/cache");
        let Some(account) = CacheAccount::begin(key) else {
            return;
        };
        let services = self.clone();
        tokio::spawn(async move {
            let _account = account;
            if let Ok(data) = services
                .call(
                    "list_projects",
                    json!({"format": "json", "detail": "stats"}),
                    CancellationToken::new(),
                )
                .await
            {
                let projects = array(&data, "projects");
                let bytes: f64 = projects
                    .iter()
                    .filter_map(|project| project["size_bytes"].as_f64())
                    .sum();
                let max_bytes = services.cache.max_bytes();
                services.telemetry(
                    "cache_size",
                    json!({"bytes": bytes, "maxBytes": max_bytes, "projects": projects.len()}),
                );
            }
        });
    }

    pub(crate) async fn auto_index_rejection_reason(
        &self,
        signal: CancellationToken,
    ) -> Result<Option<String>, String> {
        self.auto_index_rejection_reason_with_timeout(signal, None)
            .await
    }

    pub(crate) async fn auto_index_rejection_reason_with_timeout(
        &self,
        signal: CancellationToken,
        timeout_ms: Option<u64>,
    ) -> Result<Option<String>, String> {
        {
            let state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            if state
                .project
                .as_ref()
                .is_some_and(|project| !project.is_empty())
            {
                return Ok(None);
            }
            if let Some(reason) = &state.skip_reason {
                return Ok(Some(reason.clone()));
            }
        }
        let root = self.root(signal, timeout_ms).await?;
        let in_flight = ACTIVE_INDEXES
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&self.index_key(root.clone()))
            .cloned();
        if let Some(request) = in_flight {
            let _ = request.await;
        }
        let reason = validate_auto_index_path(&root).err();
        if let Some(reason) = &reason {
            self.state
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .skip_reason = Some(reason.clone());
        }
        Ok(reason)
    }

    pub(crate) async fn project(&self, signal: CancellationToken) -> Result<String, String> {
        self.project_with_timeout(signal, None).await
    }

    pub(crate) async fn project_with_timeout(
        &self,
        signal: CancellationToken,
        timeout_ms: Option<u64>,
    ) -> Result<String, String> {
        let cached = self
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .project
            .clone();
        if let Some(project) = cached.filter(|project| !project.is_empty()) {
            return Ok(project);
        }
        let root = self.root(signal.clone(), timeout_ms).await?;
        let args = json!({"format": "json"});
        let listed = if let Some(timeout) = timeout_ms {
            self.client
                .call_with_timeout("list_projects", args, signal, timeout)
                .await?
        } else {
            self.call("list_projects", args, signal).await?
        };
        let project = array(&listed, "projects")
            .iter()
            .find(|candidate| candidate["root_path"].as_str() == Some(root.as_str()))
            .and_then(|candidate| candidate["name"].as_str())
            .map_or_else(|| project_name(&root), str::to_owned);
        self.state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .project = Some(project.clone());
        Ok(project)
    }

    pub(crate) async fn read_symbol(
        &self,
        params: &Value,
        signal: CancellationToken,
    ) -> Result<Value, String> {
        if let Some(reason) = self.auto_index_rejection_reason(signal.clone()).await? {
            return Ok(auto_index_rejection_error(&reason));
        }
        let project = self.project(signal.clone()).await?;
        let data = self
            .call(
                "search_graph",
                read_arguments(&project, params),
                signal.clone(),
            )
            .await?;
        let candidates = readable_candidates(data);
        let matches = candidates
            .iter()
            .filter(|candidate| matches_symbol(candidate, params))
            .collect::<Vec<_>>();
        if matches.len() > 1 {
            return Ok(
                json!({"project": project, "candidates": matches, "error": "Symbol lookup is ambiguous; retry with qualified_name or file_path."}),
            );
        }
        let Some((selected, qualified_name)) = matches.first().and_then(|candidate| {
            candidate["qualified_name"]
                .as_str()
                .map(|name| (candidate, name))
        }) else {
            return Ok(
                json!({"project": project, "candidates": candidates, "error": "No matching symbol found"}),
            );
        };
        let snippet = self.snippet(&project, qualified_name, signal).await?;
        Ok(
            json!({"project": project, "symbol": selected, "snippet": bound_snippet(snippet, &params["max_symbol_lines"], 220)}),
        )
    }

    pub(crate) async fn search_and_read_symbols(
        &self,
        params: &Value,
        signal: CancellationToken,
    ) -> Result<Value, String> {
        if let Some(reason) = self.auto_index_rejection_reason(signal.clone()).await? {
            return Ok(auto_index_rejection_error(&reason));
        }
        let project = self.project(signal.clone()).await?;
        let data = self
            .call(
                "search_graph",
                search_arguments(&project, params),
                signal.clone(),
            )
            .await?;
        let candidates = readable_candidates(data);
        let total_candidates = candidates.len();
        let selected = total_candidates.min(clamp_int(&params["read_limit"], 1, 12, 6));
        let lines = &params["max_symbol_lines"];
        let reads = candidates[..selected]
            .iter()
            .filter_map(|candidate| candidate["qualified_name"].as_str())
            .map(|name| {
                let project = project.as_str();
                let signal = signal.clone();
                async move {
                    let data = self.snippet(project, name, signal).await?;
                    Ok::<_, String>(json!({"snippet": bound_snippet(data, lines, 120)}))
                }
            });
        let symbols = try_join_all(reads).await?;
        Ok(json!({
            "project": project,
            "total_candidates": total_candidates,
            "read_candidates": symbols.len(),
            "omitted_candidates": total_candidates - selected,
            "symbols": symbols,
        }))
    }

    async fn snippet(
        &self,
        project: &str,
        qualified_name: &str,
        signal: CancellationToken,
    ) -> Result<Value, String> {
        self.call(
            "get_code_snippet",
            json!({
                "project": project,
                "qualified_name": qualified_name,
                "source_mode": "full",
                "max_lines": 220,
                "format": "json",
            }),
            signal,
        )
        .await
    }
}

pub(crate) fn auto_index_rejection_error(reason: &str) -> Value {
    json!({"error": format!("This folder is not auto-indexed due to: {reason}. Index it only after explicit user approval/request.")})
}

fn array<'a>(value: &'a Value, key: &str) -> &'a [Value] {
    value[key].as_array().map_or(&[], Vec::as_slice)
}

fn read_arguments(project: &str, params: &Value) -> Value {
    let mut args = Map::new();
    args.insert("project".into(), json!(project));
    if let Some(name) = params.get("qualified_name") {
        args.insert("qn_pattern".into(), name.clone());
    } else if let Some(name) = params.get("name") {
        args.insert("query".into(), name.clone());
    }
    args.insert("format".into(), json!("json"));
    args.insert("limit".into(), json!(10));
    Value::Object(args)
}

fn search_arguments(project: &str, params: &Value) -> Value {
    let mut args = Map::new();
    args.insert("project".into(), json!(project));
    for key in ["query", "file_pattern"] {
        if let Some(value) = params.get(key) {
            args.insert(key.into(), value.clone());
        }
    }
    args.insert(
        "limit".into(),
        params
            .get("limit")
            .filter(|value| !value.is_null())
            .cloned()
            .unwrap_or_else(|| json!(20)),
    );
    args.insert("format".into(), json!("json"));
    Value::Object(args)
}

fn readable_candidates(mut data: Value) -> Vec<Value> {
    let mut candidates = match data.get_mut("results").map(Value::take) {
        Some(Value::Array(results)) if !results.is_empty() => results,
        _ => compact_candidates(&data),
    };
    candidates.retain(|candidate| {
        !matches!(
            candidate["label"].as_str(),
            Some("File" | "Folder" | "Module")
        )
    });
    candidates
}

fn compact_candidates(data: &Value) -> Vec<Value> {
    let Some(cols) = data["cols"].as_array() else {
        return Vec::new();
    };
    let cols = cols.iter().filter_map(Value::as_str).collect::<Vec<_>>();
    if let Some(groups) = data["groups"].as_array() {
        let cols = cols.as_slice();
        return groups
            .iter()
            .flat_map(|group| {
                let file = group.get("file");
                let prefix = js_string(group.get("qn_prefix"));
                array(group, "rows")
                    .iter()
                    .filter_map(Value::as_array)
                    .map(move |row| {
                        let mut candidate = from_row(cols, row, false);
                        let name = js_string(candidate.get("name"));
                        if let Some(file) = file {
                            candidate.insert("file".into(), file.clone());
                        } else {
                            candidate.shift_remove("file");
                        }
                        candidate
                            .insert("qualified_name".into(), json!(format!("{prefix}.{name}")));
                        Value::Object(candidate)
                    })
            })
            .collect();
    }
    array(data, "rows")
        .iter()
        .filter_map(Value::as_array)
        .map(|row| Value::Object(from_row(&cols, row, true)))
        .collect()
}

fn from_row(cols: &[&str], row: &[Value], flat: bool) -> Map<String, Value> {
    let mut map = Map::new();
    let mut undefined = Vec::new();
    for (index, &col) in cols.iter().enumerate() {
        let key = if flat && col == "qn" {
            "qualified_name"
        } else {
            col
        };
        if let Some(value) = row.get(index) {
            map.insert(key.into(), value.clone());
        } else {
            map.insert(key.into(), Value::Null);
            undefined.push(key);
        }
    }
    for key in undefined {
        map.shift_remove(key);
    }
    map
}

fn matches_symbol(candidate: &Value, params: &Value) -> bool {
    let qualified = candidate["qualified_name"].as_str().unwrap_or_default();
    let name_matches = params["name"]
        .as_str()
        .filter(|name| !name.is_empty())
        .is_none_or(|name| {
            candidate["name"].as_str() == Some(name) || qualified.rsplit('.').next() == Some(name)
        });
    name_matches
        && (!truthy(&params["qualified_name"])
            || params["qualified_name"].as_str() == Some(qualified))
        && (!truthy(&params["file_path"]) || {
            let path = candidate
                .get("file")
                .filter(|value| !value.is_null())
                .or_else(|| candidate.get("file_path").filter(|value| !value.is_null()));
            path.map(|path| js_string(Some(path)))
                .unwrap_or_default()
                .contains(&js_string(params.get("file_path")))
        })
}

fn truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(value) => *value,
        Value::Number(number) => number.as_f64() != Some(0.0),
        Value::String(value) => !value.is_empty(),
        _ => true,
    }
}

fn js_string(value: Option<&Value>) -> String {
    match value {
        None => "undefined".into(),
        Some(Value::String(value)) => value.clone(),
        Some(Value::Object(_)) => "[object Object]".into(),
        Some(Value::Array(items)) => items
            .iter()
            .map(|item| {
                if item.is_null() {
                    String::new()
                } else {
                    js_string(Some(item))
                }
            })
            .collect::<Vec<_>>()
            .join(","),
        Some(value) => felan_json::to_string(value),
    }
}

fn project_name(path: &str) -> String {
    path.rsplit(['/', '\\'])
        .find(|part| !part.is_empty())
        .map_or_else(
            || "project".into(),
            |part| {
                part.chars()
                    .map(|ch| {
                        if ch.is_ascii_alphanumeric() || matches!(ch, '.' | '_' | '-') {
                            ch
                        } else {
                            '-'
                        }
                    })
                    .collect()
            },
        )
}

fn safe_integer(value: &Value) -> Option<f64> {
    value
        .as_f64()
        .filter(|value| value.abs() <= 9_007_199_254_740_991.0 && value.fract() == 0.0)
}

fn clamp_int(value: &Value, min: usize, max: usize, default: usize) -> usize {
    safe_integer(value).map_or(default, |value| {
        value.clamp(min as f64, max as f64) as usize
    })
}

fn bound_text(value: &str, limit: usize) -> Option<(String, usize)> {
    let original_lines = value.bytes().filter(|byte| *byte == b'\n').count() + 1;
    (original_lines > limit).then(|| {
        let text = value
            .split('\n')
            .take(limit)
            .map(|line| line.strip_suffix('\r').unwrap_or(line))
            .collect::<Vec<_>>()
            .join("\n");
        (text, original_lines)
    })
}

fn bound_snippet(mut value: Value, requested_lines: &Value, default_lines: usize) -> Value {
    let limit = clamp_int(requested_lines, 1, 220, default_lines);
    if let Value::String(text) = &value {
        return bound_text(text, limit).map_or(
            value,
            |(text, original_lines)| json!({"text": text, "originalLines": original_lines}),
        );
    }
    if let Value::Object(record) = &mut value {
        for field in ["code", "source", "snippet"] {
            let Some(text) = record.get(field).and_then(Value::as_str) else {
                continue;
            };
            if let Some((text, original_lines)) = bound_text(text, limit) {
                record.insert(field.into(), json!(text));
                record.insert("truncated".into(), Value::Bool(true));
                record.insert("original_lines".into(), json!(original_lines));
            }
            break;
        }
    }
    value
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn deduplicates_only_the_same_frontend_and_root() -> Result<(), String> {
        let key = IndexKey {
            frontend: 1,
            root: "/work/fixture".into(),
        };
        let (release, wait) = tokio::sync::oneshot::channel();
        let first = start_index(key.clone(), async move {
            wait.await.map_err(|error| error.to_string())
        });
        let shared = start_index(key.clone(), async { Err("duplicate request".into()) });
        let other_frontend = start_index(
            IndexKey {
                frontend: 2,
                ..key.clone()
            },
            async { Ok(json!("other frontend")) },
        );
        let other_root = start_index(
            IndexKey {
                root: "/work/other".into(),
                ..key.clone()
            },
            async { Ok(json!("other root")) },
        );
        assert_eq!(other_frontend.await?, json!("other frontend"));
        assert_eq!(other_root.await?, json!("other root"));
        assert_eq!(
            release.send(json!({"status":"indexed","project":"fixture"})),
            Ok(())
        );
        let (first, shared) = tokio::try_join!(first, shared)?;
        assert_eq!(first, json!({"status":"indexed","project":"fixture"}));
        assert_eq!(first, shared);
        assert_eq!(
            start_index(key, async { Ok(json!("refreshed")) }).await?,
            json!("refreshed")
        );
        Ok(())
    }

    #[test]
    fn decodes_compact_and_grouped_candidates_and_filters_non_symbols() {
        let compact = readable_candidates(json!({
            "cols": ["name", "qn", "label", "file"],
            "rows": [
                ["needle", "p.a.needle", "Function", "src/a.rs"],
                ["needle", "p.b.needle", "Function", "src/b.rs"],
            ],
        }));
        assert_eq!(
            compact,
            [
                json!({"name":"needle", "qualified_name":"p.a.needle", "label":"Function", "file":"src/a.rs"}),
                json!({"name":"needle", "qualified_name":"p.b.needle", "label":"Function", "file":"src/b.rs"}),
            ]
        );
        let grouped = readable_candidates(json!({
            "cols": ["name", "label"],
            "groups": [
                {"qn_prefix": "p.a", "file": "src/a.rs", "rows": [["needle", "Function"], ["placeholder", "Module"]]},
                {"qn_prefix": "p.b", "file": "src/b.rs", "rows": [["needle", "Function"]]},
            ],
        }));
        assert_eq!(
            grouped,
            [
                json!({"name":"needle", "label":"Function", "file":"src/a.rs", "qualified_name":"p.a.needle"}),
                json!({"name":"needle", "label":"Function", "file":"src/b.rs", "qualified_name":"p.b.needle"}),
            ]
        );
        assert_eq!(
            grouped
                .iter()
                .filter(|candidate| matches_symbol(candidate, &json!({"name": "needle"})))
                .count(),
            2
        );
        assert_eq!(
            grouped
                .iter()
                .filter(|candidate| matches_symbol(
                    candidate,
                    &json!({"qualified_name": "p.a.needle", "file_path": "a.rs"})
                ))
                .collect::<Vec<_>>(),
            [&grouped[0]]
        );
        assert!(readable_candidates(json!("non-JSON upstream text")).is_empty());
    }

    #[test]
    fn omits_undefined_query_fields_and_keeps_reference_defaults() {
        assert_eq!(
            felan_json::to_string(&read_arguments("fixture", &json!({"name":"needle"}))),
            r#"{"project":"fixture","query":"needle","format":"json","limit":10}"#
        );
        assert_eq!(
            felan_json::to_string(&read_arguments(
                "fixture",
                &json!({"qualified_name":"p.a.needle","file_path":"a.rs"})
            )),
            r#"{"project":"fixture","qn_pattern":"p.a.needle","format":"json","limit":10}"#
        );
        assert_eq!(
            felan_json::to_string(&search_arguments("fixture", &json!({"query":"needle"}))),
            r#"{"project":"fixture","query":"needle","limit":20,"format":"json"}"#
        );
    }

    #[test]
    fn bounds_symbol_snippets_and_preserves_untruncated_text() {
        assert_eq!(
            bound_snippet(json!("first\r\nsecond\r\n"), &json!(1), 220),
            json!({"text":"first","originalLines":3})
        );
        let original = json!({"source":"first\r\nsecond\r\n", "lang":"rs"});
        assert_eq!(
            bound_snippet(original.clone(), &json!(2), 120),
            json!({"source":"first\nsecond", "lang":"rs", "truncated":true, "original_lines":3})
        );
        assert_eq!(bound_snippet(original.clone(), &Value::Null, 120), original);
        assert_eq!(clamp_int(&json!(1.5), 1, 220, 120), 120);
        assert_eq!(clamp_int(&json!(1000), 1, 220, 120), 220);
    }
}
