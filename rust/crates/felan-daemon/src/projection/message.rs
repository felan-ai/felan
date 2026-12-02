use super::*;
use felan_protocol::MESSAGE_DISPLAY_KEY;
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

pub(crate) fn timestamp(text: &str) -> Option<i64> {
    OffsetDateTime::parse(text, &Rfc3339)
        .ok()
        .or_else(|| OffsetDateTime::parse(&format!("{text}T00:00:00Z"), &Rfc3339).ok())
        .map(|t| (t.unix_timestamp_nanos() / 1_000_000) as i64)
}
pub fn bounded_text(text: &str, bytes: usize) -> &str {
    &text[..text.floor_char_boundary(bytes.min(text.len()))]
}
pub fn tool_id(v: &Value) -> String {
    let id = s(v);
    if !id.is_empty() && id.len() <= limits::ID_BYTES {
        return id.into();
    }
    format!(
        "tool:{}",
        hex::encode(Sha256::digest(
            id.encode_utf16()
                .flat_map(u16::to_le_bytes)
                .collect::<Vec<_>>()
        ))
    )
}
pub fn tool_name(v: &Value) -> &str {
    let name = bounded_text(s(v), limits::COMMAND_BYTES);
    if name.is_empty() { "unknown" } else { name }
}
pub(crate) fn plain(v: &Value, depth: usize) -> Value {
    match v {
        Value::Array(_) | Value::Object(_) if depth >= limits::DEPTH - 8 => {
            json!("[Nested data omitted]")
        }
        Value::Array(a) => Value::Array(a.iter().map(|x| plain(x, depth + 1)).collect()),
        Value::Object(o) => Value::Object(
            o.iter()
                .filter(|(k, _)| *k != "__proto__")
                .map(|(k, x)| (k.clone(), plain(x, depth + 1)))
                .collect(),
        ),
        _ => v.clone(),
    }
}
fn copy(dst: &mut Value, src: &Value, keys: &[&str]) {
    for &key in keys {
        if let Some(v) = src.get(key) {
            dst[key] = v.clone()
        }
    }
}
pub(crate) fn display(m: &Value) -> Option<Value> {
    let d = match s(&m["role"]) {
        "assistant" => {
            let mut d = json!({"kind":"assistant"});
            copy(
                &mut d,
                m,
                &[
                    "timestamp",
                    "api",
                    "provider",
                    "model",
                    "stopReason",
                    "errorMessage",
                ],
            );
            let mut u = json!({});
            copy(
                &mut u,
                &m["usage"],
                &["input", "output", "cacheRead", "cacheWrite", "totalTokens"],
            );
            let mut c = json!({});
            copy(
                &mut c,
                &m["usage"]["cost"],
                &["input", "output", "cacheRead", "cacheWrite", "total"],
            );
            u["cost"] = c;
            d["usage"] = u;
            d
        }
        "toolResult" => json!({"kind":"tool","name":m["toolName"],"timestamp":m["timestamp"]}),
        _ => return None,
    };
    wire::parse_message_display(&d).ok()
}
pub(crate) fn result_text(raw: &Value) -> String {
    arr(&raw["content"])
        .iter()
        .filter(|p| p["type"] == "text")
        .filter_map(|p| p["text"].as_str())
        .collect::<Vec<_>>()
        .join("\n")
}
fn image(p: &Value) -> Value {
    let normalize = |s: &str| {
        if s == "image/jpg" {
            "image/jpeg".into()
        } else {
            s.to_owned()
        }
    };
    let mime = normalize(s(&p["mimeType"]));
    if !matches!(
        mime.as_str(),
        "image/png" | "image/jpeg" | "image/gif" | "image/webp"
    ) {
        return json!({"type":"text","text":"[Image omitted: unsupported format]"});
    }
    let cleaned = s(&p["data"]).replace(|c: char| c.is_whitespace() || c == '\u{feff}', "");
    let data = if let Some(uri) = cleaned.strip_prefix("data:") {
        uri.split_once(";base64,")
            .filter(|(t, _)| normalize(t) == mime)
            .map_or("", |(_, d)| d)
    } else {
        &cleaned
    };
    if data.is_empty() || wire::validate_base64(&json!(data), None).is_err() {
        json!({"type":"text","text":"[Image omitted: invalid data]"})
    } else {
        json!({"type":"image","mimeType":mime,"data":data})
    }
}
pub fn visible(e: &Value) -> bool {
    matches!(s(&e["type"]), "message" | "compaction" | "branch_summary")
        || e["type"] == "custom_message" && e["display"] == true
}
fn fallback(m: &Value) -> Value {
    let mut f = json!({});
    copy(
        &mut f,
        m,
        &["id", "entryId", "parentEntryId", "role", "timestamp"],
    );
    f["content"] = json!([{"type":"text","text":"[Message could not be displayed.]"}]);
    f
}
pub fn sanitize_message(mut m: Value, identity: &Value, d: Option<Value>) -> Value {
    let Some(parts) = m.get_mut("content").and_then(Value::as_array_mut) else {
        return fallback(identity);
    };
    for p in parts {
        match s(&p["type"]) {
            "tool_call" => {
                p["id"] = json!(tool_id(&p["id"]));
                p["name"] = json!(tool_name(&p["name"]))
            }
            "image" => *p = image(p),
            "tool_result" => p["id"] = json!(tool_id(&p["id"])),
            _ => {}
        }
    }
    m = plain(&m, 0);
    if let Some(d) = d {
        if !m["details"].is_object() {
            m["details"] = json!({});
        }
        m["details"][MESSAGE_DISPLAY_KEY] = d;
    }
    if m.get("customType").is_some() {
        m["customType"] = json!(tool_name(&m["customType"]));
    }
    if m["id"] != identity["id"] || m["entryId"] != identity["entryId"] {
        return fallback(identity);
    }
    wire::parse_named("MessageSchema", &m)
        .map(bound_message)
        .unwrap_or_else(|_| fallback(identity))
}
pub fn project_pi_message(e: &Value, id: &str, origin: Option<&Value>) -> Value {
    let raw = if e["type"] == "message" {
        &e["message"]
    } else {
        e
    };
    let role = match s(&e["type"]) {
        "message" => match s(&raw["role"]) {
            "toolResult" => "tool",
            x @ ("user" | "assistant" | "system" | "custom") => x,
            _ => "custom",
        },
        "custom_message" => "custom",
        _ => "system",
    };
    let mut m = json!({"id":id,"entryId":e["id"]});
    if e["parentId"].as_str().is_some_and(|s| !s.is_empty()) {
        m["parentEntryId"] = e["parentId"].clone();
    }
    m["role"] = json!(role);
    m["timestamp"] = json!(timestamp(s(&e["timestamp"])).unwrap_or_default().max(0));
    let ident = m.clone();
    if !raw.is_object() {
        return fallback(&ident);
    }
    let input = if matches!(s(&e["type"]), "compaction" | "branch_summary") {
        &e["summary"]
    } else {
        raw.get("content").unwrap_or(&raw["summary"])
    };
    if arr(input).iter().any(Value::is_null) {
        return fallback(&ident);
    }
    let mut content = Vec::new();
    if let Some(t) = input.as_str() {
        content.push(json!({"type":"text","text":t}));
    } else {
        for p in arr(input) {
            let item = match s(&p["type"]) {
                "text" => json!({"type":"text","text":p["text"]}),
                "thinking" => json!({"type":"thinking","text":p["thinking"]}),
                "image" => json!({"type":"image","mimeType":p["mimeType"],"data":p["data"]}),
                "toolCall" => {
                    let mut item = json!({"type":"tool_call","id":p["id"],"name":p["name"]});
                    copy(&mut item, p, &["arguments"]);
                    item
                }
                _ => continue,
            };
            content.push(item)
        }
    }
    if raw["role"] == "toolResult" {
        content.retain(|p| p["type"] == "image");
        let mut part = json!({"type":"tool_result","id":raw["toolCallId"],"text":result_text(raw),"isError":raw["isError"]});
        copy(&mut part, raw, &["details"]);
        content.insert(0, part)
    }
    m["content"] = Value::Array(content);
    if matches!(s(&e["type"]), "custom_message" | "message") {
        copy(&mut m, raw, &["customType"]);
    }
    if raw["role"] == "bashExecution" {
        m["customType"] = json!("bashExecution");
        m["content"] = json!([{"type":"text","text":raw["output"]}]);
        let mut d = json!({});
        copy(&mut d, raw, &["command"]);
        d["exitCode"] = raw["exitCode"].clone();
        copy(&mut d, raw, &["cancelled", "truncated"]);
        d["excludeFromContext"] = json!(raw["excludeFromContext"].as_bool().unwrap_or(false));
        if !s(&raw["fullOutputPath"]).is_empty() {
            d["fullOutputPath"] = raw["fullOutputPath"].clone()
        }
        m["details"] = d;
    } else if matches!(s(&e["type"]), "message" | "custom_message") {
        copy(&mut m, raw, &["details"])
    }
    if let Some(o) = origin {
        m["origin"] = o.clone()
    };
    sanitize_message(
        m,
        &ident,
        if e["type"] == "message" {
            display(raw)
        } else {
            None
        },
    )
}
fn encoded_char_bytes(c: char) -> usize {
    match c {
        '"' | '\\' | '\n' | '\r' | '\t' | '\x08' | '\x0c' => 2,
        '\x00'..='\x1f' => 6,
        _ => c.len_utf8(),
    }
}
pub(crate) fn encoded_prefix(t: &str, mut budget: usize) -> &str {
    for (i, c) in t.char_indices() {
        let cost = encoded_char_bytes(c);
        if cost > budget {
            return &t[..i];
        }
        budget -= cost;
    }
    t
}
fn message_prefix(text: &str, budget: usize) -> &str {
    // JSON.stringify escapes a lone high surrogate. Pi counts those six bytes at a UTF-16 midpoint.
    let mut low = 0;
    let mut high = text.encode_utf16().count();
    while low < high {
        let middle = (low + high).div_ceil(2);
        let mut units = 0;
        let mut bytes = 0;
        for c in text.chars() {
            if units == middle || bytes > budget {
                break;
            }
            units += c.len_utf16();
            if units > middle {
                bytes += 6;
                break;
            }
            bytes += encoded_char_bytes(c);
        }
        if bytes <= budget {
            low = middle
        } else {
            high = middle - 1
        }
    }
    let mut units = 0;
    for (i, c) in text.char_indices() {
        units += c.len_utf16();
        if units > low {
            return &text[..i];
        }
    }
    text
}
fn bound_message(mut msg: Value) -> Value {
    let cap = limits::PAGE_BYTES / 4;
    if size(&msg) <= cap {
        return msg;
    }
    let notice = "[Clipped for display; full content remains in the canonical transcript.]";
    let omitted = json!({"projectionNotice":notice});
    if size(&msg["details"]) > limits::STRUCTURED_BYTES {
        let mut d = omitted.clone();
        if let Some(v) = msg["details"]
            .get(MESSAGE_DISPLAY_KEY)
            .filter(|v| size(v) <= limits::STRUCTURED_BYTES / 2)
        {
            d[MESSAGE_DISPLAY_KEY] = v.clone()
        }
        msg["details"] = d;
    }
    let parts = std::mem::replace(&mut msg["content"], json!([]));
    let marker = json!({"type":"text","text":notice});
    let mut left = cap.saturating_sub(size(&msg) + size(&marker) + 2);
    let mut out = vec![];
    for mut p in parts.as_array().cloned().unwrap_or_default() {
        if left < 256 {
            break;
        }
        let k = match s(&p["type"]) {
            "tool_call" => "arguments",
            "tool_result" => "details",
            _ => "",
        };
        if !k.is_empty() && size(&p[k]) > limits::STRUCTURED_BYTES {
            p[k] = omitted.clone();
        }
        if size(&p) + 1 > left {
            match s(&p["type"]) {
                "text" | "thinking" | "tool_result" => {
                    let t = std::mem::replace(&mut p["text"], json!(""));
                    p["text"] = json!(message_prefix(s(&t), left.saturating_sub(size(&p) + 1)))
                }
                "tool_call" => p[k] = omitted.clone(),
                _ => p = json!({"type":"text","text":"[Image omitted from display.]"}),
            }
        }
        let n = size(&p) + 1;
        if n > left {
            break;
        }
        left -= n;
        out.push(p);
    }
    out.push(marker);
    msg["content"] = Value::Array(out);
    msg
}
