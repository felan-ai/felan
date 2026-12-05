use crate::managed;
use felan_extension::{
    Command, CompletionItem, Init, Result,
    config::{Config, ConfigDefinition, ConfigField, FieldType},
    services::{InstallResult, RUNTIME_DEPENDENCIES_SERVICE, RuntimeDependenciesService},
    ui::UiStatusSeverity as Level,
};
use felan_runtime::CancellationToken;
use serde_json::Value;
use std::{
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};
const DESCRIPTION: &str = "Inspect or install the Claude Code model provider";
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
    let p = prefix
        .trim_start_matches(|c: char| c.is_whitespace() || c == '\u{feff}')
        .to_lowercase();
    let values: Vec<_> = [
        (
            "status",
            "Show Claude Agent SDK, provider and plan settings",
        ),
        (
            "install",
            "Install the managed Claude Agent SDK through the local Felan host",
        ),
    ]
    .into_iter()
    .filter(|(k, _)| k.starts_with(&p))
    .map(|(k, d)| CompletionItem {
        value: k.into(),
        label: k.into(),
        description: Some(d.into()),
    })
    .collect();
    (!values.is_empty()).then_some(values)
}
async fn reply(
    args: &str,
    c: &Config,
    registered: bool,
    inspect: impl Future<Output = Result<std::path::PathBuf>>,
    svc: Option<&dyn RuntimeDependenciesService>,
    signal: Option<&CancellationToken>,
) -> (Level, String) {
    match args.trim().to_lowercase().as_str() {
        "" | "status" => {
            let (level, status) = match inspect.await {
                Ok(_) => (Level::Info, format!("available ({})", managed::VERSION)),
                Err(e) => (Level::Warning, format!("unavailable ({e})")),
            };
            (
                level,
                format!(
                    "Claude Agent SDK: {status}\nProvider: {}\nplan={}\nlongContextExtraUsage={}\nforceTwoHundredK={}",
                    if registered {
                        "registered"
                    } else {
                        "not registered"
                    },
                    c["plan"].as_str().unwrap_or("pro"),
                    c["longContextExtraUsage"],
                    felan_json::to_string(&c["forceTwoHundredK"])
                ),
            )
        }
        "install" => {
            let Some(svc) = svc else {
                return(Level::Warning,"Claude Code installation requires the local Felan host with a runtime-dependencies provider.".into());
            };
            match svc.install("claude-code",signal).await {
              Ok(InstallResult::Installed) => (Level::Info,"Claude Agent SDK installed successfully. Start a new session or reload to load Claude models.".into()),
              Ok(InstallResult::Cancelled(v) | InstallResult::Unavailable(v)) => (Level::Warning,v),
              Err(_) if signal.is_some_and(CancellationToken::is_cancelled) => (Level::Warning,"Claude Code installation request cancelled.".into()),
              Err(e) => (Level::Error,format!("Claude Code installation failed: {e}")),
            }
        }
        _ => (
            Level::Warning,
            "Usage: /claude-code [status|install]".into(),
        ),
    }
}
pub fn register(init: &Init<'_>, registered: Arc<AtomicBool>) -> Result<()> {
    let dep = init.api.services.get(&RUNTIME_DEPENDENCIES_SERVICE)?;
    let c = init.api.config.clone();
    let ui = init.api.ui.clone();
    let rt = init.api.runtime.clone();
    init.api.registration.register_command_with_completions(
        "claude-code",
        Command {
            description: Some(DESCRIPTION.into()),
            handler: Arc::new(move |args, ctx| {
                let (ui, c, dep, rt) = (ui.clone(), c.clone(), dep.clone(), rt.clone());
                let registered = registered.load(Ordering::Acquire);
                Box::pin(async move {
                    let (level, text) = reply(
                        args,
                        &c,
                        registered,
                        managed::inspect(rt.as_ref()),
                        dep.as_deref(),
                        ctx.signal.as_ref(),
                    )
                    .await;
                    ui.notify(level, &text).await
                })
            }),
        },
        Some(Arc::new(|p| Box::pin(async move { Ok(completions(p)) }))),
    )
}
#[cfg(test)]
mod tests {
    use super::*;
    use async_trait::async_trait;
    use serde_json::json;
    struct Service(String);
    #[async_trait]
    impl RuntimeDependenciesService for Service {
        async fn install(&self, id: &str, _: Option<&CancellationToken>) -> Result<InstallResult> {
            assert_eq!(id, "claude-code");
            match self.0.as_str() {
                "installed" => Ok(InstallResult::Installed),
                "cancelled" => Ok(InstallResult::Cancelled("not approved".into())),
                "unavailable" => Ok(InstallResult::Unavailable("not approved".into())),
                _ => Err("offline".into()),
            }
        }
    }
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
    #[tokio::test]
    async fn original_command_matrix() {
        let d = definition();
        d.validate().unwrap();
        for case in felan_json::parse(include_str!("../tests/command-cases.json"))
            .unwrap()
            .as_array()
            .unwrap()
        {
            assert_eq!(case["description"], DESCRIPTION);
            assert_eq!(case["name"], d.id);
            let mut c: Config = d
                .fields
                .iter()
                .filter_map(|(k, f)| f.default.clone().map(|v| (k.clone(), v)))
                .collect();
            c.extend(case["overrides"].as_object().unwrap().clone());
            for v in case["completions"].as_array().unwrap() {
                assert_eq!(
                    json!(completions(v["prefix"].as_str().unwrap())),
                    v["items"]
                );
            }
            let svc = Service(case["install"].as_str().unwrap().into());
            let signal = CancellationToken::new();
            if svc.0 == "aborted" {
                signal.cancel();
            }
            for row in case["replies"].as_array().unwrap() {
                let unavailable = async {
                    Err("The managed Claude Agent SDK supports macOS and Linux only; Windows paths are not supported.".into())
                };
                let (l, t) = reply(
                    row["args"].as_str().unwrap(),
                    &c,
                    false,
                    unavailable,
                    (svc.0 != "absent").then_some(&svc as &dyn RuntimeDependenciesService),
                    Some(&signal),
                )
                .await;
                assert_eq!(json!([{ "text":t,"level":l}]), row["notifications"]);
            }
        }
    }
}
