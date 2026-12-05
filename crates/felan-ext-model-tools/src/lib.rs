mod classify;
mod images;

use async_trait::async_trait;
use felan_agent::AgentToolResult;
use felan_extension::{
    Extension, ExtensionApi, ExtensionTool, Init, Result, ToolExecutor,
    hooks::SessionStart,
    services::{MODELS_SERVICE, Requirements},
};
use serde_json::{Value, json};
use std::sync::{
    Arc, LazyLock,
    atomic::{AtomicBool, Ordering},
};

pub struct ModelToolsExtension;

fn blank(text: &str) -> bool {
    text.chars().all(|c| matches!(c, '\u{9}'..='\u{d}'|' '|'\u{a0}'|'\u{1680}'|'\u{2000}'..='\u{200a}'|'\u{2028}'|'\u{2029}'|'\u{202f}'|'\u{205f}'|'\u{3000}'|'\u{feff}'))
}

fn result(details: Value) -> AgentToolResult {
    let mut result = AgentToolResult::new();
    result.insert(
        "content".into(),
        json!([{ "type":"text", "text":felan_json::to_string(&details) }]),
    );
    result.insert("details".into(), details);
    result
}

fn register_tool(api: &ExtensionApi, name: &str, execute: ToolExecutor) -> Result<()> {
    static DEFINITIONS: LazyLock<Value> = LazyLock::new(|| {
        felan_json::parse(include_str!("definitions.json")).expect("recorded tool definitions")
    });
    let definition = &DEFINITIONS[name];
    api.registration.register_tool(
        Arc::new(ExtensionTool {
            declaration: serde_json::from_value(definition.clone()).map_err(|e| e.to_string())?,
            label: definition["label"].as_str().expect("tool label").into(),
            mode: None,
            replay: None,
            output_schema: None,
            prepare: None,
            host: api.actions.clone(),
            execute,
        }),
        Default::default(),
    )
}

#[async_trait]
impl Extension for ModelToolsExtension {
    fn name(&self) -> &str {
        "@felan-ai/ext-model-tools"
    }
    fn service_requirements(&self) -> Requirements {
        Requirements {
            optional: vec![MODELS_SERVICE.key()],
            ..Default::default()
        }
    }
    async fn register(&self, init: &mut Init<'_>) -> Result<()> {
        let api = &init.api;
        let models = api.services.get(&MODELS_SERVICE)?;
        if api.runtime.classifier().is_some() {
            let runtime = api.runtime.clone();
            register_tool(
                api,
                "classify",
                Arc::new(move |_, input, signal, _, _| {
                    let runtime = runtime.clone();
                    Box::pin(async move { classify::execute(&*runtime, &input, signal).await })
                }),
            )?;
        }
        let Some(models) = models else { return Ok(()) };
        let runtime = api.runtime.clone();
        let service = models.clone();
        let execute: ToolExecutor = Arc::new(move |_, input, signal, _, _| {
            let runtime = runtime.clone();
            let service = service.clone();
            Box::pin(async move { images::execute(&*runtime, &*service, &input, signal).await })
        });
        if !images::discover(&*models, None)
            .await
            .unwrap_or_default()
            .is_empty()
        {
            return register_tool(api, "generate_images", execute);
        }
        let late_api = api.clone();
        let registered = Arc::new(AtomicBool::new(false));
        api.registration.on::<SessionStart>(move |_, _| {
            let registered = registered.clone();
            let api = late_api.clone();
            let models = models.clone();
            let execute = execute.clone();
            Box::pin(async move {
                if !registered.load(Ordering::Acquire)
                    && !images::discover(&*models, None)
                        .await
                        .unwrap_or_default()
                        .is_empty()
                    && !registered.swap(true, Ordering::AcqRel)
                    && let Err(e) = register_tool(&api, "generate_images", execute)
                {
                    registered.store(false, Ordering::Release);
                    return Err(e);
                }
                Ok(None)
            })
        })?;
        Ok(())
    }
}
