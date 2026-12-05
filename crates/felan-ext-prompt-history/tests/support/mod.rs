use async_trait::async_trait;
use felan_extension::services::*;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{fmt::Write, sync::OnceLock};

mod portable;

pub fn oracle() -> &'static Value {
    static ORACLE: OnceLock<Value> = OnceLock::new();
    ORACLE.get_or_init(|| felan_json::parse(include_str!("../oracle.json")).unwrap())
}

pub fn same(actual: &Value, expected: &Value) {
    let actual = felan_json::to_string(actual);
    let expected = felan_json::to_string(expected);
    if actual != expected {
        let at = actual
            .bytes()
            .zip(expected.bytes())
            .position(|(a, b)| a != b)
            .unwrap_or(actual.len().min(expected.len()));
        let near = |s: &str| {
            s[s.floor_char_boundary(at.saturating_sub(40))
                ..s.ceil_char_boundary((at + 120).min(s.len()))]
                .to_owned()
        };
        panic!(
            "wire mismatch at byte {at}\nactual:   {:?}\nexpected: {:?}",
            near(&actual),
            near(&expected)
        );
    }
}

pub fn s(value: &Value) -> &str {
    value.as_str().unwrap()
}
pub fn rows(value: &Value) -> &[Value] {
    value.as_array().unwrap()
}
pub fn n(value: &Value) -> usize {
    value.as_u64().unwrap() as usize
}

pub fn materialize(input: &Value) -> String {
    input["value"]
        .as_str()
        .map(str::to_owned)
        .unwrap_or_else(|| {
            format!(
                "{}{}{}",
                input["prefix"].as_str().unwrap_or(""),
                s(&input["unit"]).repeat(n(&input["count"])),
                input["suffix"].as_str().unwrap_or(""),
            )
        })
}
pub fn digest(value: &str) -> String {
    let mut hex = String::with_capacity(64);
    for byte in Sha256::digest(value.as_bytes()) {
        write!(&mut hex, "{byte:02x}").unwrap();
    }
    hex
}

pub fn entry(id: &str, content: &str) -> Value {
    json!({"type":"message","id":id,"parentId":null,"timestamp":"2026-01-01T00:00:01Z","message":{"role":"user","content":content}})
}

pub fn session_ref(id: &str) -> SessionRef {
    SessionRef {
        id: id.into(),
        root: id.into(),
        parent: None,
    }
}

pub fn info(value: &Value) -> HistoryInfo {
    HistoryInfo {
        session: session_ref(s(&value["id"])),
        title: s(&value["title"]).into(),
        cwd: s(&value["cwd"]).into(),
        updated_at: value["updatedAt"].as_i64().unwrap(),
        state: HistoryState::Open,
        diagnostic: value
            .get("diagnostic")
            .map(|_| HistoryDiagnostic::Inaccessible),
    }
}

pub fn revision(value: &Value) -> Revision {
    Revision {
        session_id: s(&value["sessionId"]).into(),
        revision: s(&value["revision"]).into(),
        branch: value["branch"].as_str().map(str::to_owned),
    }
}

pub fn checkpoint_fixture(value: &Value) -> Checkpoint {
    Checkpoint {
        at: revision(value),
        byte_length: n(&value["byteLength"]) as u64,
        transcript_digest: s(&value["transcriptDigest"]).into(),
    }
}

pub fn wire_revision(at: &Revision) -> Value {
    json!({"sessionId": at.session_id,"revision": at.revision,"branch": at.branch})
}

pub struct EmptyHistory;
#[async_trait]
impl SessionsHistory for EmptyHistory {
    fn current(&self) -> SessionRef {
        session_ref("current")
    }
    async fn list(&self, _: HistoryScope, _: PageOptions) -> SessionResult<Page<HistoryInfo>> {
        Ok(Page {
            items: Vec::new(),
            next_cursor: None,
        })
    }
    async fn checkpoint(
        &self,
        _: &str,
        _: Option<&tokio_util::sync::CancellationToken>,
    ) -> SessionResult<Checkpoint> {
        panic!("empty catalogue has no sessions")
    }
    async fn history(
        &self,
        _: &str,
        _: Option<&Revision>,
        _: PageOptions,
    ) -> SessionResult<HistoryPage> {
        panic!("empty catalogue has no sessions")
    }
}
