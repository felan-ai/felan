use crate::graph::*;
use serde_json::Value;
use std::collections::HashMap;
fn one_line(value: &str, max: usize) -> String {
    let compact = value
        .split(whitespace)
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    if compact.encode_utf16().count() > max {
        format!(
            "{}…",
            String::from_utf16_lossy(&compact.encode_utf16().take(max - 1).collect::<Vec<_>>())
        )
    } else {
        compact
    }
}
pub fn summary(state: &TaskState) -> String {
    let c = state.counts();
    if state.tasks.is_empty() {
        return "No session tasks.".into();
    }
    format!(
        "Tasks r{}: {}/{} completed · {} active · {} ready · {} blocked",
        felan_json::number_to_string(state.revision),
        c["completed"],
        c["total"],
        c["active"],
        c["ready"],
        c["blocked"]
    )
}
pub fn line(state: &TaskState, t: &Value) -> String {
    let avail = state.availability(t);
    let owner = t["ownerSessionId"]
        .as_str()
        .map_or_else(String::new, |id| format!(" @{id}"));
    let waiting = if avail == "waiting" {
        format!(
            " ← waiting on {}",
            state
                .incomplete(t)
                .iter()
                .map(|t| s(t, "id"))
                .collect::<Vec<_>>()
                .join(",")
        )
    } else {
        t["blockedReason"]
            .as_str()
            .map_or_else(String::new, |r| format!(" — {}", one_line(r, 60)))
    };
    format!(
        "{} [P{}] {avail}{owner}  {}{waiting}",
        s(t, "id"),
        t["priority"],
        one_line(s(t, "title"), 100)
    )
}
pub fn list(state: &TaskState, tasks: &[&Value], view: &str, limit: usize) -> String {
    let mut lines = vec![summary(state), format!("View: {view}")];
    if tasks.is_empty() || limit == 0 {
        lines.push("No matching tasks.".into())
    } else {
        lines.push(String::new());
        lines.extend(tasks.iter().take(limit).map(|t| line(state, t)));
        if tasks.len() > limit {
            lines.push(format!("… {} more", tasks.len() - limit))
        }
    }
    lines.join("\n")
}
pub fn details(state: &TaskState, t: &Value) -> String {
    let mut lines = vec![
        format!("Task {}", s(t, "id")),
        s(t, "title").into(),
        String::new(),
        "Lifecycle".into(),
        format!("  Status: {}", displayed_status(t)),
        format!("  Availability: {}", state.availability(t)),
        format!("  Priority: P{}", t["priority"]),
        String::new(),
        "Execution".into(),
        format!("  Owner: {}", t["ownerSessionId"].as_str().unwrap_or("-")),
        String::new(),
        "Dependencies".into(),
    ];
    for (label, ids) in [
        ("Depends on", deps(t)),
        (
            "Unblocks",
            state
                .dependents(s(t, "id"))
                .into_iter()
                .map(|t| s(t, "id"))
                .collect(),
        ),
    ] {
        lines.push(format!("  {label} ({}):", ids.len()));
        if ids.is_empty() {
            lines.push("    - None".into())
        }
        for id in ids {
            lines.push(match state.get(id) {
                Ok(t) => format!(
                    "    - {id} · {} · {}",
                    state.availability(t),
                    one_line(s(t, "title"), 80)
                ),
                Err(_) => format!("    - {id} · missing"),
            })
        }
    }
    lines.extend([String::new(), "Work context".into()]);
    for (k, label) in [
        ("description", "Description"),
        ("acceptanceCriteria", "Acceptance criteria"),
        ("blockedReason", "Blocked reason"),
        ("notes", "Notes"),
        ("result", "Result"),
    ] {
        let value = t[k].as_str().unwrap_or("-").replace("\r\n", "\n");
        let mut parts = value.split('\n');
        lines.push(format!("  {label}: {}", parts.next().unwrap_or_default()));
        lines.extend(parts.map(|p| format!("    {}", if p.is_empty() { " " } else { p })))
    }
    lines.extend([
        String::new(),
        "Timeline".into(),
        format!("  Created: {}", s(t, "createdAt")),
        format!("  Updated: {}", s(t, "updatedAt")),
        format!("  Completed: {}", t["completedAt"].as_str().unwrap_or("-")),
    ]);
    lines.join("\n")
}
pub fn mutation(action: &str, state: &TaskState, t: &Value) -> String {
    let dependencies = deps(t).join(", ");
    format!(
        "{action} {}: {}\nStatus: {}\nAvailability: {}\nPriority: P{}\nBlocked by: {}\n\n{}",
        s(t, "id"),
        s(t, "title"),
        displayed_status(t),
        state.availability(t),
        t["priority"],
        if dependencies.is_empty() {
            "-"
        } else {
            &dependencies
        },
        summary(state)
    )
}
pub fn context(state: &TaskState) -> String {
    let mut lines = vec!["# Session Tasks".into(), summary(state)];
    for (view, label) in [
        ("active", "Active"),
        ("ready", "Ready"),
        ("blocked", "Blocked"),
    ] {
        let tasks = state.list(view);
        if !tasks.is_empty() {
            lines.push(format!("{label}:"));
            lines.extend(
                tasks
                    .iter()
                    .take(8)
                    .map(|t| format!("- {}", line(state, t))),
            );
            if tasks.len() > 8 {
                lines.push(format!("- … {} more", tasks.len() - 8))
            }
        }
    }
    lines.push("Use TaskList for the current frontier and TaskGet for full task context.".into());
    lines.join("\n")
}
pub fn layers(state: &TaskState) -> Vec<Vec<&Value>> {
    fn depth<'a>(state: &'a TaskState, t: &'a Value, cache: &mut HashMap<&'a str, usize>) -> usize {
        let id = s(t, "id");
        if let Some(&v) = cache.get(id) {
            return v;
        }
        let d = deps(t)
            .into_iter()
            .filter_map(|id| state.get(id).ok())
            .map(|p| depth(state, p, cache) + 1)
            .max()
            .unwrap_or(0);
        cache.insert(id, d);
        d
    }
    let mut cache = HashMap::new();
    let mut result = Vec::new();
    for t in &state.tasks {
        let d = depth(state, t, &mut cache);
        if result.len() <= d {
            result.resize_with(d + 1, Vec::new)
        }
        result[d].push(t)
    }
    for row in &mut result {
        row.sort_by_key(|t| (priority_rank(t), s(t, "id")))
    }
    result
}
