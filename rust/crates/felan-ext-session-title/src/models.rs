use crate::contracts::*;
use async_trait::async_trait;
use felan_extension::{
    Result,
    services::{ModelsService, TextModelInfo},
};
use felan_models::{AssistantMessage, Model, ModelReference};
use felan_runtime::AgentRuntime;
use serde_json::json;
use std::sync::Arc;

pub(crate) struct ModelsHost {
    pub(crate) models: Arc<dyn ModelsService>,
    pub(crate) runtime: Arc<dyn AgentRuntime>,
}

#[async_trait]
impl SessionTitleHost for ModelsHost {
    async fn prepare(
        &self,
        request: SessionTitlePreparationRequest<'_>,
    ) -> Result<Option<SessionTitlePreparation>> {
        let SessionTitlePreparationRequest {
            current_model,
            prompt,
            signal,
            ..
        } = request;
        if signal.is_cancelled() {
            return Err("This operation was aborted".into());
        }
        let Some(current_model) = current_model else {
            return Ok(None);
        };
        let mut available = self
            .models
            .get_available(Some(&current_model.provider), Some(signal))
            .await?;
        if signal.is_cancelled() {
            return Err("This operation was aborted".into());
        }
        available.retain(|model| is_candidate(&current_model.provider, model));
        Ok(Some(SessionTitlePreparation {
            prompt: prompt.into(),
            provider: current_model.provider.clone(),
            models: available,
            preferred_model: None,
        }))
    }

    async fn complete(
        &self,
        request: SessionTitleCompletionRequest<'_>,
    ) -> Result<AssistantMessage> {
        let response = self
            .models
            .complete_simple(
                &ModelReference {
                    provider: request.model.provider.clone(),
                    id: request.model.id.clone(),
                },
                request.context,
                request.options,
            )
            .await?;
        let fields = json!({
            "component": "session-title", "sessionId": request.session_id, "requestId": request.request_id,
            "model": { "provider": response.provider, "id": response.model },
            "stopReason": response.stop_reason, "usage": response.usage,
        });
        if let serde_json::Value::Object(fields) = fields {
            self.runtime
                .logger()
                .debug(fields, Some("Session title completion received."));
        }
        Ok(response)
    }

    async fn report_error(&self, failure: SessionTitleFailure<'_>) -> Option<Result<()>> {
        let fields = [
            ("component".into(), "session-title".into()),
            ("sessionId".into(), failure.session_id.into()),
            ("stage".into(), failure.stage.as_str().into()),
        ]
        .into_iter()
        .collect();
        self.runtime
            .logger()
            .warn(fields, Some("Session title generation failed."));
        Some(Ok(()))
    }

    async fn report_skip(&self, skip: SessionTitleSkip<'_>) -> Result<()> {
        let fields = [
            ("component".into(), "session-title".into()),
            ("sessionId".into(), skip.session_id.into()),
            ("reason".into(), skip.reason.as_str().into()),
        ]
        .into_iter()
        .collect();
        self.runtime
            .logger()
            .debug(fields, Some("Session title generation skipped."));
        Ok(())
    }
}

pub(crate) fn model_info(model: &Model) -> TextModelInfo {
    TextModelInfo {
        id: model.id.clone(),
        name: model.name.clone(),
        api: model.api.clone(),
        provider: model.provider.clone(),
        input: model.input.clone(),
        cost: model.cost.clone(),
        reasoning: model.reasoning,
        thinking_level_map: model.thinking_level_map.clone(),
        context_window: model.context_window,
        max_tokens: model.max_tokens,
    }
}

pub(crate) fn is_candidate(provider: &str, model: &TextModelInfo) -> bool {
    model.provider == provider && model.input.iter().any(|kind| kind == "text")
}
