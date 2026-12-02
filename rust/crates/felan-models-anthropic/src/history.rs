use felan_models::{Context, Model};
use indexmap::IndexMap;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};

fn text(v: &Value) -> String {
    v.as_str()
        .map(str::to_owned)
        .unwrap_or_else(|| parts(v, "text", "text").collect::<Vec<_>>().join("\n"))
}
fn parts<'a>(v: &'a Value, kind: &'a str, key: &'a str) -> impl Iterator<Item = &'a str> {
    arr(v)
        .iter()
        .filter(move |b| b["type"] == kind)
        .map(move |b| s(&b[key]))
}
pub(crate) fn system_text(v: &Value, later: bool) -> String {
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
pub(crate) fn normalized(ctx: &Context) -> Result<Vec<Value>, String> {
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
pub(crate) fn tools_at<'a>(systems: impl Iterator<Item = &'a Value>) -> Vec<Value> {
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
pub(crate) fn estimate(msgs: &[Value]) -> f64 {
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
pub(crate) fn collapse(msgs: &[Value]) -> Vec<Value> {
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
pub(crate) fn transform(msgs: Vec<Value>, model: &Model) -> Vec<Value> {
    let mut ids = HashMap::new();
    let mut out = vec![];
    let mut held = vec![];
    let mut pending: Vec<Value> = vec![];
    let mut results: HashSet<String> = HashSet::new();
    let vision = model.input.iter().any(|i| i == "image");
    for mut m in msgs.into_iter().chain([Value::Null]) {
        let role = s(&m["role"]).to_owned();
        if matches!(role.as_str(), "assistant" | "user" | "") {
            for tc in pending.drain(..) {
                if !results.contains(s(&tc["id"])) {
                    out.push(json!({"role":"toolResult","toolCallId":tc["id"],"toolName":tc["name"],"content":[{"type":"text","text":"No result provided"}],"isError":true}));
                }
            }
            results.clear();
            out.append(&mut held);
        }
        if m.is_null() {
            break;
        }
        if !vision
            && matches!(role.as_str(), "user" | "toolResult")
            && let Some(blocks) = m["content"].as_array_mut()
        {
            let label = if role == "user" {
                "(image omitted: model does not support images)"
            } else {
                "(tool image omitted: model does not support images)"
            };
            let mut prev = false;
            blocks.retain_mut(|b| {
                if b["type"] == "image" {
                    *b = json!({"type":"text","text":label});
                    let keep = !prev;
                    prev = true;
                    keep
                } else {
                    prev = b["text"] == label;
                    true
                }
            });
        }
        match role.as_str() {
            "assistant" => {
                let skipped = matches!(s(&m["stopReason"]), "aborted" | "error");
                let same = m["provider"] == model.provider
                    && m["api"] == model.api
                    && m["model"] == model.id;
                if let Some(blocks) = m["content"].as_array_mut() {
                    blocks.retain(|b| b["type"] != "thinking" || same);
                    for b in blocks.iter_mut().filter(|b| b["type"] == "toolCall") {
                        if !same {
                            let old = s(&b["id"]);
                            let id = call_id(old);
                            ids.insert(old.to_owned(), id.clone());
                            b["id"] = id.into();
                            if let Some(o) = b.as_object_mut() {
                                o.shift_remove("thoughtSignature");
                            }
                        }
                        if !skipped {
                            pending.push(b.clone());
                        }
                    }
                }
                if skipped {
                    continue;
                }
            }
            "toolResult" => {
                if let Some(id) = ids.get(s(&m["toolCallId"])) {
                    m["toolCallId"] = json!(id);
                }
                results.insert(s(&m["toolCallId"]).into());
            }
            "system" if !pending.is_empty() => {
                held.push(m);
                continue;
            }
            _ => {}
        }
        out.push(m);
    }
    out
}

fn call_id(s: &str) -> String {
    s.encode_utf16()
        .take(64)
        .map(|ch| {
            u8::try_from(ch)
                .ok()
                .filter(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
                .map(char::from)
                .unwrap_or('_')
        })
        .collect()
}
pub(crate) fn s(v: &Value) -> &str {
    v.as_str().unwrap_or_default()
}
pub(crate) fn arr(v: &Value) -> &[Value] {
    v.as_array().map(Vec::as_slice).unwrap_or_default()
}
fn entries(v: &Value) -> impl Iterator<Item = (&String, &Value)> {
    v.as_object().into_iter().flatten()
}
use crate::tools::{ToolBuilder, tool_name};
fn image(b: &Value) -> Value {
    json!({"type":"image","source":{"type":"base64","media_type":b["mimeType"],"data":b["data"]}})
}
fn assistant_blocks(m: &Value, oauth: bool, empty_signature: bool) -> Vec<Value> {
    arr(&m["content"]).iter().filter_map(|b| Some(match s(&b["type"]) {
        "text" if !s(&b["text"]).trim().is_empty()=>json!({"type":"text","text":b["text"]}),
        "thinking" if b["redacted"]==true=>{let mut v=json!({"type":"redacted_thinking"});if let Some(sig)=b.get("thinkingSignature"){v["data"]=sig.clone()} v},
        "thinking"=>{let text=s(&b["thinking"]);let sig=s(&b["thinkingSignature"]);if !sig.trim().is_empty(){json!({"type":"thinking","thinking":text,"signature":sig})}else if text.trim().is_empty(){return None}else if empty_signature{json!({"type":"thinking","thinking":text,"signature":""})}else{json!({"type":"text","text":text})}},
        "toolCall"=>json!({"type":"tool_use","id":b["id"],"name":tool_name(s(&b["name"]),oauth),"input":b["arguments"]}),
        _=>return None,
    })).collect()
}
pub(crate) fn reply(
    model: &Model,
    output: &felan_models::AssistantMessage,
    oauth: bool,
) -> Result<Vec<Value>, String> {
    let blocks = assistant_blocks(
        &serde_json::to_value(output).map_err(|e| e.to_string())?,
        oauth,
        crate::flag(model, "allowEmptySignature", false),
    );
    Ok(if blocks.is_empty() {
        vec![]
    } else {
        vec![json!({"role":"assistant","content":blocks})]
    })
}
fn tool_result(m: &Value, suffix: &mut Vec<Value>) -> Value {
    let content = arr(&m["content"]);
    let has_images = content.iter().any(|b| b["type"] == "image");
    let content = if !has_images {
        json!(
            content
                .iter()
                .map(|b| s(&b["text"]))
                .collect::<Vec<_>>()
                .join("\n")
        )
    } else if m["isError"] == true {
        suffix.push(json!({"type":"text","text":format!("Images from the error result of tool call {} ({}):",s(&m["toolCallId"]),s(&m["toolName"]))}));
        let mut lines = vec![];
        let placeholder = "(image attached after the tool results)";
        for b in content {
            if b["type"] == "image" {
                suffix.push(image(b));
                if lines.last() != Some(&placeholder) {
                    lines.push(placeholder);
                }
            } else {
                lines.push(s(&b["text"]));
            }
        }
        json!(lines.join("\n"))
    } else {
        let mut blocks = vec![];
        if !content.iter().any(|b| b["type"] == "text") {
            blocks.push(json!({"type":"text","text":"(see attached image)"}));
        }
        blocks.extend(content.iter().map(|b| {
            if b["type"] == "text" {
                json!({"type":"text","text":b["text"]})
            } else {
                image(b)
            }
        }));
        json!(blocks)
    };
    json!({"type":"tool_result","tool_use_id":m["toolCallId"],"content":content,"is_error":m["isError"]})
}
pub(crate) fn convert(
    msgs: &[Value],
    model: &Model,
    tools: &mut ToolBuilder,
    native: bool,
    active_effort: Option<&str>,
    cache: Option<&Value>,
) -> Result<Vec<Value>, String> {
    let mut out = vec![];
    let mut pending = vec![];
    let mut iter = msgs.iter().peekable();
    while let Some(m) = iter.next() {
        match s(&m["role"]) {
            "system" => {
                let mut blocks = vec![];
                let text = system_text(m, true);
                if !text.is_empty() {
                    blocks.push(json!({"type":"text","text":text}));
                }
                if native {
                    let added = arr(&m["toolsAdded"]);
                    for r in arr(&m["toolsRemoved"])
                        .iter()
                        .filter(|r| !added.iter().any(|a| a["name"] == r["name"]))
                    {
                        blocks.push(json!({"type":"tool_removal","tool":{"type":"tool_reference","name":tool_name(s(&r["name"]),tools.oauth)}}));
                    }
                    for def in tools.convert(added, None)? {
                        blocks.push(json!({"type":"tool_addition","tool":{"type":"tool_definition","definition":def}}));
                    }
                }
                if !blocks.is_empty() {
                    pending.push(json!({"role":"system","content":blocks}));
                }
            }
            "user" => {
                let c = &m["content"];
                let content = if let Some(s) = c.as_str() {
                    if s.trim().is_empty() {
                        continue;
                    }
                    c.clone()
                } else {
                    let blocks = arr(c)
                        .iter()
                        .filter_map(|b| {
                            if b["type"] == "text" {
                                (!s(&b["text"]).trim().is_empty())
                                    .then(|| json!({"type":"text","text":b["text"]}))
                            } else {
                                Some(image(b))
                            }
                        })
                        .collect::<Vec<_>>();
                    if blocks.is_empty() {
                        continue;
                    }
                    json!(blocks)
                };
                out.push(json!({"role":"user","content":content}));
            }
            "assistant" => {
                let blocks = assistant_blocks(
                    m,
                    tools.oauth,
                    crate::flag(model, "allowEmptySignature", false),
                );
                if !blocks.is_empty() {
                    out.append(&mut pending);
                    let level = s(&m["providerThinkingLevel"]);
                    if active_effort.is_some()
                        && m["api"] == "anthropic-messages"
                        && m["provider"] == model.provider
                        && matches!(level, "low" | "medium" | "high" | "xhigh" | "max")
                    {
                        out.push(
                            json!({"role":"system","content":[],"output_config":{"effort":level}}),
                        );
                    }
                    out.push(json!({"role":"assistant","content":blocks}));
                }
            }
            "toolResult" => {
                let mut suffix = vec![];
                let mut results = vec![tool_result(m, &mut suffix)];
                while let Some(m) = iter.next_if(|m| m["role"] == "toolResult") {
                    results.push(tool_result(m, &mut suffix));
                }
                results.append(&mut suffix);
                out.push(json!({"role":"user","content":results}));
            }
            _ => {}
        }
    }
    out.append(&mut pending);
    if let Some(cache) = cache
        && let Some(m) = out.last_mut().filter(|m| m["role"] != "assistant")
    {
        if m["content"].is_string() {
            m["content"] = json!([{"type":"text","text":m["content"],"cache_control":cache}]);
        } else if let Some(b) = m["content"].as_array_mut().and_then(|a| a.last_mut()) {
            b["cache_control"] = cache.clone();
        }
    }
    if let Some(effort) = active_effort {
        out.push(json!({"role":"system","content":[],"output_config":{"effort":effort}}));
    }
    Ok(out)
}
