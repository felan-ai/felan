use crate::{
    Context,
    compat::{arr, entries, s},
};
use indexmap::IndexMap;
use serde_json::{Value, json};

pub fn text(v: &Value) -> String {
    v.as_str()
        .map(str::to_owned)
        .unwrap_or_else(|| parts(v, "text", "text").collect::<Vec<_>>().join("\n"))
}
pub(crate) fn parts<'a>(
    v: &'a Value,
    kind: &'a str,
    key: &'a str,
) -> impl Iterator<Item = &'a str> {
    arr(v)
        .iter()
        .filter(move |b| b["type"] == kind)
        .map(move |b| s(&b[key]))
}
pub fn system_text(v: &Value, later: bool) -> String {
    let mut all = vec![text(&v["content"])];
    for (k, val) in entries(&v["sections"]) {
        if later {
            all.push(if val.is_null() {
                format!("Removed system prompt section \"{k}\".")
            } else {
                format!("Updated system prompt section \"{k}\":\n\n{}", s(val))
            });
        } else if let Some(t) = val.as_str() {
            all.push(t.into())
        }
    }
    all.retain(|t| !t.is_empty());
    all.join("\n\n")
}
pub fn normalized(ctx: &Context) -> Result<Vec<Value>, String> {
    let mut out = vec![];
    let tools = ctx.tools.as_deref().unwrap_or_default();
    let prompt = ctx.system_prompt.as_deref().unwrap_or_default();
    if !tools.is_empty() || !prompt.is_empty() {
        let mut head = json!({"role":"system","content":prompt,"timestamp":0});
        if !tools.is_empty() {
            head["toolsAdded"] = json!(tools);
        }
        out.push(head);
    }
    for m in &ctx.messages {
        out.push(serde_json::to_value(m).map_err(|e| e.to_string())?);
    }
    for msg in &mut out {
        felan_json::order_keys(msg);
    }
    Ok(out)
}
pub fn tools_at<'a>(systems: impl Iterator<Item = &'a Value>) -> Vec<Value> {
    let mut tools = IndexMap::new();
    for m in systems {
        for t in arr(&m["toolsRemoved"]) {
            tools.shift_remove(s(&t["name"]));
        }
        for t in arr(&m["toolsAdded"]) {
            tools.insert(s(&t["name"]), t.clone());
        }
    }
    tools.into_values().collect()
}
pub fn estimate(msgs: &[Value]) -> f64 {
    fn len(t: &str) -> i64 {
        t.encode_utf16().count() as i64
    }
    fn tokens(n: i64) -> f64 {
        (n as f64 / 3.5).ceil()
    }
    let mut latest = i64::MIN;
    let mut total = 0.;
    for m in msgs {
        let ts = m["timestamp"].as_i64().unwrap_or(0);
        let prefix = ts >= latest;
        latest = latest.max(ts);
        let c = &m["content"];
        total += match s(&m["role"]) {
            "system" => {
                tokens(len(&system_text(m, false)))
                    + ["toolsAdded", "toolsRemoved"]
                        .into_iter()
                        .filter(|k| !arr(&m[k]).is_empty())
                        .map(|k| tokens(len(&felan_json::to_string(&m[k]))))
                        .sum::<f64>()
            }
            "assistant" => {
                let u = &m["usage"];
                let mut used = u["totalTokens"].as_f64().unwrap_or(0.);
                if used == 0. {
                    used = ["input", "output", "cacheRead", "cacheWrite"]
                        .iter()
                        .filter_map(|k| u[k].as_f64())
                        .sum();
                }
                if used > 0. && prefix && !matches!(s(&m["stopReason"]), "aborted" | "error") {
                    total = used;
                    continue;
                }
                tokens(
                    arr(c)
                        .iter()
                        .map(|b| match s(&b["type"]) {
                            "text" => len(s(&b["text"])),
                            "thinking" => len(s(&b["thinking"])),
                            _ => len(s(&b["name"])) + len(&felan_json::to_string(&b["arguments"])),
                        })
                        .sum(),
                )
            }
            _ => tokens(c.as_str().map(len).unwrap_or_else(|| {
                arr(c)
                    .iter()
                    .map(|b| {
                        if b["type"] == "text" {
                            len(s(&b["text"]))
                        } else {
                            4800
                        }
                    })
                    .sum()
            })),
        };
    }
    total
}
pub fn collapse(msgs: &[Value]) -> Vec<Value> {
    let systems = msgs.iter().filter(|m| m["role"] == "system");
    let mut out = Vec::new();
    if let Some(first) = systems.clone().next() {
        let mut head = json!({"role":"system","content":systems.clone().map(|m|text(&m["content"])).filter(|s|!s.is_empty()).collect::<Vec<_>>().join("\n\n"),"timestamp":first["timestamp"]});
        let mut sections = IndexMap::new();
        for m in systems.clone() {
            for (k, v) in entries(&m["sections"]) {
                if v.is_null() {
                    sections.shift_remove(k);
                } else {
                    sections.insert(k, v);
                }
            }
        }
        head["sections"] = json!(sections);
        head["toolsAdded"] = json!(tools_at(systems));
        out.push(head)
    }
    out.extend(msgs.iter().filter(|m| m["role"] != "system").cloned());
    out
}
