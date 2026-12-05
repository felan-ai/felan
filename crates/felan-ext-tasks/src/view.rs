use crate::{data, detail, graph::*, presentation};
use serde_json::{Value, json};
use std::{collections::HashSet, sync::LazyLock};
static CONTROLS: LazyLock<Value> = LazyLock::new(|| {
    felan_json::parse(include_str!("controls.json")).expect("generated task controls")
});
fn plain(value: &str) -> String {
    let mut out = String::new();
    for c in value.chars() {
        if c.is_control() {
            out += &format!("\\u{:04x}", c as u32)
        } else {
            out.push(c)
        }
    }
    out
}
fn markdown(value: &str) -> String {
    let mut out = String::new();
    for c in value.chars() {
        match c {
            '\t' | '\n' => out.push(c),
            c if c.is_control() => out += &format!("\\\\u{:04x}", c as u32),
            '&' => out += "&amp;",
            '<' => out += "&lt;",
            '>' => out += "&gt;",
            '[' => out += "&#91;",
            ']' => out += "&#93;",
            c if "\\`*_{}()#+.!|~-".contains(c) => {
                out.push('\\');
                out.push(c)
            }
            c => out.push(c),
        }
    }
    out
}
fn action(kind: &str, id: &str) -> Value {
    CONTROLS["actions"]
        .get(format!("{kind}.{id}"))
        .expect("registered task view action")
        .clone()
}
pub struct TaskView {
    id: String,
    revision: u64,
    pub(crate) graph_revision: f64,
    filter: String,
    search: String,
    page: usize,
    pub(crate) selected: Option<String>,
    graph: bool,
    detail_page: usize,
    writable: bool,
    pub current: Value,
}
impl TaskView {
    pub fn new(id: String, writable: bool) -> Self {
        Self {
            id,
            revision: 0,
            graph_revision: -1.,
            filter: "current".into(),
            search: String::new(),
            page: 0,
            selected: None,
            graph: false,
            detail_page: 0,
            writable,
            current: Value::Null,
        }
    }
    pub fn render(&mut self, snapshot: &TaskState) -> Result<&Value> {
        if self
            .selected
            .as_ref()
            .is_some_and(|id| snapshot.get(id).is_err())
        {
            self.selected = None
        }
        let mut req = json!({"viewId":self.id});
        if let Some(id) = &self.selected {
            req["selectedTaskId"] = json!(id)
        }
        let publication = data::create_task_view_publication(snapshot, &req, self.revision)?;
        let mut frames = publication.pages;
        frames.push(publication.manifest);
        let state = data::assemble_task_view(&frames, &self.id)?
            .ok_or("Invalid task presentation data.")?
            .state;
        self.graph_revision = state.revision;
        self.revision += 1;
        let r = felan_json::number_to_string(state.revision);
        let hint = json!({"id":"felan.tasks","version":"1"});
        self.current = if let Some(id) = &self.selected {
            let t = state.get(id)?;
            let pages = detail::pages(&state, t)?;
            let n = pages.len();
            self.detail_page = self.detail_page.min(n - 1);
            let page = self.detail_page + 1;
            let p = &pages[self.detail_page];
            let md = p
                .records
                .iter()
                .map(|r| {
                    if let Some(f) = r["field"].as_str() {
                        format!(
                            "## {f}\n{}",
                            markdown(r["value"].as_str().filter(|v| !v.is_empty()).unwrap_or("-"))
                        )
                    } else {
                        format!(
                            "## {}\n{}: {} ({})",
                            s(r, "relation"),
                            s(r, "id"),
                            markdown(s(r, "title")),
                            s(r, "availability")
                        )
                    }
                })
                .collect::<Vec<_>>()
                .join("\n\n");
            let mut actions = vec!["back", "graph", "open"];
            if page > 1 {
                actions.push("previous")
            }
            if page < n {
                actions.push("next")
            }
            if self.writable {
                actions.push("update")
            }
            actions.extend(["refresh", "close"]);
            json!({
                "kind": "document", "hint": hint, "id": format!("{}-detail", self.id),
                "revision": self.revision, "title": format!("Task {id} — page {page}/{n}"),
                "data": p.data, "markdown": md,
                "fallback": format!("Task {id}, graph revision {r}, detail page {page} of {n}."),
                "actions": actions.into_iter().map(|id|action("document",id)).collect::<Vec<_>>(),
            })
        } else {
            let layers = if self.graph {
                presentation::layers(&state)
            } else {
                vec![]
            };
            let search = self.search.to_lowercase();
            let tasks = if self.graph {
                layers.iter().flatten().copied().collect()
            } else {
                state
                    .list(&self.filter)
                    .into_iter()
                    .filter(|t| {
                        format!("{} {}", s(t, "id"), s(t, "title"))
                            .to_lowercase()
                            .contains(&search)
                    })
                    .collect::<Vec<_>>()
            };
            let n = tasks.len().div_ceil(20).max(1);
            self.page = self.page.min(n - 1);
            let page = self.page + 1;
            let counts = state.counts();
            let mut items = vec![];
            for t in tasks.iter().skip(20 * self.page).take(20) {
                let id = s(t, "id");
                let a = state.availability(t);
                let mut v = json!({"id":id,"title":plain(s(t,"title")),"priority":t["priority"],"status":t["status"],"availability":a});
                if self.graph {
                    v["depth"] = json!(layers.iter().position(|row| row.contains(t)));
                    v["graphRevision"] = json!(state.revision);
                    for k in ["total", "completed", "active", "ready", "blocked"] {
                        v[k] = counts[k].clone()
                    }
                    let dependents = state.dependents(id);
                    v["unblocks"] = json!(
                        dependents
                            .iter()
                            .map(|t| s(t, "id"))
                            .collect::<Vec<_>>()
                            .join(", ")
                    );
                    let mut related = json!({});
                    for t in deps(t)
                        .into_iter()
                        .filter_map(|id| state.get(id).ok())
                        .chain(dependents)
                    {
                        related[s(t, "id")] = state.availability(t).into()
                    }
                    v["relatedAvailability"] = felan_json::to_string(&related).into()
                }
                v["owner"] = plain(s(t, "ownerSessionId")).into();
                v["blockedBy"] = deps(t).join(", ").into();
                v["waitingOn"] = state
                    .incomplete(t)
                    .iter()
                    .map(|t| s(t, "id"))
                    .collect::<Vec<_>>()
                    .join(", ")
                    .into();
                for k in [
                    "blockedReason",
                    "createdAt",
                    "updatedAt",
                    "claimedAt",
                    "completedAt",
                ] {
                    v[k] = plain(s(t, k)).into()
                }
                items.push(json!({"id":id,"fallback":format!("{id}, {a}, priority {}.",t["priority"]),"values":v}))
            }
            let mut actions = vec![
                if self.graph { "back" } else { "graph" },
                "filter",
                "detail",
            ];
            let mut paging = json!({});
            if page > 1 {
                actions.push("previous");
                paging["previousActionId"] = "previous".into()
            }
            if page < n {
                actions.push("next");
                paging["nextActionId"] = "next".into()
            }
            if self.writable {
                actions.push("create")
            }
            actions.extend(["refresh", "close"]);
            let fallback = format!(
                "{} tasks: {} pending, {} ready, {} active, {} blocked, {} completed, {} cancelled.",
                counts["total"],
                counts["pending"],
                counts["ready"],
                counts["active"],
                counts["blocked"],
                counts["completed"],
                counts["cancelled"]
            );
            let mut v = json!({
                "kind":"view", "hint":hint, "id":format!("{}-list",self.id), "revision":self.revision,
                "title":format!("Tasks — {}, page {page}/{n}, {} matches (r{r})",self.filter,tasks.len()),
                "fallback":fallback, "fields": CONTROLS[if self.graph {"graphFields"} else {"listFields"}],
                "items":items, "actions":actions.into_iter().map(|id|action("view",id)).collect::<Vec<_>>(),
                "query":{"actionId":"filter","values":{"filter":self.filter,"search":self.search}},
            });
            if n > 1 {
                v["paging"] = paging
            }
            v
        };
        let limit = if self.selected.is_some() {
            256 * 1024
        } else {
            12 * 1024 * 1024
        };
        if felan_json::to_string(&self.current).len() > limit {
            return Err(
                "Task presentation exceeds the protocol byte limit; no task content was omitted."
                    .into(),
            );
        }
        Ok(&self.current)
    }
    pub fn validate(&self, r: &Value) -> Result<()> {
        let values = r["values"]
            .as_object()
            .ok_or("Invalid task action values.")?;
        let v = &self.current;
        if r["elementId"] != v["id"] || r["revision"].as_f64() != v["revision"].as_f64() {
            return Err("Stale task presentation action.".into());
        }
        let a = v["actions"]
            .as_array()
            .and_then(|l| l.iter().find(|a| a["id"] == r["actionId"]))
            .filter(|a| a["outcome"] == r["outcome"])
            .ok_or("Invalid task action.")?;
        if felan_json::to_string(r).len() > 64 * 1024 {
            return Err("Invalid task action.".into());
        }
        if a["target"] == "item" {
            if !v["items"]
                .as_array()
                .is_some_and(|l| l.iter().any(|i| i["id"] == r["itemId"]))
            {
                return Err("Task is not on the current page.".into());
            }
        } else if r.get("itemId").is_some() {
            return Err("Unexpected task action item.".into());
        }
        let fields = a["input"]["fields"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default();
        if values.keys().any(|k| !fields.iter().any(|f| f["id"] == *k)) {
            return Err("Unexpected task action field.".into());
        }
        for f in fields {
            let k = s(f, "id");
            let Some(v) = values.get(k) else {
                if f["required"] == true {
                    return Err(format!("Missing task field {k}."));
                }
                continue;
            };
            let valid = match s(f, "kind") {
                "string" => v.as_str().is_some_and(|v| {
                    v.len() <= f["maxLength"].as_u64().unwrap() as usize
                        && (f["required"] != true || !trim(v).is_empty())
                }),
                "boolean" => v.is_boolean(),
                "number" => v.as_f64().is_some_and(|n| {
                    n.fract() == 0.
                        && n >= f["minimum"].as_f64().unwrap()
                        && n <= f["maximum"].as_f64().unwrap()
                }),
                "enum" => f["options"]
                    .as_array()
                    .is_some_and(|l| l.iter().any(|o| o["id"] == *v)),
                _ => false,
            };
            if !valid {
                return Err(format!("Invalid task field {k}."));
            }
        }
        Ok(())
    }
    pub fn navigate(&mut self, state: &TaskState, r: &Value) -> Result<()> {
        let v = &r["values"];
        match s(r, "actionId") {
            "detail" | "open" => {
                let id = r["itemId"].as_str().unwrap_or(s(v, "taskId"));
                state.get(id)?;
                self.selected = Some(id.into());
                self.detail_page = 0
            }
            "back" => {
                self.selected = None;
                if self.graph {
                    self.page = 0
                }
                self.graph = false
            }
            "graph" => {
                self.selected = None;
                self.graph = true;
                self.page = 0
            }
            "filter" => {
                self.filter = s(v, "filter").into();
                self.search = s(v, "search").into();
                self.page = 0
            }
            "next" => {
                if self.selected.is_some() {
                    self.detail_page += 1
                } else {
                    self.page += 1
                }
            }
            "previous" => {
                if self.selected.is_some() {
                    self.detail_page = self.detail_page.saturating_sub(1)
                } else {
                    self.page = self.page.saturating_sub(1)
                }
            }
            _ => (),
        }
        Ok(())
    }
    pub(crate) fn created(&mut self, id: &str) {
        self.selected = Some(id.into());
        self.detail_page = 0
    }
}
pub(crate) fn mutation_input(v: &Value, id: Option<&str>) -> Result<Value> {
    let mut out = if let Some(id) = id {
        json!({"taskId":id})
    } else {
        json!({})
    };
    for (k, val) in v.as_object().ok_or("Invalid task action values.")? {
        if let Some(text) = val.as_str() {
            if trim(text).is_empty() {
                continue;
            }
            if matches!(k.as_str(), "blockedBy" | "addBlockedBy" | "removeBlockedBy") {
                let text = trim(text);
                let split = |c| c == ',' || whitespace(c);
                let ids = text
                    .split(split)
                    .filter(|s| !s.is_empty())
                    .collect::<Vec<_>>();
                if text.starts_with(split)
                    || text.ends_with(split)
                    || ids.len() > 32
                    || ids.iter().any(|id| !task_id(id))
                    || ids.iter().collect::<HashSet<_>>().len() != ids.len()
                {
                    return Err("Invalid prerequisite task IDs.".into());
                }
                out[k] = json!(ids);
                continue;
            }
        }
        out[k] = val.clone()
    }
    Ok(out)
}
