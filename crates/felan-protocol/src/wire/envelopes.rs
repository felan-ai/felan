use super::*;
use regex::Regex;
use std::sync::LazyLock;

pub fn validate_base64(data: &Value, max_bytes: Option<f64>) -> Result<usize> {
    let Some(text) = data.as_str() else {
        if data.is_null() {
            return Err(type_error(
                "Cannot read properties of null (reading 'length')",
            ));
        }
        let len = data
            .as_array()
            .map(|a| a.len() as f64)
            .or_else(|| data.get("length").and_then(Value::as_f64));
        return Err(if len.is_some_and(|n| n % 4. == 0.) {
            type_error("data.endsWith is not a function")
        } else {
            invalid("Invalid base64 data")
        });
    };
    let b = text.as_bytes();
    if !b.len().is_multiple_of(4) {
        return Err(invalid("Invalid base64 data"));
    }
    let pad = if b.ends_with(b"==") {
        2
    } else {
        usize::from(b.ends_with(b"="))
    };
    let mut last = 0;
    for &c in &b[..b.len() - pad] {
        last = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return Err(invalid("Invalid base64 data")),
        }
    }
    if (pad == 2 && last & 15 != 0) || (pad == 1 && last & 3 != 0) {
        return Err(invalid("Noncanonical base64 data"));
    }
    let len = b.len() / 4 * 3 - pad;
    if max_bytes.is_some_and(|max| len as f64 > max) {
        return Err(invalid("Decoded byte limit exceeded"));
    }
    Ok(len)
}
pub fn validate_prompt(prompt: &Value) -> Result<()> {
    if prompt.is_null() {
        return Err(type_error(
            "Cannot read properties of null (reading 'attachments')",
        ));
    }
    let attachments = &prompt["attachments"];
    if !(attachments.is_null() || attachments.is_array() || attachments.is_string()) {
        return Err(type_error(
            "object is not iterable (cannot read property Symbol(Symbol.iterator))",
        ));
    }
    for a in arr(attachments) {
        if a.is_null() {
            return Err(type_error(
                "Cannot read properties of null (reading 'type')",
            ));
        }
        if a["type"] == "image" {
            validate_base64(
                a.get("data").ok_or_else(|| {
                    type_error("Cannot read properties of undefined (reading 'length')")
                })?,
                None,
            )?;
        }
    }
    Ok(())
}
pub fn request_timestamp(id: &str) -> Result<u64> {
    static UUID: LazyLock<Regex> = LazyLock::new(|| Regex::new(UUID_V7_PATTERN).unwrap());
    let err = || invalid("Mutation request ID must be UUIDv7");
    if !UUID.is_match(id) {
        return Err(err());
    }
    u64::from_str_radix(&format!("{}{}", &id[..8], &id[9..13]), 16).map_err(|_| err())
}
pub fn request_retain_until(id: &str, admitted_at: f64) -> Result<f64> {
    if admitted_at.fract() != 0. || !(0.0..=9_007_199_254_740_991.).contains(&admitted_at) {
        return Err(invalid("Invalid admission time"));
    }
    Ok(admitted_at.max(request_timestamp(id)? as f64) + limits::REQUEST_RETENTION_MS as f64)
}
fn check_version(v: &Value) -> Result<()> {
    if v.get("v").is_some_and(|v| n(v) != 1.) {
        return Err(ProtocolValidationError::new(
            json!("protocol_mismatch"),
            "Unsupported protocol version",
        ));
    }
    Ok(())
}
fn assert_envelope_depth(v: &Value, depth: usize) -> Result<()> {
    if !(v.is_object() || v.is_array()) {
        return Ok(());
    }
    if depth > limits::DEPTH {
        return Err(invalid("JSON nesting limit exceeded"));
    }
    if let Some(o) = v.as_object() {
        for child in o.values() {
            assert_envelope_depth(child, depth + 1)?
        }
    }
    if let Some(a) = v.as_array() {
        for child in a {
            assert_envelope_depth(child, depth + 1)?
        }
    }
    Ok(())
}
pub fn parse_client_envelope(value: &Value) -> Result<Value> {
    assert_envelope_depth(value, 0)?;
    assert_json(value, None)?;
    if value["op"] == "config.set" && value["params"].get("expectedRevision").is_some() {
        return Err(invalid(
            "config.set.expectedRevision is obsolete; configuration uses locked field merges",
        ));
    }
    check_version(value)?;
    let mut v = parse_named("ClientEnvelopeSchema", value)?;
    let def =
        operation_definition(s(&v["op"])).ok_or_else(|| invalid("Schema validation failed"))?;
    if def.scope == "host" && value.get("session").is_some() {
        return Err(invalid("Host operation must not name a session"));
    }
    if def.mutation {
        let id = s(&v["id"]);
        request_timestamp(id)?;
        v["id"] = json!(id.to_ascii_lowercase())
    }
    let p = &v["params"];
    match s(&v["op"]) {
        "prompt" | "steer" | "follow_up" => validate_prompt(p)?,
        "command.invoke" if p.get("attachments").is_some() => validate_prompt(p)?,
        "queue.update" => {
            let edits = arr(&p["edits"]);
            if !unique(edits.iter().map(|e| &e["id"])) {
                return Err(invalid("Duplicate queue edit"));
            }
            for e in edits {
                if e["op"] == "replace" {
                    validate_prompt(&e["prompt"])?;
                }
            }
        }
        "processes.write" => {
            validate_base64(&p["data"], Some(limits::PROCESS_WRITE_BYTES as f64))?;
        }
        "remote.configure" => {
            parse_remote_configure_params(p)?;
        }
        "config.set" if p["values"].as_object().is_none_or(|o| o.is_empty()) => {
            return Err(invalid("Empty configuration update"));
        }
        "config.get" | "config.set" if p["scope"] == "session" && v.get("session").is_none() => {
            return Err(invalid("Session configuration requires a session"));
        }
        _ => {}
    }
    if (v["op"] == "config.set" && p["scope"] != "global" && p["values"].get("voice").is_some())
        || (v["op"] == "sessions.create" && p["config"].get("voice").is_some())
    {
        return Err(invalid("Voice uses global configuration"));
    }
    Ok(v)
}
pub fn parse_operation_result(op: &str, value: &Value) -> Result<Value> {
    let v = parse_named(&format!("ResultSchemas.{op}"), value)?;
    match op {
        "remote.status" | "remote.configure" => {
            parse_remote_status(&v)?;
        }
        "attach" => {
            let snap = &v["snapshot"];
            validate_snapshot_invariants(snap)?;
            for p in arr(&snap["presentation"]) {
                parse_presentation(p)?;
            }
        }
        "processes.read" => {
            let bytes = validate_base64(&v["data"], Some(limits::PROCESS_READ_BYTES as f64))?;
            if n(&v["nextOffset"]) != n(&v["offset"]) + bytes as f64 {
                return Err(invalid("Process output offset mismatch"));
            }
        }
        _ => {}
    }
    Ok(v)
}
pub fn parse_server_envelope(v: &Value, op: Option<&str>) -> Result<Value> {
    check_version(v)?;
    if v.get("re").is_some() {
        if v["outcome"] == "accepted" {
            let op = op.filter(|s| !s.is_empty()).ok_or_else(|| {
                invalid("Accepted responses require the outstanding request operation")
            })?;
            let mut r = parse_named("AcceptedResponseHeaderSchema", v)?;
            let result = v
                .get("result")
                .ok_or_else(|| invalid("Expected finite, acyclic JSON data"))?;
            r["result"] = parse_operation_result(op, result)?;
            return Ok(r);
        }
        return parse_named("RejectedResponseSchema", v);
    }
    if v.get("stream").is_some() {
        return parse_named("TextStreamEventSchema", v);
    }
    if v.get("presentationEvent").is_some() {
        return parse_named("PresentationEventSchema", v);
    }
    if v.get("interaction").is_some() {
        let r = parse_named("InteractionNotificationSchema", v)?;
        let i = parse_interaction(&r["interaction"])?;
        if i["scope"]["kind"] != "host" {
            return Err(invalid(
                "Session interactions require the revisioned event stream",
            ));
        }
        return Ok(r);
    }
    parse_session_event(v)
}
pub fn parse_control_request(v: &Value) -> Result<Value> {
    let r = parse_named("ControlRequestSchema", v)?;
    if r["op"] != "host.status" {
        request_timestamp(s(&r["id"]))?;
    }
    Ok(r)
}
pub fn parse_control_response(v: &Value) -> Result<Value> {
    let r = parse_named("ControlResponseSchema", v)?;
    if (r["outcome"] == "rejected") != r.get("error").is_some() {
        return Err(invalid("Control response outcome mismatch"));
    }
    Ok(r)
}
fn canonical(v: &Value) -> String {
    match v {
        Value::Array(a) => format!(
            "[{}]",
            a.iter().map(canonical).collect::<Vec<_>>().join(",")
        ),
        Value::Object(o) => {
            let mut items = o.iter().collect::<Vec<_>>();
            items.sort_by(|(a, _), (b, _)| a.encode_utf16().cmp(b.encode_utf16()));
            format!(
                "{{{}}}",
                items
                    .into_iter()
                    .map(|(k, v)| format!("{}:{}", to_string(&json!(k)), canonical(v)))
                    .collect::<Vec<_>>()
                    .join(",")
            )
        }
        v => to_string(v),
    }
}
fn payload(request: &Value) -> String {
    let mut p = json!({"op":request["op"],"params":request["params"]});
    if let Some(v) = request.get("session") {
        p["session"] = v.clone()
    }
    canonical(&p)
}
pub fn canonical_request_payload(v: &Value) -> Result<String> {
    Ok(payload(&parse_client_envelope(v)?))
}
pub fn compare_request_payload(previous: Option<&Value>, next: &Value) -> Result<&'static str> {
    let next = parse_client_envelope(next)?;
    let Some(prev) = previous else {
        return Ok("unavailable");
    };
    let prev = parse_client_envelope(prev)?;
    Ok(
        if prev["id"] == next["id"] && payload(&prev) == payload(&next) {
            "same"
        } else {
            "conflict"
        },
    )
}
pub fn parse_stored_request_record(v: &Value) -> Result<Value> {
    let mut r = parse_named("StoredRequestRecordSchema", v)?;
    if n(&r["retainUntil"]) < request_retain_until(s(&r["id"]), n(&r["admittedAt"]))? {
        return Err(invalid(
            "Request retention is shorter than the retry lifetime",
        ));
    }
    let raw = framing::command_json(s(&r["payload"]), &r["id"])?;
    let request = parse_client_envelope(&raw)?;
    let op = s(&request["op"]);
    let def = operation_definition(op).ok_or_else(|| invalid("Schema validation failed"))?;
    if def.storage != "durable"
        || !def.mutation
        || request.get("session") != r.get("session")
        || payload(&request) != s(&r["payload"])
    {
        return Err(invalid("Invalid durable command identity"));
    }
    if r["state"]["phase"] == "terminal" {
        let outcome = parse_server_envelope(&v["state"]["response"], Some(op))?;
        if outcome["re"] != r["id"] {
            return Err(invalid("Request outcome identity mismatch"));
        }
        r["state"]["response"] = outcome;
    }
    Ok(r)
}
