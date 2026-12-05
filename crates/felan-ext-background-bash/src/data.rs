pub use crate::view::split_process_log;
use crate::{
    output::clip,
    store::{copy, text},
};
use serde_json::{Value, json};
use std::collections::HashSet;
pub fn process_view_job(v: &Value) -> Value {
    let meta = &v["meta"];
    let status = &v["status"];
    let cmd = text(meta, "command");
    let command = clip(cmd, 512);
    let mut out = json!({"id":meta["id"],"command":command,"commandTruncated":command!=cmd,"status":status["status"],"startedAt":meta["startedAt"],"updatedAt":status["updatedAt"]});
    copy(&mut out, status, &["completedAt"]);
    out
}
pub fn clip_process_text(s: &str, maximum: usize) -> &str {
    clip(s, maximum)
}
fn keys(v: &Value, keys: &[&str]) -> bool {
    v.as_object()
        .is_some_and(|o| o.keys().all(|k| keys.contains(&k.as_str())))
}
fn int(v: &Value, max: u64) -> bool {
    v.as_u64().is_some_and(|n| n <= max)
}
fn id(v: &Value) -> bool {
    v.as_str().is_some_and(|s| {
        !s.is_empty()
            && s.len() <= 128
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    })
}
fn string(v: &Value, max: usize) -> bool {
    v.as_str().is_some_and(|s| s.len() <= max)
}
const MAX: u64 = 9_007_199_254_740_991;
const ERR: &str = "Invalid process view data.";
pub fn parse_process_view_request(v: &Value) -> Result<Value, &'static str> {
    if !keys(
        v,
        &[
            "viewId",
            "sequence",
            "offset",
            "total",
            "running",
            "jobs",
            "selectedId",
            "notice",
            "detail",
        ],
    ) || !id(&v["viewId"])
        || !int(&v["sequence"], MAX)
        || v["sequence"] == 0
        || !int(&v["offset"], MAX)
        || !int(&v["total"], MAX)
    {
        return Err(ERR);
    }
    let offset = v["offset"].as_u64().unwrap();
    let total = v["total"].as_u64().unwrap();
    let jobs = v["jobs"].as_array().ok_or(ERR)?;
    if !offset.is_multiple_of(18)
        || if total == 0 {
            offset != 0
        } else {
            offset >= total
        }
        || !int(&v["running"], total)
        || jobs.len() as u64 != 18.min(total - offset)
    {
        return Err(ERR);
    }
    let mut ids = HashSet::new();
    let mut running = 0;
    for j in jobs {
        if !keys(
            j,
            &[
                "id",
                "command",
                "commandTruncated",
                "status",
                "startedAt",
                "updatedAt",
                "completedAt",
            ],
        ) || !id(&j["id"])
            || !ids.insert(text(j, "id"))
            || !string(&j["command"], 512)
            || !j["commandTruncated"].is_boolean()
            || !matches!(
                text(j, "status"),
                "running" | "completed" | "failed" | "unknown" | "killed"
            )
            || !int(&j["startedAt"], MAX)
            || !int(&j["updatedAt"], MAX)
            || j.get("completedAt").is_some_and(|n| !int(n, MAX))
        {
            return Err(ERR);
        }
        running += u64::from(j["status"] == "running")
    }
    if running > v["running"].as_u64().unwrap()
        || v.get("selectedId")
            .is_some_and(|s| s.as_str().is_none_or(|s| !ids.contains(s)))
        || v.get("notice").is_some_and(|s| !string(s, 512))
    {
        return Err(ERR);
    }
    if let Some(d) = v.get("detail")
        && (!keys(d, &["id", "index", "chunks", "text"])
            || !id(&d["id"])
            || d["id"] != v["selectedId"]
            || !int(&d["chunks"], 64)
            || d["chunks"] == 0
            || !int(&d["index"], d["chunks"].as_u64().unwrap() - 1)
            || !string(&d["text"], 24576)
            || felan_json::to_string(&d["text"]).len() > 24576)
    {
        return Err(ERR);
    }
    if felan_json::to_string(v).len() > 60 * 1024 {
        return Err(ERR);
    }
    Ok(v.clone())
}
pub fn parse_process_view_action(v: &Value, request: &Value) -> Result<Value, &'static str> {
    if !v.is_object() || v["viewId"] != request["viewId"] || v["sequence"] != request["sequence"] {
        return Err(ERR);
    }
    let mut ks = vec!["viewId", "sequence", "action"];
    let valid = match text(v, "action") {
        "close" | "list" | "refresh" => true,
        "page" => {
            ks.extend(["offset", "select"]);
            int(&v["offset"], MAX)
                && v["offset"].as_u64().is_some_and(|n| {
                    n.is_multiple_of(18) && n < request["total"].as_u64().unwrap_or(0)
                })
                && matches!(text(v, "select"), "first" | "last")
        }
        "detail" | "signal" => {
            ks.push("id");
            let visible = request["jobs"]
                .as_array()
                .is_some_and(|a| a.iter().any(|j| j["id"] == v["id"]));
            if v["action"] == "signal" {
                ks.push("signal");
                visible && matches!(text(v, "signal"), "SIGTERM" | "SIGKILL")
            } else {
                visible
            }
        }
        "output" => {
            ks.push("index");
            request["detail"]["chunks"]
                .as_u64()
                .is_some_and(|n| n > 0 && int(&v["index"], n - 1))
        }
        _ => false,
    };
    if !valid || !keys(v, &ks) {
        return Err(ERR);
    }
    Ok(v.clone())
}
