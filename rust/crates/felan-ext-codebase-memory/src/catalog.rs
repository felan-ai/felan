use serde_json::Value;
use std::{
    collections::HashMap,
    sync::{LazyLock, OnceLock},
};

pub(crate) static DEFINITIONS: LazyLock<Value> = LazyLock::new(|| {
    felan_json::parse(include_str!("definitions.json"))
        .expect("generated Codebase Memory definitions")
});
struct Command {
    schema: &'static Value,
    validator: OnceLock<jsonschema::Validator>,
}
static COMMANDS: LazyLock<HashMap<&str, Command>> = LazyLock::new(|| {
    DEFINITIONS["direct"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| {
            (
                t["name"].as_str().unwrap(),
                Command {
                    schema: &t["parameters"],
                    validator: OnceLock::new(),
                },
            )
        })
        .collect()
});
pub(crate) fn validate(name: &str, args: &Value) -> Result<(), String> {
    let entry = COMMANDS.get(name).ok_or_else(|| {
        let prefix: Vec<_> = name.encode_utf16().take(80).collect();
        format!(
            "Unsupported Codebase Memory command: {}",
            String::from_utf16_lossy(&prefix)
        )
    })?;
    if !args.is_object() {
        return Err(format!("Invalid arguments for {name}: expected an object."));
    }
    let schema = entry.schema;
    let validator = entry
        .validator
        .get_or_init(|| jsonschema::validator_for(schema).expect("generated raw command schema"));
    if validator.is_valid(args) {
        return Ok(());
    }
    let required: Vec<_> = schema["required"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|s| s.as_str().unwrap())
        .collect();
    let optional: Vec<_> = schema["properties"]
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .filter(|k| !required.contains(k))
        .collect();
    let fields = |names: &[&str]| {
        if names.is_empty() {
            "none".into()
        } else {
            names.join(", ")
        }
    };
    Err(format!(
        "Invalid arguments for {name}: expected the command schema; required fields: {}; optional fields: {}. Unknown fields are not allowed.",
        fields(&required),
        fields(&optional)
    ))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn validates_raw_catalog() {
        for row in felan_json::parse(include_str!("../tests/validation.json"))
            .unwrap()
            .as_array()
            .unwrap()
        {
            let name = row["command"].as_str().unwrap();
            let args = &row["args"];
            let outcome = validate(name, args);
            match outcome {
                Ok(()) => assert_eq!(args, &row["result"], "{row}"),
                Err(e) => assert_eq!(Some(e.as_str()), row["error"].as_str(), "{row}"),
            }
        }
    }
}
