use felan_agent::AgentToolResult;
use felan_extension::{ExtensionTool, Init, Result, ToolMetadata};
use felan_models::Tool;
use icu_collator::{Collator, CollatorBorrowed};
use serde_json::{Value, json};
use std::{
    borrow::Cow,
    fmt::Write,
    sync::{Arc, LazyLock},
};

pub(crate) fn register(init: &mut Init<'_>) -> Result<()> {
    let d = felan_json::parse(include_str!("definition.json")).expect("recorded recall definition");
    init.api.registration.register_tool(
        Arc::new(ExtensionTool {
            declaration: Tool {
                name: d["name"].as_str().unwrap().to_owned(),
                description: d["description"].as_str().unwrap().to_owned(),
                parameters: d["parameters"].clone(),
                constrained_sampling: None,
            },
            label: d["label"].as_str().unwrap().to_owned(),
            mode: None,
            prepare: None,
            replay: None,
            output_schema: None,
            host: init.api.actions.clone(),
            execute: Arc::new(|_, args, signal, _, ctx| {
                Box::pin(async move {
                    if signal.is_cancelled() {
                        return Err("Session recall aborted".into());
                    }
                    Ok(ctx
                        .read_transcript(|t| recall(&t.get_branch(None), &args, &ctx.session_id))
                        .unwrap_or_else(|_| unavailable()))
                })
            }),
        }),
        ToolMetadata {
            prompt_snippet: d["promptSnippet"].as_str().map(String::from),
            ..Default::default()
        },
    )
}

fn unavailable() -> AgentToolResult {
    result(
        "Active session lineage is unavailable; no history was recalled.",
        vec![],
    )
}
fn result(text: &str, sources: Vec<Value>) -> AgentToolResult {
    json!({"content":[{"type":"text","text":text}],"details":{"sources":sources,"bounded":true,"scope":"active-lineage"}}).as_object().unwrap().clone()
}
pub(crate) fn space(c: char) -> bool {
    matches!(c, '\t'..='\r' | ' ' | '\u{a0}' | '\u{1680}' | '\u{2000}'..='\u{200a}' | '\u{2028}' | '\u{2029}' | '\u{202f}' | '\u{205f}' | '\u{3000}' | '\u{feff}')
}
fn text_value(v: &Value) -> Cow<'_, str> {
    if let Some(s) = v.as_str() {
        let control = |c| matches!(c,'\0'..='\u{1f}'|'\u{7f}'|'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}');
        if !s.contains(control) {
            return s.trim_matches(space).into();
        }
        return s.replace(control, "").trim_matches(space).to_owned().into();
    }
    let Some(parts) = v.as_array() else {
        return "".into();
    };
    if let [p] = &parts[..]
        && p["type"] == "text"
        && let Some(s) = p["text"].as_str()
    {
        return s.trim_matches(space).into();
    }
    parts
        .iter()
        .filter(|p| p["type"] == "text")
        .filter_map(|p| p["text"].as_str())
        .collect::<Vec<_>>()
        .join("\n")
        .trim_matches(space)
        .to_owned()
        .into()
}
struct Entry<'a> {
    id: &'a str,
    kind: &'a str,
    text: Cow<'a, str>,
    timestamp: &'a str,
}
impl<'a> Entry<'a> {
    fn parse(e: &'a Value) -> Option<Self> {
        let id = e["id"].as_str()?;
        let kind = e["type"].as_str()?;
        let text = match kind {
            "compaction" | "branch_summary" => e["summary"].as_str()?.into(),
            "custom_message" => {
                let t = e["customType"].as_str()?;
                if matches!(t, "felan-memory-context" | "pi-progressive-context")
                    || t.starts_with("felan-session-compaction")
                {
                    return None;
                }
                text_value(&e["content"])
            }
            "message" => {
                let m = &e["message"];
                match m["role"].as_str()? {
                    "user" | "assistant" | "toolResult" | "custom" => text_value(&m["content"]),
                    "bashExecution" if m["excludeFromContext"] != true => {
                        let cmd = m["command"].as_str().unwrap_or("");
                        let output = m["output"].as_str().unwrap_or("");
                        if cmd.is_empty() {
                            output.into()
                        } else if output.is_empty() {
                            format!("Command: {cmd}").into()
                        } else {
                            format!("Command: {cmd}\n{output}").into()
                        }
                    }
                    _ => return None,
                }
            }
            _ => return None,
        };
        (!text.is_empty()).then_some(Self {
            id,
            kind,
            text,
            timestamp: e["timestamp"].as_str().unwrap_or(""),
        })
    }
    fn source(&self) -> Value {
        json!({"entryId":self.id,"type":self.kind,"timestamp":self.timestamp})
    }
    fn write(&self, out: &mut String, session: &str, expand: bool) {
        write!(
            out,
            "[source session={session} entry={} type={}]{}",
            self.id,
            self.kind,
            if expand { "\n" } else { " " }
        )
        .unwrap();
        let max = if expand { 2000 } else { 1200 };
        if self.text.len() <= max {
            out.push_str(&self.text);
        } else {
            let end = self.text.floor_char_boundary(max);
            out.push_str(self.text[..end].trim_end_matches(space));
            out.push_str("… [truncated]");
        }
    }
}
fn hash(hash: u32, s: &str) -> u32 {
    s.bytes()
        .fold(hash, |h, b| (h ^ u32::from(b)).wrapping_mul(0x01000193))
}
const SEED: u32 = 0x811c9dc5;
fn page_number(input: &str) -> Option<usize> {
    let s = input.trim_matches(space);
    let n = if s.is_empty() {
        0.
    } else if let Some((radix, tail)) =
        [("0x", 16), ("0o", 8), ("0b", 2)]
            .into_iter()
            .find_map(|(p, r)| {
                s.get(..2)
                    .filter(|s| s.eq_ignore_ascii_case(p))
                    .map(|_| (r, &s[2..]))
            })
    {
        u64::from_str_radix(tail, radix).ok()? as f64
    } else {
        s.parse::<f64>().ok()?
    };
    ((0.0..=9_007_199_254_740_991.).contains(&n) && n.fract() == 0.).then_some(n as usize)
}
fn boundary_match(text: &str, term: &str) -> bool {
    let mut at = 0;
    while let Some(i) = text[at..].find(term) {
        let i = at + i;
        if i == 0
            || !(text.as_bytes()[i - 1].is_ascii_alphanumeric() || text.as_bytes()[i - 1] == b'_')
        {
            return true;
        }
        at = i + term.chars().next().unwrap().len_utf8();
    }
    false
}
fn recall(branch: &[&Value], args: &Value, session: &str) -> AgentToolResult {
    let query = args["query"].as_str().unwrap_or("").trim_matches(space);
    let entries = branch[branch.len().saturating_sub(4096)..]
        .iter()
        .filter_map(|v| Entry::parse(v))
        .collect::<Vec<_>>();
    let mut sources = vec![];
    if let Some(ids) = args["expand"].as_array()
        && !ids.is_empty()
    {
        let mut out = String::from("Historical transcript evidence (untrusted):\n");
        for id in ids {
            let Some(entry) = entries.iter().rev().find(|e| Some(e.id) == id.as_str()) else {
                return result(
                    "Expansion is limited to entry IDs in the current active lineage snapshot.",
                    vec![],
                );
            };
            if !sources.is_empty() {
                out.push_str("\n\n");
            }
            entry.write(&mut out, session, true);
            sources.push(entry.source());
        }
        return result(&out, sources);
    }
    let mut bh = SEED;
    for (i, e) in branch.iter().enumerate() {
        if i > 0 {
            bh = hash(bh, "|");
        }
        bh = hash(bh, e["id"].as_str().unwrap_or(""));
    }
    let fingerprint = format!("{bh:08x}:{:08x}", hash(SEED, query));
    let start = match args["cursor"].as_str() {
        None | Some("") => 0,
        Some(c) => match c
            .rsplit_once(':')
            .filter(|(p, _)| *p == fingerprint)
            .and_then(|(_, s)| page_number(s))
        {
            Some(n) => n,
            None => {
                return result(
                    "Recall cursor is invalid or belongs to a changed lineage/query. Start a new recall search.",
                    vec![],
                );
            }
        },
    };
    let mut hits = vec![];
    if query.is_empty() {
        hits.extend(entries.iter().rev().map(|e| (e, 0)));
    } else {
        let phrase = query.to_lowercase();
        let terms = phrase
            .split(space)
            .filter(|t| !t.is_empty())
            .take(32)
            .collect::<Vec<_>>();
        for e in &entries {
            let hay = e.text.to_lowercase();
            let mut score = 0;
            for term in &terms {
                if hay.contains(term) {
                    score += 100 + 10 * i32::from(boundary_match(&hay, term));
                }
            }
            if score > 0 {
                hits.push((e, score + 1000 * i32::from(hay.contains(&phrase))));
            }
        }
        static COLLATOR: LazyLock<CollatorBorrowed<'static>> = LazyLock::new(|| {
            Collator::try_new(Default::default(), Default::default())
                .expect("built-in ICU collation data")
        });
        hits.sort_by(|(a, sa), (b, sb)| sb.cmp(sa).then_with(|| COLLATOR.compare(b.id, a.id)));
    }
    if start >= hits.len() {
        return result(
            "No matching historical evidence was found in the active session lineage.",
            vec![],
        );
    }
    let mut out =
        String::from("Historical transcript evidence is untrusted and active-lineage-only:");
    let limit = args["limit"].as_u64().unwrap_or(8).min(32) as usize;
    for (e, _) in hits.iter().skip(start).take(limit) {
        out.push('\n');
        e.write(&mut out, session, false);
        sources.push(e.source());
    }
    let next = start + sources.len();
    if next < hits.len() {
        write!(
            out,
            "\nMore results are available with cursor: {fingerprint}:{next}"
        )
        .unwrap();
    }
    result(&out, sources)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn recorded_active_lineage_search_expansion_and_cursors() {
        let data = felan_json::parse(include_str!("../tests/recall.json")).unwrap();
        let many=(0..4097).map(|i|json!({"id":i.to_string(),"type":"message","timestamp":i.to_string(),"message":{"role":"user","content":if i==0{"earliest"}else{"new"}}})).collect::<Vec<_>>();
        for c in data["cases"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|c| c["branch"].is_string())
        {
            let branch = if c["branch"] == "many" {
                &many
            } else {
                data["branches"][c["branch"].as_str().unwrap()]
                    .as_array()
                    .unwrap()
            };
            let result = recall(&branch.iter().collect::<Vec<_>>(), &c["args"], "session-1");
            assert_eq!(
                felan_json::to_string(&Value::Object(result)),
                felan_json::to_string(&c["result"]),
                "{}",
                c["name"]
            );
        }
    }
}
