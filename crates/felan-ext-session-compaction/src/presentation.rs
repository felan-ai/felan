use serde_json::{Value, json};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};
pub const COMPACTION_MESSAGE_TYPE: &str = "felan.compaction.v1";
pub fn method_for_entry(entry: &Value) -> Option<&'static str> {
    let d = &entry["details"];
    if d["namespace"] == "felan.session-compaction" && d["schemaVersion"] == 1 {
        match d["method"].as_str() {
            Some("classifier") => return Some("Classifier"),
            Some("summary") => return Some("Summary"),
            _ => (),
        }
    }
    (entry["fromHook"] != true).then_some("Native")
}
pub fn method_for_message(entries: &[Value], message: &Value) -> Option<&'static str> {
    let mut closest = None;
    let mut distance = f64::INFINITY;
    for e in entries.iter().filter(|e| {
        e["type"] == "compaction"
            && e["summary"] == message["summary"]
            && e["tokensBefore"].as_f64() == message["tokensBefore"].as_f64()
            && e["timestamp"].is_string()
    }) {
        let millis = OffsetDateTime::parse(e["timestamp"].as_str()?, &Rfc3339)
            .map(|d| (d.unix_timestamp_nanos() / 1_000_000) as f64)
            .unwrap_or(f64::NAN);
        let next = (millis - message["timestamp"].as_f64()?).abs();
        if closest.is_some() && next >= distance {
            continue;
        }
        closest = Some(e);
        distance = next;
    }
    closest.and_then(method_for_entry)
}
pub fn parse(value: &Value) -> Result<Value, String> {
    let valid = value.as_object().is_some_and(|o| {
        o.keys()
            .all(|k| matches!(k.as_str(), "tokensBefore" | "method"))
    }) && value["tokensBefore"]
        .as_f64()
        .is_some_and(|n| (0.0..=9007199254740991.).contains(&n) && n.fract() == 0.)
        && value
            .get("method")
            .is_none_or(|m| matches!(m.as_str(), Some("Classifier" | "Summary" | "Native")));
    if !valid {
        return Err("Invalid compaction presentation.".into());
    }
    let mut out = json!({"tokensBefore":value["tokensBefore"]});
    if let Some(method) = value.get("method") {
        out["method"] = method.clone();
    }
    Ok(out)
}
pub fn for_entry(entry: &Value) -> Result<Value, String> {
    let mut v = json!({"tokensBefore":entry["tokensBefore"]});
    if let Some(m) = method_for_entry(entry) {
        v["method"] = m.into();
    }
    parse(&v)
}
