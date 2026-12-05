use crate::transcript::{collapse, parts, system_text, text, tools_at};
pub(crate) use crate::transcript::{estimate, normalized};
use crate::{
    Model,
    compat::{arr, s, valid_detail},
    tools::{convert_tools, grammar_property},
};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};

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
fn call_id(id: &str, model: &Model) -> String {
    let Some((a, b)) = id.split_once('|') else {
        return if model.provider == "openai" {
            String::from_utf16_lossy(&id.encode_utf16().take(40).collect::<Vec<_>>())
        } else {
            id.into()
        };
    };
    let clean = |t: &str| {
        t.encode_utf16()
            .map(|c| {
                u8::try_from(c)
                    .ok()
                    .filter(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
                    .map(char::from)
                    .unwrap_or('_')
            })
            .collect::<String>()
    };
    let a = clean(a);
    let both = if b.is_empty() {
        a.clone()
    } else {
        format!("{a}_{}", clean(b))
    };
    if both.len() <= 40 {
        return both;
    }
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
    let hash = format!("{}{}", base36(h2), base36(h1));
    let hash = &hash[..8.min(hash.len())];
    format!("{}_{hash}", &a[..a.len().min(39 - hash.len())])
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
                let same = m["provider"] == model.provider
                    && m["api"] == model.api
                    && m["model"] == model.id;
                if let Some(blocks) = m["content"].as_array_mut() {
                    blocks.retain(|b| b["type"] != "thinking" || same);
                    for b in blocks.iter_mut().filter(|b| b["type"] == "toolCall") {
                        if !same {
                            let old = s(&b["id"]);
                            let id = call_id(old, model);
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
    json!({"type":"image_url","image_url":{"url":format!("data:{};base64,{}",s(&b["mimeType"]),s(&b["data"]))}})
}
fn assistant(
    m: &Value,
    model: &Model,
    c: &Value,
    grammar: &HashMap<String, String>,
) -> Result<Option<Value>, String> {
    let mut a = json!({"role":"assistant","content":if c["requiresAssistantAfterToolResult"]==true||c["requiresNonNullAssistantContent"]==true{json!("")}else{Value::Null}});
    let content = &m["content"];
    let texts = parts(content, "text", "text")
        .filter(|s| !s.trim().is_empty())
        .collect::<Vec<_>>();
    let thinking = parts(content, "thinking", "thinking")
        .filter(|s| !s.trim().is_empty())
        .collect::<Vec<_>>();
    let mut details = None;
    let mut legacy = vec![];
    let mut opaque = None;
    let mut first_field = None;
    let mut calls = vec![];
    let mut saw_text = false;
    for b in arr(content) {
        if b["type"] == "thinking" {
            let sig = s(&b["thinkingSignature"]);
            if let Ok(val) = felan_json::parse(sig) {
                if val.is_array() && !arr(&val).is_empty() && arr(&val).iter().all(valid_detail) {
                    details.get_or_insert(val);
                } else if !s(&val["reasoning_opaque"]).is_empty()
                    && (val.get("field").is_none()
                        || matches!(
                            s(&val["field"]),
                            "reasoning" | "reasoning_text" | "reasoning_content"
                        ))
                {
                    opaque = Some(val);
                }
            }
            if !saw_text && !s(&b["thinking"]).trim().is_empty() {
                saw_text = true;
                if matches!(sig, "reasoning" | "reasoning_text" | "reasoning_content") {
                    first_field = Some(sig);
                }
            }
        } else if b["type"] == "toolCall" {
            if let Ok(d) = felan_json::parse(s(&b["thoughtSignature"]))
                && d["type"] == "reasoning.encrypted"
                && valid_detail(&d)
                && !s(&d["id"]).is_empty()
                && !s(&d["data"]).is_empty()
            {
                legacy.push(d)
            }
            let name = s(&b["name"]);
            let call = if let Some(key) = grammar.get(name) {
                let input = b["arguments"][key].as_str().ok_or_else(|| {
                    format!(
                        "Grammar tool call \"{name}\" requires argument \"{key}\" to be a string."
                    )
                })?;
                json!({"id":b["id"], "type":"custom", "custom":{"name":name,"input":input}})
            } else {
                json!({"id":b["id"], "type":"function", "function":{"name":name,"arguments":felan_json::to_string(&b["arguments"])}})
            };
            calls.push(call);
        }
    }
    if details.is_none() && !legacy.is_empty() {
        details = Some(json!(legacy));
    }
    if !thinking.is_empty() && c["requiresThinkingAsText"] == true {
        let mut p = vec![json!({"type":"text","text":thinking.join("\n\n")})];
        p.extend(texts.iter().map(|t| json!({"type":"text","text":t})));
        a["content"] = p.into();
    } else {
        if !texts.is_empty() {
            a["content"] = texts.concat().into();
        }
        let field = if let Some(o) = &opaque {
            o["field"].as_str()
        } else {
            first_field
        };
        if !thinking.is_empty()
            && details.is_none()
            && let Some(f) = field
        {
            a[if model.provider == "opencode-go" && f == "reasoning" {
                "reasoning_content"
            } else {
                f
            }] = thinking.join("\n").into();
        }
    }
    if !calls.is_empty() {
        a["tool_calls"] = calls.into();
    }
    if let Some(d) = details {
        a["reasoning_details"] = d
    } else if let Some(o) = opaque {
        a["reasoning_opaque"] = o["reasoning_opaque"].clone();
    }
    if model.reasoning
        && c["requiresReasoningContentOnAssistantMessages"] == true
        && a.get("reasoning_content").is_none()
    {
        a["reasoning_content"] = json!("");
    }
    Ok(
        (!s(&a["content"]).is_empty() || a["content"].is_array() || a["tool_calls"].is_array())
            .then_some(a),
    )
}
pub(crate) struct History {
    pub messages: Vec<Value>,
    pub tools: Vec<Value>,
    pub has_tools: bool,
}
pub(crate) fn resolved(msgs: Vec<Value>, c: &Value) -> Vec<Value> {
    if c["supportsMidConvoSystemMessages"] == true {
        msgs
    } else {
        collapse(&msgs)
    }
}
pub(crate) fn convert(msgs: Vec<Value>, model: &Model, c: &Value) -> Result<History, String> {
    let msgs = resolved(msgs, c);
    let systems: Vec<_> = msgs.iter().filter(|m| m["role"] == "system").collect();
    let mut folded = systems.len();
    let mut grammar = HashMap::new();
    let mut declared = HashSet::new();
    if c["supportsMidConvoToolAdditions"] == true && c["supportsMidConvoSystemMessages"] == true {
        folded = usize::from(msgs.first().is_some_and(|m| m["role"] == "system"));
        for (i, m) in systems.iter().enumerate() {
            if !arr(&m["toolsRemoved"]).is_empty() {
                folded = i + 1;
            }
            for t in arr(&m["toolsAdded"]) {
                if !declared.insert(s(&t["name"])) {
                    folded = i + 1;
                }
            }
        }
    }
    for m in &systems {
        for t in arr(&m["toolsAdded"]) {
            if let Some(g) = grammar_property(t, c)? {
                grammar.insert(s(&t["name"]).into(), g);
            }
        }
    }
    let tools = convert_tools(&tools_at(systems.into_iter().take(folded)), c)?;
    let has_tools = msgs.iter().any(|m| {
        m["role"] == "toolResult"
            || m["role"] == "assistant"
                && arr(&m["content"]).iter().any(|b| b["type"] == "toolCall")
    });
    let msgs = transform(msgs, model);
    let mut out = vec![];
    let mut last = "";
    let mut si = 0;
    let mut i = 0;
    let bridge = || json!({"role":"assistant","content":"I have processed the tool results."});
    while i < msgs.len() {
        let m = &msgs[i];
        let role = s(&m["role"]);
        if role == "user" && last == "toolResult" && c["requiresAssistantAfterToolResult"] == true {
            out.push(bridge());
        }
        match role {
            "system" => {
                if si >= folded && !arr(&m["toolsAdded"]).is_empty() {
                    out.push(
                        json!({"role":"system","tools":convert_tools(arr(&m["toolsAdded"]),c)?}),
                    );
                }
                si += 1;
                let t = system_text(m, i > 0);
                if !t.is_empty() {
                    out.push(json!({"role":if model.reasoning&&c["supportsDeveloperRole"]==true{"developer"}else{"system"},"content":t}));
                }
            }
            "user" => {
                let content = if m["content"].is_string() {
                    m["content"].clone()
                } else {
                    let p = arr(&m["content"])
                        .iter()
                        .filter(|b| b["type"] != "text" || !s(&b["text"]).is_empty())
                        .map(|b| {
                            if b["type"] == "text" {
                                json!({"type":"text","text":b["text"]})
                            } else {
                                image(b)
                            }
                        })
                        .collect::<Vec<_>>();
                    if p.is_empty() {
                        i += 1;
                        continue;
                    }
                    p.into()
                };
                out.push(json!({"role":"user","content":content}));
            }
            "assistant" => {
                if let Some(a) = assistant(m, model, c, &grammar)? {
                    out.push(a)
                } else {
                    i += 1;
                    continue;
                }
            }
            "toolResult" => {
                let mut images = vec![];
                while i < msgs.len() && msgs[i]["role"] == "toolResult" {
                    let r = &msgs[i];
                    let t = text(&r["content"]);
                    let has_image = arr(&r["content"]).iter().any(|b| b["type"] == "image");
                    let mut o = json!({"role":"tool","content":if !t.trim().is_empty(){t.as_str()}else if has_image{"(see attached image)"}else{"(no tool output)"},"tool_call_id":r["toolCallId"]});
                    if c["requiresToolResultName"] == true && !s(&r["toolName"]).is_empty() {
                        o["name"] = r["toolName"].clone();
                    }
                    out.push(o);
                    images.extend(
                        arr(&r["content"])
                            .iter()
                            .filter(|b| b["type"] == "image")
                            .map(image),
                    );
                    i += 1;
                }
                last = "toolResult";
                if !images.is_empty() {
                    if c["requiresAssistantAfterToolResult"] == true {
                        out.push(bridge());
                    }
                    images.insert(
                        0,
                        json!({"type":"text","text":"Attached image(s) from tool result:"}),
                    );
                    out.push(json!({"role":"user","content":images}));
                    last = "user";
                }
                continue;
            }
            _ => {}
        }
        last = role;
        i += 1;
    }
    Ok(History {
        messages: out,
        tools,
        has_tools,
    })
}
