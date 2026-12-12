use crate::detect::{DetectedClaudeCodeCli, js_space};
use felan_extension::{
    Command, CompletionItem, Init, Result,
    config::{Config, ConfigDefinition, ConfigField, FieldType},
    ui::UiStatusSeverity as Level,
};
use serde_json::Value;
use std::{
    path::Path,
    sync::{Arc, Mutex},
};
const DESCRIPTION: &str = "Inspect the Claude Code model provider";
#[derive(Clone)]
pub(crate) enum Activation {
    Unavailable(String),
    Detected {
        cli: DetectedClaudeCodeCli,
        models_listed: bool,
        registered: bool,
        diagnostic: Option<String>,
    },
}
pub fn definition() -> ConfigDefinition {
    let d = felan_json::parse(include_str!("config.json")).unwrap();
    let fields = d["fields"]
        .as_object()
        .unwrap()
        .iter()
        .map(|(name, v)| {
            let mut f = ConfigField::new(
                match v["type"].as_str() {
                    Some("boolean") => FieldType::Boolean,
                    Some("json") => FieldType::Json,
                    _ => FieldType::String,
                },
                v["default"].clone(),
                v["description"].as_str().unwrap(),
            );
            f.default = v.get("default").cloned();
            f.optional = v["optional"] == true;
            f.values = v
                .get("values")
                .map(|v| serde_json::from_value(v.clone()).unwrap());
            match name.as_str() {
                "forceTwoHundredK" => {
                    f.validate = Some(Arc::new(|v| {
                        (!v.as_array().is_some_and(|a| a.iter().all(Value::is_string)))
                            .then(|| "must be an array of strings".into())
                    }))
                }
                "pathToClaudeCodeExecutable" => {
                    f.validate = Some(Arc::new(|v| {
                        (!v.as_str()
                            .is_some_and(|s| Path::new(s).is_absolute() && !s.contains('\0')))
                        .then(|| "must be an absolute path".into())
                    }))
                }
                _ => {}
            }
            (name.clone(), f)
        })
        .collect();
    ConfigDefinition {
        id: "claude-code".into(),
        title: "Claude Code".into(),
        fields,
    }
}
fn completions(prefix: &str) -> Option<Vec<CompletionItem>> {
    "status"
        .starts_with(&prefix.trim_start_matches(js_space).to_lowercase())
        .then(|| {
            vec![CompletionItem {
                value: "status".into(),
                label: "status".into(),
                description: Some("Show Claude Code, provider and plan settings".into()),
            }]
        })
}
fn reply(args: &str, config: &Config, activation: &Activation) -> (Level, String) {
    if !matches!(
        args.trim_matches(js_space).to_lowercase().as_str(),
        "" | "status"
    ) {
        return (Level::Warning, "Usage: /claude-code [status]".into());
    }
    let (status, registered) = match activation {
        Activation::Unavailable(reason) => (format!("Claude Code: unavailable ({reason})"), false),
        Activation::Detected {
            cli,
            models_listed,
            registered,
            diagnostic,
        } => {
            let models = if *models_listed {
                "Models: available"
            } else {
                diagnostic.as_deref().unwrap_or("Claude Code is installed but did not list its models, which usually means it is not signed in. Run `claude`, sign in, then run `/reload` in Felan.")
            };
            (
                format!(
                    "Claude Code: {} ({})\n{models}",
                    cli.path.display(),
                    cli.version
                ),
                *registered,
            )
        }
    };
    (
        if registered {
            Level::Info
        } else {
            Level::Warning
        },
        format!(
            "{status}\nProvider: {}\nplan={}\nlongContextExtraUsage={}\nforceTwoHundredK={}",
            if registered {
                "registered"
            } else {
                "not registered"
            },
            config.get("plan").and_then(Value::as_str).unwrap_or("pro"),
            config
                .get("longContextExtraUsage")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            config
                .get("forceTwoHundredK")
                .map_or_else(|| "[]".into(), felan_json::to_string),
        ),
    )
}
pub(crate) fn register(init: &Init<'_>, activation: Arc<Mutex<Activation>>) -> Result<()> {
    let config = init.api.config.clone();
    let ui = init.api.ui.clone();
    init.api.registration.register_command_with_completions(
        "claude-code",
        Command {
            description: Some(DESCRIPTION.into()),
            handler: Arc::new(move |args, _| {
                let ui = ui.clone();
                let (level, text) = reply(args, &config, &activation.lock().unwrap());
                Box::pin(async move { ui.notify(level, &text).await })
            }),
        },
        Some(Arc::new(|p| Box::pin(async move { Ok(completions(p)) }))),
    )
}
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn settings_from_original() {
        use felan_extension::config::{ConfigOverride, resolve_configs};
        for case in felan_json::parse(include_str!("../tests/config-cases.json"))
            .unwrap()
            .as_array()
            .unwrap()
        {
            let input = case["input"].as_object().unwrap().clone();
            let got = resolve_configs(
                &[definition()],
                &[ConfigOverride {
                    extension_id: "claude-code".into(),
                    source: "Claude Code settings".into(),
                    values: input,
                }],
            );
            match got {
                Ok(map) => assert_eq!(json!(map["claude-code"]), case["values"]),
                Err(e) => assert_eq!(e, case["error"]),
            }
        }
    }

    #[test]
    fn original_command_matrix() {
        let d = definition();
        d.validate().unwrap();
        let cases = felan_json::parse(include_str!("../tests/detection.json")).unwrap();
        for case in cases["commands"].as_array().unwrap() {
            let state = &case["state"];
            let activation = if let Some(reason) = state["reason"].as_str() {
                Activation::Unavailable(reason.into())
            } else {
                Activation::Detected {
                    cli: DetectedClaudeCodeCli {
                        path: state["cli"]["path"].as_str().unwrap().into(),
                        version: state["cli"]["version"].as_str().unwrap().into(),
                    },
                    registered: state["registered"].as_bool().unwrap(),
                    models_listed: state["modelsListed"].as_bool().unwrap(),
                    diagnostic: None,
                }
            };
            let config = case["settings"]
                .as_object()
                .unwrap()
                .clone()
                .into_iter()
                .collect();
            assert_eq!(case["description"], DESCRIPTION);
            for (p, items) in case["prefixes"]
                .as_array()
                .unwrap()
                .iter()
                .zip(case["completions"].as_array().unwrap())
            {
                assert_eq!(json!(completions(p.as_str().unwrap())), *items);
            }
            for (arg, notification) in case["args"]
                .as_array()
                .unwrap()
                .iter()
                .zip(case["replies"].as_array().unwrap())
            {
                let (level, text) = reply(arg.as_str().unwrap(), &config, &activation);
                assert_eq!(json!({"level":level,"text":text}), *notification);
            }
        }
    }
}
