use async_trait::async_trait;
use felan_daemon::session_history::{HistoryReader, SessionHistoryBackend};
use felan_extension::services::*;
use felan_models::CancellationToken;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, VecDeque},
    fs,
    path::{Path, PathBuf},
    process::Command,
    sync::{Arc, Mutex},
};
fn s(v: &Value) -> &str {
    v.as_str().unwrap_or_default()
}
struct Reader {
    calls: Mutex<VecDeque<Value>>,
    dir: PathBuf,
}
impl Reader {
    fn step(
        &self,
        op: &str,
        src: Option<&Value>,
        sig: Option<&CancellationToken>,
    ) -> SessionResult<Value> {
        let mut calls = self.calls.lock().unwrap();
        let next = calls
            .pop_front()
            .unwrap_or_else(|| panic!("unexpected history I/O {op}"));
        assert_eq!(next["op"], op);
        if let Some(src) = src {
            assert_eq!(next["source"], *src)
        }
        if next["abort"] == true {
            sig.unwrap().cancel()
        }
        if next["error"].is_string() {
            return Err(SessionError::new(
                SessionErrorCode::Inaccessible,
                Some("private fixture error".into()),
            ));
        }
        Ok(next)
    }
}
#[async_trait]
impl HistoryReader for Reader {
    fn generation(&self) -> String {
        s(&self.step("generation", None, None).unwrap()["value"]).into()
    }
    async fn inventory(&self, sig: Option<&CancellationToken>) -> SessionResult<Vec<Value>> {
        Ok(self.step("inventory", None, sig)?["value"]
            .as_array()
            .unwrap()
            .clone())
    }
    async fn refresh(
        &self,
        src: &Value,
        sig: Option<&CancellationToken>,
    ) -> SessionResult<Option<Value>> {
        Ok(self.step("refresh", Some(src), sig)?.get("value").cloned())
    }
    async fn read(
        &self,
        src: &Value,
        max: usize,
        sig: Option<&CancellationToken>,
    ) -> SessionResult<Vec<u8>> {
        let step = self.step("read", Some(src), sig)?;
        assert_eq!(step["maxBytes"], max);
        let h = s(&step["value"]);
        assert!(h.len() == 64 && h.bytes().all(|c| c.is_ascii_hexdigit()));
        Ok(fs::read(self.dir.join(h)).unwrap())
    }
}
fn info(row: HistoryInfo) -> Value {
    let mut v = json!({"id":row.session.id,"root":row.session.root});
    if let Some(p) = row.session.parent {
        v["parent"] = json!(p)
    }
    v["cwd"] = json!(row.cwd);
    v["title"] = json!(row.title);
    v["updatedAt"] = json!(row.updated_at);
    v["state"] = json!(match row.state {
        HistoryState::Open => "open",
        HistoryState::Closed => "closed",
    });
    if let Some(d) = row.diagnostic {
        v["diagnostic"] = json!(match d {
            HistoryDiagnostic::Oversize => "oversize",
            HistoryDiagnostic::Inaccessible => "inaccessible",
            HistoryDiagnostic::Unsupported => "unsupported",
        })
    }
    v
}
async fn replay(
    b: &SessionHistoryBackend,
    c: &Value,
    known: &HashMap<String, String>,
) -> SessionResult<(Value, Option<String>)> {
    let opts = &c["options"];
    let cursor = opts["cursor"]
        .as_str()
        .map(|t| known.get(t).cloned().unwrap_or_else(|| t.into()));
    let token = CancellationToken::new();
    if c["aborted"] == true {
        token.cancel()
    }
    let limit = opts
        .get("limit")
        .map(|v| v.as_u64().and_then(|n| u32::try_from(n).ok()).unwrap_or(0));
    let o = PageOptions {
        limit,
        cursor,
        signal: Some(token.clone()),
    };
    let id = s(&c["target"]);
    let at = opts.get("at").map(|v| Revision {
        session_id: s(&v["sessionId"]).into(),
        revision: s(&v["revision"]).into(),
        branch: v["branch"].as_str().map(str::to_owned),
    });
    match s(&c["op"]) {
        "checkpoint" => {
            let cp = b.checkpoint(id, Some(&token)).await?;
            Ok((
                json!({"sessionId":cp.at.session_id,"revision":cp.at.revision,"branch":cp.at.branch,"byteLength":cp.byte_length,"transcriptDigest":cp.transcript_digest}),
                None,
            ))
        }
        "list" => {
            let scope = match s(&c["target"]["scope"]) {
                "root" => HistoryScope::Root,
                "project" => HistoryScope::Project,
                "visible" => HistoryScope::Visible,
                s => panic!("{s}"),
            };
            let page = b.list(scope, o).await?;
            Ok((
                json!({"items":page.items.into_iter().map(info).collect::<Vec<_>>()}),
                page.next_cursor,
            ))
        }
        "history" => {
            let p = b.history(id, at.as_ref(), o).await?;
            let mut v =
                json!({"sessionId":p.at.session_id,"revision":p.at.revision,"branch":p.at.branch});
            if let Some(t) = p.started_at {
                v["startedAt"] = json!(t)
            }
            v["entries"] = json!(p.entries);
            Ok((v, p.next_cursor))
        }
        op => panic!("unknown {op}"),
    }
}
#[tokio::test]
#[cfg_attr(not(feature = "migration"), ignore = "needs the TypeScript original")]
async fn typescript_history_cases() {
    let tmp = tempfile::Builder::new()
        .prefix("c4a-history-")
        .tempdir_in("/tmp")
        .unwrap();
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/session_history/record.mjs");
    let run = Command::new("node")
        .arg(script)
        .arg(tmp.path())
        .env("HOME", tmp.path())
        .env("FELAN_AGENT_DIR", tmp.path().join("agent"))
        .env("TMPDIR", tmp.path())
        .output();
    if run
        .as_ref()
        .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
    {
        eprintln!("Skipping history comparison: node is missing.");
        return;
    }
    let r = run.unwrap();
    if r.status.code() == Some(77) {
        eprint!("{}", String::from_utf8_lossy(&r.stderr));
        return;
    }
    assert!(
        r.status.success(),
        "{}",
        String::from_utf8_lossy(&r.stderr)
            .lines()
            .map(|s| &s[..s.floor_char_boundary(s.len().min(500))])
            .collect::<Vec<_>>()
            .join("\n")
    );
    let cases =
        felan_json::parse(&fs::read_to_string(tmp.path().join("history.json")).unwrap()).unwrap();
    for case in cases.as_array().unwrap() {
        let reader = Arc::new(Reader {
            calls: Default::default(),
            dir: tmp.path().into(),
        });
        let backends = case["backends"]
            .as_array()
            .unwrap()
            .iter()
            .map(|b| {
                SessionHistoryBackend::new(
                    SessionRef {
                        id: s(&b["current"]["id"]).into(),
                        root: s(&b["current"]["root"]).into(),
                        parent: None,
                    },
                    s(&b["project"]).into(),
                    reader.clone(),
                )
                .unwrap()
            })
            .collect::<Vec<_>>();
        let mut known = HashMap::new();
        for c in case["calls"].as_array().unwrap() {
            *reader.calls.lock().unwrap() = c["io"].as_array().unwrap().clone().into();
            let result = replay(&backends[c["id"].as_u64().unwrap() as usize], c, &known).await;
            let label = format!("{} {}", case["name"], c["op"]);
            match result {
                Err(e) => {
                    let code = if e.message == "Session history request aborted." {
                        "abort".into()
                    } else {
                        format!("{:?}", e.code).to_lowercase()
                    };
                    assert_eq!(code, s(&c["error"]), "{label}")
                }
                Ok((v, cursor)) => {
                    assert_eq!(
                        hex::encode(Sha256::digest(felan_json::to_string(&v))),
                        s(&c["digest"]),
                        "{label}"
                    );
                    assert_eq!(cursor.is_some(), c["cursor"].is_string(), "{label}");
                    if let Some(t) = cursor {
                        known.insert(s(&c["cursor"]).into(), t);
                    }
                }
            }
            if !s(&case["name"]).contains("concurrent loads") {
                assert!(reader.calls.lock().unwrap().is_empty(), "{label}");
            }
        }
    }
}
