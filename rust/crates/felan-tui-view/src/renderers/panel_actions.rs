use felan_protocol::wire::{parse_ui_presentation, validate_ui_action};
use serde_json::{Value, json};

use crate::transcript::items;

pub fn panel_source(source: &Value) -> Result<Value, String> {
    let source = parse_ui_presentation(source).map_err(|error| error.to_string())?;
    if matches!(source["kind"].as_str(), Some("view" | "document")) {
        Ok(source)
    } else {
        Err("Expected a view or document.".into())
    }
}

pub fn update_panel_source(current: &mut Value, next: &Value) -> Result<bool, String> {
    let next = parse_ui_presentation(next).map_err(|error| error.to_string())?;
    if next["kind"] != current["kind"]
        || next["id"] != current["id"]
        || !matches!(next["kind"].as_str(), Some("view" | "document"))
    {
        return Ok(false);
    }
    *current = next;
    Ok(true)
}

pub fn element_action(
    source: &Value,
    id: &str,
    item_id: Option<&str>,
    values: Value,
) -> Option<Value> {
    let action = items(&source["actions"]).find(|action| action["id"] == id)?;
    if action["target"] == "item"
        && (source["kind"] != "view"
            || !items(&source["items"]).any(|item| item["id"].as_str() == item_id))
    {
        return None;
    }
    let mut request = json!({"elementId": source["id"], "revision": source["revision"], "actionId": action["id"], "outcome": action["outcome"], "values": values});
    if action["target"] == "item"
        && let Some(item) = item_id
    {
        request["itemId"] = json!(item);
    }
    Some(request)
}

pub fn checked_action(
    source: &Value,
    id: &str,
    item_id: Option<&str>,
    values: Value,
) -> Result<Option<Value>, String> {
    element_action(source, id, item_id, values)
        .map(|request| validate_ui_action(source, &request).map_err(|error| error.to_string()))
        .transpose()
}
