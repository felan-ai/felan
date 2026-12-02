use crate::tools::{convert_tools, grammar_property};
use felan_models::{Context, Model};
use indexmap::IndexMap;
use indexmap::IndexSet;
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
fn system_text(v: &Value, later: bool) -> String {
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
fn tools_at<'a>(systems: impl Iterator<Item = &'a Value>) -> Vec<Value> {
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
fn collapse(msgs: &[Value]) -> Vec<Value> {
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
fn base36(mut x: u32) -> String {
    let mut buf = vec![];
    loop {
        buf.push(char::from_digit(x % 36, 36).unwrap_or('0'));
        x /= 36;
        if x == 0 {
            break;
        }
    }
    buf.into_iter().rev().collect()
}
pub(crate) fn s(v: &Value) -> &str {
    v.as_str().unwrap_or("")
}
pub(crate) fn arr(v: &Value) -> &[Value] {
    v.as_array().map(Vec::as_slice).unwrap_or_default()
}
fn entries(v: &Value) -> impl Iterator<Item = (&String, &Value)> {
    v.as_object().into_iter().flatten()
}
fn short_hash(id: &str) -> String {
    let (mut h1, mut h2) = (0xdeadbeef_u32, 0x41c6ce57_u32);
    for ch in id.encode_utf16() {
        h1 = (h1 ^ u32::from(ch)).wrapping_mul(2654435761);
        h2 = (h2 ^ u32::from(ch)).wrapping_mul(1597334677);
    }
    let mix = |a: u32, b: u32| {
        (a ^ (a >> 16)).wrapping_mul(2246822507) ^ (b ^ (b >> 13)).wrapping_mul(3266489909)
    };
    h1 = mix(h1, h2);
    h2 = mix(h2, h1);
    format!("{}{}", base36(h2), base36(h1))
}
fn call_id(id: &str, model: &Model, foreign: bool) -> String {
    fn clean(part: &str) -> String {
        part.encode_utf16()
            .take(64)
            .map(|c| {
                u8::try_from(c)
                    .ok()
                    .filter(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
                    .map(char::from)
                    .unwrap_or('_')
            })
            .collect::<String>()
            .trim_end_matches('_')
            .into()
    }
    let mut parts = id.split('|');
    let call = parts.next().unwrap_or_default();
    let Some(item) = parts.next() else {
        return clean(id);
    };
    if !(matches!(
        model.provider.as_str(),
        "openai" | "openai-codex" | "opencode"
    ) || (model.api == crate::endpoint::AZURE && model.provider == "azure"))
    {
        return clean(id);
    }
    let mut item = if foreign {
        format!("fc_{}", short_hash(item))
    } else {
        clean(item)
    };
    if !item.starts_with("fc_") {
        item = clean(&format!("fc_{item}"));
    }
    format!("{}|{}", clean(call), item)
}
fn transform(msgs: Vec<Value>, model: &Model) -> Vec<Value> {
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
                    out.push(json!({"role":"toolResult","toolCallId":tc["id"],"toolName":tc["name"],"content":[{"type":"text","text":"No result provided"}]}));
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
                let foreign = m["provider"] != model.provider || m["api"] != model.api;
                let same = m["provider"] == model.provider
                    && m["api"] == model.api
                    && m["model"] == model.id;
                if let Some(blocks) = m["content"].as_array_mut() {
                    blocks.retain(|b| b["type"] != "thinking" || same);
                    for b in blocks.iter_mut().filter(|b| b["type"] == "toolCall") {
                        if !same {
                            let old = s(&b["id"]);
                            let id = call_id(old, model, foreign);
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
fn image(b: &Value) -> Value {
    json!({"type":"input_image","detail":"auto","image_url":format!("data:{};base64,{}",s(&b["mimeType"]),s(&b["data"]))})
}
fn assistant(
    m: &Value,
    model: &Model,
    index: usize,
    grammar: &HashMap<String, String>,
) -> Result<Vec<Value>, String> {
    let mut out = vec![];
    let same_api = m["provider"] == model.provider && m["api"] == model.api;
    let same = same_api && m["model"] == model.id;
    let mut n = 0;
    for b in arr(&m["content"]) {
        match s(&b["type"]) {
            "thinking" if same => {
                if let Some(sig) = b["thinkingSignature"].as_str().filter(|s| !s.is_empty()) {
                    out.push(
                        felan_json::parse(sig)
                            .map_err(|e| crate::arguments::format_syntax_error(sig, &e))?,
                    );
                }
            }
            "text" => {
                let sig = b["textSignature"].as_str().filter(|_| same);
                let parsed = sig
                    .filter(|s| s.starts_with('{'))
                    .and_then(|s| felan_json::parse(s).ok())
                    .filter(|v| v["v"] == 1 && v["id"].is_string());
                let id = parsed
                    .as_ref()
                    .and_then(|v| v["id"].as_str())
                    .or(sig)
                    .filter(|s| !s.is_empty())
                    .map(|s| {
                        if s.encode_utf16().count() > 64 {
                            format!("msg_{}", short_hash(s))
                        } else {
                            s.into()
                        }
                    })
                    .unwrap_or_else(|| {
                        if n == 0 {
                            format!("msg_pi_{index}")
                        } else {
                            format!("msg_pi_{index}_{n}")
                        }
                    });
                n += 1;
                let mut item = json!({"type":"message","role":"assistant","content":[{"type":"output_text","text":b["text"],"annotations":[]}],"status":"completed","id":id});
                if let Some(phase) = parsed
                    .as_ref()
                    .and_then(|v| v["phase"].as_str())
                    .filter(|p| matches!(*p, "commentary" | "final_answer"))
                {
                    item["phase"] = phase.into();
                }
                out.push(item);
            }
            "toolCall" => {
                let mut split = s(&b["id"]).split('|');
                let call = split.next().unwrap_or_default();
                let name = s(&b["name"]);
                let prop = grammar.get(name);
                let mut item =
                    json!({"type":if prop.is_some(){"custom_tool_call"}else{"function_call"}});
                if let Some(id) = split.next().filter(|id| {
                    !(same_api && !same)
                        && id.starts_with(if prop.is_some() { "ctc_" } else { "fc_" })
                }) {
                    item["id"] = id.into();
                }
                item["call_id"] = call.into();
                item["name"] = name.into();
                item["status"] = "completed".into();
                if same && let Some(v) = b.get("namespace") {
                    item["namespace"] = v.clone();
                }
                if let Some(k) = prop {
                    item["input"]=b["arguments"][k].as_str().ok_or_else(||format!("Grammar tool call \"{name}\" requires argument \"{k}\" to be a string."))?.into();
                } else {
                    item["arguments"] = felan_json::to_string(&b["arguments"]).into();
                }
                out.push(item);
            }
            _ => {}
        }
    }
    Ok(out)
}
pub(crate) fn continuation_items(
    model: &Model,
    output: &felan_models::AssistantMessage,
    grammar: &HashMap<String, String>,
) -> Result<Vec<Value>, String> {
    assistant(
        &serde_json::to_value(output).map_err(|e| e.to_string())?,
        model,
        0,
        grammar,
    )
}
pub(crate) struct Prompt {
    pub input: Vec<Value>,
    pub tools: Vec<Value>,
    pub baseline: Option<String>,
    pub grammar: HashMap<String, String>,
}
pub(crate) fn prompt(
    msgs: Vec<Value>,
    m: &Model,
    c: &Value,
    effort: Option<&str>,
) -> Result<Prompt, String> {
    let codex = m.api == crate::endpoint::CODEX;
    let mid = c["supportsMidConvoSystemMessages"] == true;
    let msgs = if mid { msgs } else { collapse(&msgs) };
    let systems = msgs.iter().filter(|m| m["role"] == "system");
    let changes = mid && c["supportsAdditionalTools"] == true;
    let additions = !changes && c["supportsToolSearch"] == true;
    let mut folded = if changes { 0 } else { systems.clone().count() };
    let mut seen = HashMap::new();
    if additions {
        folded = usize::from(msgs.first().is_some_and(|m| m["role"] == "system"));
    }
    for (i, m) in systems.clone().enumerate() {
        if additions && !arr(&m["toolsRemoved"]).is_empty() {
            folded = i + 1;
        }
        for t in arr(&m["toolsAdded"]) {
            if seen.insert(s(&t["name"]), t).is_some() && additions {
                folded = i + 1;
            }
        }
    }
    let mut grammar = HashMap::new();
    for (k, t) in seen {
        if let Some(p) = grammar_property(t, c)? {
            grammar.insert(k.to_owned(), p);
        }
    }
    let tools = convert_tools(&tools_at(systems.take(folded)), c, codex, false)?;
    let role = if m.reasoning && c["supportsDeveloperRole"] != false {
        "developer"
    } else {
        "system"
    };
    let mut out = vec![];
    let mut index = 0;
    let mut si = 0;
    let mut declared = false;
    let mut unavailable = IndexSet::new();
    let mut baseline = None;
    let mut previous = None;
    let mut update = |out: &mut Vec<Value>, level: &str| {
        if codex {
            if previous.as_deref() == Some(level) {
                return;
            }
            previous = Some(level.to_owned());
            if baseline.is_none() {
                baseline = Some(level.to_owned());
                return;
            }
        }
        out.push(json!({"type":"configuration_update","reasoning":{"effort":level}}));
    };
    for (source, msg) in transform(msgs, m).iter().enumerate() {
        let leading = source == 0 && msg["role"] == "system";
        let content = &msg["content"];
        match s(&msg["role"]) {
            "system" => {
                let anchored = si >= folded;
                si += 1;
                let mut text = system_text(msg, !leading);
                if anchored {
                    let added = arr(&msg["toolsAdded"]);
                    let names = added.iter().map(|t| s(&t["name"])).collect::<Vec<_>>();
                    for n in &names {
                        unavailable.shift_remove(*n);
                    }
                    if !added.is_empty() {
                        let defs = convert_tools(added, c, codex, additions)?;
                        if changes {
                            if declared {
                                let mut notice="This is an incremental tools update. Previously declared tools remain available unless explicitly marked unavailable. A tool declared again here is available again, and its latest definition replaces the earlier one.".to_owned();
                                if !unavailable.is_empty() {
                                    notice.push_str(&format!(
                                        "\nStill unavailable: {}.",
                                        unavailable
                                            .iter()
                                            .cloned()
                                            .collect::<Vec<String>>()
                                            .join(", ")
                                    ));
                                }
                                out.push(json!({"role":role,"content":notice}));
                            }
                            declared = true;
                            out.push(
                                json!({"type":"additional_tools","role":"developer","tools":defs}),
                            );
                        } else if additions {
                            let id = format!(
                                "pi_tool_load_{}",
                                short_hash(&format!("system:{index}:{}", names.join(",")))
                            );
                            out.push(json!({"type":"tool_search_call","call_id":id,"execution":"client","status":"completed","arguments":{"query":names.join(" "),"limit":names.len()}}));
                            out.push(json!({"type":"tool_search_output","call_id":id,"execution":"client","status":"completed","tools":defs}));
                        }
                    }
                    let removed = arr(&msg["toolsRemoved"])
                        .iter()
                        .map(|t| s(&t["name"]))
                        .filter(|n| !names.contains(n))
                        .collect::<Vec<_>>();
                    if !removed.is_empty() {
                        if !text.is_empty() {
                            text.push_str("\n\n");
                        }
                        text.push_str(
                            "The following tools are no longer available. Do not call them:",
                        );
                        for n in removed {
                            text.push_str("\n- ");
                            text.push_str(n);
                            unavailable.insert(n.to_owned());
                        }
                    }
                }
                if !text.is_empty() {
                    out.push(json!({"role":role,"content":text}));
                }
            }
            "assistant" => {
                let items = assistant(msg, m, index, &grammar)?;
                if items.is_empty() {
                    continue;
                }
                if effort.is_some()
                    && msg["model"] == m.id
                    && msg["api"] == m.api
                    && msg["provider"] == m.provider
                    && let Some(e) = msg["providerThinkingLevel"].as_str()
                {
                    update(&mut out, e);
                }
                out.extend(items);
            }
            "user" => {
                let parts = if let Some(t) = content.as_str() {
                    vec![json!({"type":"input_text","text":t})]
                } else {
                    arr(content)
                        .iter()
                        .map(|b| {
                            if b["type"] == "text" {
                                json!({"type":"input_text","text":b["text"]})
                            } else {
                                image(b)
                            }
                        })
                        .collect()
                };
                if parts.is_empty() {
                    continue;
                }
                out.push(json!({"role":"user","content":parts}));
            }
            "toolResult" => {
                let text = text(content);
                let images = arr(content)
                    .iter()
                    .filter(|b| b["type"] == "image")
                    .map(image)
                    .collect::<Vec<_>>();
                let val = if images.is_empty() || !m.input.iter().any(|i| i == "image") {
                    json!(if !text.trim().is_empty() {
                        &text
                    } else if images.is_empty() {
                        "(no tool output)"
                    } else {
                        "(see attached image)"
                    })
                } else {
                    let mut parts = vec![];
                    if !text.trim().is_empty() {
                        parts.push(json!({"type":"input_text","text":text}));
                    }
                    parts.extend(images);
                    json!(parts)
                };
                out.push(json!({"type":if grammar.contains_key(s(&msg["toolName"])){"custom_tool_call_output"}else{"function_call_output"},"call_id":s(&msg["toolCallId"]).split('|').next(),"output":val}));
            }
            _ => {}
        }
        if !leading {
            index += 1;
        }
    }
    if let Some(e) = effort {
        update(&mut out, e);
    }
    Ok(Prompt {
        input: out,
        tools,
        baseline,
        grammar,
    })
}
