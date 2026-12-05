use super::*;
use indexmap::{IndexMap, IndexSet};
use std::cmp::Reverse;

macro_rules! re {
    ($p:literal) => {{
        static RE: LazyLock<Regex> = LazyLock::new(|| Regex::new($p).unwrap());
        &*RE
    }};
}
fn diag(s: &str) -> String {
    let s = sanitize(s, s.len());
    if s.len() <= 992 {
        return s;
    }
    let marker = "\n[... output omitted ...]\n";
    let bytes = 992 - marker.len();
    format!(
        "{}{marker}{}",
        sanitize(&s, (bytes * 2).div_ceil(3)),
        &s[s.ceil_char_boundary(s.len().saturating_sub(bytes / 3))..]
    )
}
fn arg(v: &Value, depth: usize) -> Value {
    if depth > 4 {
        return json!("[depth omitted]");
    }
    match v {
        Value::Object(o) => {
            let mut ks = o.keys().collect::<Vec<_>>();
            ks.sort_by(|a, b| a.encode_utf16().cmp(b.encode_utf16()));
            ks.truncate(if depth == 0 { 32 } else { 16 });
            let mut out = json!({});
            for k in ks {
                out[k]=if re!(r"(?i)^(?:token|access[_-]?token|id[_-]?token|refresh[_-]?token|secret|password|authorization|cookie|api[_-]?key)$").is_match(k){"[redacted]".into()}else{arg(&o[k],depth+1)};
            }
            out
        }
        Value::Array(a) => Value::Array(a.iter().take(16).map(|v| arg(v, depth + 1)).collect()),
        Value::String(s) => {
            let (s, n) = bounded(s, 512);
            if n > 0 {
                format!("{s} [... {n} bytes omitted]").into()
            } else {
                s.into()
            }
        }
        other => other.clone(),
    }
}
fn call_text(name: &str, args: &Value) -> String {
    let mut data = std::collections::BTreeMap::new();
    match name {
        "apply_patch" => {
            if let Some(patch) = args["input"].as_str() {
                let paths =
                    re!(r"(?m)^\*\*\* (?:(?:Add|Update|Delete) File|Move to): ([^\r\n]+)\r?$")
                        .captures_iter(patch)
                        .map(|c| sanitize(&c[1], 512))
                        .filter(|p| !p.is_empty())
                        .take(32)
                        .collect::<IndexSet<_>>();
                if !paths.is_empty() {
                    data.insert("paths", json!(paths));
                }
                data.insert("payloadBytes", patch.len().into());
            }
        }
        "write" | "edit" => {
            let path = sanitize(s(args, "path"), 512);
            if !path.is_empty() {
                data.insert("path", path.into());
            }
            for (k, d) in [
                ("content", "contentBytes"),
                ("oldText", "oldTextBytes"),
                ("newText", "newTextBytes"),
            ] {
                if (name == "write") == (k == "content")
                    && let Some(v) = args[k].as_str()
                {
                    data.insert(d, v.len().into());
                }
            }
        }
        _ => {
            return format!(
                "{name} {}",
                felan_json::to_string(&if args.is_object() {
                    arg(args, 0)
                } else {
                    json!({})
                })
            );
        }
    }
    format!("{name} {}", felan_json::to_string(&json!(data)))
}
struct Extract<'a> {
    text_limit: usize,
    items: Vec<Value>,
    omitted: Omitted,
    calls: HashMap<&'a str, &'a Value>,
}
impl<'a> Extract<'a> {
    fn add(&mut self, src: &Value, mut item: Value) {
        let required = src["section"] == "turn_prefix"
            && (item["status"] == "failed" || matches!(s(&item, "kind"), "error" | "test"));
        if self.items.len() >= 2048 {
            self.omitted.add(
                if required {
                    "required-prefix-evidence-limit"
                } else {
                    "evidence-item-limit"
                },
                1,
                0,
            );
            return;
        }
        let (text, n) = bounded(s(&item, "text"), self.text_limit);
        if text.is_empty() {
            return;
        }
        if n > 0 {
            self.omitted.add("text-byte-limit", 0, n);
            if required {
                self.omitted.add("required-prefix-evidence-limit", 0, 0);
            }
        }
        item["id"] = format!("evidence:{}:{}", s(src, "sourceId"), self.items.len()).into();
        item["sourceId"] = src["sourceId"].clone();
        item["text"] = text.into();
        self.items.push(item);
    }
    fn message(&mut self, src: &Value, m: &'a Value) {
        match s(m, "role") {
            "user" => {
                for t in texts(&m["content"]) {
                    self.add(src,json!({"provenance":"requested","kind":"request","status":"requested","text":t}));
                    let mut at = 0;
                    let mut sentences = vec![];
                    for ws in re!(r"[\s\u{feff}]+").find_iter(t) {
                        if t[..ws.start()].ends_with(['.', '!', '?']) {
                            sentences.push(&t[at..ws.start()]);
                            at = ws.end();
                        } else if let Some(i) = ws.as_str().find('\n') {
                            sentences.push(&t[at..ws.start() + i]);
                            at = ws.end();
                        }
                    }
                    sentences.push(&t[at..]);
                    for line in sentences {
                        let line = line.trim_matches(space);
                        for (kind, pat) in [
                            (
                                "constraint",
                                re!(
                                    r"(?i)(?-u:\b)(?:must|need to|required?|always|never|do not|don't|prefer|constraint)(?-u:\b)"
                                ),
                            ),
                            (
                                "decision",
                                re!(
                                    r"(?i)(?-u:\b)(?:decided|decision|we will|choose|chosen|agreed|keep|avoid)(?-u:\b)"
                                ),
                            ),
                            (
                                "open-loop",
                                re!(
                                    r"(?i)(?-u:\b)(?:todo|to-do|still need|remaining|follow[- ]?up|next step|blocked|waiting for)(?-u:\b)"
                                ),
                            ),
                        ] {
                            if pat.is_match(line) {
                                self.add(src,json!({"provenance":"requested","kind":kind,"status":"requested","text":line,"key":format!("{kind}:{}",line.to_lowercase())}));
                                break;
                            }
                        }
                    }
                }
            }
            "assistant" => {
                for b in arr(&m["content"]) {
                    match s(b, "type") {
                        "text" => self.add(src,json!({"provenance":"agent-reported", "kind":"report", "status":"observed", "text":b["text"]})),
                        "thinking" => if let Some(t) = b["thinking"].as_str() {
                            self.add(src,json!({"provenance":"agent-reported", "kind":"report", "status":"observed", "text":format!("Reasoning: {t}")}));
                        },
                        "toolCall" => if let (Some(id),Some(name)) = (b["id"].as_str(),b["name"].as_str()) {
                            self.calls.insert(id,b);
                            self.add(src,json!({
                                "provenance":"requested", "kind":"tool-call", "status":"requested",
                                "text":call_text(name,&b["arguments"]), "toolCallId":stable(id,"call"), "toolName":stable(name,"tool")
                            }));
                        },
                        _ => (),
                    }
                }
            }
            "toolResult" => self.tool(src, m),
            _ => self.omitted.add("unsupported-message", 1, 0),
        }
    }
    fn tool(&mut self, src: &Value, m: &Value) {
        let raw = s(m, "toolCallId");
        let call = self.calls.get(raw).copied().unwrap_or(&Value::Null);
        let name = m["toolName"]
            .as_str()
            .or(call["name"].as_str())
            .unwrap_or("unknown");
        let id = stable(raw, "call");
        let args = &call["arguments"];
        let details = &m["details"];
        let text = || texts(&m["content"]).join("\n");
        let item = |kind: &str, status: &str, text: String, key: Option<String>| {
            let mut i = json!({"provenance":if kind=="observation"{"observed"}else{"recorded-result"},"kind":kind,"status":status,"text":text,"toolCallId":id,"toolName":stable(name,"tool")});
            if let Some(k) = key {
                i["key"] = k.into();
            }
            i
        };
        let mut handled = true;
        if m["isError"] == true {
            let err = diag(&text());
            let label = sanitize(
                &if call.is_null() {
                    name.to_owned()
                } else {
                    call_text(s(call, "name"), args)
                },
                992,
            );
            self.add(
                src,
                item(
                    "error",
                    "failed",
                    format!(
                        "{label} failed{}",
                        if err.is_empty() {
                            String::new()
                        } else {
                            format!(": {err}")
                        }
                    ),
                    Some(format!("failure:{id}")),
                ),
            );
        } else {
            match name {
                "apply_patch"
                    if matches!(s(details, "status"), "success" | "partial_failure")
                        && details["result"].is_object() =>
                {
                    let raw = arr(&details["result"]["changedFiles"]);
                    let clean = raw
                        .iter()
                        .take(32)
                        .filter_map(Value::as_str)
                        .map(|p| sanitize(p, 512))
                        .filter(|p| !p.is_empty())
                        .collect::<Vec<_>>();
                    if raw.len() > clean.len() {
                        self.omitted
                            .add("path-limit-or-invalid", raw.len() - clean.len(), 0);
                    }
                    let paths = clean.into_iter().collect::<IndexSet<_>>();
                    let partial = details["status"] == "partial_failure";
                    let mut t = if partial {
                        "Patch partially applied"
                    } else {
                        "Patch applied"
                    }
                    .to_owned();
                    let failed = sanitize(s(details, "failedPath"), 512);
                    if partial && !failed.is_empty() {
                        t.push_str(&format!("; failed at {failed}"));
                    }
                    if !paths.is_empty() {
                        t.push_str(&format!(
                            "; changed {}",
                            paths
                                .iter()
                                .map(String::as_str)
                                .collect::<Vec<_>>()
                                .join(", ")
                        ));
                    }
                    let mut i = item(
                        "file",
                        if partial { "partial" } else { "succeeded" },
                        t,
                        Some(format!("patch:{id}")),
                    );
                    i["paths"] = json!(paths);
                    self.add(src, i);
                }
                "read" | "write" | "edit" => {
                    let p = sanitize(s(args, "path"), 512);
                    let action = match name {
                        "read" => "Read",
                        "write" => "Wrote",
                        _ => "Edited",
                    };
                    let mut i = item(
                        "file",
                        "succeeded",
                        format!(
                            "{action} {}",
                            if p.is_empty() {
                                "file (path unavailable)"
                            } else {
                                &p
                            }
                        ),
                        (!p.is_empty()).then(|| format!("file:{p}")),
                    );
                    if !p.is_empty() {
                        i["paths"] = json!([p]);
                    }
                    self.add(src, i);
                }
                "TaskCreate" | "TaskUpdate" | "TaskList" | "TaskGet" => {
                    handled = false;
                    let tasks = if details["task"].is_object() {
                        vec![&details["task"]]
                    } else {
                        arr(&details["tasks"])
                            .iter()
                            .filter(|v| v.is_object())
                            .collect()
                    };
                    for task in tasks.iter().take(32) {
                        let Some(taskid) = task["id"].as_str() else {
                            continue;
                        };
                        let taskid = stable(taskid, "task");
                        let status = match s(task, "status") {
                            k @ ("completed" | "cancelled" | "blocked") => k,
                            "in_progress" => "running",
                            "pending" => "requested",
                            _ => continue,
                        };
                        let t = sanitize(s(task, "title"), 1024);
                        self.add(
                            src,
                            item(
                                "task",
                                status,
                                format!(
                                    "{taskid} {status}: {}",
                                    if t.is_empty() { "(untitled)" } else { &t }
                                ),
                                Some(format!("task:{taskid}")),
                            ),
                        );
                        handled = true;
                    }
                    if tasks.len() > 32 {
                        self.omitted.add("task-limit", tasks.len() - 32, 0);
                    }
                }
                n if n.ends_with("_background_bash") => {
                    handled = false;
                    for v in [details, &details["job"]]
                        .into_iter()
                        .chain(arr(&details["jobs"]))
                        .filter(|v| v.is_object())
                        .take(32)
                    {
                        let Some(job) = v["id"].as_str().or(v["meta"]["id"].as_str()) else {
                            continue;
                        };
                        let job = stable(job, "job");
                        let status = match v["status"].as_str().unwrap_or(s(&v["status"], "status"))
                        {
                            s @ ("running" | "completed") => s,
                            "failed" | "unknown" => "failed",
                            "killed" => "cancelled",
                            _ => continue,
                        };
                        let exit =
                            v["status"]["exitCode"]
                                .as_number()
                                .map_or_else(String::new, |_| {
                                    format!(
                                        " (exit {})",
                                        felan_json::to_string(&v["status"]["exitCode"])
                                    )
                                });
                        self.add(
                            src,
                            item(
                                "background-job",
                                status,
                                format!("Background job {job}: {status}{exit}"),
                                Some(format!("background:{job}")),
                            ),
                        );
                        handled = true;
                    }
                }
                "bash" | "exec_command" | "write_stdin" => {
                    let raw = args["command"]
                        .as_str()
                        .or(args["cmd"].as_str())
                        .unwrap_or(name);
                    let cmd = diag(raw);
                    let t = diag(&text());
                    let k=if re!(r"(?i)(?:^|\s)(?:test|vitest|jest|pytest|cargo test|go test|pnpm test|npm test)(?:\s|$)").is_match(raw){"test"}else{"command"};
                    self.add(
                        src,
                        item(
                            k,
                            "succeeded",
                            format!(
                                "Completed: {cmd}{}",
                                if t.is_empty() {
                                    String::new()
                                } else {
                                    format!("\n{t}")
                                }
                            ),
                            Some(format!("{k}:{cmd}")),
                        ),
                    );
                }
                _ => handled = false,
            }
        }
        if !handled {
            let t = text();
            if !t.is_empty() {
                self.add(src, item("observation", "observed", t, None));
            }
        }
        let r = if details["rtkCompaction"].is_object() {
            &details["rtkCompaction"]
        } else {
            &details["metadata"]["rtkCompaction"]
        };
        if r["applied"] == true {
            let techniques = arr(&r["techniques"])
                .iter()
                .filter_map(Value::as_str)
                .take(16)
                .map(|v| sanitize(v, 64))
                .filter(|v| !v.is_empty())
                .collect::<Vec<_>>();
            let mut t = "RTK compacted output".to_owned();
            if !techniques.is_empty() {
                t.push_str(&format!(" using {}", techniques.join(", ")));
            }
            let p = sanitize(s(r, "recoveryPath"), 512);
            let recovery = r["truncated"] == true && !p.is_empty();
            if recovery {
                t.push_str(&format!("; recovery {p}"));
            }
            let mut i = item("rtk-pointer", "observed", t, None);
            if recovery {
                i["recoveryPath"] = p.into();
            }
            i["techniques"] = json!(techniques);
            self.add(src, i);
        }
    }
}
pub(crate) fn extract_evidence(span: &Span<'_>) -> Value {
    extract_limited(span, 2048)
}
pub(crate) fn extract_limited(span: &Span<'_>, text_limit: usize) -> Value {
    let o = &span.metadata["omitted"];
    let mut state = Extract {
        text_limit,
        items: vec![],
        calls: HashMap::new(),
        omitted: Omitted {
            items: o["itemCount"].as_u64().unwrap_or(0) as usize,
            bytes: o["byteCount"].as_u64().unwrap_or(0) as usize,
            reasons: arr(&o["reasons"])
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect(),
        },
    };
    let mut order = HashMap::new();
    for (n, src) in arr(&span.metadata["sources"]).iter().enumerate() {
        order.insert(s(src, "sourceId"), (n, src["section"] == "turn_prefix"));
        if src["section"] != "previous_summary" {
            state.message(src, span.message(src));
        }
    }
    let mut unique = IndexMap::<String, (Value, usize, usize, usize, bool)>::new();
    for (ordinal, i) in state.items.into_iter().enumerate() {
        let (pos, pre) = order[s(&i, "sourceId")];
        let kind = s(&i, "kind");
        let required = pre && (i["status"] == "failed" || matches!(kind, "test" | "error"));
        let rank = pos
            + if pre { 10000 } else { 0 }
            + match kind {
                "request" | "constraint" | "decision" | "open-loop" => 900,
                "error" | "test" | "task" | "file" => 700,
                "report" => 500,
                "observation" => 100,
                _ => 300,
            };
        let key = if required {
            s(&i, "id")
        } else {
            i["key"].as_str().unwrap_or(s(&i, "id"))
        };
        if unique.get(key).is_none_or(|v| rank >= v.1) {
            unique.insert(key.to_owned(), (i, rank, pos, ordinal, required));
        }
    }
    let mut items = unique.into_values().collect::<Vec<_>>();
    items.sort_by_key(|v| {
        if v.4 {
            (0, Reverse(0), Reverse(0))
        } else {
            (1, Reverse(v.1), Reverse(v.2))
        }
    });
    let mut bytes = 0;
    let mut count = 0;
    items.retain(|v| {
        let size = felan_json::to_string(&v.0).len();
        if count >= 256 || bytes + size > 65536 {
            state.omitted.add(
                if v.4 {
                    "required-prefix-evidence-limit"
                } else if count >= 256 {
                    "evidence-item-limit"
                } else {
                    "evidence-byte-limit"
                },
                1,
                if count >= 256 { 0 } else { size },
            );
            false
        } else {
            bytes += size;
            count += 1;
            true
        }
    });
    items.sort_by_key(|v| (v.2, v.3));
    json!({"schemaVersion":1,"items":items.into_iter().map(|v|v.0).collect::<Vec<_>>(),"omitted":state.omitted.value()})
}
