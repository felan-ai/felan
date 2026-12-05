use async_trait::async_trait;
use felan_ext_codex::CodexExtension;
use felan_extension::{
    ExecutionContribution, Extension, Init, Result,
    config::{Config, ConfigDefinition},
    services::{Requirements, ServiceAccess},
};
use felan_models::{AssistantMessageEventStream, Context, Model, StreamFn, StreamOptions};
use felan_models_responses::ResponsesOptions;
use std::sync::Arc;

pub(crate) struct Codex;

#[async_trait]
impl Extension for Codex {
    fn name(&self) -> &str {
        CodexExtension.name()
    }
    fn config_definition(&self) -> Option<ConfigDefinition> {
        CodexExtension.config_definition()
    }
    fn service_requirements(&self) -> Requirements {
        CodexExtension.service_requirements()
    }
    fn execution(
        &self,
        config: &Config,
        services: &ServiceAccess,
    ) -> Option<Arc<dyn ExecutionContribution>> {
        let native = CodexExtension.execution(config, services)?;
        Some(Arc::new(Execution {
            native,
            config: Arc::new(config.clone()),
        }))
    }
    async fn register(&self, init: &mut Init<'_>) -> Result<()> {
        CodexExtension.register(init).await
    }
}

struct Execution {
    native: Arc<dyn ExecutionContribution>,
    config: Arc<Config>,
}

impl ExecutionContribution for Execution {
    fn wrap_stream_fn(&self, original: Arc<dyn StreamFn>) -> Arc<dyn StreamFn> {
        Arc::new(CodexStream {
            original: self.native.wrap_stream_fn(original),
            config: self.config.clone(),
        })
    }
    fn supports_native_thinking_updates(&self, model: &Model) -> bool {
        self.native.supports_native_thinking_updates(model)
    }
}

struct CodexStream {
    original: Arc<dyn StreamFn>,
    config: Arc<Config>,
}

impl StreamFn for CodexStream {
    fn stream(
        &self,
        model: &Model,
        context: &Context,
        options: StreamOptions,
    ) -> Result<AssistantMessageEventStream> {
        let mut options = ResponsesOptions::from(options);
        options.transport = options.common.transport.take();
        options.service_tier = options.common.service_tier.take();
        options.text_verbosity = options.common.text_verbosity.take();
        CodexExtension::prepare_response_options(&self.config, model, &mut options);
        options.common.transport = options.transport;
        options.common.service_tier = options.service_tier;
        options.common.text_verbosity = options.text_verbosity;
        self.original.stream(model, context, options.common)
    }
}
