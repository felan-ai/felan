use super::*;
use std::cmp::Reverse;
pub(crate) fn render_prefix(span: &Span<'_>, evidence: &Value, n: usize) -> Option<String> {
    if arr(&evidence["omitted"]["reasons"])
        .iter()
        .any(|r| r == "required-prefix-evidence-limit")
    {
        return None;
    }
    let sources = arr(&span.metadata["sources"])
        .iter()
        .filter(|s| s["section"] == "turn_prefix")
        .collect::<Vec<_>>();
    if sources.len() != n {
        return None;
    }
    if n == 0 {
        return Some("(none)".into());
    }
    let completed = sources
        .iter()
        .map(|s| span.message(s))
        .filter(|m| m["role"] == "toolResult")
        .filter_map(|m| m["toolCallId"].as_str())
        .map(|v| stable(v, "call"))
        .collect::<HashSet<_>>();
    let mut all = vec![];
    for (pos, src) in sources.into_iter().enumerate() {
        let m = span.message(src);
        let source = s(src, "sourceId");
        let role = s(m, "role");
        let blocks = arr(&m["content"]);
        let mut add = |label: &str, raw: &str, index: usize| {
            let (t, omitted) = bounded(raw, 65536);
            if omitted > 0 {
                return None;
            }
            if !t.is_empty() {
                all.push((
                    pos,
                    index,
                    format!("[{label} source={source}] {t}"),
                    1000,
                    true,
                ));
            }
            Some(())
        };
        match role {
            "assistant" => {
                for (i, b) in blocks.iter().enumerate() {
                    match s(b, "type") {
                        "thinking" => add("assistant reasoning", s(b, "thinking"), i * 2)?,
                        "text" => add("assistant", s(b, "text"), i * 2)?,
                        _ => (),
                    }
                }
            }
            "toolResult" => (),
            "bashExecution" => {
                add("user bash request", s(m, "command"), 0)?;
                let t = sanitize(s(m, "output"), 2048);
                if !t.is_empty() {
                    all.push((
                        pos,
                        1,
                        format!("[bash result source={source}] {t}"),
                        750,
                        false,
                    ));
                }
            }
            "branchSummary" | "compactionSummary" => add(role, s(m, "summary"), 0)?,
            "user" | "custom" => {
                for (i, t) in texts(&m["content"]).into_iter().enumerate() {
                    add(role, t, i * 2)?;
                }
            }
            _ => return None,
        }
        for (i, e) in arr(&evidence["items"])
            .iter()
            .filter(|e| e["sourceId"] == source)
            .enumerate()
        {
            let k = s(e, "kind");
            let id = s(e, "toolCallId");
            if (role == "assistant" && k == "report")
                || (role == "user"
                    && matches!(k, "request" | "constraint" | "decision" | "open-loop"))
                || (k == "tool-call" && completed.contains(id))
            {
                continue;
            }
            let mut ordinal = blocks.len() * 2 + i;
            if k == "tool-call"
                && let Some(n) = blocks.iter().position(|b| {
                    b["type"] == "toolCall"
                        && b["id"].as_str().is_some_and(|s| stable(s, "call") == id)
                })
            {
                ordinal = n * 2;
            }
            let label = if k == "tool-call" {
                "assistant tool call"
            } else {
                "tool result"
            };
            let mut t = format!("[{label}/{k}/{}", s(e, "status"));
            for (field, key) in [("tool", "toolName"), ("call", "toolCallId")] {
                if !s(e, key).is_empty() {
                    t.push_str(&format!(" {field}={}", s(e, key)));
                }
            }
            t.push_str(&format!(" source={source}] {}", s(e, "text")));
            let failed = e["status"] == "failed" || k == "error";
            let pri = if failed {
                950
            } else {
                match k {
                    "test" | "file" | "task" | "background-job" => 850,
                    "command" | "rtk-pointer" => 750,
                    "tool-call" => 600,
                    _ => 300,
                }
            };
            all.push((pos, ordinal, t, pri, failed || k == "test"));
        }
    }
    if all.is_empty() {
        return None;
    }
    all.sort_by_key(|v| Reverse((v.4, v.3, v.0, v.1)));
    let mut out = vec![];
    let mut size = 0;
    for v in all {
        let added = v.2.len() + if out.is_empty() { 0 } else { 2 };
        if size + added > 65536 {
            if v.4 {
                return None;
            }
            continue;
        }
        size += added;
        out.push(v);
    }
    out.sort_by_key(|v| (v.0, v.1));
    Some(
        out.into_iter()
            .map(|v| v.2)
            .collect::<Vec<_>>()
            .join("\n\n"),
    )
}
