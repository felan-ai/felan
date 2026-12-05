use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[serde(default, rename_all = "camelCase")]
pub struct CompactionSettings {
    pub enabled: bool,
    pub reserve_tokens: u64,
    pub keep_recent_tokens: u64,
}

impl Default for CompactionSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            reserve_tokens: 16_384,
            keep_recent_tokens: 20_000,
        }
    }
}

fn js_string(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Array(a) => a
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
        _ => felan_json::to_string(v),
    }
}
fn token_setting(v: Option<&Value>, path: &str) -> Result<Option<u64>, String> {
    v.map(|v| {
        v.as_f64()
            .filter(|n| (0.0..=9_007_199_254_740_991.0).contains(n) && n.fract() == 0.)
            .map(|n| n as u64)
            .ok_or_else(|| {
                format!(
                    "Invalid {path} setting: {}. Expected a non-negative safe integer.",
                    js_string(v)
                )
            })
    })
    .transpose()
}

impl CompactionSettings {
    /// Resolve the `compaction` section after the host has merged project and user settings.
    pub fn resolve(
        section: &Value,
        model: Option<&felan_models::ModelReference>,
    ) -> Result<Self, String> {
        let defaults = Self::default();
        let key = model.map(|m| format!("{}/{}", m.provider, m.id));
        let resolve = |field: &str, fallback| {
            let ordinary = token_setting(section.get(field), &format!("compaction.{field}"))?;
            if let Some(key) = &key
                && let Some(entry) = section["modelOverrides"].get(key)
            {
                let path = format!("compaction.modelOverrides[\"{key}\"]");
                if !entry.is_object() {
                    return Err(format!(
                        "Invalid {path} setting: {}. Expected an object.",
                        js_string(entry)
                    ));
                }
                if let Some(value) = token_setting(entry.get(field), &format!("{path}.{field}"))? {
                    return Ok(value);
                }
            }
            Ok(ordinary.unwrap_or(fallback))
        };
        let enabled = match &section["enabled"] {
            Value::Bool(b) => *b,
            Value::Number(n) => n.as_f64() != Some(0.),
            Value::String(s) => !s.is_empty(),
            _ => true,
        };
        Ok(Self {
            enabled,
            reserve_tokens: resolve("reserveTokens", defaults.reserve_tokens)?,
            keep_recent_tokens: resolve("keepRecentTokens", defaults.keep_recent_tokens)?,
        })
    }
}
