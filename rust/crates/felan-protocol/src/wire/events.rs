use super::*;

pub fn stop_reason_of(v: &Value) -> Option<&str> {
    v.as_str()
        .filter(|v| matches!(*v, "stop" | "length" | "toolUse" | "error" | "aborted"))
}
pub fn parse_message_display(v: &Value) -> Result<Value> {
    parse_named("MessageDisplaySchema", v)
}
pub fn parse_active_message_display(v: &Value) -> Result<Value> {
    parse_named("ActiveMessageDisplaySchema", v)
}
pub fn read_message_display(v: &Value) -> Result<Option<Value>> {
    v.get(MESSAGE_DISPLAY_KEY)
        .map(parse_message_display)
        .transpose()
}
pub fn parse_presentation(v: &Value) -> Result<Value> {
    match parse_named("PresentationSchema", v) {
        Ok(p) => {
            if matches!(s(&p["kind"]), "status" | "progress" | "document" | "view") {
                parse_ui_presentation(&p)
            } else {
                Ok(p)
            }
        }
        Err(err) => {
            parse_named("UnknownPresentationSchema", v).map_err(|_| err)?;
            Ok(json!({"id":v["id"],"kind":"notification","level":"info","text":v["fallback"]}))
        }
    }
}
pub fn parse_interaction(v: &Value) -> Result<Value> {
    let i = parse_named("InteractionSchema", v)?;
    if i["request"]["kind"] == "form" {
        parse_ui_form(&i["request"]["form"])?;
    }
    if n(&i["expiresAt"]) < n(&i["createdAt"]) {
        return Err(invalid("Invalid interaction expiry"));
    }
    if n(&i["resolvedAt"]) < n(&i["createdAt"]) {
        return Err(invalid("Invalid interaction resolution time"));
    }
    if i["state"] == "answered" {
        validate_interaction_answer(&i, &i["result"])?;
    }
    Ok(i)
}
pub fn validate_interaction_answer(interaction: &Value, value: &Value) -> Result<Value> {
    let a = parse_named("InteractionAnswerSchema", value)?;
    let req = &interaction["request"];
    if req["kind"] != a["kind"] {
        return Err(invalid("Interaction answer kind mismatch"));
    }
    let bad = match s(&req["kind"]) {
        "select" => {
            let choices = arr(&a["choices"]);
            (req["multiple"] != true && choices.len() != 1)
                || choices
                    .iter()
                    .any(|id| !arr(&req["choices"]).iter().any(|c| c["id"] == *id))
        }
        "tool_approval" => !arr(&req["options"])
            .iter()
            .any(|c| c["id"] == a["optionId"]),
        "form" => {
            validate_ui_form_answer(&req["form"], &a)?;
            false
        }
        _ => false,
    };
    if bad {
        return Err(invalid("Invalid interaction answer selection"));
    }
    Ok(a)
}
fn validate_queue(q: &Value) -> Result<()> {
    for item in arr(q) {
        validate_prompt(&item["prompt"])?
    }
    if !unique(arr(q).iter().map(|i| &i["id"])) {
        return Err(invalid("Duplicate queue item"));
    }
    Ok(())
}
pub fn validate_snapshot_invariants(v: &Value) -> Result<()> {
    if v["history"]["revision"] != v["revision"] || v["history"]["branch"] != v["branch"] {
        return Err(invalid("Snapshot history cutover mismatch"));
    }
    let active = arr(&v["activeStreams"]);
    let complete = arr(&v["completionOnlyStreams"]);
    if active.len() + complete.len() > limits::ACTIVE_STREAMS
        || !unique(active.iter().chain(complete).map(|s| &s["id"]))
    {
        return Err(invalid("Invalid snapshot stream identities"));
    }
    if active.iter().map(|i| s(&i["text"]).len()).sum::<usize>() > limits::ACTIVE_STREAMS_BYTES {
        return Err(invalid("Active stream aggregate limit exceeded"));
    }
    for stream in active {
        if code_point_length(s(&stream["text"])) as f64 != n(&stream["offset"]) {
            return Err(invalid("Snapshot stream is not a complete prefix"));
        }
    }
    for i in arr(&v["interactions"]) {
        parse_interaction(i)?;
    }
    validate_queue(&v["queue"])
}
pub fn parse_session_snapshot(v: &Value) -> Result<Value> {
    assert_json(v, None)?;
    let mut candidate = v.clone();
    if let Some(rows) = candidate
        .get_mut("presentation")
        .and_then(Value::as_array_mut)
    {
        for row in rows {
            *row = parse_presentation(row)?;
        }
    }
    let r = parse_named("SessionSnapshotSchema", &candidate)?;
    validate_snapshot_invariants(&r)?;
    Ok(r)
}
pub fn trim_snapshot_lists(v: &Value) -> Result<Value> {
    if v.is_null() {
        return Err(type_error(
            "Cannot read properties of null (reading 'tools')",
        ));
    }
    let mut out = v.clone();
    for key in ["tools", "processes", "children"] {
        let a = v[key]
            .as_array()
            .ok_or_else(|| type_error("Cannot read properties of undefined (reading 'length')"))?;
        let mut excess = a.len().saturating_sub(limits::PAGE_ENTRIES);
        if excess == 0 {
            continue;
        }
        let mut kept = a
            .iter()
            .filter(|item| {
                let running = if key == "children" {
                    matches!(
                        s(&item["run"]["state"]),
                        "running" | "waiting" | "cancelling"
                    )
                } else {
                    item["state"] == "running"
                };
                if excess > 0 && !running {
                    excess -= 1;
                    false
                } else {
                    true
                }
            })
            .cloned()
            .collect::<Vec<_>>();
        kept.drain(..kept.len().saturating_sub(limits::PAGE_ENTRIES));
        out[key] = Value::Array(kept)
    }
    Ok(out)
}
pub fn parse_session_event(v: &Value) -> Result<Value> {
    assert_json(v, None)?;
    let mut c = v.clone();
    if c["change"]["type"] == "presentation.updated" {
        let p = c["change"]
            .get("presentation")
            .ok_or_else(|| invalid("Expected finite, acyclic JSON data"))?;
        c["change"]["presentation"] = parse_presentation(p)?
    }
    let event = parse_named("SessionEventSchema", &c)?;
    let change = &event["change"];
    match s(&change["type"]) {
        "interaction.requested" | "interaction.resolved" => {
            let i = parse_interaction(&change["interaction"])?;
            let term = matches!(s(&i["state"]), "answered" | "cancelled" | "expired");
            if term != (change["type"] == "interaction.resolved") {
                return Err(invalid("Interaction event state mismatch"));
            }
        }
        "queue.updated" => validate_queue(&change["queue"])?,
        "presentation.updated" => {
            parse_presentation(&change["presentation"])?;
        }
        _ => {}
    }
    Ok(event)
}
pub(crate) fn validate_row_event(row: &Value) -> Result<()> {
    parse_session_event(
        &json!({"v":1,"session":row["session"],"rev":row["rev"],"change":row["change"]}),
    )?;
    Ok(())
}
pub fn parse_stored_event_row(v: &Value) -> Result<Value> {
    let row = parse_named("StoredEventRowSchema", v)?;
    validate_row_event(&row)?;
    Ok(row)
}
pub fn classify_revision(current: &Value, incoming: &Value) -> Result<&'static str> {
    parse_named("RevisionSchema", current)?;
    parse_named("RevisionSchema", incoming)?;
    Ok(if n(incoming) <= n(current) {
        "duplicate"
    } else if n(incoming) == n(current) + 1. {
        "next"
    } else {
        "gap"
    })
}
pub fn classify_text_delta(
    prefix: Option<&Value>,
    v: &Value,
    state: Option<&str>,
) -> Result<&'static str> {
    let d = parse_named("TextStreamEventSchema", v)?;
    if matches!(state, Some("completion_only" | "completed")) {
        return Ok("ignore");
    }
    let stream = &d["stream"];
    let offset = n(&stream["offset"]);
    let Some(p) = prefix.filter(|p| ["id", "message", "kind"].iter().all(|k| p[k] == stream[k]))
    else {
        return Ok(if offset == 0. { "start" } else { "gap" });
    };
    let count = n(&p["offset"]);
    if count == offset {
        return Ok("append");
    }
    let text = s(&d["text"]);
    let end = offset + code_point_length(text) as f64;
    if end <= count {
        let prefix = s(&p["text"]);
        let len = (end - offset) as usize;
        let eq = if prefix.encode_utf16().count() as f64 == count {
            prefix
                .encode_utf16()
                .skip(offset as usize)
                .take(len)
                .eq(text.encode_utf16())
        } else {
            prefix
                .chars()
                .skip(offset as usize)
                .take(len)
                .eq(text.chars())
        };
        if eq {
            return Ok("duplicate");
        }
    }
    Ok("gap")
}
