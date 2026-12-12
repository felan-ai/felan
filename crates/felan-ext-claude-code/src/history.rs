use felan_extension::Result;
use felan_models::{ContentBlock as Block, Context, InputContent, Message};
use serde_json::{Value, json};
use std::collections::HashMap;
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
    let mut names = HashMap::with_capacity(tools.len() * 2);
    for tool in tools {
        names.insert(tool.name.clone(), tool.name.as_str());
        names.insert(tool.name.to_lowercase(), tool.name.as_str());
    }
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
                            let normalized = name.to_lowercase();
                            if normalized.starts_with("mcp__custom-tools__") {
                                return Err(format!(
                                    "mapPiToolNameToSdk: \"{name}\" is already an SDK tool name — pi history holds pi tool names"
                                ));
                            }
                            let name = if name.is_empty() {
                                String::new()
                            } else {
                                format!(
                                    "mcp__custom-tools__{}",
                                    names
                                        .get(name)
                                        .or_else(|| names.get(&normalized))
                                        .copied()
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
    use std::{
        fs,
        io::{BufWriter, Write},
        path::Path,
        process::{Command, Stdio},
    };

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

    fn repository_text(path: &str) -> &'static str {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .join(path);
        Box::leak(std::fs::read_to_string(path).unwrap().into_boxed_str())
    }
    #[test]
    #[cfg_attr(not(feature = "migration"), ignore = "needs the TypeScript original")]
    fn original_import_every_prefix() {
        let usage = json!({
            "input":0,"output":0,"cacheRead":0,"cacheWrite":0,"totalTokens":0,
            "cost":{"input":0,"output":0,"cacheRead":0,"cacheWrite":0,"total":0}
        });
        let corpus: Vec<Value> =
            repository_text("packages/ext-claude-code/test/upstream/fixtures/pi-history-310.jsonl")
                .lines()
                .map(|line| {
                    let mut message = felan_json::parse(line).unwrap();
                    message["timestamp"] = json!(0);
                    match message["role"].as_str().unwrap() {
                        "assistant" => {
                            message["api"] = json!("mock");
                            message["model"] = json!("fixture");
                            message["usage"] = usage.clone();
                            message["stopReason"] = json!("stop");
                        }
                        "toolResult" => message["toolName"] = json!("fixture"),
                        "user" => (),
                        role => panic!("Unexpected fixture role {role}"),
                    }
                    message
                })
                .collect();
        assert_eq!(corpus.len(), 310);
        let cases = felan_json::parse(include_str!("../tests/history.json")).unwrap();
        let exotic = &cases
            .as_array()
            .unwrap()
            .iter()
            .find(|case| case["name"] == "exotic-import")
            .unwrap()["context"];
        let corpus: Context = serde_json::from_value(json!({
            "messages": corpus, "tools": exotic["tools"]
        }))
        .unwrap();
        let exotic: Context = serde_json::from_value(exotic.clone()).unwrap();
        let scratch = tempfile::tempdir_in("/tmp").unwrap();
        let cwd = scratch.path().canonicalize().unwrap();
        let claude_dir = cwd.join("claude-history");
        let node = std::env::split_paths(&std::env::var_os("PATH").expect("Node on PATH"))
            .map(|dir| dir.join("node"))
            .find(|path| path.is_absolute() && path.is_file())
            .expect("Node on PATH");
        for program in ["claude", "agy"] {
            fs::write(cwd.join(program), "#!/bin/sh\nexit 127\n").unwrap();
        }
        let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/history-import.mjs");
        let mut child = Command::new(node)
            .arg(script)
            .arg("--replay-import")
            .current_dir(&cwd)
            .env_clear()
            .env("HOME", &cwd)
            .env("TMPDIR", &cwd)
            .env("PATH", &cwd)
            .env("FELAN_AGENT_DIR", &cwd)
            .env("FELAN_DEPENDENCY_INSTALLS", "deny")
            .stdin(Stdio::piped())
            .spawn()
            .unwrap();
        let written = (|| -> Result<()> {
            let mut input = BufWriter::new(child.stdin.take().unwrap());
            for (name, context) in [("corpus", corpus), ("exotic-import", exotic)] {
                for prefix in 0..=context.messages.len() {
                    let converted = convert(&context, prefix)?;
                    let rebuilt = crate::rebuild::rebuild(
                        converted.clone(),
                        &cwd,
                        Some("claude-sonnet-4-6"),
                        None,
                        false,
                        Some(&claude_dir),
                    )?;
                    let mut records = Vec::new();
                    if let Some(resume) = &rebuilt.resume
                        && let Ok(projects) = fs::read_dir(claude_dir.join("projects"))
                    {
                        for project in projects {
                            let file = project.unwrap().path().join(format!("{resume}.jsonl"));
                            if let Ok(data) = fs::read_to_string(&file) {
                                assert!(data.ends_with('\n'));
                                assert!(rebuilt.integrity_warnings.is_empty());
                                records.extend(
                                    data.lines().map(|line| felan_json::parse(line).unwrap()),
                                );
                                fs::remove_file(file).unwrap();
                            }
                        }
                    }
                    let row = json!({"name":name,"prefix":prefix,"converted":converted,"cwd":cwd,"resume":rebuilt.resume,"records":records});
                    writeln!(input, "{}", felan_json::to_string(&row))
                        .map_err(|e| e.to_string())?;
                }
            }
            input.flush().map_err(|e| e.to_string())
        })();
        assert!(
            child.wait().unwrap().success(),
            "Claude Code import replay failed"
        );
        written.unwrap();
    }
}
