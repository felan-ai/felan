use crate::{Error, Result};
use serde_json::{Value, json};
pub(crate) fn event(v: &Value) -> Result<Value> {
    if v["type"] != "message_update" {
        return Ok(v.clone());
    }
    if v["message"]["role"] != "assistant" {
        return Err(Error::new(
            "invalid_request",
            "Invalid assistant update event.",
        ));
    }
    let mut delta = v["assistantMessageEvent"].clone();
    let obj = delta
        .as_object_mut()
        .ok_or_else(|| Error::new("invalid_request", "Invalid assistant update event."))?;
    let partial = obj.shift_remove("partial");
    if delta["type"] == "toolcall_start" {
        let t = partial
            .as_ref()
            .and_then(|p| p["content"].get(delta["contentIndex"].as_u64()? as usize))
            .filter(|t| t["type"] == "toolCall")
            .ok_or_else(|| Error::new("invalid_request", "Invalid tool-call start event."))?;
        delta["id"] = t["id"].clone();
        delta["toolName"] = t["name"].clone();
    }
    Ok(json!({"type":"message_update","usage":v["message"]["usage"],"assistantMessageEvent":delta}))
}
pub(crate) fn frame(id: &str, n: u64, data: &Value) -> Value {
    json!({"v":1,"session":id,"presentationEvent":{"sequence":n,"data":data}})
}
