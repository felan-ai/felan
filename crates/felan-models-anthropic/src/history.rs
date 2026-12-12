use felan_models::Model;
pub(crate) use felan_models::transcript::{collapse, estimate, normalized, system_text, tools_at};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};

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
use crate::tools::{ToolBuilder, tool_name};
fn image(b: &Value) -> Value {
    json!({"type":"image","source":{"type":"base64","media_type":b["mimeType"],"data":b["data"]}})
}
fn assistant_blocks(m: &Value, claude_code_tool_names: bool, empty_signature: bool) -> Vec<Value> {
    arr(&m["content"]).iter().filter_map(|b| Some(match s(&b["type"]) {
        "text" if !s(&b["text"]).trim().is_empty()=>json!({"type":"text","text":b["text"]}),
        "thinking" if b["redacted"]==true=>{let mut v=json!({"type":"redacted_thinking"});if let Some(sig)=b.get("thinkingSignature"){v["data"]=sig.clone()} v},
        "thinking"=>{let text=s(&b["thinking"]);let sig=s(&b["thinkingSignature"]);if !sig.trim().is_empty(){json!({"type":"thinking","thinking":text,"signature":sig})}else if text.trim().is_empty(){return None}else if empty_signature{json!({"type":"thinking","thinking":text,"signature":""})}else{json!({"type":"text","text":text})}},
        "toolCall"=>json!({"type":"tool_use","id":b["id"],"name":tool_name(s(&b["name"]),claude_code_tool_names),"input":b["arguments"]}),
        _=>return None,
    })).collect()
}
pub(crate) fn reply(
    model: &Model,
    output: &felan_models::AssistantMessage,
    claude_code_tool_names: bool,
) -> Result<Vec<Value>, String> {
    let blocks = assistant_blocks(
        &serde_json::to_value(output).map_err(|e| e.to_string())?,
        claude_code_tool_names,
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
                        blocks.push(json!({"type":"tool_removal","tool":{"type":"tool_reference","name":tool_name(s(&r["name"]),tools.claude_code_tool_names)}}));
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
                    tools.claude_code_tool_names,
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
