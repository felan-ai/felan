use crate::PROVIDER_ID;
use felan_extension::{
    Result,
    config::{Config, ConfigDefinition, ConfigField, ConfigOverride, FieldType, resolve_configs},
};
use serde_json::{Value, json};
use std::{path::Path, sync::Arc};

pub(crate) fn definition() -> ConfigDefinition {
    let mut path = ConfigField::new(
        FieldType::String,
        Value::Null,
        "Absolute path to the agy executable instead of looking it up on PATH",
    );
    path.default = None;
    path.optional = true;
    path.validate = Some(Arc::new(|value| {
        (!value
            .as_str()
            .is_some_and(|s| Path::new(s).is_absolute() && !s.contains('\0')))
        .then(|| "must be an absolute path without NUL bytes".into())
    }));
    let mut context = ConfigField::new(
        FieldType::Number,
        Value::Null,
        "Override the estimated context window in tokens for every Antigravity model",
    );
    context.default = None;
    context.optional = true;
    context.validate = Some(Arc::new(|value| {
        (!value.as_f64().is_some_and(|n| n > 0.0 && n.fract() == 0.0))
            .then(|| "must be a positive integer".into())
    }));
    ConfigDefinition {
        id: PROVIDER_ID.into(),
        title: "Antigravity".into(),
        fields: [
            ("enabled".into(), ConfigField::new(FieldType::Boolean, json!(true),
                "Offer Antigravity models when the agy CLI is installed. They run under your agy sign-in")),
            ("pathToAgyExecutable".into(), path),
            ("contextWindow".into(), context),
        ].into_iter().collect(),
    }
}

pub(crate) struct Settings {
    pub enabled: bool,
    pub path: Option<String>,
    pub context_window: Option<f64>,
}

pub(crate) fn settings(config: &Config) -> Result<Settings> {
    let resolved = resolve_configs(
        &[definition()],
        &[ConfigOverride {
            extension_id: PROVIDER_ID.into(),
            values: config.clone(),
            source: "Antigravity settings".into(),
        }],
    )?;
    let config = &resolved[PROVIDER_ID];
    Ok(Settings {
        enabled: config["enabled"].as_bool().unwrap_or(true),
        path: config
            .get("pathToAgyExecutable")
            .and_then(Value::as_str)
            .map(str::to_owned),
        context_window: config.get("contextWindow").and_then(Value::as_f64),
    })
}
