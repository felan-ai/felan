use felan_models::{ContentBlock, Context, InputContent, Message};
use indexmap::IndexMap;
use serde_json::{Value, json};

pub fn normalize(mut c: Context) -> Context {
    let mut sections = IndexMap::new();
    let mut tools = IndexMap::new();
    let mut parts = vec![];
    let mut has_system = false;
    c.messages.retain(|m| {
        let Message::System(s) = m else {
            return true;
        };
        has_system = true;
        let text = match &s.content {
            InputContent::Text(t) => t.clone(),
            InputContent::Blocks(bs) => bs
                .iter()
                .filter_map(|b| {
                    if let ContentBlock::Text { text, .. } = b {
                        Some(text.as_str())
                    } else {
                        None
                    }
                })
                .collect::<Vec<_>>()
                .join("\n"),
        };
        if !text.is_empty() {
            parts.push(text);
        }
        for (key, v) in s.sections.iter().flatten() {
            if let Some(v) = v {
                sections.insert(key.clone(), v.clone());
            } else {
                sections.shift_remove(key);
            }
        }
        for t in s.tools_removed.iter().flatten() {
            tools.shift_remove(&t.name);
        }
        for t in s.tools_added.iter().flatten() {
            tools.insert(t.name.clone(), t.clone());
        }
        false
    });
    if has_system {
        let order = [
            "preamble",
            "tools",
            "rules",
            "docs",
            "addendum",
            "project_context",
            "skills",
            "cwd",
        ];
        sections
            .sort_by_cached_key(|k, _| order.iter().position(|v| v == k).unwrap_or(order.len()));
        parts.extend(sections.into_values().filter(|v| !v.is_empty()));
        c.system_prompt = (!parts.is_empty()).then(|| parts.join("\n\n"));
        c.tools = (!tools.is_empty()).then(|| tools.into_values().collect());
    }
    c
}
pub fn prior(c: &Context) -> usize {
    c.messages
        .iter()
        .rposition(|m| !matches!(m, Message::User(_)))
        .map_or(0, |i| i + 1)
}
pub fn prompt(c: &Context) -> Option<Value> {
    let mut blocks = Vec::new();
    let mut strings = Vec::new();
    let mut image = false;
    for m in &c.messages[prior(c)..] {
        let Message::User(m) = m else { continue };
        match &m.content {
            InputContent::Text(t) if !t.is_empty() => {
                strings.push(t.clone());
                blocks.push(json!({"type":"text","text":t}));
            }
            InputContent::Blocks(items) => {
                let mut ts = vec![];
                for b in items {
                    match b {
                        ContentBlock::Text { text, .. } if !text.is_empty() => {
                            ts.push(text.as_str());
                            blocks.push(json!({"type":"text","text":text}));
                        }
                        ContentBlock::Image { mime_type, data }
                            if !mime_type.is_empty() && !data.is_empty() =>
                        {
                            image = true;
                            blocks.push(json!({"type":"image","source":{"type":"base64","media_type":mime_type,"data":data}}));
                        }
                        _ => {}
                    }
                }
                if !ts.is_empty() {
                    strings.push(ts.join("\n"));
                }
            }
            _ => {}
        }
    }
    if image {
        Some(json!(blocks))
    } else if !strings.is_empty() {
        Some(json!(strings.join("\n")))
    } else {
        None
    }
}
pub fn as_blocks(v: Value) -> Value {
    if v.is_string() {
        json!([{"type":"text","text":v}])
    } else {
        v
    }
}
pub fn results(c: &Context) -> Vec<Value> {
    let start = c
        .messages
        .iter()
        .rposition(|m| matches!(m, Message::Assistant(_)))
        .map_or(0, |i| i + 1);
    c.messages[start..]
        .iter()
        .filter_map(|m| {
            let Message::ToolResult(r) = m else {
                return None;
            };
            let mut content: Vec<_> = r
                .content
                .iter()
                .filter_map(|b| match b {
                    ContentBlock::Text { text, .. } if !text.is_empty() => {
                        Some(json!({"type":"text","text":text}))
                    }
                    ContentBlock::Image { mime_type, data }
                        if !mime_type.is_empty() && !data.is_empty() =>
                    {
                        Some(json!({"type":"image","data":data,"mimeType":mime_type}))
                    }
                    _ => None,
                })
                .collect();
            if content.is_empty() {
                content.push(json!({"type":"text","text":""}));
            }
            Some(json!({"content":content,"isError":r.is_error,"toolCallId":r.tool_call_id}))
        })
        .collect()
}
