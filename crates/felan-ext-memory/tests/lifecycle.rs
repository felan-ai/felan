use std::sync::Mutex;

use async_trait::async_trait;
use felan_agent::CancellationToken;
use felan_ext_memory::{
    checkpoint::{
        ActiveBranchDigester, create_session_checkpoint, is_memory_context_entry,
        remove_memory_context_entries, visible_memory_context_leaf_id,
    },
    contracts::SessionCheckpoint,
    session_history::{
        MaterializeMemorySessionCheckpointOptions, materialize_memory_session_checkpoint,
        read_memory_session_checkpoint,
    },
};
use felan_extension::services::{
    Checkpoint, HistoryInfo, HistoryPage, HistoryScope, Page, PageOptions, Revision, SessionError,
    SessionErrorCode, SessionRef, SessionResult, SessionsHistory,
};
use serde_json::{Value, json};

fn fixture() -> Value {
    felan_json::parse(include_str!("lifecycle.json")).unwrap()
}

#[test]
#[cfg_attr(not(feature = "migration"), ignore = "needs the TypeScript original")]
fn typescript_lifecycle_oracle_is_current() {
    match std::process::Command::new("node")
        .arg(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/lifecycle-oracle.mjs"
        ))
        .status()
    {
        Ok(status) => assert!(status.success()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            eprintln!("SKIP: node missing")
        }
        Err(error) => panic!("node: {error}"),
    }
}

#[test]
fn checkpoints_match_typescript() {
    for test in fixture()["checkpoint"].as_array().unwrap() {
        let branch = test["branch"].as_array().unwrap();
        let leaf = test["leafId"].as_str();
        let actual = create_session_checkpoint("session-1", test["file"].as_str(), leaf, branch);
        assert_eq!(
            felan_json::serialize(&actual).unwrap(),
            felan_json::to_string(&test["record"]),
            "{}",
            test["name"]
        );
        assert_eq!(
            felan_json::to_string(&json!(remove_memory_context_entries(branch))),
            felan_json::to_string(&test["entries"])
        );
        assert_eq!(
            json!(visible_memory_context_leaf_id(branch, leaf)),
            test["visibleLeaf"]
        );
        assert_eq!(
            json!(
                branch
                    .iter()
                    .map(is_memory_context_entry)
                    .collect::<Vec<_>>()
            ),
            test["flags"]
        );
        let mut digester = ActiveBranchDigester::new();
        for entry in branch {
            digester.update(entry).unwrap();
        }
        assert_eq!(digester.digest().unwrap(), test["digest"]);
        assert_eq!(
            digester.update(&json!("after")).unwrap_err(),
            test["updateError"]
        );
        assert_eq!(digester.digest().unwrap_err(), test["finishError"]);
    }
}

#[tokio::test]
async fn paginated_history_matches_typescript() {
    for test in fixture()["history"].as_array().unwrap() {
        let service = History {
            test,
            requests: Mutex::new(Vec::new()),
            pages: Mutex::new(0),
        };
        let checkpoint: SessionCheckpoint =
            serde_json::from_value(test["checkpoint"].clone()).unwrap();
        let previous: Option<SessionCheckpoint> =
            serde_json::from_value(test["previous"].clone()).unwrap();
        let token = CancellationToken::new();
        let signal = (test["cancelled"] == true).then_some(&token);
        if signal.is_some() {
            token.cancel();
        }
        let replay =
            materialize_memory_session_checkpoint(MaterializeMemorySessionCheckpointOptions {
                sessions: &service,
                checkpoint: &checkpoint,
                previous_checkpoint: previous.as_ref(),
                max_output_bytes: test["maxOutputBytes"].as_u64().map(|n| n as usize),
                signal,
            })
            .await;
        assert_eq!(
            felan_json::serialize(&replay).unwrap(),
            felan_json::to_string(&test["result"]),
            "{}",
            test["name"]
        );
        assert_eq!(
            json!(*service.requests.lock().unwrap()),
            test["replayCalls"],
            "{}",
            test["name"]
        );
        service.requests.lock().unwrap().clear();
        *service.pages.lock().unwrap() = 0;
        if test["skipRead"] != true {
            let startup = match read_memory_session_checkpoint(&service, "session-1", None).await {
                Ok(value) => json!({"value":value}),
                Err(error) => json!({"error":error}),
            };
            assert_eq!(
                felan_json::to_string(&startup),
                felan_json::to_string(&test["startup"]),
                "{}",
                test["name"]
            );
        }
        assert_eq!(
            json!(*service.requests.lock().unwrap()),
            test["startupCalls"],
            "{}",
            test["name"]
        );
    }
}

struct History<'a> {
    test: &'a Value,
    requests: Mutex<Vec<Value>>,
    pages: Mutex<usize>,
}
impl History<'_> {
    fn revision(&self) -> Revision {
        Revision {
            session_id: "session-1".into(),
            revision: "revision-7".into(),
            branch: self.test["branch"].as_str().map(str::to_owned),
        }
    }
    fn mode(&self, mode: &str) -> bool {
        self.test["mode"] == mode
    }
}
#[async_trait]
impl SessionsHistory for History<'_> {
    fn current(&self) -> SessionRef {
        SessionRef {
            id: "session-1".into(),
            root: "session-1".into(),
            parent: None,
        }
    }
    async fn list(&self, _: HistoryScope, _: PageOptions) -> SessionResult<Page<HistoryInfo>> {
        panic!("unexpected list")
    }
    async fn history(
        &self,
        id: &str,
        at: Option<&Revision>,
        options: PageOptions,
    ) -> SessionResult<HistoryPage> {
        let mut call = json!({"kind":"history","id":id});
        if let Some(at) = at {
            call["at"] =
                json!({"sessionId":at.session_id,"revision":at.revision,"branch":at.branch});
        }
        if let Some(cursor) = &options.cursor {
            call["cursor"] = cursor.clone().into();
        }
        call["limit"] = json!(options.limit);
        self.requests.lock().unwrap().push(call);
        if self.mode("error") {
            return Err(SessionError::new(
                SessionErrorCode::Unavailable,
                Some("private backend diagnostic".into()),
            ));
        }
        let mut at = self.revision();
        if self.mode("revision") && options.cursor.is_some() {
            at.revision = "revision-8".into();
        }
        if self.mode("foreign")
            && self
                .requests
                .lock()
                .unwrap()
                .last()
                .unwrap()
                .get("at")
                .is_some()
        {
            at.session_id = "foreign".into();
        }
        let mut pages = self.pages.lock().unwrap();
        *pages += 1;
        let data = self.test[if *pages > 2 && self.mode("change") {
            "replay"
        } else {
            "entries"
        }]
        .as_array()
        .unwrap();
        let (entries, next_cursor) = if self.mode("repeat") {
            (Vec::new(), Some("repeat".into()))
        } else if options.cursor.is_none() {
            (
                data[..3.min(data.len())].to_vec(),
                (data.len() > 3).then(|| "next".into()),
            )
        } else {
            (data[3..].to_vec(), None)
        };
        Ok(HistoryPage {
            at,
            entries,
            started_at: None,
            next_cursor,
        })
    }
    async fn checkpoint(
        &self,
        id: &str,
        _: Option<&CancellationToken>,
    ) -> SessionResult<Checkpoint> {
        self.requests
            .lock()
            .unwrap()
            .push(json!({"kind":"checkpoint","id":id}));
        let mut at = self.revision();
        if self.mode("pin") {
            at.session_id = "foreign".into();
        }
        Ok(Checkpoint {
            at,
            transcript_digest: String::new(),
            byte_length: 0,
        })
    }
}
