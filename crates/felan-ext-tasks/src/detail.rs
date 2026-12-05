use crate::{data::PAGE_BYTES, graph::*};
use serde_json::{Value, json};
const FIELDS: [&str; 14] = [
    "id",
    "title",
    "status",
    "availability",
    "priority",
    "ownerSessionId",
    "description",
    "acceptanceCriteria",
    "blockedReason",
    "notes",
    "result",
    "createdAt",
    "updatedAt",
    "completedAt",
];
pub fn records(state: &TaskState, t: &Value) -> Result<Vec<Value>> {
    let mut records = Vec::new();
    for field in FIELDS {
        let value = match field {
            "priority" => felan_json::to_string(&t[field]),
            "availability" => state.availability(t).into(),
            "status" => displayed_status(t).into(),
            _ => s(t, field).into(),
        };
        records.push(json!({"field":field,"value":value}));
    }
    let related = |task: &Value, kind: &str| {
        json!({
            "relation":kind,"id":task["id"],"title":task["title"],"availability":state.availability(task),
        })
    };
    for id in deps(t) {
        records.push(related(state.get(id)?, "prerequisite"))
    }
    for dep in state.dependents(s(t, "id")) {
        records.push(related(dep, "dependent"))
    }
    Ok(records)
}
pub struct DetailPage {
    pub data: Value,
    pub records: Vec<Value>,
}
pub fn pages(state: &TaskState, t: &Value) -> Result<Vec<DetailPage>> {
    let base = json!({"taskId":t["id"],"prerequisites":deps(t).len(),"dependents":state.dependents(s(t,"id")).len()});
    let encode = |records: &[Value]| {
        let mut data = base.clone();
        let raw = felan_json::to_string(&json!(records));
        let mut chars = raw.chars();
        for i in 0.. {
            let chunk = chars.by_ref().take(4000).collect::<String>();
            if chunk.is_empty() {
                break;
            }
            data[format!("records{i}")] = chunk.into()
        }
        data
    };
    let mut result = vec![];
    let mut pending = vec![];
    for record in records(state, t)? {
        pending.push(record);
        if felan_json::to_string(&encode(&pending)).len() > PAGE_BYTES {
            let last = pending.pop().unwrap();
            if pending.is_empty() {
                return Err("Task detail record exceeds the presentation byte limit.".into());
            }
            result.push(DetailPage {
                data: encode(&pending),
                records: pending,
            });
            pending = vec![last]
        }
    }
    result.push(DetailPage {
        data: encode(&pending),
        records: pending,
    });
    Ok(result)
}
pub fn read(data: &Value) -> Result<Value> {
    let invalid = "Invalid task detail data.";
    let number = |v: &Value| {
        v.as_f64()
            .is_some_and(|n| n.fract() == 0. && (0.0..=9_007_199_254_740_991.).contains(&n))
    };
    if !task_id(s(data, "taskId"))
        || !number(&data["prerequisites"])
        || !number(&data["dependents"])
    {
        return Err(invalid.into());
    }
    let mut keys = data
        .as_object()
        .unwrap()
        .keys()
        .filter_map(|k| {
            k.strip_prefix("records")
                .filter(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
                .map(|s| (s.parse::<usize>().unwrap_or(usize::MAX), k))
        })
        .collect::<Vec<_>>();
    keys.sort_by_key(|(i, _)| *i);
    let mut raw = String::new();
    for (i, (_, k)) in keys.into_iter().enumerate() {
        if *k != format!("records{i}") {
            return Err(invalid.into());
        }
        raw.push_str(data[k].as_str().ok_or(invalid)?)
    }
    let records = felan_json::parse(&raw).map_err(|e| {
        if raw.is_empty() {
            "Unexpected end of JSON input".into()
        } else {
            e.to_string()
        }
    })?;
    if !records.as_array().is_some_and(|a| {
        a.iter().all(|r| {
            if r.get("field").is_some() {
                FIELDS.contains(&s(r, "field")) && r["value"].is_string()
            } else {
                matches!(s(r, "relation"), "prerequisite" | "dependent")
                    && task_id(s(r, "id"))
                    && r["title"].is_string()
                    && r["availability"].is_string()
            }
        })
    }) {
        return Err(invalid.into());
    }
    Ok(
        json!({"taskId":data["taskId"],"prerequisites":data["prerequisites"],"dependents":data["dependents"],"records":records}),
    )
}
