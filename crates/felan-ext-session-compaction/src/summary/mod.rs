mod continuity;
mod evidence;
mod prefix;
use crate::recall::space;
#[cfg(test)]
pub(crate) use continuity::merge_resolutions;
pub(crate) use continuity::{latest_continuity, merge_continuity, render_continuity};
pub(crate) use evidence::extract_evidence;
#[cfg(test)]
pub(crate) use evidence::extract_limited;
use felan_extension::hooks::SessionBeforeCompact;
pub(crate) use prefix::render_prefix;
use regex::Regex;
use serde_json::{Value, json};
use std::{
    collections::{BTreeSet, HashMap, HashSet, VecDeque},
    sync::LazyLock,
};
fn s<'a>(v: &'a Value, k: &str) -> &'a str {
    v[k].as_str().unwrap_or("")
}
fn arr(v: &Value) -> &[Value] {
    v.as_array().map(Vec::as_slice).unwrap_or_default()
}
fn texts(v: &Value) -> Vec<&str> {
    if let Some(s) = v.as_str() {
        vec![s]
    } else {
        arr(v)
            .iter()
            .filter(|v| v["type"] == "text")
            .filter_map(|v| v["text"].as_str())
            .collect()
    }
}
pub(crate) fn sanitize(s: &str, bytes: usize) -> String {
    bounded(s, bytes).0
}
fn bounded(s: &str, bytes: usize) -> (String, usize) {
    if bytes == 0 {
        return (String::new(), 0);
    }
    let mut head = String::with_capacity(s.len().min(bytes));
    let mut total = 0;
    let mut trimmed_size = 0;
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        let c = match c {
            '\r' => {
                chars.next_if_eq(&'\n');
                '\n'
            }
            '\0'..='\u{8}'
            | '\u{b}'
            | '\u{c}'
            | '\u{e}'..='\u{1f}'
            | '\u{7f}'
            | '\u{202a}'..='\u{202e}'
            | '\u{2066}'..='\u{2069}' => continue,
            c => c,
        };
        let whitespace = space(c);
        if total == 0 && whitespace {
            continue;
        }
        total += c.len_utf8();
        if !whitespace {
            trimmed_size = total;
        }
        if total <= bytes {
            head.push(c);
        }
    }
    head.truncate(head.trim_end_matches(space).len());
    let omitted = trimmed_size - head.len();
    (head, omitted)
}
fn stable(s: &str, fallback: &str) -> String {
    if (1..=128).contains(&s.len())
        && s.as_bytes()[0].is_ascii_alphanumeric()
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._:-".contains(&b))
    {
        s.to_owned()
    } else {
        let h = s.bytes().fold(0x811c9dc5u32, |h, b| {
            (h ^ u32::from(b)).wrapping_mul(0x01000193)
        });
        format!("{fallback}-{h:08x}")
    }
}
#[derive(Default)]
struct Omitted {
    items: usize,
    bytes: usize,
    reasons: BTreeSet<String>,
}
impl Omitted {
    fn add(&mut self, reason: &str, n: usize, bytes: usize) {
        self.items += n;
        self.bytes += bytes;
        self.reasons.insert(reason.into());
    }
    fn value(self) -> Value {
        json!({"itemCount":self.items,"byteCount":self.bytes,"reasons":self.reasons})
    }
}
fn fingerprint(m: &Value) -> String {
    if !m.is_object() {
        return felan_json::to_string(m);
    }
    let timestamp = m["timestamp"]
        .as_number()
        .map(|_| felan_json::to_string(&m["timestamp"]))
        .unwrap_or_default();
    let content = if m["content"].is_array() {
        arr(&m["content"])
            .iter()
            .map(|v| s(v, "text"))
            .collect::<Vec<_>>()
            .join("\u{241e}")
    } else {
        s(m, "content").into()
    };
    [
        s(m, "role"),
        &timestamp,
        s(m, "toolCallId"),
        s(m, "toolName"),
        &content,
    ]
    .join("\u{241f}")
}
pub(crate) struct Span<'a> {
    pub metadata: Value,
    prep: &'a felan_extension::hooks::CompactionPreparation,
}
impl<'a> Span<'a> {
    fn message(&self, source: &Value) -> &'a Value {
        let index = source["index"].as_u64().unwrap() as usize;
        if source["section"] == "turn_prefix" {
            &self.prep.turn_prefix_messages[index]
        } else {
            &self.prep.messages_to_summarize[index]
        }
    }
    #[cfg(test)]
    pub(crate) fn snapshot(&self) -> Value {
        let mut v = self.metadata.clone();
        for source in v["sources"].as_array_mut().unwrap() {
            if source["section"] == "previous_summary" {
                source["text"] = json!(self.prep.previous_summary);
            } else {
                source["message"] = self.message(source).clone();
            }
        }
        v
    }
}
pub(crate) fn prepare_span(e: &SessionBeforeCompact) -> Span<'_> {
    let p = &e.preparation;
    let branch = &e.branch_entries;
    let mut omitted = Omitted::default();
    let start = branch.len().saturating_sub(4096);
    if start > 0 {
        omitted.add("branch-entry-limit", start, 0);
    }
    let mut ids = HashMap::<String, VecDeque<&str>>::new();
    let mut previous = None;
    for entry in &branch[start..] {
        if entry["type"] == "message"
            && entry["message"].is_object()
            && let Some(id) = entry["id"].as_str()
        {
            ids.entry(fingerprint(&entry["message"]))
                .or_default()
                .push_back(id);
        }
        if entry["type"] == "compaction"
            && let Some(ps) = p.previous_summary.as_deref()
            && entry["summary"] == ps
        {
            previous = entry["id"].as_str();
        }
    }
    let mut sources = vec![];
    if p.previous_summary.is_some() {
        let mut v = json!({"sourceId":previous.filter(|s|!s.is_empty()).map(|s|format!("entry:{}",stable(s,"compaction"))).unwrap_or_else(||"prepared:previous-summary".into()),"section":"previous_summary","index":0});
        if let Some(id) = previous {
            v["entryId"] = id.into();
        }
        sources.push(v);
    }
    let pre = p.turn_prefix_messages.len().min(512);
    let hist = p.messages_to_summarize.len().min(512 - pre);
    let missing = p.turn_prefix_messages.len() + p.messages_to_summarize.len() - pre - hist;
    if missing > 0 {
        omitted.add("message-limit", missing, 0);
    }
    for (section, msgs) in [
        ("messages_to_summarize", &p.messages_to_summarize[..hist]),
        ("turn_prefix", &p.turn_prefix_messages[..pre]),
    ] {
        for (i, m) in msgs.iter().enumerate() {
            let entry = ids.get_mut(&fingerprint(m)).and_then(VecDeque::pop_front);
            let mut v = json!({"sourceId":entry.filter(|s|!s.is_empty()).map(|s|format!("entry:{}",stable(s,"message"))).unwrap_or_else(||format!("prepared:{section}:{i}")),"section":section,"index":i});
            if let Some(id) = entry {
                v["entryId"] = id.into();
            }
            sources.push(v);
        }
    }
    Span {
        metadata: json!({"schemaVersion":1,"firstKeptEntryId":stable(&p.first_kept_entry_id,"first-kept"),"sources":sources,"omitted":omitted.value()}),
        prep: p,
    }
}
pub(crate) fn file_lists(e: &SessionBeforeCompact) -> Value {
    let prev = e
        .branch_entries
        .iter()
        .rev()
        .find(|e| e["type"] == "compaction")
        .map(|e| &e["details"])
        .unwrap_or(&Value::Null);
    let ops = &e.preparation.file_ops;
    let collect = |paths: Vec<&str>| {
        paths
            .into_iter()
            .map(|p| sanitize(p, 1024))
            .filter(|p| !p.is_empty() && !p.contains('\n'))
            .collect::<HashSet<_>>()
    };
    let mut read = collect(
        ops.read
            .iter()
            .map(String::as_str)
            .chain(arr(&prev["readFiles"]).iter().filter_map(Value::as_str))
            .collect(),
    );
    let modified = collect(
        ops.written
            .iter()
            .chain(&ops.edited)
            .map(String::as_str)
            .chain(arr(&prev["modifiedFiles"]).iter().filter_map(Value::as_str))
            .collect(),
    );
    read.retain(|p| !modified.contains(p));
    let sorted = |set: HashSet<String>| {
        let mut paths = set.into_iter().collect::<Vec<_>>();
        paths.sort_unstable_by(|a, b| a.encode_utf16().cmp(b.encode_utf16()));
        paths.truncate(200);
        paths
    };
    json!({"readFiles":sorted(read),"modifiedFiles":sorted(modified)})
}
pub(crate) fn format_file_lists(v: &Value) -> String {
    let mut out = String::new();
    for (k, tag) in [
        ("readFiles", "read-files"),
        ("modifiedFiles", "modified-files"),
    ] {
        if !arr(&v[k]).is_empty() {
            out.push_str(&format!(
                "\n\n<{tag}>\n{}\n</{tag}>",
                arr(&v[k])
                    .iter()
                    .filter_map(Value::as_str)
                    .collect::<Vec<_>>()
                    .join("\n")
            ));
        }
    }
    out
}
pub(crate) fn strip_file_lists(text: &str) -> String {
    static RE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?is)<read-files>.*?</read-files>|<modified-files>.*?</modified-files>")
            .unwrap()
    });
    RE.replace_all(text, "").trim_matches(space).into()
}
