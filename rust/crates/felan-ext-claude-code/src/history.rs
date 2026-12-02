use felan_extension::Result;
use felan_models::{ContentBlock as Block, Context, InputContent, Message};
use serde_json::{Value, json};
fn id(s: &str) -> String {
    s.encode_utf16()
        .map(|u| {
            if u < 128 && (u as u8).is_ascii_alphanumeric() || u == 45 || u == 95 {
                char::from_u32(u as u32).unwrap()
            } else {
                '_'
            }
        })
        .collect()
}
fn input(b: &Block) -> Option<Value> {
    match b {
        Block::Text { text, .. } if !text.is_empty() => Some(json!({"type":"text","text":text})),
        Block::Image { mime_type, data } if !mime_type.is_empty() && !data.is_empty() => Some(
            json!({"type":"image","source":{"type":"base64","media_type":mime_type,"data":data}}),
        ),
        _ => None,
    }
}
fn result_content(bs: &[Block]) -> Value {
    let mut image = false;
    let mut has_text = false;
    let mut texts = vec![];
    let mut blocks = vec![];
    for b in bs {
        if let Some(v) = input(b) {
            if let Some(t) = v["text"].as_str() {
                has_text = true;
                texts.push(t.to_owned());
            } else {
                image = true;
            }
            blocks.push(v);
        } else {
            let t = match b {
                Block::Thinking { .. } => "[thinking]",
                Block::ToolCall { .. } => "[toolCall]",
                _ => continue,
            };
            texts.push(t.into());
            blocks.push(json!({"type":"text","text":t}));
        }
    }
    if image {
        json!(blocks)
    } else if has_text {
        json!(texts.join("\n"))
    } else {
        json!("")
    }
}
pub(crate) fn convert(c: &Context, prior: usize) -> Result<Vec<Value>> {
    let tools = c.tools.as_deref().unwrap_or_default();
    let mut messages: Vec<Value> = vec![];
    let mut asst = None;
    let mut results: Option<usize> = None;
    for msg in &c.messages[..prior] {
        let (role, content) = match msg {
            Message::System(_) => continue,
            Message::User(m) => (
                "user",
                match &m.content {
                    InputContent::Text(t) => json!(if t.is_empty() { "[empty]" } else { t }),
                    InputContent::Blocks(bs) => {
                        let v = bs.iter().filter_map(input).collect::<Vec<_>>();
                        if v.is_empty() {
                            json!("[image]")
                        } else {
                            json!(v)
                        }
                    }
                },
            ),
            Message::Assistant(m) => {
                if m.content.is_empty() {
                    continue;
                }
                let mut bs = vec![];
                for b in &m.content {
                    match b {
                        Block::Text { text, .. } if !text.is_empty() => {
                            bs.push(json!({"type":"text","text":text}))
                        }
                        Block::Thinking {
                            thinking,
                            thinking_signature: Some(sig),
                            ..
                        } if m.provider == "claude-code" && !sig.is_empty() => {
                            bs.push(json!({"type":"thinking","thinking":thinking,"signature":sig}))
                        }
                        Block::ToolCall {
                            id: call_id,
                            name,
                            arguments,
                            ..
                        } => {
                            if name.to_lowercase().starts_with("mcp__custom-tools__") {
                                return Err(format!(
                                    "mapPiToolNameToSdk: \"{name}\" is already an SDK tool name — pi history holds pi tool names"
                                ));
                            }
                            let name = if name.is_empty() {
                                String::new()
                            } else {
                                format!(
                                    "mcp__custom-tools__{}",
                                    tools
                                        .iter()
                                        .find(|t| t.name == *name)
                                        .or_else(|| tools
                                            .iter()
                                            .find(|t| t.name.eq_ignore_ascii_case(name)))
                                        .map(|t| t.name.as_str())
                                        .unwrap_or(name)
                                )
                            };
                            bs.push(json!({"type":"tool_use","id":id(call_id),"name":name,"input":arguments}));
                        }
                        _ => {}
                    }
                }
                if bs.is_empty() {
                    bs.push(json!({"type":"text","text":"[incompatible content omitted]"}));
                }
                asst = Some(messages.len());
                results = None;
                ("assistant", json!(bs))
            }
            Message::ToolResult(r) => {
                let b = json!({"type":"tool_result","tool_use_id":id(&r.tool_call_id),"content":result_content(&r.content),"is_error":r.is_error});
                if let Some(i) = results {
                    messages[i]["content"].as_array_mut().unwrap().push(b);
                } else {
                    let i = asst.map_or(messages.len(), |i| i + 1);
                    messages.insert(i, json!({"role":"user","content":[b]}));
                    results = Some(i);
                }
                continue;
            }
        };
        messages.push(json!({"role":role,"content":content}));
    }
    Ok(messages)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn original_history_matrix() {
        for case in felan_json::parse(include_str!("../tests/history.json"))
            .unwrap()
            .as_array()
            .unwrap()
        {
            let context: Context = serde_json::from_value(case["context"].clone()).unwrap();
            let result = match convert(&context, context.messages.len()) {
                Ok(v) => json!(v),
                Err(e) => json!(e),
            };
            assert_eq!(result, case["result"], "{}", case["name"]);
        }
    }
}
