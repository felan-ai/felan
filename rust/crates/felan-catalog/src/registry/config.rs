use std::{path::Path, sync::LazyLock};

use regex::Regex;
use serde_json::Value;

use crate::builtin_catalog;

pub(super) fn parse(text: &str, path: &Path) -> Result<Value, String> {
    static COMMENTS: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#""(?:\\.|[^"\\])*"|//[^\n]*"#).expect("valid JSON comment regex")
    });
    static TRAILING_COMMAS: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#""(?:\\.|[^"\\])*"|,([\s\u{feff}]*[}\]])"#).expect("valid JSON comma regex")
    });
    static VALIDATOR: LazyLock<jsonschema::Validator> = LazyLock::new(|| {
        jsonschema::validator_for(builtin_catalog().models_config_schema())
            .expect("generated models.json schema compiles")
    });
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let text = COMMENTS.replace_all(text, |c: &regex::Captures<'_>| {
        if c[0].starts_with('"') {
            c[0].to_owned()
        } else {
            String::new()
        }
    });
    let text = TRAILING_COMMAS.replace_all(&text, |c: &regex::Captures<'_>| {
        c.get(1)
            .unwrap_or_else(|| c.get(0).expect("whole match"))
            .as_str()
            .to_owned()
    });
    let parsed = felan_json::parse(&text).map_err(|error| {
        format!(
            "Failed to parse models.json: {error}\n\nFile: {}",
            path.display()
        )
    })?;
    let errors = VALIDATOR
        .iter_errors(&parsed)
        .map(|e| {
            let path = e.instance_path().to_string();
            let path = path.trim_start_matches('/').replace('/', ".");
            let path = if path.is_empty() { "root" } else { &path };
            format!(
                "  - {path}: does not match schema constraint {}",
                e.schema_path()
            )
        })
        .collect::<Vec<_>>();
    if errors.is_empty() {
        Ok(parsed["providers"].clone())
    } else {
        Err(format!(
            "Invalid models.json schema:\n{}\n\nFile: {}",
            errors.join("\n"),
            path.display()
        ))
    }
}
