use crate::*;
use indexmap::IndexSet;
use serde::Serialize;
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};
#[derive(Default, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RecoveryPlan {
    pub resumable_continuations: Vec<String>,
    pub reconcile_detached: Vec<String>,
    pub missing_resources: Vec<String>,
    pub restore_sessions: Vec<String>,
    pub continue_runs: Vec<Value>,
    pub changed_sessions: IndexSet<String>,
}
fn iso(now: i64) -> Result<String> {
    if now > 8_640_000_000_000_000 {
        return Err(invalid("Invalid time value"));
    }
    let t = time::OffsetDateTime::from_unix_timestamp_nanos(i128::from(now) * 1_000_000)
        .map_err(|_| invalid("Invalid time value"))?;
    let year = t.year();
    let y = if (0..=9999).contains(&year) {
        format!("{year:04}")
    } else {
        format!("{year:+07}")
    };
    Ok(format!(
        "{y}-{:02}-{:02}T{:02}:{:02}:{:02}.{:03}Z",
        u8::from(t.month()),
        t.day(),
        t.hour(),
        t.minute(),
        t.second(),
        t.millisecond()
    ))
}
pub(crate) fn recover(s: &mut ControlState, n: i64, held: &[Value]) -> Result<RecoveryPlan> {
    let mut plan = RecoveryPlan::default();
    let mut continuing = HashSet::new();
    for record in held {
        if let Some(row) = s.get(Table::Sessions, string(&record["session"]))
            && row["state"] == "open"
            && row.get("deletedAt").is_none()
            && row["root"] == record["root"]
            && row["run"]["id"] == record["run"]["id"]
            && matches!(string(&row["run"]["state"]), "running" | "waiting")
            && row
                .get("execution")
                .is_none_or(|e| e.get("completedAt").is_none() && e.get("startedAt").is_some())
        {
            continuing.insert(string(&row["id"]).to_owned());
            plan.continue_runs.push(record.clone());
        }
    }
    plan.continue_runs.sort_by_key(|r| {
        let mut depth = 0;
        let mut next = r["session"].as_str();
        while let Some(parent) = next
            .and_then(|id| s.get(Table::Sessions, id))
            .and_then(|s| s["parent"].as_str())
        {
            depth += 1;
            next = Some(parent);
        }
        depth
    });
    let owed: HashSet<_> = s
        .resources
        .iter()
        .filter(|r| {
            r["kind"] == "detached"
                && (matches!(string(&r["state"]), "running" | "reconciling")
                    || r["notice"] == "pending")
        })
        .map(|r| string(&r["session"]))
        .collect();
    plan.restore_sessions = s
        .sessions
        .iter()
        .filter(|r| {
            owed.contains(string(&r["id"]))
                && r["state"] == "open"
                && r.get("deletedAt").is_none()
                && r.get("parent").is_none()
        })
        .map(|r| string(&r["id"]).into())
        .collect();
    for r in &mut s.requests {
        if r["phase"] == "terminal" {
            continue;
        }
        let dispatched = r["phase"] == "dispatch_intent";
        let r = Arc::make_mut(r);
        r["phase"] = json!("terminal");
        let (outcome, code, message) = if dispatched {
            (
                "indeterminate",
                "indeterminate",
                "Dispatch may have occurred before interruption; do not automatically retry.",
            )
        } else {
            (
                "rejected",
                "unavailable",
                "Request was not dispatched before interruption; a new explicit request is required.",
            )
        };
        r["response"] = json!({"v":1,"re":r["id"],"outcome":outcome,"error":{"code":code,"retryable":false,"message":message}});
    }
    for row in &mut s.sessions {
        let id = string(&row["id"]).to_owned();
        if continuing.contains(&id) {
            if row["residency"] != "evicted" || row["run"]["state"] != "running" {
                let row = Arc::make_mut(row);
                row["residency"] = json!("evicted");
                row["run"]["state"] = json!("running");
                plan.changed_sessions.insert(id);
            }
            continue;
        }
        if row
            .get("execution")
            .is_some_and(|e| e.get("completedAt").is_none())
        {
            let e = &mut Arc::make_mut(row)["execution"];
            e["completedAt"] = json!(iso(n)?);
            e["outcome"] = json!("cancelled");
            e["error"] = json!({"code":"host_shutdown","message":"Execution was interrupted by daemon restart."});
            e["completionPending"] = json!(e["request"]["notifyOnCompletion"] == true);
            if let Some(o) = e.as_object_mut() {
                o.shift_remove("message");
            }
            plan.changed_sessions.insert(id.clone());
        }
        if row["residency"] != "evicted"
            || !matches!(string(&row["run"]["state"]), "idle" | "interrupted")
        {
            let row = Arc::make_mut(row);
            row["residency"] = json!("evicted");
            if row["run"]["state"] != "idle" {
                row["run"]["state"] = json!("interrupted");
            }
            plan.changed_sessions.insert(id);
        }
    }
    for r in &mut s.resources {
        if matches!(string(&r["state"]), "running" | "reconciling") {
            let r = Arc::make_mut(r);
            let detached = r["kind"] == "detached";
            r["state"] = json!(if detached { "reconciling" } else { "missing" });
            r["updatedAt"] = json!(n);
            plan.changed_sessions.insert(string(&r["session"]).into());
            (if detached {
                &mut plan.reconcile_detached
            } else {
                &mut plan.missing_resources
            })
            .push(string(&r["id"]).into());
        }
    }
    for i in &mut s.interactions {
        if !matches!(string(&i["state"]), "waiting" | "deferred") {
            continue;
        }
        let i = Arc::make_mut(i);
        if let Some(id) = i["scope"]["session"].as_str() {
            plan.changed_sessions.insert(id.into());
        }
        let expired = i.get("expiresAt").is_some_and(|v| num(v) <= n);
        if !expired && i["deferrable"] == true {
            i["state"] = json!("deferred");
            if i.get("expiresAt").is_none() {
                i["expiresAt"] = json!(n + 1_800_000);
            }
            continue;
        }
        i["state"] = json!(if expired { "expired" } else { "cancelled" });
        i["resolvedAt"] = json!(n);
        i["result"] = json!({"cancelled":true,"reason":if expired{"timeout"}else{"restart"}});
    }
    for c in &mut s.continuations {
        let phase = match string(&c["phase"]) {
            "dispatch_intent" => "indeterminate",
            "ready" => {
                if s.interactions.iter().any(|i| {
                    i["id"] == c["interaction"]
                        && i["state"] == "answered"
                        && i["deferrable"] == true
                }) && s
                    .sessions
                    .iter()
                    .any(|r| r["id"] == c["session"] && r["state"] == "open")
                {
                    plan.resumable_continuations.push(string(&c["id"]).into());
                    continue;
                }
                "cancelled"
            }
            _ => continue,
        };
        let c = Arc::make_mut(c);
        c["phase"] = json!(phase);
        c["updatedAt"] = json!(n);
        plan.changed_sessions.insert(string(&c["session"]).into());
    }
    Ok(plan)
}
pub(crate) fn prune(s: &mut ControlState, t: &mut IndexSet<String>, n: i64) {
    s.requests
        .retain(|r| r["phase"] != "terminal" || num(&r["retainUntil"]) >= n);
    s.continuations.retain(|c| {
        matches!(
            string(&c["phase"]),
            "ready" | "dispatch_intent" | "indeterminate"
        ) || num(&c["updatedAt"]) + RETENTION_MS >= n
    });
    s.interactions.retain(|i| {
        let keep = i
            .get("resolvedAt")
            .is_none_or(|v| num(v) + RETENTION_MS >= n)
            || s.continuations.iter().any(|c| c["interaction"] == i["id"]);
        if !keep && let Some(id) = i["scope"]["session"].as_str() {
            t.insert(id.into());
        }
        keep
    });
    let mut by_root: HashMap<&str, Vec<&Value>> = HashMap::new();
    for r in s.resources.iter().rev() {
        if r["state"] == "exited" && num(&r["updatedAt"]) + RETENTION_MS >= n {
            by_root.entry(string(&r["root"])).or_default().push(r);
        }
    }
    let mut kept = HashSet::new();
    for mut group in by_root.into_values() {
        group.sort_by_key(|r| std::cmp::Reverse(num(&r["updatedAt"])));
        kept.extend(
            group
                .into_iter()
                .take(1000)
                .map(|r| string(&r["id"]).to_owned()),
        );
    }
    s.resources.retain(|r| {
        let keep = r["state"] != "exited" || kept.contains(string(&r["id"]));
        if !keep {
            t.insert(string(&r["session"]).into());
        }
        keep
    });
    let mut refs: HashSet<String> = HashSet::new();
    for r in &s.sessions {
        for key in ["root", "parent"] {
            if r[key] != r["id"]
                && let Some(v) = r[key].as_str()
            {
                refs.insert(v.into());
            }
        }
    }
    for r in s
        .requests
        .iter()
        .chain(&s.continuations)
        .chain(&s.resources)
    {
        if let Some(v) = r["session"].as_str() {
            refs.insert(v.into());
        }
    }
    for r in &s.resources {
        refs.insert(string(&r["root"]).into());
    }
    for i in &s.interactions {
        if let Some(id) = i["scope"]["session"].as_str() {
            refs.insert(id.into());
        }
    }
    s.sessions.retain(|s| {
        let keep = s
            .get("deletedAt")
            .is_none_or(|v| num(v) + RETENTION_MS >= n)
            || refs.contains(string(&s["id"]));
        if !keep {
            t.shift_remove(string(&s["id"]));
        }
        keep
    });
    for r in &mut s.sessions {
        let keep =
            |v: &Value| num(&v["updatedAt"]) + RETENTION_MS >= n || v["value"]["type"] == "queue";
        if r["projections"]
            .as_array()
            .is_some_and(|a| a.iter().any(|v| !keep(v)))
        {
            t.insert(string(&r["id"]).into());
            if let Some(a) = Arc::make_mut(r)["projections"].as_array_mut() {
                a.retain(keep);
            }
        }
    }
}
