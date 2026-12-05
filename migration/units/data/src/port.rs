#![forbid(unsafe_code)]

use serde_json::{Value, json};

fn invalid() -> String {
    "Invalid task presentation data.".into()
}

fn task_id(value: &Value) -> Result<&str, String> {
    value
        .as_str()
        .filter(|s| {
            s.strip_prefix("T-").is_some_and(|id| {
                id.len() == 6
                    && id
                        .bytes()
                        .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
            })
        })
        .ok_or_else(invalid)
}

pub fn parse_task_view_request(value: Value) -> Result<Value, String> {
    let object = value.as_object().ok_or_else(invalid)?;
    if object
        .keys()
        .any(|key| key != "viewId" && key != "selectedTaskId")
    {
        return Err(invalid());
    }
    let view = value["viewId"]
        .as_str()
        .filter(|s| {
            (1..=80).contains(&s.len())
                && s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
        })
        .ok_or_else(invalid)?;
    let mut result = json!({"viewId":view});
    if let Some(selected) = object
        .get("selectedTaskId")
        .filter(|v| !crate::js::is_undefined(v))
    {
        result["selectedTaskId"] = Value::from(task_id(selected)?);
    }
    Ok(result)
}

pub fn parse_task_view_action(value: Value) -> Result<Value, String> {
    let object = value.as_object().ok_or_else(invalid)?;
    match (value["action"].as_str(), object.len()) {
        (Some("close"), 1) => Ok(json!({"action":"close"})),
        (Some("detail"), 2) => Ok(json!({"action":"detail", "taskId":task_id(&value["taskId"])?})),
        _ => Err(invalid()),
    }
}
