//! The DiscreteStack provider registration.

mod auth;
pub mod data;

use async_trait::async_trait;
pub use auth::{
    Auth, AuthCheck, Credential, CredentialLookup, INVALID_KEY_TYPE, LOGIN_NAME, LOGIN_PROMPT,
    LoginPrompt, ResolvedAuth, login,
};
use data::{DISCRETESTACK_MODELS, DISCRETESTACK_PROVIDER_ID};
use felan_catalog::registry::ModelRegistry;
use felan_extension::{Extension, Init, Result, providers::ModelProvider};
use felan_models::{
    AssistantMessage, AssistantMessageEvent, AssistantMessageEventStream, Context, Model,
    OpenAiCompletions, RequestAuth, StopReason, StreamFn, StreamOptions,
};
use felan_runtime::AgentRuntime;
use futures::StreamExt;
use std::{sync::Arc, time::SystemTime};

#[derive(Clone, Default)]
pub struct DiscreteStackExtension {
    credentials: Option<Arc<dyn CredentialLookup>>,
}

impl DiscreteStackExtension {
    pub fn with_credentials(credentials: Arc<dyn CredentialLookup>) -> Self {
        Self {
            credentials: Some(credentials),
        }
    }
}

#[async_trait]
impl Extension for DiscreteStackExtension {
    fn name(&self) -> &str {
        "@felan-ai/ext-discretestack"
    }

    async fn register(&self, init: &mut Init<'_>) -> Result<()> {
        init.api
            .registration
            .register_provider(Arc::new(create_discrete_stack_provider(
                init.api.runtime.clone(),
                self.credentials.clone(),
            )))
    }
}

#[derive(Clone)]
pub struct DiscreteStackProvider {
    runtime: Arc<dyn AgentRuntime>,
    credentials: Option<Arc<dyn CredentialLookup>>,
    models: Option<Arc<[Model]>>,
}

pub fn create_discrete_stack_provider(
    runtime: Arc<dyn AgentRuntime>,
    credentials: Option<Arc<dyn CredentialLookup>>,
) -> DiscreteStackProvider {
    DiscreteStackProvider {
        runtime,
        credentials,
        models: None,
    }
}

impl DiscreteStackProvider {
    /// Applies host catalog overlays. An invalid overlay restores the native model list.
    pub fn apply_model_overlays(&mut self, catalog: &ModelRegistry) -> Result<()> {
        self.models = None;
        self.models = catalog
            .overlay_native_models(self.id(), &*DISCRETESTACK_MODELS)?
            .map(Arc::from);
        Ok(())
    }

    pub fn name(&self) -> &'static str {
        data::DISCRETESTACK_PROVIDER_NAME
    }

    pub async fn check_auth(&self) -> Result<Option<AuthCheck>> {
        auth::check(&*self.runtime, self.credentials.as_deref()).await
    }

    pub async fn resolve_discrete_stack_auth(
        &self,
        options: &StreamOptions,
    ) -> Result<Option<ResolvedAuth>> {
        auth::resolve(&*self.runtime, self.credentials.as_deref(), options).await
    }

    fn stream_using(
        &self,
        model: &Model,
        context: &Context,
        mut options: StreamOptions,
        adapter: impl StreamFn + 'static,
    ) -> AssistantMessageEventStream {
        let provider = self.clone();
        let mut model = model.clone();
        let context = context.clone();
        let signal = options.signal.clone();
        let timestamp = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as i64;
        let (sender, stream) = AssistantMessageEventStream::channel();
        tokio::spawn(async move {
            let request = async {
                let resolved = provider
                    .resolve_discrete_stack_auth(&options)
                    .await?
                    .ok_or_else(|| {
                        format!("Provider is not configured: {DISCRETESTACK_PROVIDER_ID}")
                    })?;
                model.base_url = resolved.auth.base_url.into();
                options.api_key = Some(resolved.auth.api_key);
                let mut env = resolved.env;
                env.extend(std::mem::take(&mut options.env));
                options.env = env;
                adapter.stream(&model, &context, options)
            }
            .await;
            drop(context);
            match request {
                Ok(mut source) => {
                    while let Some(event) = source.next().await {
                        sender.push(event);
                    }
                }
                Err(error_message) => {
                    let reason = if signal.is_cancelled() {
                        StopReason::Aborted
                    } else {
                        StopReason::Error
                    };
                    sender.push(AssistantMessageEvent::Error {
                        reason,
                        error: AssistantMessage {
                            role: Default::default(),
                            content: vec![],
                            api: model.api,
                            provider: model.provider,
                            model: model.id,
                            usage: Default::default(),
                            stop_reason: reason,
                            timestamp,
                            error_message: Some(error_message),
                            response_id: None,
                            response_model: None,
                            raw_stop_reason: None,
                            provider_thinking_level: None,
                            thinking_level: None,
                            diagnostics: None,
                            deferred: None,
                            end_turn: None,
                            duration_ms: None,
                        },
                    });
                }
            }
        });
        stream
    }
}

impl StreamFn for DiscreteStackProvider {
    fn stream(
        &self,
        model: &Model,
        context: &Context,
        options: StreamOptions,
    ) -> Result<AssistantMessageEventStream> {
        Ok(self.stream_using(model, context, options, OpenAiCompletions))
    }
}

#[async_trait]
impl ModelProvider for DiscreteStackProvider {
    fn id(&self) -> &str {
        DISCRETESTACK_PROVIDER_ID
    }

    fn models(&self) -> &[Model] {
        self.models.as_deref().unwrap_or(&*DISCRETESTACK_MODELS)
    }

    async fn configured(&self) -> Result<bool> {
        Ok(self.check_auth().await?.is_some())
    }

    async fn resolve_auth(&self, _: &Model, options: &StreamOptions) -> Result<RequestAuth> {
        Ok(self
            .resolve_discrete_stack_auth(options)
            .await?
            .map(|resolved| RequestAuth {
                api_key: Some(resolved.auth.api_key),
                env: resolved.env,
                ..Default::default()
            })
            .unwrap_or_default())
    }
}

#[cfg(test)]
mod parity;
