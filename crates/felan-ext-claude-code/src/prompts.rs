use felan_extension::{
    Init, Result,
    hooks::{AgentStart, BeforeAgentStart, PromptOptions, TurnStart},
};
use indexmap::{IndexMap, IndexSet};
use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, Mutex},
};

struct Edge {
    start: usize,
    end: usize,
    id: usize,
}
struct Capture {
    key: String,
    options: PromptOptions,
    inherited: Vec<Edge>,
    source: &'static str,
}
#[derive(Default)]
struct Captures {
    keys: IndexMap<String, usize>,
    nodes: HashMap<usize, Capture>,
    next: usize,
}
impl Captures {
    fn reachable(&self) -> IndexSet<usize> {
        let mut found = IndexSet::new();
        let mut stack: Vec<_> = self.keys.values().copied().rev().collect();
        while let Some(id) = stack.pop() {
            if found.insert(id) {
                stack.extend(self.nodes[&id].inherited.iter().rev().map(|e| e.id));
            }
        }
        found
    }
    fn inherited(&self, key: &str, custom: &str) -> Vec<Edge> {
        let mut matches = vec![];
        for id in self.reachable() {
            let parent = &self.nodes[&id].key;
            if parent == key {
                continue;
            }
            let len = parent.encode_utf16().count();
            for (start, _) in custom.match_indices(parent) {
                matches.push((
                    std::cmp::Reverse(len),
                    start,
                    Edge {
                        start,
                        end: start + parent.len(),
                        id,
                    },
                ));
            }
        }
        matches.sort_by_key(|(len, start, _)| (*len, *start));
        let mut edges: Vec<Edge> = vec![];
        for (_, _, e) in matches {
            if !edges.iter().any(|o| o.start < e.end && o.end > e.start) {
                edges.push(e);
            }
        }
        edges.sort_by_key(|e| e.start);
        edges
    }
    fn touch(&mut self, key: String, id: usize) {
        self.keys.shift_remove(&key);
        self.keys.insert(key, id);
        if self.keys.len() > 256 {
            self.keys.shift_remove_index(0);
            let keep = self.reachable();
            self.nodes.retain(|id, _| keep.contains(id));
        }
    }
    fn record(&mut self, key: String, options: PromptOptions, source: &'static str) {
        if key.is_empty() {
            return;
        }
        let id = self.keys.get(&key).copied().unwrap_or_else(|| {
            self.next += 1;
            self.next
        });
        let inherited = if self
            .nodes
            .get(&id)
            .is_some_and(|c| c.options.custom_prompt == options.custom_prompt)
        {
            std::mem::take(&mut self.nodes.get_mut(&id).unwrap().inherited)
        } else {
            self.inherited(&key, options.custom_prompt.as_deref().unwrap_or_default())
        };
        self.nodes.insert(
            id,
            Capture {
                key: key.clone(),
                options,
                inherited,
                source,
            },
        );
        self.touch(key, id);
    }
    fn missing(&self, key: &str) -> String {
        let n = key.encode_utf16().count();
        let mut shared = 0;
        let mut best = vec![];
        for (k, id) in &self.keys {
            let prefix = k
                .encode_utf16()
                .zip(key.encode_utf16())
                .take_while(|(a, b)| a == b)
                .count();
            if prefix >= shared {
                if prefix > shared {
                    shared = prefix;
                    best.clear();
                }
                best.push((k.encode_utf16().count(), self.nodes[id].source));
            }
        }
        let closest = if best.is_empty() {
            "No known captures to compare against.".into()
        } else {
            let mut sample: Vec<_> = best.iter().take(3).copied().collect();
            let same = best.iter().filter(|(len, _)| *len == n).count();
            if same > 0 && !sample.iter().any(|(len, _)| *len == n) {
                *sample.last_mut().unwrap() = *best.iter().find(|(len, _)| *len == n).unwrap();
            }
            let mut details: Vec<_> = sample
                .iter()
                .map(|(len, source)| format!("{len}-char key, last recorded at {source}"))
                .collect();
            if best.len() > sample.len() {
                details.push(format!("{} more", best.len() - sample.len()));
            }
            format!(
                "Closest known match offset {shared} ({} tied, {same} same length): {}.",
                best.len(),
                details.join("; ")
            )
        };
        if shared == n
            && let Some((len, source)) = best.iter().find(|(len, _)| *len > n)
        {
            return format!(
                "prompt-capture: this {n}-char prompt is the {len}-char capture recorded at {source} with its final {} chars missing. {closest} The prompt lacks extension additions present at capture time. The turn fails; later turns may resolve.",
                len - n
            );
        }
        format!(
            "prompt-capture: no capture for this {n}-char system prompt, and it embeds none of the {} known. {closest} Claude Code would receive none of this turn's context files, skills or custom instructions. When the divergence sits at a section's opening tag, the capture and this prompt disagree about that section — pi's mcp_servers since pi 0.99.2, or one an extension added. Otherwise an extension loaded after Felan's Claude Code extension rewrote the system prompt from before_agent_start — one that wraps it is fine, one that rebuilds or strips it leaves nothing to match — or pi rebuilt the prompt outside before_agent_start (a late-registered tool or fresh resource discovery). See the @felan-ai/ext-claude-code README (Compatibility section) and run /claude-code status for prompt compatibility troubleshooting.",
            self.keys.len()
        )
    }
}
#[derive(Default)]
pub struct Prompts {
    captures: Mutex<Captures>,
}
impl Prompts {
    pub(crate) fn len(&self) -> usize {
        self.captures.lock().unwrap().keys.len()
    }

    pub(crate) fn record(&self, key: String, options: PromptOptions, source: &'static str) {
        self.captures.lock().unwrap().record(key, options, source);
    }
    pub fn register(self: &Arc<Self>, init: &Init<'_>) -> Result<()> {
        let latest = Arc::new(Mutex::new(None));
        let saved = latest.clone();
        let p = self.clone();
        init.api.registration.on::<BeforeAgentStart>(move |e, _| {
            let p = p.clone();
            let saved = saved.clone();
            Box::pin(async move {
                let opts = e.options();
                *saved.lock().unwrap() = Some(opts.clone());
                p.record(e.system_prompt()?, opts, "before_agent_start");
                Ok(None)
            })
        })?;
        macro_rules! boundary {
            ($hook:ty,$source:literal) => {{
                let p = self.clone();
                let latest = latest.clone();
                init.api.registration.on::<$hook>(move |_, ctx| {
                    let p = p.clone();
                    let latest = latest.clone();
                    Box::pin(async move {
                        if let Some(get) = &ctx.get_system_prompt {
                            p.record(
                                get()?,
                                latest.lock().unwrap().clone().unwrap_or_default(),
                                $source,
                            );
                        }
                        Ok(None)
                    })
                })?;
            }};
        }
        boundary!(AgentStart, "agent_start");
        boundary!(TurnStart, "turn_start");
        Ok(())
    }
    pub fn restore_order(
        &self,
        canonical: String,
        base: &[String],
        sections: &IndexMap<String, String>,
        built_in: usize,
    ) -> String {
        let map = self.captures.lock().unwrap();
        if map.keys.contains_key(&canonical) || map.keys.is_empty() {
            return canonical;
        }
        let mut tried = HashSet::from([sections
            .keys()
            .skip(built_in)
            .map(String::as_str)
            .collect::<Vec<_>>()]);
        for id in map.keys.values() {
            let order: Vec<_> = map.nodes[id]
                .options
                .sections
                .keys()
                .filter_map(|name| {
                    sections
                        .get_index_of(name)
                        .filter(|&i| i >= built_in)
                        .map(|_| name.as_str())
                })
                .collect();
            if order.len() != sections.len() - built_in || tried.contains(&order) {
                continue;
            }
            let candidate = base
                .iter()
                .chain(sections.values().take(built_in))
                .map(String::as_str)
                .chain(order.iter().map(|name| sections[*name].as_str()))
                .collect::<Vec<_>>()
                .join("\n\n");
            if map.keys.contains_key(&candidate) {
                return candidate;
            }
            tried.insert(order);
        }
        canonical
    }
    pub fn project(&self, key: &str, read: bool) -> Result<Option<String>> {
        if key.is_empty() {
            return Ok(None);
        }
        let mut map = self.captures.lock().unwrap();
        let exact = map.keys.get(key).copied().or_else(|| {
            map.reachable()
                .into_iter()
                .find(|id| map.nodes[id].key == key)
        });
        let transient;
        let node = if let Some(id) = exact {
            map.touch(key.into(), id);
            &map.nodes[&id]
        } else {
            let inherited = map.inherited(key, key);
            if inherited.is_empty() {
                return Err(map.missing(key));
            }
            transient = Capture {
                key: key.into(),
                options: PromptOptions {
                    custom_prompt: Some(key.into()),
                    ..Default::default()
                },
                inherited,
                source: "unknown",
            };
            &transient
        };
        let value = project(&map, node, read, &mut HashSet::new(), &mut HashSet::new())?;
        Ok((!value.is_empty()).then_some(value))
    }
}
pub fn guard(text: &str) -> Result<()> {
    check_parts(&[("the isolated system prompt".into(), text.into())], None)
}
fn check_parts(parts: &[(String, String)], node: Option<&Capture>) -> Result<()> {
    let mut findings = vec![];
    let preamble = "You are a coding assistant running inside pi";
    for (label, text) in parts {
        if let Some((offset, _)) = text
            .match_indices(preamble)
            .find(|(i, _)| *i == 0 || text.as_bytes()[i - 1] == b'\n')
        {
            findings.push(format!(
                "  Found: pi's preamble (\"{preamble}\") in {label}, at offset {} of {} chars.",
                text[..offset].encode_utf16().count(),
                text.encode_utf16().count()
            ));
        }
        if text.contains("docs/custom-provider.md") && text.contains("docs/packages.md") {
            findings.push(format!(
                "  Found: docs/custom-provider.md and docs/packages.md in {label}."
            ));
        }
    }
    if findings.is_empty() {
        return Ok(());
    }
    let origin = node
        .map(|c| {
            format!(
                "  Capture: {}, {} inherited capture(s) substituted.",
                c.source,
                c.inherited.len()
            )
        })
        .unwrap_or_else(|| "  Source: isolated system prompt.".into());
    Err(format!(
        "prompt-capture: refusing to send this prompt. Claude Code's Anthropic path reads a request\n  carrying pi's harness, or the phrase pair its subscription gate rejects, as a third-party\n  app: it fails with 400 or is billed as extra usage.\n{}\n{origin}\n  If this came from an inherited prompt, see the @felan-ai/ext-claude-code README (Compatibility section) and run /claude-code status.\n  If it is your own text, reword or remove it.",
        findings.join("\n")
    ))
}
fn project(
    map: &Captures,
    node: &Capture,
    read: bool,
    visiting: &mut HashSet<String>,
    all_paths: &mut HashSet<String>,
) -> Result<String> {
    if !visiting.insert(node.key.clone()) {
        return Err("Cyclic prompt inheritance".into());
    }
    let o = &node.options;
    let custom = o.custom_prompt.as_deref().unwrap_or_default();
    let mut c = String::new();
    let mut pos = 0;
    let mut skill_paths = HashSet::new();
    for e in &node.inherited {
        c.push_str(&custom[pos..e.start]);
        let mut parent_paths = HashSet::new();
        c.push_str(&project(
            map,
            &map.nodes[&e.id],
            read,
            visiting,
            &mut parent_paths,
        )?);
        skill_paths.extend(parent_paths);
        pos = e.end;
    }
    c.push_str(&custom[pos..]);
    let mut parts = vec![];
    if !o.context_files.is_empty() {
        let mut p =
            "<project_context>\n\nProject-specific instructions and guidelines:\n\n".to_owned();
        for f in &o.context_files {
            p.push_str(&format!(
                "<project_instructions path=\"{}\">\n{}\n</project_instructions>\n\n",
                f.path, f.content
            ));
        }
        p.push_str("</project_context>");
        parts.push(("the project context block".into(), p));
    }
    if read && o.selected_tools.iter().any(|t| t == "read") {
        let mut skills = String::new();
        for v in &o.skills {
            let Some(path) = v["filePath"].as_str() else {
                continue;
            };
            if v["disableModelInvocation"] == true || !skill_paths.insert(path.into()) {
                continue;
            }
            skills.push_str(&format!("\n  <skill>\n    <name>{}</name>\n    <description>{}</description>\n    <location>{}</location>\n  </skill>",xml(v["name"].as_str().unwrap_or_default()),xml(v["description"].as_str().unwrap_or_default()),xml(path)));
        }
        if !skills.is_empty() {
            parts.push(("the skills block".into(),format!("The following skills provide specialized instructions for specific tasks.\nUse the read tool (mcp__custom-tools__read) to load a skill's file when the task matches its description.\nResolve relative paths against the skill's directory (parent of SKILL.md). Use absolute paths in tool calls.\n\n<available_skills>{skills}\n</available_skills>")));
        }
    }
    all_paths.extend(skill_paths);
    if !c.is_empty() {
        parts.push(("the custom prompt".into(), c));
    }
    if !o.append_system_prompt.is_empty() {
        parts.push((
            "the appended instructions".into(),
            o.append_system_prompt.clone(),
        ));
    }
    for (k, v) in &o.sections {
        if !v.is_empty() {
            parts.push((format!("the {k} section"), format!("<{k}>\n{v}\n</{k}>")));
        }
    }
    check_parts(&parts, Some(node))?;
    visiting.remove(&node.key);
    Ok(parts
        .into_iter()
        .map(|(_, text)| text)
        .collect::<Vec<_>>()
        .join("\n\n"))
}

fn xml(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn original_prompt_capture_matrix() {
        let prompts = Prompts::default();
        let steps = felan_json::parse(include_str!("../tests/prompts.json")).unwrap();
        let mut count_base = 0;
        for step in steps.as_array().unwrap() {
            if let Some(count) = step["fill"].as_u64() {
                let start = step["start"].as_u64().unwrap_or_default();
                for i in start..start + count {
                    prompts.record(
                        format!("churn {i};"),
                        PromptOptions::default(),
                        "before_agent_start",
                    );
                }
                continue;
            }
            if step["countDeltaBase"] == true {
                count_base = prompts.captures.lock().unwrap().keys.len();
                continue;
            }
            if let Some(delta) = step["countDelta"].as_u64() {
                assert_eq!(
                    prompts.captures.lock().unwrap().keys.len() as u64,
                    count_base as u64 + delta
                );
                continue;
            }
            let key = step["key"].as_str().unwrap();
            if let Some(opts) = step.get("options") {
                let source = match step["source"].as_str().unwrap() {
                    "agent_start" => "agent_start",
                    "turn_start" => "turn_start",
                    "before_agent_start" => "before_agent_start",
                    v => panic!("unknown source {v}"),
                };
                prompts.record(
                    key.into(),
                    serde_json::from_value(opts.clone()).unwrap(),
                    source,
                );
                continue;
            }
            let label = step["label"].as_str().unwrap();
            let result = if step["summary"] == true {
                guard(key).map(|_| Some(key.to_owned()))
            } else {
                prompts.project(key, step["read"].as_bool().unwrap())
            };
            let expected = &step["result"];
            if let Some(error) = expected["error"].as_str() {
                assert!(expected["request"].is_null());
                let expected=error.strip_suffix(" CLAUDE_BRIDGE_DEBUG=1 writes the full prompt to\n  <agent>/claude-bridge.log.").unwrap_or(error);
                assert_eq!(result.unwrap_err(), expected, "{label}");
            } else {
                assert_eq!(
                    serde_json::json!(result.unwrap()),
                    expected["request"]["append"],
                    "{label}"
                );
            }
        }
    }
}
