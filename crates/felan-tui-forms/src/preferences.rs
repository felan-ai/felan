use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DisplayMode {
    #[default]
    Inline,
    Overlay,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SingleSelectLayout {
    #[default]
    Auto,
    List,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct AskUserConfig {
    pub display_mode: DisplayMode,
    pub single_select_layout: SingleSelectLayout,
    pub overlay_toggle_key: String,
    pub comment_toggle_key: String,
}

impl Default for AskUserConfig {
    fn default() -> Self {
        Self {
            display_mode: DisplayMode::Inline,
            single_select_layout: SingleSelectLayout::Auto,
            overlay_toggle_key: "alt+o".into(),
            comment_toggle_key: "ctrl+g".into(),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum ShortcutOverride {
    #[default]
    Inherit,
    Disabled,
    Key(String),
}

pub(crate) fn js_whitespace(c: char) -> bool {
    matches!(c, '\t'..='\r' | ' ' | '\u{a0}' | '\u{1680}' | '\u{2000}'..='\u{200a}' | '\u{2028}' | '\u{2029}' | '\u{202f}' | '\u{205f}' | '\u{3000}' | '\u{feff}')
}

pub(crate) fn trim(text: &str) -> &str {
    text.trim_matches(js_whitespace)
}

pub fn normalize_ask_user_shortcut(value: Option<Option<&str>>) -> ShortcutOverride {
    let value = match value {
        None => return ShortcutOverride::Inherit,
        Some(None) => return ShortcutOverride::Disabled,
        Some(Some(value)) => trim(value).to_lowercase(),
    };
    if matches!(value.as_str(), "" | "off" | "none" | "disabled") {
        return ShortcutOverride::Disabled;
    }
    if !value.bytes().all(|b| b.is_ascii_graphic())
        || value.starts_with('+')
        || value.ends_with('+')
        || value.contains("++")
    {
        return ShortcutOverride::Inherit;
    }
    ShortcutOverride::Key(value)
}

pub(crate) fn js_string(value: &serde_json::Value) -> String {
    use serde_json::Value;
    match value {
        Value::String(s) => s.clone(),
        Value::Array(values) => values
            .iter()
            .map(|v| {
                if v.is_null() {
                    String::new()
                } else {
                    js_string(v)
                }
            })
            .collect::<Vec<_>>()
            .join(","),
        Value::Object(_) => "[object Object]".into(),
        _ => felan_json::to_string(value),
    }
}

pub(crate) fn truthy(value: &serde_json::Value) -> bool {
    use serde_json::Value;
    match value {
        Value::Null => false,
        Value::Bool(v) => *v,
        Value::String(s) => !s.is_empty(),
        Value::Number(n) => n.as_f64().is_some_and(|n| n != 0.0),
        _ => true,
    }
}

pub(crate) fn timer_duration(ms: f64) -> std::time::Duration {
    let ms = if (1.0..=f64::from(i32::MAX)).contains(&ms) {
        ms as u64
    } else {
        1
    };
    std::time::Duration::from_millis(ms)
}
