use super::*;
use indexmap::IndexMap;
fn fact_kind(k: &str) -> bool {
    matches!(
        k,
        "request"
            | "constraint"
            | "decision"
            | "open-loop"
            | "file-state"
            | "failure"
            | "task-state"
            | "background-job"
    )
}
fn valid(v: &Value) -> bool {
    let len = |v: &Value, n| v.as_str().is_some_and(|s| s.encode_utf16().count() <= n);
    fact_kind(s(v, "kind"))
        && len(&v["key"], 512)
        && len(&v["text"], 2048)
        && v["sourceIds"]
            .as_array()
            .is_some_and(|a| a.len() <= 32 && a.iter().all(|i| len(i, 256)))
}
pub(crate) fn latest_continuity(entries: &[Value]) -> Option<Value> {
    entries
        .iter()
        .rev()
        .filter(|e| e["type"] == "compaction")
        .find_map(|e| read_details(&e["details"]))
}
fn read_details(d: &Value) -> Option<Value> {
    let c = &d["continuity"];
    if d["namespace"] != "felan.session-compaction"
        || d["schemaVersion"] != 1
        || c["schemaVersion"] != 1
    {
        return None;
    }
    let mut facts = vec![];
    for f in c["facts"].as_array()?.iter().take(128) {
        if !valid(f) {
            return None;
        }
        facts.push(
            json!({"key":f["key"],"kind":f["kind"],"text":f["text"],"sourceIds":f["sourceIds"]}),
        );
    }
    let o = &c["omitted"];
    let count = |k: &str| {
        o[k].as_f64()
            .filter(|n| (0.0..=9007199254740991.).contains(n) && n.fract() == 0.)
            .unwrap_or(0.)
    };
    let reasons = arr(&o["reasons"])
        .iter()
        .filter_map(Value::as_str)
        .take(32)
        .collect::<Vec<_>>();
    Some(
        json!({"schemaVersion":1,"facts":facts,"omitted":{"itemCount":count("itemCount"),"byteCount":count("byteCount"),"reasons":reasons}}),
    )
}
pub(crate) fn merge_continuity(prior: Option<&Value>, evidence: &Value) -> Value {
    merge_resolutions(prior, evidence, &[])
}
pub(crate) fn merge_resolutions(
    prior: Option<&Value>,
    evidence: &Value,
    resolutions: &[Value],
) -> Value {
    let proofs: HashSet<_> = resolutions
        .iter()
        .filter(|r| {
            arr(&evidence["items"]).iter().any(|e| {
                r["evidenceId"] == e["id"]
                    && ((r["mode"] == "override" && e["provenance"] == "requested")
                        || (r["mode"] == "positive"
                            && e["provenance"] == "recorded-result"
                            && matches!(s(e, "status"), "succeeded" | "completed" | "cancelled")))
            })
        })
        .map(|r| s(r, "targetKey"))
        .collect();
    let mut merged = IndexMap::new();
    for f in prior
        .into_iter()
        .flat_map(|p| arr(&p["facts"]))
        .filter(|f| valid(f) && !proofs.contains(s(f, "key")))
    {
        merged.insert(s(f, "key").to_owned(), f.clone());
    }
    let mut order = HashMap::new();
    for (i, e) in arr(&evidence["items"]).iter().enumerate() {
        let source = s(e, "sourceId");
        order.insert(source, i as i64);
        let k = s(e, "kind");
        let (kind, prefix) = match k {
            "request" | "constraint" | "decision" | "open-loop" => (k, k),
            "file" if e["status"] != "failed" => ("file-state", "file-result"),
            "error" | "test" | "command" if e["status"] == "failed" => ("failure", "failure"),
            "task" => ("task-state", "task"),
            "background-job" => ("background-job", "background"),
            _ => continue,
        };
        let key = if k == "file" && arr(&e["paths"]).len() == 1 {
            format!("file:{}", e["paths"][0].as_str().unwrap_or(""))
        } else {
            e["key"]
                .as_str()
                .map(String::from)
                .unwrap_or_else(|| format!("{prefix}:{}", s(e, "id")))
        };
        let text = sanitize(s(e, "text"), 2048);
        if !text.is_empty() {
            let f = json!({"key":key,"kind":kind,"text":text,"sourceIds":[source]});
            merged.insert(key, f);
        }
    }
    let mut facts = merged.into_values().collect::<Vec<_>>();
    facts.sort_by_cached_key(|f| {
        std::cmp::Reverse(
            arr(&f["sourceIds"])
                .iter()
                .map(|s| order.get(s.as_str().unwrap_or("")).copied().unwrap_or(-1))
                .max()
                .unwrap_or(i64::MIN)
                + if matches!(
                    s(f, "kind"),
                    "request" | "constraint" | "decision" | "open-loop"
                ) {
                    1000
                } else {
                    800
                },
        )
    });
    let mut used = 0;
    let mut count = 0;
    let mut omitted = Omitted::default();
    facts.retain(|f| {
        if count >= 128 {
            omitted.add("continuity-item-limit", 1, 0);
            return false;
        }
        let size = felan_json::to_string(f).len();
        if used + size > 32768 {
            omitted.add("continuity-byte-limit", 1, size);
            return false;
        }
        count += 1;
        used += size;
        true
    });
    json!({"schemaVersion":1,"facts":facts,"omitted":omitted.value()})
}
pub(crate) fn render_continuity(c: &Value) -> String {
    let mut lines = arr(&c["facts"])
        .iter()
        .map(|f| format!("- [{}] {}", s(f, "kind"), s(f, "text")))
        .collect::<Vec<_>>();
    let o = &c["omitted"];
    let (i, b) = (
        o["itemCount"].as_f64().unwrap_or(0.),
        o["byteCount"].as_f64().unwrap_or(0.),
    );
    if i > 0. || b > 0. {
        lines.push(format!(
            "- [bounded] Additional continuity was omitted ({i} items, {b} bytes)."
        ));
    }
    sanitize(&lines.join("\n"), 32768)
}
