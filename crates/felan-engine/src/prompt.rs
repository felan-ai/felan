use felan_extension::hooks::PromptOptions;
use felan_models::Message;
use felan_runtime::AgentRuntime;
use indexmap::IndexMap;
use serde::Deserialize;
use serde_json::{Value, json};
use std::{borrow::Cow, path::Path};

pub const PREAMBLE: &str = include_str!("preamble.txt");
pub const PROJECT_INSTRUCTIONS: &str = "felan-project-instructions";
pub fn trim(s: &str) -> &str {
    s.trim_matches(|c: char| c == '\u{feff}' || c != '\u{85}' && c.is_whitespace())
}
fn escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}
pub fn sections(o: &PromptOptions) -> Result<IndexMap<String, String>, String> {
    let mut parts = IndexMap::new();
    parts.insert(
        "preamble".into(),
        o.custom_prompt.as_deref().unwrap_or(PREAMBLE).to_string(),
    );
    if !o.append_system_prompt.is_empty() {
        parts.insert("addendum".into(), o.append_system_prompt.clone());
    }
    if !o.context_files.is_empty() {
        let mut files = vec!["Project-specific instructions and guidelines:".to_string()];
        files.extend(o.context_files.iter().map(|f| {
            format!(
                "<project_instructions path=\"{}\">\n{}\n</project_instructions>",
                f.path, f.content
            )
        }));
        parts.insert("project_context".into(), files.join("\n\n"));
    }
    let readers = ["read", "bash"];
    let active = |r: &&str| o.selected_tools.iter().any(|s| s == *r);
    let reader = readers
        .into_iter()
        .find(|r| active(r) && !o.hidden_tools.iter().any(|s| s == r))
        .or_else(|| readers.iter().any(active).then_some("indirect"));
    let visible: Vec<_> = o
        .skills
        .iter()
        .filter(|s| s["disableModelInvocation"] != true)
        .collect();
    if let Some(reader) = reader
        && !visible.is_empty()
    {
        let hint = match reader {
            "read" => "Use the read tool to load",
            "bash" => "Use bash to load",
            _ => "Load",
        };
        let mut lines=vec!["The following skills provide specialized instructions for specific tasks.".into(),format!("{hint} a skill's file when the task matches its description."),"Resolve relative paths against the skill's directory (parent of SKILL.md). Use absolute paths in tool calls.".into(),String::new(),"<available_skills>".into()];
        for s in visible {
            lines.push("  <skill>".into());
            for (k, tag) in [
                ("name", "name"),
                ("description", "description"),
                ("filePath", "location"),
            ] {
                let value = escape(
                    s[k].as_str()
                        .ok_or_else(|| format!("Skill is missing {k}"))?,
                );
                lines.push(format!("    <{tag}>{value}</{tag}>"));
            }
            lines.push("  </skill>".into());
        }
        lines.push("</available_skills>".into());
        parts.insert("skills".into(), lines.join("\n"));
    }
    if let Some(model) = &o.model {
        let provider = &model.provider;
        let details = if model.name == model.id {
            format!("provider: {provider}")
        } else {
            format!("id: {}, provider: {provider}", model.id)
        };
        parts.insert(
            "model".into(),
            format!("You are powered by the model {} ({details}).", model.name),
        );
    }
    parts.insert("cwd".into(), o.cwd.replace('\\', "/"));
    for (name, value) in &o.sections {
        if name == "preamble"
            || !name.starts_with(|c: char| c.is_ascii_lowercase())
            || !name
                .bytes()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, b'-' | b'_'))
        {
            return Err(format!("Invalid system prompt section name: {name}"));
        }
        if !value.is_empty() {
            parts.insert(name.clone(), value.clone());
        }
    }
    for (k, v) in &mut parts {
        if k != "preamble" {
            *v = format!("<{k}>\n{v}\n</{k}>");
        }
    }
    Ok(parts)
}
pub fn render(o: &PromptOptions) -> Result<String, String> {
    if let Some(s) = &o.force_system_prompt {
        return Ok(s.clone());
    }
    Ok(sections(o)?
        .into_values()
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("\n\n"))
}
pub fn current_system(messages: &[Value]) -> Option<Value> {
    let mut stamp = None;
    let mut parts = vec![];
    let mut sections = serde_json::Map::new();
    let mut tools = IndexMap::new();
    for m in messages.iter().filter(|m| m["role"] == "system") {
        stamp = stamp.or_else(|| m.get("timestamp"));
        let text = m["content"].as_str().map(str::to_owned).unwrap_or_else(|| {
            m["content"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|b| b["text"].as_str())
                .collect::<Vec<_>>()
                .join("\n")
        });
        if !text.is_empty() {
            parts.push(text);
        }
        for (k, v) in m["sections"].as_object().into_iter().flatten() {
            if v.is_null() {
                sections.shift_remove(k);
            } else {
                sections.insert(k.clone(), v.clone());
            }
        }
        for v in m["toolsRemoved"].as_array().into_iter().flatten() {
            tools.shift_remove(v["name"].as_str()?);
        }
        for v in m["toolsAdded"].as_array().into_iter().flatten() {
            tools.insert(v["name"].as_str()?, v);
        }
    }
    if stamp.is_none() && tools.is_empty() {
        return None;
    }
    let mut out = json!({"role":"system","content":parts.join("\n\n")});
    if !sections.is_empty() {
        out["sections"] = sections.into();
    }
    if !tools.is_empty() {
        out["toolsAdded"] = json!(tools.into_values().collect::<Vec<_>>());
    }
    out["timestamp"] = stamp.cloned().unwrap_or(json!(0));
    Some(out)
}
pub(crate) fn patch(
    o: &PromptOptions,
    messages: &[Value],
    now: i64,
) -> Result<Option<Value>, String> {
    let previous = current_system(messages).unwrap_or_default();
    let desired = sections(o)?;
    let mut patch = serde_json::Map::new();
    for (k, v) in &desired {
        if previous["sections"][k] != *v {
            patch.insert(k.clone(), json!(v));
        }
    }
    for k in previous["sections"]
        .as_object()
        .into_iter()
        .flat_map(|m| m.keys())
    {
        if !desired.contains_key(k) {
            patch.insert(k.clone(), Value::Null);
        }
    }
    Ok((!patch.is_empty())
        .then(|| json!({"role":"system","content":"","sections":patch,"timestamp":now})))
}
pub(crate) async fn project(rt: &dyn AgentRuntime, now: i64) -> Option<Value> {
    for name in ["AGENTS.md", "CLAUDE.md"] {
        if let Ok(bytes) = rt.read_file(Path::new(name), &Default::default()).await {
            let s = String::from_utf8_lossy(&bytes);
            let content = s.strip_prefix('\u{feff}').unwrap_or(&s);
            if trim(content).is_empty() {
                return None;
            }
            let path = format!(
                "{}/{name}",
                rt.cwd()
                    .to_string_lossy()
                    .replace('\\', "/")
                    .trim_end_matches('/')
            );
            let text = format!(
                "# Project instructions from {}\n\n<INSTRUCTIONS>\n{content}\n</INSTRUCTIONS>",
                felan_json::to_string(&json!(path))
            );
            return Some(
                json!({"role":"custom","customType":PROJECT_INSTRUCTIONS,"content":text,"details":{"path":path,"content":content,"contextText":text},"display":false,"timestamp":now}),
            );
        }
    }
    None
}
pub(crate) async fn expand(rt: &dyn AgentRuntime, skills: &[Value], text: &str) -> String {
    if let Some(rest) = text.strip_prefix("/skill:") {
        let (name, args) = rest.split_once(' ').unwrap_or((rest, ""));
        if let Some(s) = skills.iter().find(|s| s["name"] == name)
            && let (Some(path), Some(dir)) = (s["filePath"].as_str(), s["baseDir"].as_str())
            && let Ok(bytes) = rt.read_file(Path::new(path), &Default::default()).await
        {
            let Ok((_, body)) = crate::resources::frontmatter(&String::from_utf8_lossy(&bytes))
            else {
                return text.into();
            };
            let block = format!(
                "<skill name=\"{name}\" location=\"{path}\">\nReferences are relative to {dir}.\n\n{}\n</skill>",
                trim(&body)
            );
            let args = trim(args);
            return if args.is_empty() {
                block
            } else {
                format!("{block}\n\n{args}")
            };
        }
    }
    text.into()
}
pub(crate) fn convert<'a>(
    messages: impl IntoIterator<Item = Cow<'a, Value>>,
    block_images: bool,
) -> Result<Vec<Message>, String> {
    let mut out = vec![];
    for mut m in messages {
        let text = match m["role"].as_str() {
            Some("custom") => {
                let content = if m["content"].is_string() {
                    json!([{"type":"text","text":m["content"]}])
                } else {
                    m["content"].clone()
                };
                m = Cow::Owned(json!({"role":"user","content":content,"timestamp":m["timestamp"]}));
                None
            }
            Some("branchSummary" | "compactionSummary") => Some(format!(
                "{}\n\n<summary>\n{}{}</summary>",
                if m["role"] == "branchSummary" {
                    "The following is a summary of a branch that this conversation came back from:"
                } else {
                    "The conversation history before this point was compacted into the following summary:"
                },
                m["summary"].as_str().unwrap_or_default(),
                if m["role"] == "branchSummary" {
                    ""
                } else {
                    "\n"
                }
            )),
            Some("bashExecution") if m["excludeFromContext"] != true => {
                let output = m["output"].as_str().unwrap_or_default();
                let mut s = format!(
                    "Ran `{}`\n{}",
                    m["command"].as_str().unwrap_or_default(),
                    if output.is_empty() {
                        "(no output)".into()
                    } else {
                        format!("```\n{output}\n```")
                    }
                );
                if m["cancelled"] == true {
                    s.push_str("\n\n(command cancelled)");
                } else if let Some(n) = m["exitCode"].as_i64().filter(|n| *n != 0) {
                    s.push_str(&format!("\n\nCommand exited with code {n}"));
                }
                if m["truncated"] == true {
                    let note = m["fullOutputPath"]
                        .as_str()
                        .map(|p| format!(". Full output: {p}"))
                        .or_else(|| {
                            m["fullOutputError"]
                                .as_str()
                                .map(|p| format!(". Could not save the full output: {p}"))
                        })
                        .unwrap_or_default();
                    s.push_str(&format!("\n\n[Output truncated{note}]"));
                }
                Some(s)
            }
            Some("system" | "user" | "assistant" | "toolResult") => None,
            _ => continue,
        };
        if let Some(text) = text {
            m = Cow::Owned(
                json!({"role":"user","content":[{"type":"text","text":text}],"timestamp":m["timestamp"]}),
            );
        }
        if block_images
            && matches!(m["role"].as_str(), Some("user" | "toolResult"))
            && m["content"]
                .as_array()
                .is_some_and(|a| a.iter().any(|b| b["type"] == "image"))
            && let Some(a) = m.to_mut()["content"].as_array_mut()
        {
            let placeholder = json!({"type":"text","text":"Image reading is disabled."});
            for b in a.iter_mut() {
                if b["type"] == "image" {
                    *b = placeholder.clone();
                }
            }
            a.dedup_by(|a, b| *a == placeholder && *b == placeholder);
        }
        let message = match m {
            Cow::Borrowed(value) => Message::deserialize(value),
            Cow::Owned(value) => serde_json::from_value(value),
        };
        out.push(message.map_err(|e| e.to_string())?);
    }
    Ok(out)
}
