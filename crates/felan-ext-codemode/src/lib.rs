//! The local codemode tool and its QuickJS sandbox.

mod catalog;
mod execute;
mod output;
mod pending;
mod source;
mod vm;

use std::sync::{Arc, LazyLock, Mutex};

use async_trait::async_trait;
use felan_extension::{
    Extension, ExtensionTool, Init, Reach, ToolExposure, ToolMetadata,
    hooks::{BeforeAgentStart, SessionStart},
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
        let listed = Arc::new(Mutex::new(None::<Vec<String>>));
        let loadout_listed = listed.clone();
        let execute_registration = reg.clone();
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
                    let registration = execute_registration.clone();
                    Box::pin(async move {
                        execute::execute(
                            id,
                            args["code"].as_str().unwrap_or_default(),
                            signal,
                            update,
                            ctx,
                            runtime.as_ref(),
                            registration.pending_namespaces()?,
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
                reaches_tools: Some(Arc::new(|_| Reach::Words(Vec::new()))),
                prepare_loadout: Some(Arc::new(move |loadout| {
                    let listed = loadout_listed.lock().unwrap().clone();
                    match catalog::loadout(loadout, mode, listed.as_deref()) {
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
        let prompt_host = host.clone();
        let prompt_registration = reg.clone();
        reg.on::<BeforeAgentStart>(move |event, ctx| {
            let active = prompt_host.get_active_tools();
            let registered = ctx.session().and_then(|session| session.all_tools());
            let pending = prompt_registration.pending_namespaces();
            let listed = listed.clone();
            Box::pin(async move {
                let active = active?;
                let registered = registered?;
                *listed.lock().unwrap() = Some(
                    registered
                        .iter()
                        .filter(|tool| {
                            matches!(tool.metadata.exposure, ToolExposure::Direct)
                                && active.contains(&tool.tool.declaration().name)
                        })
                        .map(|tool| tool.tool.declaration().name.clone())
                        .collect(),
                );
                let section = if active.iter().any(|name| name == NAME) {
                    catalog::section(&registered, &active, &pending?, mode, budget)?
                } else {
                    None
                };
                event.edit_options(|options| {
                    if let Some(section) = section {
                        options.sections.insert(NAME.into(), section);
                    } else {
                        options.sections.shift_remove(NAME);
                    }
                });
                Ok(None)
            })
        })?;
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
