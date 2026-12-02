use crate::graph::*;
use serde_json::{Value, json};
use std::collections::HashSet;
pub const PAGE_BYTES: usize = 60 * 1024;
pub const MAX_PAGES: usize = 64;
const DETAIL: [&str; 4] = ["description", "acceptanceCriteria", "notes", "result"];
const SAFE: u64 = 9_007_199_254_740_991;
fn invalid() -> String {
    "Invalid task presentation data.".into()
}
fn check(b: bool) -> Result<()> {
    if b { Ok(()) } else { Err(invalid()) }
}
fn exact(v: &Value, keys: &[&str]) -> bool {
    v.as_object()
        .is_some_and(|m| m.keys().all(|k| keys.contains(&k.as_str())))
}
fn integer(v: &Value, max: u64) -> Result<u64> {
    v.as_f64()
        .filter(|n| n.fract() == 0. && *n >= 0. && *n <= max as f64)
        .map(|n| n as u64)
        .ok_or_else(invalid)
}
fn text(v: &Value, max: usize) -> bool {
    v.as_str()
        .is_some_and(|s| !s.is_empty() && s.encode_utf16().count() <= max)
}
fn view(id: &str) -> bool {
    (1..=80).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}
fn unique(a: &[Value]) -> bool {
    let mut seen = HashSet::new();
    a.iter().all(|x| seen.insert(x.as_str()))
}
fn bytes(v: &Value) -> usize {
    felan_json::to_string(v).len()
}
pub fn parse_task_view_request(v: &Value) -> Result<Value> {
    check(exact(v, &["viewId", "selectedTaskId"]) && view(s(v, "viewId")))?;
    let mut r = json!({"viewId":v["viewId"]});
    if v.get("selectedTaskId").is_some() {
        check(task_id(s(v, "selectedTaskId")))?;
        r["selectedTaskId"] = v["selectedTaskId"].clone()
    }
    Ok(r)
}
pub fn parse_task_view_action(v: &Value) -> Result<Value> {
    match s(v, "action") {
        "close" if exact(v, &["action"]) => Ok(json!({"action":"close"})),
        "detail" if exact(v, &["action", "taskId"]) && task_id(s(v, "taskId")) => {
            Ok(json!({"action":"detail","taskId":v["taskId"]}))
        }
        _ => Err(invalid()),
    }
}
fn summary(v: &Value) -> Result<()> {
    check(
        exact(
            v,
            &[
                "id",
                "title",
                "priority",
                "status",
                "blockedBy",
                "createdAt",
                "updatedAt",
                "ownerSessionId",
                "claimedAt",
                "completedAt",
                "blockedReason",
            ],
        ) && task_id(s(v, "id"))
            && text(&v["title"], 8000)
            && STATUSES.contains(&s(v, "status"))
            && text(&v["createdAt"], 256)
            && text(&v["updatedAt"], 256),
    )?;
    integer(&v["priority"], 4)?;
    let ids = v["blockedBy"].as_array().ok_or_else(invalid)?;
    check(
        ids.len() <= MAX_DEPENDENCIES
            && unique(ids)
            && ids.iter().all(|id| id.as_str().is_some_and(task_id)),
    )?;
    for (key, limit, status) in [
        ("ownerSessionId", 256, "in_progress"),
        ("claimedAt", 256, "in_progress"),
        ("completedAt", 256, "completed"),
        ("blockedReason", 8000, "blocked"),
    ] {
        check(if v["status"] == status {
            text(&v[key], limit)
        } else {
            v.get(key).is_none()
        })?
    }
    Ok(())
}
pub fn parse_task_view_frame(v: &Value) -> Result<Value> {
    check(view(s(v, "viewId")) && bytes(v) <= PAGE_BYTES)?;
    integer(&v["sequence"], SAFE)?;
    if v["kind"] == "manifest" {
        check(exact(
            v,
            &[
                "kind",
                "viewId",
                "sequence",
                "revision",
                "pages",
                "detailFields",
                "selectedTaskId",
            ],
        ))?;
        integer(&v["revision"], SAFE)?;
        check(integer(&v["pages"], MAX_PAGES as u64)? > 0)?;
        let fs = v["detailFields"].as_array().ok_or_else(invalid)?;
        check(
            fs.len() <= 4
                && unique(fs)
                && fs
                    .iter()
                    .all(|v| v.as_str().is_some_and(|s| DETAIL.contains(&s)))
                && if v.get("selectedTaskId").is_some() {
                    task_id(s(v, "selectedTaskId"))
                } else {
                    fs.is_empty()
                },
        )?;
        return Ok(v.clone());
    }
    integer(&v["index"], MAX_PAGES as u64 - 1)?;
    if v["kind"] == "summary" {
        check(exact(v, &["kind", "viewId", "sequence", "index", "tasks"]))?;
        let tasks = v["tasks"].as_array().ok_or_else(invalid)?;
        check(tasks.len() <= MAX_TASKS)?;
        for t in tasks {
            summary(t)?
        }
        Ok(
            json!({"kind":"summary","viewId":v["viewId"],"sequence":v["sequence"],"index":v["index"],"tasks":tasks}),
        )
    } else {
        check(
            exact(
                v,
                &[
                    "kind", "viewId", "sequence", "index", "taskId", "field", "value",
                ],
            ) && v["kind"] == "detail"
                && task_id(s(v, "taskId"))
                && DETAIL.contains(&s(v, "field"))
                && text(&v["value"], PAGE_BYTES),
        )?;
        Ok(
            json!({"kind":"detail","viewId":v["viewId"],"sequence":v["sequence"],"index":v["index"],"taskId":v["taskId"],"field":v["field"],"value":v["value"]}),
        )
    }
}
#[derive(Debug)]
pub struct Publication {
    pub manifest: Value,
    pub pages: Vec<Value>,
}
pub fn create_task_view_publication(
    state: &TaskState,
    request: &Value,
    sequence: u64,
) -> Result<Publication> {
    let state = parse_task_state(&state.json())?;
    let request = parse_task_view_request(request)?;
    check(sequence <= SAFE)?;
    let selected = request["selectedTaskId"]
        .as_str()
        .map(|id| state.get(id).map_err(|_| invalid()))
        .transpose()?;
    let view = &request["viewId"];
    let page = |index: usize| json!({"kind":"summary","viewId":view,"sequence":sequence,"index":index,"tasks":[]});
    let mut pages = vec![];
    let mut current = page(0);
    let mut size = bytes(&current);
    for task in &state.tasks {
        let mut t = task.clone();
        remove(&mut t, &DETAIL);
        let n = bytes(&t);
        let items = current["tasks"].as_array_mut().unwrap();
        let next = size + n + usize::from(!items.is_empty());
        if next > PAGE_BYTES {
            check(!items.is_empty())?;
            pages.push(current);
            current = page(pages.len());
            size = bytes(&current) + n;
            check(size <= PAGE_BYTES)?
        } else {
            size = next
        }
        current["tasks"].as_array_mut().unwrap().push(t)
    }
    pages.push(current);
    let mut fields = vec![];
    if let Some(t) = selected {
        for k in DETAIL {
            if let Some(v) = t.get(k) {
                fields.push(k);
                pages.push(json!({"kind":"detail","viewId":view,"sequence":sequence,"index":pages.len(),"taskId":t["id"],"field":k,"value":v}))
            }
        }
    }
    check(pages.len() <= MAX_PAGES)?;
    let mut manifest = json!({"kind":"manifest","viewId":view,"sequence":sequence,"revision":state.revision,"pages":pages.len(),"detailFields":fields});
    if let Some(t) = selected {
        manifest["selectedTaskId"] = t["id"].clone()
    }
    for p in &pages {
        parse_task_view_frame(p)?;
    }
    parse_task_view_frame(&manifest)?;
    Ok(Publication { manifest, pages })
}
#[derive(Debug)]
pub struct Assembled {
    pub sequence: u64,
    pub state: TaskState,
    pub selected_task_id: Option<String>,
}
pub fn assemble_task_view(values: &[Value], id: &str) -> Result<Option<Assembled>> {
    check(view(id) && values.len() <= MAX_PAGES + 1)?;
    let frames = values
        .iter()
        .map(parse_task_view_frame)
        .collect::<Result<Vec<_>>>()?;
    check(frames.iter().all(|v| v["viewId"] == id))?;
    let mut manifests = frames.iter().filter(|v| v["kind"] == "manifest");
    let Some(m) = manifests.next() else {
        return Ok(None);
    };
    check(manifests.next().is_none())?;
    let seq = integer(&m["sequence"], SAFE)?;
    let count = integer(&m["pages"], MAX_PAGES as u64)? as usize;
    let mut pages = frames
        .iter()
        .filter(|p| p["kind"] != "manifest" && p["sequence"].as_f64() == Some(seq as f64))
        .collect::<Vec<_>>();
    pages.sort_by_key(|p| p["index"].as_f64().unwrap() as usize);
    let mut prev = None;
    for p in &pages {
        let i = p["index"].as_f64().unwrap() as usize;
        check(i < count && prev != Some(i))?;
        prev = Some(i)
    }
    if pages.len() < count {
        return Ok(None);
    }
    let mut tasks = pages
        .iter()
        .filter_map(|p| p["tasks"].as_array())
        .flatten()
        .cloned()
        .collect::<Vec<_>>();
    check(tasks.len() <= MAX_TASKS)?;
    validate_graph(&tasks).map_err(|_| invalid())?;
    for t in &tasks {
        if matches!(s(t, "status"), "completed" | "in_progress") {
            check(deps(t).iter().all(|id| {
                tasks
                    .iter()
                    .any(|p| p["id"] == *id && p["status"] == "completed")
            }))?
        }
    }
    let selected = m["selectedTaskId"].as_str();
    let mut selection = selected
        .map(|id| tasks.iter_mut().find(|t| t["id"] == id).ok_or_else(invalid))
        .transpose()?;
    let fields = m["detailFields"].as_array().unwrap();
    let mut seen = HashSet::new();
    for p in pages.iter().filter(|p| p["kind"] == "detail") {
        let t = selection.as_mut().ok_or_else(invalid)?;
        let k = s(p, "field");
        check(p["taskId"] == t["id"] && fields.contains(&p["field"]) && seen.insert(k))?;
        t[k] = p["value"].clone()
    }
    check(
        seen.len() == fields.len()
            && selection.is_none_or(|t| t["status"] != "completed" || !s(t, "result").is_empty()),
    )?;
    Ok(Some(Assembled {
        sequence: seq,
        state: TaskState {
            revision: m["revision"].as_f64().unwrap(),
            tasks,
        },
        selected_task_id: selected.map(str::to_string),
    }))
}
