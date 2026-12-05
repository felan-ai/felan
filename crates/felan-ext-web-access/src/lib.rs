//! Bounded web discovery and matching passages from public pages.
mod config;
mod content_find;
mod credentials;
mod extract;
mod http;
mod input;
mod output;
mod pdf;
mod providers;
mod registry;
mod ssrf;

use async_trait::async_trait;
use felan_extension::{Extension, ExtensionTool, Init, Result, config::ConfigDefinition};
use felan_models::Tool;
use serde_json::Value;
use std::sync::{Arc, LazyLock};

static DEFINITIONS: LazyLock<Value> = LazyLock::new(|| {
    felan_json::parse(include_str!("definitions.json")).expect("generated web-access definitions")
});
fn js_space(c: char) -> bool {
    matches!(c,'\u{9}'..='\u{d}'|' '|'\u{a0}'|'\u{1680}'|'\u{2000}'..='\u{200a}'|'\u{2028}'|'\u{2029}'|'\u{202f}'|'\u{205f}'|'\u{3000}'|'\u{feff}')
}
fn js_trim(s: &str) -> &str {
    s.trim_matches(js_space)
}

#[derive(Default)]
pub struct WebAccessExtension;
#[async_trait]
impl Extension for WebAccessExtension {
    fn name(&self) -> &str {
        "@felan-ai/ext-web-access"
    }
    fn config_definition(&self) -> Option<ConfigDefinition> {
        Some(config::definition())
    }
    async fn register(&self, init: &mut Init<'_>) -> Result<()> {
        let config = Arc::new(config::settings(&init.api.config));
        for spec in DEFINITIONS["tools"].as_array().expect("generated tools") {
            let declaration: Tool =
                serde_json::from_value(spec.clone()).expect("generated declaration");
            let search = declaration.name == "web_search";
            let config = config.clone();
            let events = init.api.registration.clone();
            let runtime = init.api.runtime.clone();
            let tool = ExtensionTool {
                declaration,
                label: spec["label"].as_str().unwrap().into(),
                mode: None,
                replay: None,
                output_schema: None,
                prepare: None,
                host: init.api.actions.clone(),
                execute: Arc::new(move |_, args, signal, _, ctx| {
                    let config = config.clone();
                    let runtime = runtime.clone();
                    let events = events.clone();
                    Box::pin(async move {
                        if search {
                            let (queries, selection, options) = input::search(&args, &config)?;
                            let env = providers::ProviderEnvironment {
                                config: &config,
                                runtime: runtime.as_ref(),
                                signal,
                                registry: ctx.model_registry.as_deref(),
                            };
                            let transport = http::EndpointTransport {
                                config: &config,
                                signal,
                            };
                            let mut batches = Vec::with_capacity(queries.len());
                            for query in queries {
                                let outcome = providers::search_providers(
                                    &query,
                                    selection.clone(),
                                    &options,
                                    &env,
                                    &transport,
                                )
                                .await?;
                                batches.push(output::SearchBatch { query, outcome });
                            }
                            output::search(batches)
                        } else {
                            let p = input::fetch(&args)?;
                            let pages =
                                extract::pages(p.urls, &config, &events, p.ignore_llms_txt, signal)
                                    .await?;
                            output::fetch(pages, &p.queries, p.limit)
                        }
                    })
                }),
            };
            init.api
                .registration
                .register_tool(Arc::new(tool), Default::default())?;
        }
        Ok(())
    }
}
#[cfg(all(test, unix))]
#[path = "../tests/providers/replay.rs"]
mod provider_tests;
#[cfg(test)]
mod tests;
