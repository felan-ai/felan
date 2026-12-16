#![cfg(unix)]

mod support;

use async_trait::async_trait;
use felan_ext_prompt_history::{
    history::*, sessions::SessionsPromptHistory, text::split_prompt_history_text,
};
use felan_extension::{Result, services::*};
use serde_json::{Value, json};
use std::{
    cell::RefCell,
    io,
    path::Path,
    process::Command,
    sync::{Arc, Mutex},
};
use support::*;
use tokio_util::sync::CancellationToken;

fn repository_text(path: &str) -> &'static str {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join(path);
    Box::leak(std::fs::read_to_string(path).unwrap().into_boxed_str())
}
#[test]
#[cfg_attr(not(feature = "migration"), ignore = "needs the TypeScript original")]
fn package_metadata_and_attribution() {
    assert_eq!(env!("CARGO_PKG_LICENSE"), "MIT");
    assert_eq!(
        env!("CARGO_PKG_REPOSITORY"),
        "https://github.com/felan-ai/felan"
    );
    assert_eq!(
        include_str!("../LICENSE"),
        repository_text("original/packages/ext-prompt-history/LICENSE")
    );
    assert_eq!(
        include_str!("../NOTICE"),
        repository_text("original/packages/ext-prompt-history/NOTICE")
    );
}

#[test]
#[cfg_attr(not(feature = "migration"), ignore = "needs the TypeScript original")]
fn live_original_recording() {
    let run = Command::new("node")
        .arg(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/generate.mjs"))
        .output();
    let output = match run {
        Err(err) if err.kind() == io::ErrorKind::NotFound => {
            eprintln!("Skipping live prompt-history oracle: Node is not installed.");
            return;
        }
        other => other.unwrap(),
    };
    if !output.stderr.is_empty() {
        eprint!("{}", String::from_utf8_lossy(&output.stderr));
    }
    assert!(
        output.status.success(),
        "live prompt-history oracle failed: {}",
        String::from_utf8_lossy(&output.stdout)
    );
}

#[test]
fn extraction_and_metadata() {
    let case = &oracle()["collection"];
    let metadata = &case["metadata"];
    let collect = |entries: &[Value]| {
        collect_prompts(
            entries,
            Path::new("/tmp"),
            PromptMetadata {
                identity: s(&metadata["identity"]),
                cwd: s(&metadata["cwd"]),
                session_label: s(&metadata["sessionLabel"]),
                session_name: metadata["sessionName"].as_str(),
                timestamp_fallback: metadata["timestampFallback"].as_i64().unwrap(),
            },
        )
    };
    same(
        &json!(collect(rows(&case["entries"])).unwrap()),
        &case["result"],
    );
    for row in rows(&case["invalidEntries"]) {
        assert_eq!(
            collect(std::slice::from_ref(&row["input"])).unwrap_err(),
            s(&row["error"])
        );
    }
}

fn history_item(row: &Value) -> Arc<PromptHistoryItem> {
    Arc::new(PromptHistoryItem {
        id: s(&row["id"]).into(),
        text: s(&row["text"]).into(),
        cwd: s(&row["cwd"]).into(),
        session_label: s(&row["sessionLabel"]).into(),
        session_name: row["sessionName"].as_str().map(str::to_owned),
        timestamp: row["timestamp"].as_i64().unwrap(),
    })
}

#[test]
fn fuzzy_search_scores_and_deduplication() {
    let data = &oracle()["fuzzy"];
    let items = rows(&data["items"])
        .iter()
        .map(history_item)
        .collect::<Vec<_>>();
    for case in rows(&data["cases"]) {
        let ids: Vec<_> = limited_prompts(items.clone(), s(&case["query"]))
            .into_iter()
            .map(|item| json!(item.id))
            .collect();
        assert_eq!(json!(ids), case["ids"], "query {:?}", case["query"]);
    }
}

fn summary(state: &PromptHistorySearchState) -> Value {
    let ids: Vec<_> = state.items.iter().map(|item| &item.id).collect();
    let mut out = json!({"items":ids,"loading":state.loading,"scanned":state.scanned});
    if let Some(total) = state.total {
        out["total"] = json!(total);
    }
    out["complete"] = json!(state.complete);
    out
}

struct Scans {
    input: &'static Value,
    calls: Mutex<Vec<Value>>,
}
#[async_trait]
impl PromptHistoryHost for Scans {
    async fn list_sessions(&self, dir: &str) -> Result<Vec<PromptHistorySessionReference>> {
        self.calls.lock().unwrap().push(json!(["list", dir]));
        if self.input["listFailed"] == true {
            return Err("private list error".into());
        }
        Ok(rows(&self.input["saved"])
            .iter()
            .map(|row| {
                PromptHistorySessionReference::new(
                    s(&row["id"]).into(),
                    s(&row["title"]).into(),
                    row["updatedAt"].as_i64().unwrap(),
                )
            })
            .collect())
    }
    async fn read_session(
        &self,
        reference: &PromptHistorySessionReference,
    ) -> Result<Option<PromptHistorySession>> {
        let id = reference.id();
        self.calls.lock().unwrap().push(json!(["read", id]));
        let row = rows(&self.input["saved"])
            .iter()
            .find(|row| row["id"] == id)
            .unwrap();
        if row["failed"] == true {
            return Err("private read error".into());
        }
        if row["missing"] == true {
            return Ok(None);
        }
        Ok(Some(PromptHistorySession {
            cwd: s(&row["cwd"]).into(),
            name: Some(s(&row["title"]).into()),
            entries: self.input.get("count").map_or_else(
                || rows(&row["entries"]).to_vec(),
                |count| {
                    (0..n(count))
                        .map(|index| {
                            entry(&format!("{id}-{index}"), &format!("{id} prompt {index}"))
                        })
                        .collect()
                },
            ),
        }))
    }
}

#[tokio::test]
async fn project_and_global_scans() {
    for case in rows(&oracle()["scans"]) {
        let input = &case["input"];
        let host = Arc::new(Scans {
            input,
            calls: Mutex::default(),
        });
        let source = PromptHistorySource::new(
            "/project",
            "/ignored".into(),
            "/tmp".into(),
            host.clone(),
            || Ok(vec![]),
        );
        let scope = PROMPT_HISTORY_SCOPES
            .into_iter()
            .find(|scope| scope.as_str() == input["scope"])
            .unwrap();
        let progress = RefCell::new(Vec::new());
        let result = search_prompt_history(
            &source,
            scope,
            s(&input["query"]),
            |state| progress.borrow_mut().push(summary(&state)),
            || progress.borrow().len() < input.get("maxBatches").map_or(usize::MAX, n),
        )
        .await
        .unwrap();
        same(&summary(&result), &case["result"]);
        same(&json!(progress.into_inner()), &case["progress"]);
        same(&json!(*host.calls.lock().unwrap()), &case["calls"]);
    }
}

struct Backend {
    input: &'static Value,
    calls: Mutex<Vec<Value>>,
}
impl Backend {
    fn log(&self, call: Value) -> usize {
        let mut calls = self.calls.lock().unwrap();
        let count = calls.iter().filter(|row| row[0] == call[0]).count();
        calls.push(call);
        count
    }
}
fn options(value: PageOptions) -> Value {
    let mut wire = json!({});
    if let Some(cursor) = value.cursor {
        wire["cursor"] = if cursor.encode_utf16().count() > 128 {
            json!({"sha256":digest(&cursor)})
        } else {
            json!(cursor)
        };
    }
    wire["limit"] = json!(value.limit);
    wire["signal"] = json!(value.signal.is_some_and(|s| !s.is_cancelled()));
    wire
}
fn scripted(values: &Value, index: usize) -> Option<SessionResult<&Value>> {
    let values = values.as_array()?;
    let value = &values[index.min(values.len() - 1)];
    Some(match value["error"].as_str() {
        Some(error) => Err(SessionError::new(
            SessionErrorCode::Unavailable,
            Some(error.into()),
        )),
        None => Ok(value),
    })
}
#[async_trait]
impl SessionsHistory for Backend {
    fn current(&self) -> SessionRef {
        session_ref("current")
    }
    async fn list(
        &self,
        scope: HistoryScope,
        page: PageOptions,
    ) -> SessionResult<Page<HistoryInfo>> {
        assert!(matches!(scope, HistoryScope::Visible));
        let index = self.log(json!(["list", "visible", options(page)]));
        let fixture = &oracle()["service"]["info"];
        if let Some(result) = scripted(&self.input["list"], index) {
            let row = result?;
            return Ok(Page {
                items: rows(&row["items"]).iter().map(info).collect(),
                next_cursor: row["nextCursor"].as_str().map(str::to_owned),
            });
        }
        if self.input["largeCursor"].is_object() && index == 0 {
            return Ok(Page {
                items: vec![],
                next_cursor: Some(materialize(&self.input["largeCursor"])),
            });
        }
        let items = if self.input["oversizedList"] == true {
            (0..257)
                .map(|i| {
                    let mut row = info(fixture);
                    row.session.id = format!("page-{i}");
                    row
                })
                .collect()
        } else {
            vec![info(fixture)]
        };
        Ok(Page {
            items,
            next_cursor: None,
        })
    }
    async fn checkpoint(
        &self,
        id: &str,
        signal: Option<&CancellationToken>,
    ) -> SessionResult<Checkpoint> {
        self.log(json!([
            "checkpoint",
            id,
            signal.is_some_and(|s| !s.is_cancelled())
        ]));
        Ok(checkpoint_fixture(
            self.input
                .get("checkpoint")
                .unwrap_or(&oracle()["service"]["checkpoint"]),
        ))
    }
    async fn history(
        &self,
        id: &str,
        at: Option<&Revision>,
        page: PageOptions,
    ) -> SessionResult<HistoryPage> {
        let index = self.log(json!(["history", id, at.map(wire_revision), options(page)]));
        let service = &oracle()["service"];
        let row = if let Some(r) = scripted(&self.input["pages"], index) {
            r?
        } else if index == 0
            && self.input["oversizedJournal"] != true
            && self.input["oversizedPage"] != true
        {
            &service["page"]
        } else {
            &service["last"]
        };
        let entries = if self.input["oversizedJournal"] == true {
            vec![entry("large", &"Z".repeat(64 * 1024 * 1024))]
        } else if self.input["oversizedPage"] == true {
            (0..257)
                .map(|i| entry(&format!("page-{i}"), "prompt"))
                .collect()
        } else {
            rows(&row["entries"]).to_vec()
        };
        Ok(HistoryPage {
            at: revision(row),
            entries,
            started_at: None,
            next_cursor: row["nextCursor"].as_str().map(str::to_owned),
        })
    }
}

#[tokio::test]
async fn visible_references_checkpoints_and_paging() {
    for case in rows(&oracle()["sessions"]) {
        let input = &case["input"];
        let backend = Arc::new(Backend {
            input,
            calls: Mutex::default(),
        });
        let token = CancellationToken::new();
        let host = SessionsPromptHistory::new(backend.clone(), token.clone());
        let other = SessionsPromptHistory::new(backend.clone(), token.clone());
        let mut references = Vec::new();
        let mut outcomes = Vec::new();
        for step in rows(&input["steps"]).iter().map(s) {
            let result = if step == "list" {
                host.list_sessions("/ignored").await.map(|refs| {
                    references = refs;
                    json!(
                        references
                            .iter()
                            .map(
                                |r| json!({"id":r.id(),"label":r.label(),"timestamp":r.timestamp()})
                            )
                            .collect::<Vec<_>>()
                    )
                })
            } else {
                let reference = &references[0];
                let result = match step {
                    "forged" => {
                        host.read_session(&PromptHistorySessionReference::new(
                            reference.id().into(),
                            reference.label().into(),
                            reference.timestamp(),
                        ))
                        .await
                    }
                    "other-host" => other.read_session(reference).await,
                    "abort-read" => {
                        token.cancel();
                        host.read_session(reference).await
                    }
                    _ => host.read_session(reference).await,
                };
                result.map(|value| json!(value))
            };
            outcomes.push(match result {
                Ok(value) => json!({"value":value}),
                Err(error) => json!({"error":error,"name":if token.is_cancelled() {"AbortError"} else {"Error"}}),
            });
        }
        assert_eq!(json!(outcomes), case["outcomes"], "{}", input["id"]);
        same(&json!(*backend.calls.lock().unwrap()), &case["calls"]);
    }
}

#[test]
fn encoded_text_chunks_and_size_limit() {
    for case in rows(&oracle()["text"]) {
        let text = materialize(&case["input"]);
        match split_prompt_history_text(&text) {
            Ok(text_parts) => {
                assert_eq!(text_parts.bytes, n(&case["bytes"]));
                assert_eq!(text_parts.chunks.concat(), text);
                let chunks = text_parts
                    .chunks
                    .into_iter()
                    .map(|chunk| {
                        let bytes = felan_json::to_string(&json!(chunk)).len();
                        assert!(bytes <= 24 * 1024);
                        json!({"bytes":bytes,"sha256":digest(chunk)})
                    })
                    .collect::<Vec<_>>();
                same(&json!(chunks), &case["chunks"]);
            }
            Err(error) => assert_eq!(error, s(&case["error"])),
        }
    }
}
