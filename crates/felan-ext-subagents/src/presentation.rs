use felan_agent::AgentToolResult;
use felan_extension::services::{Execution, ExecutionState, SessionError, SessionErrorCode};
use serde_json::{Value, json};

pub(crate) fn state(s: &ExecutionState) -> &'static str {
    match s {
        ExecutionState::Queued => "queued",
        ExecutionState::Running => "running",
        ExecutionState::Completed => "completed",
        ExecutionState::Failed => "failed",
        ExecutionState::Cancelled => "cancelled",
    }
}
fn record(row: Execution, compact: bool) -> Value {
    let timeout = row
        .result
        .as_ref()
        .and_then(|r| r.error.as_deref())
        .is_some_and(|s| s.starts_with("timed_out:"));
    let mut v = json!({
        "agentId": row.id,
        "parentSessionId": row.parent.unwrap_or_default(),
        "rootSessionId": row.session.map(|s| s.root).unwrap_or_default(),
        "type": row.label.as_deref().unwrap_or("session"),
        "description": row.description.unwrap_or_default(),
        "status": if timeout { "timed_out" } else { state(&row.state) },
        "createdAt": row.created_at.unwrap_or_default(),
    });
    if let Some(t) = row.started_at.filter(|s| !s.is_empty()) {
        v["startedAt"] = t.into();
    }
    if let Some(t) = row.completed_at.filter(|s| !s.is_empty()) {
        v["completedAt"] = t.into();
    }
    if !compact && let Some(r) = row.result {
        v["result"] = r.text.into();
        if let Some(e) = r.error.filter(|s| !s.is_empty()) {
            v["error"] = e.into();
        }
    }
    v
}
fn render(v: &Value) -> String {
    let field = |k: &str| v[k].as_str().unwrap_or_default();
    let mut text = format!(
        "agent_id: {}\nstatus: {}\ntype: {}\ndescription: {}",
        field("agentId"),
        field("status"),
        field("type"),
        field("description")
    );
    if let Some(s) = v["result"].as_str() {
        text.push_str("\nresult:\n");
        text.push_str(s);
    }
    if let Some(s) = v["error"].as_str() {
        text.push_str("\nerror: ");
        text.push_str(s);
    }
    text
}
fn result(text: String, details: Value) -> AgentToolResult {
    [
        ("content".into(), json!([{"type":"text","text":text}])),
        ("details".into(), details),
    ]
    .into_iter()
    .collect()
}
pub(crate) fn error(code: &str, message: &str) -> AgentToolResult {
    result(
        format!("Subagent error: {code} — {message}"),
        json!({"error":{"code":code,"message":message}}),
    )
}
pub(crate) fn service_error(e: SessionError) -> AgentToolResult {
    error(
        match e.code {
            SessionErrorCode::Inaccessible => "not_child",
            SessionErrorCode::Stale => "not_steerable",
            SessionErrorCode::Unavailable => "parent_unavailable",
            _ => "invalid_request",
        },
        &e.message,
    )
}
pub(crate) fn single(r: Execution) -> AgentToolResult {
    let v = record(r, false);
    result(render(&v), v)
}
pub(crate) fn list(mut rows: Vec<Execution>, limit: usize) -> AgentToolResult {
    let priority = |r: &Execution| match r.state {
        ExecutionState::Running => 0,
        ExecutionState::Queued => 1,
        ExecutionState::Completed => 3,
        _ => 2,
    };
    let collator = icu_collator::Collator::try_new(Default::default(), Default::default())
        .expect("built-in ICU collation data");
    rows.sort_by(|a, b| {
        priority(a).cmp(&priority(b)).then_with(|| {
            collator.compare(
                a.created_at.as_deref().unwrap_or_default(),
                b.created_at.as_deref().unwrap_or_default(),
            )
        })
    });
    let records = rows
        .into_iter()
        .take(limit)
        .map(|r| record(r, true))
        .collect::<Vec<_>>();
    let text = if records.is_empty() {
        "No subagents.".into()
    } else {
        let mut items = records.iter().map(render).collect::<Vec<_>>();
        if items.len() >= limit {
            items.push(format!(
                "Showing at most {limit} subagents; use get_subagent_result for a specific child."
            ));
        }
        items.join("\n\n")
    };
    result(text, Value::Array(records))
}
