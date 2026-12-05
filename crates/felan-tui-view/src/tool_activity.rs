mod state;
pub use state::*;

use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum LocalToolDisplayMode {
    #[default]
    Grouped,
    Full,
}

pub fn get_local_tool_display_mode(settings: &Value) -> Result<LocalToolDisplayMode, &'static str> {
    use LocalToolDisplayMode::*;
    let settings = settings.as_object().ok_or("Settings must be an object")?;
    let Some(tui) = settings.get("felanTui") else {
        return Ok(Grouped);
    };
    let tui = tui.as_object().ok_or("felanTui must be an object")?;
    match tui.get("toolDisplay") {
        None => Ok(Grouped),
        Some(value) if value == "grouped" => Ok(Grouped),
        Some(value) if value == "full" => Ok(Full),
        _ => Err("felanTui.toolDisplay must be \"grouped\" or \"full\""),
    }
}

pub fn is_renderer_preserved(tool_name: &str) -> bool {
    tool_name == "ask_user"
}

mod presentation;
mod read_command;
pub use presentation::*;
pub(crate) use state::timestamp;
