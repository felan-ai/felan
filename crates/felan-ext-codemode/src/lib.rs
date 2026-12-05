//! The local codemode tool and its QuickJS sandbox.

mod catalog;
mod execute;
mod output;
mod source;
mod vm;

use std::sync::{Arc, LazyLock};

use async_trait::async_trait;
use felan_extension::{
    Extension, ExtensionTool, Init, Reach, ToolExposure, ToolMetadata, hooks::SessionStart,
};
use felan_models::Tool;
use serde_json::{Value, json};

pub const PACKAGE: &str = "@felan-ai/felan/codemode";
const NAME: &str = "codemode";
static DEFINITION: LazyLock<Value> = LazyLock::new(|| {
    felan_json::parse(include_str!("definition.json")).expect("generated codemode definition")
});

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LocalCodemodeMode {
    #[default]
    Off,
    On,
    Only,
}

impl LocalCodemodeMode {
    pub fn from_settings(settings: &Value) -> Result<Self, String> {
        let Some(value) = settings.get("codemode") else {
            return Ok(Self::Off);
        };
        let object = value.as_object().ok_or("codemode must be an object")?;
        match object.get("mode") {
            None => Ok(Self::Off),
            Some(Value::String(mode)) if mode == "off" => Ok(Self::Off),
            Some(Value::String(mode)) if mode == "on" => Ok(Self::On),
            Some(Value::String(mode)) if mode == "only" => Ok(Self::Only),
            _ => Err("codemode.mode must be \"off\", \"on\", or \"only\"".into()),
        }
    }

    fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::On => "on",
            Self::Only => "only",
        }
    }
}

pub struct CodemodeExtension {
    pub mode: LocalCodemodeMode,
    pub inline_budget: Option<f64>,
}

fn string(key: &str) -> &str {
    DEFINITION[key].as_str().expect("generated definition text")
}

fn words(code: &str) -> impl Iterator<Item = &str> {
    code.split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
        .filter(|s| !s.is_empty())
}

fn reaches(input: &serde_json::Map<String, Value>) -> Reach {
    let source = input
        .get("code")
        .and_then(Value::as_str)
        .unwrap_or_default();
    if words(source).any(|s| {
        matches!(
            s,
            "searchTools" | "describeTool" | "describeNamespace" | "ALL_TOOLS"
        )
    }) {
        Reach::All
    } else {
        Reach::Words(words(source).map(str::to_owned).collect())
    }
}

#[async_trait]
impl Extension for CodemodeExtension {
    fn name(&self) -> &str {
        PACKAGE
    }

    async fn register(&self, init: &mut Init<'_>) -> felan_extension::Result<()> {
        if self.mode == LocalCodemodeMode::Off {
            return Ok(());
        }
        let reg = &init.api.registration;
        let host = init.api.actions.clone();
        let runtime = init.api.runtime.clone();
        let logger = runtime.clone();
        let mode = self.mode;
        let budget = self.inline_budget.filter(|b| b.is_finite() && *b >= 0.);
        reg.register_tool(
            Arc::new(ExtensionTool {
                declaration: Tool {
                    name: string("name").into(),
                    description: string("description").into(),
                    parameters: DEFINITION["parameters"].clone(),
                    constrained_sampling: Some(DEFINITION["constrainedSampling"].clone()),
                },
                label: NAME.into(),
                host: host.clone(),
                mode: None,
                replay: None,
                output_schema: None,
                prepare: None,
                execute: Arc::new(move |id, args, signal, update, ctx| {
                    let runtime = runtime.clone();
                    Box::pin(async move {
                        execute::execute(
                            id,
                            args["code"].as_str().unwrap_or_default(),
                            signal,
                            update,
                            ctx,
                            runtime.as_ref(),
                        )
                        .await
                    })
                }),
            }),
            ToolMetadata {
                prompt_snippet: Some(string("promptSnippet").into()),
                prompt_guidelines: DEFINITION["promptGuidelines"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect(),
                default_active: Some(false),
                exposure: ToolExposure::ModelOnly,
                reaches_tools: Some(Arc::new(reaches)),
                prepare_loadout: Some(Arc::new(move |loadout| {
                    match catalog::loadout(loadout, mode, budget) {
                        Ok(changes) => Some(changes),
                        Err(error) => {
                            logger.logger().warn(
                                json!({"error":error})
                                    .as_object_mut()
                                    .map(std::mem::take)
                                    .unwrap_or_default(),
                                Some("Could not prepare codemode tool descriptions"),
                            );
                            None
                        }
                    }
                })),
                ..Default::default()
            },
        )?;
        reg.on::<SessionStart>(move |_, _| {
            let host = host.clone();
            Box::pin(async move {
                let mut active = host.get_active_tools()?;
                active.push(NAME.into());
                host.set_active_tools(active)?;
                Ok(None)
            })
        })
        .map(|_| ())
    }
}

#[cfg(all(test, unix))]
mod tests;
