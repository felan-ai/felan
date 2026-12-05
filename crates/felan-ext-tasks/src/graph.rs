use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};

pub type Result<T> = std::result::Result<T, String>;
pub const MAX_TASKS: usize = 200;
pub const MAX_DEPENDENCIES: usize = 32;
pub const STATUSES: [&str; 5] = [
    "pending",
    "in_progress",
    "blocked",
    "completed",
    "cancelled",
];
pub const VIEWS: [&str; 7] = [
    "current",
    "ready",
    "active",
    "blocked",
    "pending",
    "completed",
    "all",
];
#[derive(Clone, Debug, Default)]
pub struct TaskState {
    pub(crate) revision: f64,
    pub(crate) tasks: Vec<Value>,
}
impl TaskState {
    pub fn revision(&self) -> f64 {
        self.revision
    }
    pub fn tasks(&self) -> &[Value] {
        &self.tasks
    }
    pub fn json(&self) -> Value {
        json!({"schemaVersion":1,"revision":self.revision,"tasks":self.tasks})
    }
    pub fn get(&self, id: &str) -> Result<&Value> {
        self.tasks
            .iter()
            .find(|t| t["id"] == id)
            .ok_or_else(|| error("not_found", format!("Task not found: {id}")))
    }
    pub fn dependents(&self, id: &str) -> Vec<&Value> {
        self.tasks
            .iter()
            .filter(|t| deps(t).contains(&id))
            .collect()
    }
    pub fn incomplete(&self, t: &Value) -> Vec<&Value> {
        deps(t)
            .into_iter()
            .filter_map(|id| self.get(id).ok())
            .filter(|p| p["status"] != "completed")
            .collect()
    }
    pub fn availability(&self, t: &Value) -> &'static str {
        match s(t, "status") {
            "completed" => "completed",
            "cancelled" => "cancelled",
            "in_progress" => "in_progress",
            "blocked" => "blocked",
            _ if self.incomplete(t).is_empty() => "ready",
            _ => "waiting",
        }
    }
    pub fn list(&self, view: &str) -> Vec<&Value> {
        let rank = |t: &Value| match self.availability(t) {
            "in_progress" => 0,
            "ready" => 1,
            "blocked" | "waiting" => 2,
            "completed" => 3,
            _ => 4,
        };
        let mut tasks: Vec<_> = self
            .tasks
            .iter()
            .filter(|t| match view {
                "all" => true,
                "current" => !terminal(t),
                "ready" => self.availability(t) == "ready",
                "active" => t["status"] == "in_progress",
                "blocked" => matches!(self.availability(t), "waiting" | "blocked"),
                "pending" => t["status"] == "pending",
                _ => t["status"] == "completed",
            })
            .collect();
        let collator = icu_collator::Collator::try_new(Default::default(), Default::default())
            .expect("built-in ICU collation data");
        tasks.sort_by(|a, b| {
            rank(a)
                .cmp(&rank(b))
                .then_with(|| priority_rank(a).cmp(&priority_rank(b)))
                .then_with(|| collator.compare(s(a, "createdAt"), s(b, "createdAt")))
                .then(s(a, "id").cmp(s(b, "id")))
        });
        tasks
    }
    pub fn counts(&self) -> Value {
        let [
            mut ready,
            mut active,
            mut blocked,
            mut pending,
            mut completed,
            mut cancelled,
        ] = [0usize; 6];
        for t in &self.tasks {
            match self.availability(t) {
                "ready" => ready += 1,
                "in_progress" => active += 1,
                "blocked" | "waiting" => blocked += 1,
                "completed" => completed += 1,
                _ => cancelled += 1,
            };
            if t["status"] == "pending" {
                pending += 1
            }
        }
        json!({"total":self.tasks.len(),"ready":ready,"active":active,"blocked":blocked,"pending":pending,"completed":completed,"cancelled":cancelled})
    }
    pub fn has_open_tasks(&self) -> bool {
        self.tasks.iter().any(|t| !terminal(t))
    }
}
pub(crate) fn s<'a>(v: &'a Value, k: &str) -> &'a str {
    v[k].as_str().unwrap_or_default()
}
pub(crate) fn priority_rank(task: &Value) -> u8 {
    task["priority"].as_f64().unwrap_or_default() as u8
}
pub(crate) fn displayed_status(task: &Value) -> &str {
    // The stored-state parser tests String(status), then keeps the original value.
    let mut value = &task["status"];
    while let Some([item]) = value.as_array().map(Vec::as_slice) {
        value = item;
    }
    value.as_str().unwrap_or_default()
}
pub(crate) fn deps(v: &Value) -> Vec<&str> {
    v["blockedBy"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect()
}
fn terminal(v: &Value) -> bool {
    matches!(s(v, "status"), "completed" | "cancelled")
}
pub(crate) fn whitespace(c: char) -> bool {
    matches!(c,'\u{9}'..='\u{d}'|' '|'\u{a0}'|'\u{1680}'|'\u{2000}'..='\u{200a}'|'\u{2028}'|'\u{2029}'|'\u{202f}'|'\u{205f}'|'\u{3000}'|'\u{feff}')
}
pub(crate) fn trim(s: &str) -> &str {
    s.trim_matches(whitespace)
}
pub fn task_id(id: &str) -> bool {
    id.strip_prefix("T-").is_some_and(|p| {
        p.len() == 6
            && p.bytes()
                .all(|b| b.is_ascii_digit() || b.is_ascii_uppercase())
    })
}
fn error(code: &str, msg: impl std::fmt::Display) -> String {
    format!("Task error: {code} — {msg}")
}
fn required(v: Option<&Value>, label: &str) -> Result<String> {
    let text = match v {
        Some(Value::String(s)) => trim(s),
        Some(Value::Null) => return Err("Cannot read properties of null (reading 'trim')".into()),
        None => return Err("Cannot read properties of undefined (reading 'trim')".into()),
        _ => return Err("value.trim is not a function".into()),
    };
    if text.is_empty() {
        Err(error("invalid_request", format!("{label} cannot be empty")))
    } else {
        Ok(text.into())
    }
}
fn priority(v: &Value) -> Result<u8> {
    v.as_f64()
        .filter(|n| n.fract() == 0. && (0.0..=4.0).contains(n))
        .map(|n| n as u8)
        .ok_or_else(|| {
            error(
                "invalid_priority",
                "Priority must be an integer from 0 to 4",
            )
        })
}
fn ids(v: Option<&Value>) -> Result<Vec<String>> {
    let mut out = vec![];
    if let Some(v) = v.filter(|v| !v.is_null()) {
        for id in v.as_array().ok_or("ids.map is not a function")? {
            let id = trim(id.as_str().ok_or("id.trim is not a function")?);
            if !task_id(id) {
                return Err(error(
                    "invalid_id",
                    "Dependency IDs must use the task ID returned by TaskCreate",
                ));
            }
            if !out.iter().any(|i| i == id) {
                out.push(id.into())
            }
        }
    }
    if out.len() > MAX_DEPENDENCIES {
        return Err(error(
            "dependency_limit",
            "A task may have at most 32 prerequisites",
        ));
    }
    Ok(out)
}
pub(crate) fn remove(v: &mut Value, fields: &[&str]) {
    if let Some(o) = v.as_object_mut() {
        for k in fields {
            o.shift_remove(*k);
        }
    }
}
fn copy_text(input: &Value, t: &mut Value, fields: &[(&str, &str)]) -> Result<()> {
    for (k, label) in fields {
        if let Some(v) = input.get(k) {
            t[k] = required(Some(v), label)?.into()
        }
    }
    Ok(())
}
pub fn create_task(
    state: &TaskState,
    input: &Value,
    id: &str,
    now: &str,
) -> Result<(TaskState, Value)> {
    if state.tasks.len() >= MAX_TASKS {
        return Err(error(
            "task_limit",
            "A session task graph may contain at most 200 tasks",
        ));
    }
    if !task_id(id) {
        return Err(error("invalid_id", format!("Invalid task id: {id}")));
    }
    if state.get(id).is_ok() {
        return Err(error("duplicate_id", format!("Task already exists: {id}")));
    }
    let blocked = ids(input.get("blockedBy"))?;
    let title = required(input.get("title"), "title")?;
    let priority = if input["priority"].is_null() {
        2
    } else {
        priority(&input["priority"])?
    };
    let mut task = json!({
        "id":id,"title":title,"priority":priority,"status":"pending",
        "blockedBy":blocked,"createdAt":now,"updatedAt":now,
    });
    copy_text(
        input,
        &mut task,
        &[
            ("description", "description"),
            ("acceptanceCriteria", "acceptance criteria"),
        ],
    )?;
    let mut next = state.clone();
    next.tasks.push(task.clone());
    validate_graph(&next.tasks)?;
    next.revision += 1.;
    Ok((next, task))
}
fn completed(t: &Value, tasks: &[Value]) -> Result<()> {
    let missing = deps(t)
        .into_iter()
        .filter(|id| {
            !tasks
                .iter()
                .any(|t| t["id"] == *id && t["status"] == "completed")
        })
        .collect::<Vec<_>>();
    if missing.is_empty() {
        Ok(())
    } else {
        Err(error(
            "blocked",
            format!("{} is waiting on {}", s(t, "id"), missing.join(", ")),
        ))
    }
}
pub(crate) fn validate_graph(tasks: &[Value]) -> Result<()> {
    let mut by_id = HashMap::new();
    for t in tasks {
        let id = s(t, "id");
        if by_id.insert(id, t).is_some() {
            return Err(error("invalid_state", format!("Duplicate task id: {id}")));
        }
    }
    for t in tasks {
        let id = s(t, "id");
        let deps = deps(t);
        if deps.len() > MAX_DEPENDENCIES {
            return Err(error(
                "dependency_limit",
                format!("{id} has more than 32 prerequisites"),
            ));
        }
        for d in deps {
            if d == id {
                return Err(error(
                    "self_dependency",
                    format!("{id} cannot block itself"),
                ));
            }
            if !by_id.contains_key(d) {
                return Err(error("unknown_dependency", format!("Task not found: {d}")));
            }
        }
    }
    fn visit<'a>(
        id: &'a str,
        by: &HashMap<&str, &'a Value>,
        path: &mut Vec<&'a str>,
        done: &mut HashSet<&'a str>,
    ) -> Result<()> {
        if done.contains(id) {
            return Ok(());
        }
        if let Some(i) = path.iter().position(|v| *v == id) {
            return Err(error(
                "dependency_cycle",
                format!("{} -> {id}", path[i..].join(" -> ")),
            ));
        }
        path.push(id);
        for d in deps(by[id]) {
            visit(d, by, path, done)?
        }
        path.pop();
        done.insert(id);
        Ok(())
    }
    let mut path = vec![];
    let mut done = HashSet::new();
    for t in tasks {
        visit(s(t, "id"), &by_id, &mut path, &mut done)?
    }
    Ok(())
}
pub fn update_task(
    state: &TaskState,
    i: &Value,
    actor: &str,
    now: &str,
) -> Result<(TaskState, Value)> {
    let id = i["taskId"].as_str().unwrap_or("undefined");
    let orig = state.get(id)?;
    let actor = required(Some(&json!(actor)), "session id")?;
    let mut t = orig.clone();
    let status = i["status"].as_str();
    let old = s(orig, "status");
    if old == "in_progress" && orig["ownerSessionId"] != actor && i["force"] != true {
        return Err(error(
            "not_owner",
            format!("{id} is claimed by {}", s(orig, "ownerSessionId")),
        ));
    }
    if old == "completed" && status.is_some() && status != Some("completed") {
        let protected = state
            .dependents(id)
            .into_iter()
            .filter(|t| matches!(s(t, "status"), "completed" | "in_progress"))
            .map(|t| s(t, "id"))
            .collect::<Vec<_>>();
        if !protected.is_empty() {
            return Err(error(
                "dependent_started",
                format!(
                    "Reopen dependent tasks before reopening {id}: {}",
                    protected.join(", ")
                ),
            ));
        }
    }
    copy_text(
        i,
        &mut t,
        &[
            ("title", "title"),
            ("description", "description"),
            ("acceptanceCriteria", "acceptance criteria"),
        ],
    )?;
    if let Some(p) = i.get("priority") {
        t["priority"] = priority(p)?.into()
    }
    copy_text(i, &mut t, &[("notes", "notes")])?;
    if (i.get("addBlockedBy").is_some() || i.get("removeBlockedBy").is_some())
        && terminal(orig)
        && status != Some("pending")
    {
        return Err(error(
            "terminal_task",
            "Reopen a completed or cancelled task before changing its dependencies",
        ));
    }
    let add = ids(i.get("addBlockedBy"))?;
    let rm = ids(i.get("removeBlockedBy"))?;
    if let Some(d) = add.iter().find(|d| rm.contains(d)) {
        return Err(error(
            "dependency_conflict",
            format!("{d} cannot be added and removed together"),
        ));
    }
    let mut blocked = deps(orig)
        .into_iter()
        .map(str::to_owned)
        .filter(|id| !rm.contains(id))
        .collect::<Vec<_>>();
    for d in add {
        if !blocked.contains(&d) {
            blocked.push(d)
        }
    }
    t["blockedBy"] = json!(blocked);
    if i.get("result").is_some() && status != Some("completed") && old != "completed" {
        return Err(error(
            "invalid_result",
            "A result can only be written while completing a task",
        ));
    }
    if i.get("blockedReason").is_some() && status != Some("blocked") && old != "blocked" {
        return Err(error(
            "invalid_blocker",
            "A blocked reason requires blocked status",
        ));
    }
    let ownership = ["ownerSessionId", "claimedAt"];
    let terminal = ["result", "completedAt"];
    match status {
        Some("in_progress") => {
            if !matches!(old, "pending" | "in_progress") {
                return Err(error(
                    "not_ready",
                    format!("{id} must be pending before it can be claimed"),
                ));
            }
            if let Some(busy) = state.tasks.iter().find(|t| {
                t["status"] == "in_progress" && t["ownerSessionId"] == actor && t["id"] != id
            }) {
                return Err(error(
                    "actor_busy",
                    format!("{actor} already owns {}", s(busy, "id")),
                ));
            }
            completed(&t, &state.tasks)?;
            remove(&mut t, &["blockedReason"]);
            remove(&mut t, &terminal);
            t["ownerSessionId"] = json!(actor);
            t["claimedAt"] = if orig["ownerSessionId"] == actor {
                orig["claimedAt"].clone()
            } else {
                json!(now)
            };
        }
        Some("blocked") => {
            let reason = i
                .get("blockedReason")
                .or_else(|| orig.get("blockedReason"))
                .filter(|v| v.as_str() != Some(""))
                .ok_or_else(|| {
                    error(
                        "blocked_reason_required",
                        "Blocked tasks require a blocked reason",
                    )
                })?;
            remove(&mut t, &terminal);
            remove(&mut t, &ownership);
            t["blockedReason"] = required(Some(reason), "blocked reason")?.into()
        }
        Some("completed") => {
            if !matches!(old, "in_progress" | "completed") {
                return Err(error(
                    "claim_required",
                    format!("{id} must be claimed before completion"),
                ));
            }
            let result = i
                .get("result")
                .or_else(|| orig.get("result"))
                .filter(|v| v.as_str() != Some(""))
                .ok_or_else(|| error("result_required", "Completed tasks require a result"))?;
            completed(&t, &state.tasks)?;
            remove(&mut t, &["blockedReason"]);
            remove(&mut t, &ownership);
            t["result"] = required(Some(result), "result")?.into();
            t["completedAt"] = json!(orig["completedAt"].as_str().unwrap_or(now));
        }
        Some(_) => {
            remove(&mut t, &["blockedReason"]);
            remove(&mut t, &terminal);
            remove(&mut t, &ownership)
        }
        None => copy_text(
            i,
            &mut t,
            &[("result", "result"), ("blockedReason", "blocked reason")],
        )?,
    }
    if let Some(status) = status {
        t["status"] = json!(if STATUSES.contains(&status) {
            status
        } else {
            "cancelled"
        })
    }
    let mut next = state.clone();
    let index = state.tasks.iter().position(|t| t["id"] == id).unwrap();
    next.tasks[index] = t.clone();
    validate_graph(&next.tasks)?;
    if matches!(s(&t, "status"), "in_progress" | "completed") {
        completed(&t, &next.tasks)?
    }
    if felan_json::to_string(&t) == felan_json::to_string(orig) {
        return Err(error(
            "no_changes",
            format!("No changes were supplied for {id}"),
        ));
    }
    t["updatedAt"] = json!(now);
    next.tasks[index] = t.clone();
    next.revision += 1.;
    Ok((next, t))
}

pub fn parse_task_state(v: &Value) -> Result<TaskState> {
    let rev = v["revision"]
        .as_f64()
        .filter(|n| n.fract() == 0. && *n >= 0.);
    if v["schemaVersion"].as_f64() != Some(1.) || rev.is_none() {
        return Err(error(
            "invalid_state",
            "Stored task state has an unsupported schema or revision",
        ));
    }
    let list = v["tasks"]
        .as_array()
        .filter(|a| a.len() <= MAX_TASKS)
        .ok_or_else(|| {
            error(
                "invalid_state",
                "Stored task state has an invalid task collection",
            )
        })?;
    let mut tasks = vec![];
    for v in list {
        let id = s(v, "id");
        if !task_id(id) {
            return Err(error("invalid_state", "Stored task has an invalid id"));
        }
        let status = s(v, "status");
        if !v["title"].is_string() || !STATUSES.contains(&displayed_status(v)) {
            return Err(error(
                "invalid_state",
                format!("Stored task {id} has invalid required fields"),
            ));
        }
        if !v["blockedBy"]
            .as_array()
            .is_some_and(|a| a.iter().all(Value::is_string))
        {
            return Err(error(
                "invalid_state",
                format!("Stored task {id} has invalid dependencies"),
            ));
        }
        let mut t = json!({"id":id,"title":required(v.get("title"),"title")?,"priority":priority(&v["priority"] )?,"status":v["status"],"blockedBy":ids(v.get("blockedBy"))?});
        for k in ["createdAt", "updatedAt"] {
            if trim(s(v, k)).is_empty() {
                return Err(error(
                    "invalid_state",
                    format!("Stored task {id} has invalid {k}"),
                ));
            }
            t[k] = v[k].clone()
        }
        for k in [
            "description",
            "acceptanceCriteria",
            "ownerSessionId",
            "claimedAt",
            "notes",
            "result",
            "blockedReason",
            "completedAt",
        ] {
            if let Some(x) = v.get(k) {
                if trim(x.as_str().unwrap_or_default()).is_empty() {
                    return Err(error(
                        "invalid_state",
                        format!("Stored task has invalid {k}"),
                    ));
                }
                t[k] = x.clone()
            }
        }
        for (status_key, a, b, missing, stale) in [
            (
                "in_progress",
                "ownerSessionId",
                "claimedAt",
                format!("Stored active task {id} has no owner"),
                format!("Stored inactive task {id} has active ownership"),
            ),
            (
                "blocked",
                "blockedReason",
                "blockedReason",
                format!("Stored blocked task {id} has no reason"),
                format!("Stored task {id} has a stale blocked reason"),
            ),
            (
                "completed",
                "result",
                "completedAt",
                format!("Stored completed task {id} has no result"),
                format!("Stored task {id} has stale completion data"),
            ),
        ] {
            if status == status_key && (t[a].is_null() || t[b].is_null()) {
                return Err(error("invalid_state", missing));
            }
            if status != status_key && (!t[a].is_null() || !t[b].is_null()) {
                return Err(error("invalid_state", stale));
            }
        }
        tasks.push(t)
    }
    validate_graph(&tasks)?;
    for t in &tasks {
        if matches!(s(t, "status"), "in_progress" | "completed") {
            completed(t, &tasks)?
        }
    }
    Ok(TaskState {
        revision: rev.unwrap(),
        tasks,
    })
}
