use crate::{AgentContext, AgentMessage, AgentTool};
use indexmap::IndexMap;
use serde_json::{Value, json};
use std::sync::Arc;

fn declarations(tools: &[Arc<dyn AgentTool>]) -> Vec<Value> {
    tools.iter().map(|t| json!(t.declaration())).collect()
}
pub(crate) fn initial_system(prompt: Option<&str>, tools: &[Arc<dyn AgentTool>]) -> Option<Value> {
    let prompt = prompt.unwrap_or_default();
    if prompt.is_empty() && tools.is_empty() {
        return None;
    }
    let mut m = json!({"role":"system","content":prompt});
    if !tools.is_empty() {
        m["toolsAdded"] = declarations(tools).into();
    }
    m["timestamp"] = 0.into();
    Some(m)
}
fn items<'a>(v: &'a Value, k: &str) -> impl Iterator<Item = &'a Value> {
    v[k].as_array().into_iter().flatten()
}
fn replay_tools<'a>(messages: impl Iterator<Item = &'a Value>) -> IndexMap<String, Value> {
    let mut tools = IndexMap::new();
    for m in messages.filter(|m| m["role"] == "system") {
        for t in items(m, "toolsRemoved") {
            if let Some(name) = t["name"].as_str() {
                tools.shift_remove(name);
            }
        }
        for t in items(m, "toolsAdded") {
            if let Some(name) = t["name"].as_str() {
                tools.insert(name.to_owned(), t.clone());
            }
        }
    }
    tools
}
pub(crate) fn current_system(messages: &[AgentMessage]) -> Option<Value> {
    let mut parts = Vec::new();
    let mut sections = serde_json::Map::new();
    let mut stamp = None;
    for m in messages.iter().filter(|m| m["role"] == "system") {
        stamp = stamp.or_else(|| m.get("timestamp"));
        let text = m["content"].as_str().map(str::to_owned).unwrap_or_else(|| {
            items(m, "content")
                .filter(|b| b["type"] == "text")
                .filter_map(|b| b["text"].as_str())
                .collect::<Vec<_>>()
                .join("\n")
        });
        if !text.is_empty() {
            parts.push(text);
        }
        if let Some(fields) = m["sections"].as_object() {
            for (k, v) in fields {
                if v.is_null() {
                    sections.shift_remove(k);
                } else {
                    sections.insert(k.clone(), v.clone());
                }
            }
        }
    }
    let tools = replay_tools(messages.iter());
    if stamp.is_none() && tools.is_empty() {
        return None;
    }
    let mut m = json!({"role":"system","content":parts.join("\n\n")});
    if !sections.is_empty() {
        m["sections"] = sections.into();
        felan_json::order_keys(&mut m["sections"]);
    }
    if !tools.is_empty() {
        m["toolsAdded"] = tools.into_values().collect();
    }
    m["timestamp"] = stamp.cloned().unwrap_or_else(|| 0.into());
    Some(m)
}
pub(crate) fn system_prompt(messages: &[AgentMessage]) -> String {
    let Some(m) = current_system(messages) else {
        return String::new();
    };
    std::iter::once(&m["content"])
        .chain(
            m["sections"]
                .as_object()
                .into_iter()
                .flat_map(|o| o.values()),
        )
        .filter_map(Value::as_str)
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("\n\n")
}
fn declaration_key(v: &Value) -> String {
    let mut out =
        json!({"name":v["name"],"description":v["description"],"parameters":v["parameters"]});
    if let Some(c) = v.get("constrainedSampling") {
        out["constrainedSampling"] = c.clone();
    }
    felan_json::to_string(&out)
}
pub(crate) fn declare_changes(
    context: &AgentContext,
    mut pending: Vec<AgentMessage>,
    now: impl FnOnce() -> i64,
) -> Vec<AgentMessage> {
    let index = pending.iter().rposition(|m| m["role"] == "system");
    let previous = replay_tools(
        context.messages.iter().chain(
            pending
                .iter()
                .enumerate()
                .filter(|(i, _)| Some(*i) != index)
                .map(|(_, m)| m),
        ),
    );
    let current = declarations(&context.tools);
    let current_by_name: IndexMap<_, _> = current
        .iter()
        .map(|v| (v["name"].as_str().unwrap_or_default(), v))
        .collect();
    let removed: Vec<_> = previous
        .iter()
        .filter(|(name, v)| {
            current_by_name
                .get(name.as_str())
                .is_none_or(|t| declaration_key(t) != declaration_key(v))
        })
        .map(|(name, _)| json!({"name":name}))
        .collect();
    let added: Vec<_> = current
        .into_iter()
        .filter(|v| {
            previous
                .get(v["name"].as_str().unwrap_or_default())
                .is_none_or(|t| declaration_key(t) != declaration_key(v))
        })
        .collect();
    if added.is_empty()
        && removed.is_empty()
        && index.is_none_or(|i| {
            items(&pending[i], "toolsAdded").next().is_none()
                && items(&pending[i], "toolsRemoved").next().is_none()
        })
    {
        return pending;
    }
    let i = index.unwrap_or_else(|| {
        pending.insert(0, json!({"role":"system","content":"","timestamp":now()}));
        0
    });
    if let Some(m) = pending[i].as_object_mut() {
        m.shift_remove("toolsAdded");
        m.shift_remove("toolsRemoved");
        if !added.is_empty() {
            m.insert("toolsAdded".into(), added.into());
        }
        if !removed.is_empty() {
            m.insert("toolsRemoved".into(), removed.into());
        }
    }
    pending
}
