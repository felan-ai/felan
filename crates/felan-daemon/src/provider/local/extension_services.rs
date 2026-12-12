#[cfg(all(test, unix))]
mod image_provider;

use super::LocalService;
use crate::provider::{ServicePort, SessionInputs};
use async_trait::async_trait;
use felan_extension::{Result, services::*};
use felan_models::{
    AssistantMessage, AssistantMessageEvent as Event, AssistantMessageEventStream,
    CancellationToken, Context, Model, ModelReference, StopReason, StreamFn, StreamOptions,
};
use futures::StreamExt;
use serde_json::json;
use sha2::{Digest, Sha256};

#[async_trait]
impl UsageService for LocalService {
    async fn query_savings(
        &self,
        from: i64,
        to: i64,
        signal: Option<&CancellationToken>,
    ) -> Result<SavingsSummary> {
        let v = self
            .call(
                "querySavings",
                json!({"from":from,"to":to}),
                signal.cloned().unwrap_or_default(),
            )
            .await
            .map_err(|e| e.message)?;
        Ok(SavingsSummary {
            saved_cost_usd: v["savedCostUsd"].as_f64().ok_or("Invalid savings total")?,
            has_unpriced_measurements: v["hasUnpricedMeasurements"]
                .as_bool()
                .ok_or("Invalid savings report")?,
        })
    }
}
fn allowed(inputs: &SessionInputs, provider: &str, id: &str) -> bool {
    inputs
        .allowed_models
        .as_ref()
        .is_none_or(|a| a.iter().any(|r| r.provider == provider && r.id == id))
}
async fn available(inputs: &SessionInputs, provider: Option<&str>) -> Result<Vec<Model>> {
    let mut models = if let Some(registry) = inputs.session_models.get() {
        registry.get_available_for(provider).await?
    } else {
        inputs
            .models
            .available_models(provider)
            .await?
            .into_iter()
            .cloned()
            .collect()
    };
    models.retain(|m| {
        provider.is_none_or(|p| m.provider == p) && allowed(inputs, &m.provider, &m.id)
    });
    Ok(models)
}
fn check_signal(s: Option<&CancellationToken>) -> Result<()> {
    if s.is_some_and(CancellationToken::is_cancelled) {
        Err("Model request aborted.".into())
    } else {
        Ok(())
    }
}
fn redact<T>(m: &mut AssistantMessage<T>) {
    m.diagnostics = None;
    m.error_message = match m.stop_reason {
        StopReason::Error => Some("Model request failed.".into()),
        StopReason::Aborted => Some("Model request aborted.".into()),
        _ => None,
    };
}
async fn model_events(
    session: Option<&SessionInputs>,
    gate: &super::Gate,
    reference: &ModelReference,
    ctx: &Context,
    opts: ModelCallOptions,
    tx: Option<&felan_models::EventSender>,
) -> Event {
    let signal = opts.signal.unwrap_or_default();
    let run = async {
        let _guard = gate
            .enter()
            .map_err(|_| "Model inference is unavailable before activation or while settling.")?;
        check_signal(Some(&signal))?;
        let session = session.ok_or("Model scope is unavailable.")?;
        let model = available(session, Some(&reference.provider))
            .await?
            .into_iter()
            .find(|m| m.id == reference.id)
            .ok_or("Requested model is unavailable in this session.")?;
        let id = felan_json::to_string(&json!([
            session.session_id,
            opts.session_id.unwrap_or_default()
        ]));
        let stop = signal.child_token();
        let _cancel = stop.clone().drop_guard();
        let o = StreamOptions {
            signal: stop,
            session_id: Some(format!("felan-models:{}", hex::encode(Sha256::digest(id)))),
            max_tokens: opts.max_tokens,
            reasoning: opts.reasoning,
            cache_retention: opts.cache_retention,
            max_retries: opts.max_retries,
            timeout_ms: opts.timeout_ms,
            ..Default::default()
        };
        let registry: &dyn StreamFn = match session.session_models.get() {
            Some(registry) => registry.as_ref(),
            None => session.models.as_ref(),
        };
        let mut stream = registry
            .stream(&model, ctx, o)
            .map_err(|_| "Model request failed.")?;
        loop {
            let event = tokio::select! {biased; _=gate.signal.cancelled()=>return Err("Model request aborted.".into()), _=signal.cancelled()=>return Err("Model request aborted.".into()), e=stream.next()=>e};
            let mut e = event.ok_or("Model stream closed without a final message")?;
            match e {
                Event::Done {
                    ref mut message, ..
                }
                | Event::Error {
                    error: ref mut message,
                    ..
                } => {
                    redact(message);
                    return Ok(e);
                }
                _ if tx.is_none() => continue,
                _ => (),
            }
            let m = match &mut e {
                Event::Start { partial }
                | Event::TextStart { partial, .. }
                | Event::TextDelta { partial, .. }
                | Event::TextEnd { partial, .. }
                | Event::ThinkingStart { partial, .. }
                | Event::ThinkingDelta { partial, .. }
                | Event::ThinkingEnd { partial, .. }
                | Event::ToolcallStart { partial, .. }
                | Event::ToolcallDelta { partial, .. }
                | Event::ToolcallEnd { partial, .. } => partial,
                Event::Done { .. } | Event::Error { .. } => continue,
            };
            redact(m);
            if let Some(tx) = tx {
                tx.push(e)
            }
        }
    };
    match run.await {
        Ok(event) => event,
        Err(message) => {
            let reason = if signal.is_cancelled() || gate.signal.is_cancelled() {
                StopReason::Aborted
            } else {
                StopReason::Error
            };
            Event::Error {
                reason,
                error: AssistantMessage {
                    role: Default::default(),
                    content: vec![],
                    api: String::new(),
                    provider: reference.provider.clone(),
                    model: reference.id.clone(),
                    usage: Default::default(),
                    stop_reason: reason,
                    timestamp: crate::lifecycle::now() as i64,
                    response_id: None,
                    response_model: None,
                    raw_stop_reason: None,
                    provider_thinking_level: None,
                    thinking_level: None,
                    diagnostics: None,
                    deferred: None,
                    error_message: Some(message),
                    end_turn: None,
                    duration_ms: None,
                },
            }
        }
    }
}
#[derive(Clone, Copy)]
enum ImageSource {
    Extension,
    Catalog,
}

async fn available_images(
    inputs: &SessionInputs,
    provider: Option<&str>,
    signal: &CancellationToken,
) -> Result<Vec<(ImageModelInfo, ImageSource)>> {
    let mut ext = match inputs.session_models.get() {
        Some(registry) => registry.extension_images(provider).await?,
        None => Default::default(),
    };
    let builtin = match &inputs.image_models {
        Some(models) if !provider.is_some_and(|id| ext.contains_key(id)) => {
            models.available_images(provider, signal).await?
        }
        _ => Vec::new(),
    };
    let mut models = Vec::new();
    for model in builtin {
        if let Some(replacement) = ext.get_mut(&model.provider) {
            models.extend(replacement.drain(..).map(|m| (m, ImageSource::Extension)));
        } else {
            models.push((model, ImageSource::Catalog));
        }
    }
    models.extend(
        ext.into_values()
            .flatten()
            .map(|m| (m, ImageSource::Extension)),
    );
    models.retain(|(m, _)| {
        provider.is_none_or(|p| p == m.provider) && allowed(inputs, &m.provider, &m.id)
    });
    check_signal(Some(signal))?;
    Ok(models)
}

#[async_trait]
impl ModelsService for LocalService {
    async fn subscription_usage(
        &self,
        model: &ModelReference,
        signal: Option<&CancellationToken>,
    ) -> Result<Option<SubscriptionUsage>> {
        let _guard = self.gate.enter().map_err(|e| e.message)?;
        let Some(port) = self
            .session
            .as_ref()
            .and_then(|s| s.ports.get("subscriptions"))
        else {
            return Ok(None);
        };
        let signal = signal.cloned().unwrap_or_default();
        Ok(tokio::select! {
            biased;
            _ = self.gate.signal.cancelled() => None,
            result = port.subscription_usage(model, &signal) => result,
        })
    }
    async fn get_available(
        &self,
        provider: Option<&str>,
        signal: Option<&CancellationToken>,
    ) -> Result<Vec<TextModelInfo>> {
        check_signal(signal)?;
        let models = if let Some(session) = &self.session {
            available(session, provider).await?
        } else {
            let _guard = self.gate.enter().map_err(|e| e.message)?;
            let models = self
                .maintenance
                .as_ref()
                .and_then(|maintenance| maintenance.models.get())
                .ok_or("Host models are unavailable before activation or while settling.")?;
            models
                .available_models(provider)
                .await?
                .into_iter()
                .cloned()
                .collect()
        };
        check_signal(signal)?;
        Ok(models
            .into_iter()
            .map(|m| TextModelInfo {
                id: m.id,
                name: m.name,
                api: m.api,
                provider: m.provider,
                input: m.input,
                cost: m.cost,
                reasoning: m.reasoning,
                thinking_level_map: m.thinking_level_map,
                context_window: m.context_window,
                max_tokens: m.max_tokens,
            })
            .collect())
    }
    async fn complete_simple(
        &self,
        model: &ModelReference,
        ctx: Context,
        opts: ModelCallOptions,
    ) -> Result<AssistantMessage> {
        match model_events(self.session.as_deref(), &self.gate, model, &ctx, opts, None).await {
            Event::Done { message, .. } | Event::Error { error: message, .. } => Ok(message),
            _ => unreachable!("model_events only returns terminal events"),
        }
    }
    fn stream_simple(
        &self,
        reference: &ModelReference,
        ctx: Context,
        opts: ModelCallOptions,
    ) -> AssistantMessageEventStream {
        let (tx, rx) = AssistantMessageEventStream::channel();
        let session = self.session.clone();
        let reference = reference.clone();
        let gate = self.gate.clone();
        tokio::spawn(async move {
            let terminal =
                model_events(session.as_deref(), &gate, &reference, &ctx, opts, Some(&tx)).await;
            tx.push(terminal);
        });
        rx
    }
    async fn get_available_images(
        &self,
        provider: Option<&str>,
        signal: Option<&CancellationToken>,
    ) -> Result<Vec<ImageModelInfo>> {
        check_signal(signal)?;
        let inputs = self.session.as_ref().ok_or("Model scope is unavailable.")?;
        let signal = signal.cloned().unwrap_or_default();
        let models = tokio::select! {
            biased;
            _ = signal.cancelled() => return Err("Model request aborted.".into()),
            models = available_images(inputs, provider, &signal) => models?,
        };
        Ok(models.into_iter().map(|(model, _)| model).collect())
    }
    async fn generate_images(
        &self,
        model: &ModelReference,
        ctx: ImagesContext,
        signal: Option<&CancellationToken>,
    ) -> Result<AssistantImages> {
        let _guard = self.gate.enter().map_err(|e| e.message)?;
        let inputs = self.session.as_ref().ok_or("Model scope is unavailable.")?;
        let stop = self.gate.signal.child_token();
        let _cancel = stop.clone().drop_guard();
        let caller = signal.cloned().unwrap_or_default();
        let generate = async {
            let (_, source) = available_images(inputs, Some(&model.provider), &stop)
                .await?
                .into_iter()
                .find(|(available, _)| available.id == model.id)
                .ok_or("Requested image model is unavailable in this session.")?;
            let result = match source {
                ImageSource::Extension => {
                    inputs
                        .session_models
                        .get()
                        .ok_or("Model scope is unavailable.")?
                        .generate_images(&model.provider, &model.id, ctx, stop.clone())
                        .await
                }
                ImageSource::Catalog => {
                    inputs
                        .image_models
                        .as_ref()
                        .ok_or("Model scope is unavailable.")?
                        .generate_images(model, ctx, &stop)
                        .await
                }
            };
            result.map_err(|_| "Image generation failed.".to_owned())
        };
        let mut result = tokio::select! {
            biased;
            _ = caller.cancelled() => return Err("Model request aborted.".into()),
            _ = stop.cancelled() => return Err("Model request aborted.".into()),
            result = generate => result?,
        };
        result.error_message = match result.stop_reason {
            ImagesStopReason::Stop => None,
            ImagesStopReason::Error => Some("Image generation failed.".into()),
            ImagesStopReason::Aborted => Some("Model request aborted.".into()),
        };
        Ok(result)
    }
}

impl LocalService {
    fn dependency_port(&self, id: &str) -> Option<&dyn ServicePort> {
        self.port
            .as_deref()
            .filter(|_| matches!(id, "markitdown" | "rtk" | "agent-browser"))
    }

    fn dependency_on_host(&self) -> bool {
        self.session
            .as_ref()
            .is_some_and(|session| session.runtime.kind() == felan_runtime::RuntimeKind::Host)
    }
}

#[async_trait]
impl RuntimeDependenciesService for LocalService {
    async fn installing(&self, id: &str) -> bool {
        let Ok(_guard) = self.gate.enter() else {
            return false;
        };
        if !self.dependency_on_host() {
            return false;
        }
        let Some(port) = self.dependency_port(id) else {
            return false;
        };
        port.call(
            "installing",
            json!({"id":id}),
            self.gate.signal.child_token(),
        )
        .await
        .is_ok_and(|value| value == true)
    }

    async fn install(&self, id: &str, signal: Option<&CancellationToken>) -> Result<InstallResult> {
        if !self.dependency_on_host() {
            return Ok(InstallResult::Unavailable("Dependencies are installed only on the Felan host. Add this one to the runtime image.".into()));
        }
        let (Ok(_guard), Some(port)) = (self.gate.enter(), self.dependency_port(id)) else {
            return Ok(InstallResult::Unavailable(
                "Dependency installation is unavailable.".into(),
            ));
        };
        let caller = signal.cloned().unwrap_or_default();
        let token = self.gate.signal.child_token();
        let _cancel_on_drop = token.clone().drop_guard();
        let install = port.call("install", json!({"id":id}), token.clone());
        tokio::pin!(install);
        let result = tokio::select! {
            _ = caller.cancelled() => { token.cancel(); install.await }
            result = &mut install => result,
        }
        .map_err(|e| e.message)?;
        let message = || {
            result["message"]
                .as_str()
                .unwrap_or("Dependency installation is unavailable.")
                .to_owned()
        };
        Ok(match result["status"].as_str() {
            Some("installed") => InstallResult::Installed,
            Some("cancelled") => InstallResult::Cancelled(message()),
            _ => InstallResult::Unavailable(message()),
        })
    }
}

fn secret_error(error: crate::Error) -> SecretError {
    match error.code {
        "invalid" => SecretError::Invalid,
        "conflict" => SecretError::Conflict,
        _ => SecretError::Unavailable,
    }
}

fn secret_record(value: serde_json::Value) -> std::result::Result<SecretRecord, SecretError> {
    Ok(SecretRecord {
        value: value["value"]
            .as_str()
            .ok_or(SecretError::Unavailable)?
            .into(),
        version: value["version"]
            .as_str()
            .ok_or(SecretError::Unavailable)?
            .into(),
    })
}

#[async_trait]
impl SecretsService for LocalService {
    async fn read(
        &self,
        address: &SecretAddress,
        signal: Option<&CancellationToken>,
    ) -> std::result::Result<Option<SecretRecord>, SecretError> {
        let value = self
            .call(
                "read",
                json!({"address": {"namespace": address.namespace, "key": address.key}}),
                signal.cloned().unwrap_or_default(),
            )
            .await
            .map_err(secret_error)?;
        if value.is_null() {
            Ok(None)
        } else {
            secret_record(value).map(Some)
        }
    }

    async fn write(
        &self,
        address: &SecretAddress,
        value: &str,
        expected_version: Option<&str>,
        signal: Option<&CancellationToken>,
    ) -> std::result::Result<SecretRecord, SecretError> {
        let value = self.call("write", json!({"address": {"namespace": address.namespace, "key": address.key}, "record": {"value": value, "expectedVersion": expected_version}}), signal.cloned().unwrap_or_default()).await.map_err(secret_error)?;
        secret_record(value)
    }

    async fn remove(
        &self,
        address: &SecretAddress,
        expected_version: &str,
        signal: Option<&CancellationToken>,
    ) -> std::result::Result<(), SecretError> {
        self.call("remove", json!({"address": {"namespace": address.namespace, "key": address.key}, "expectedVersion": expected_version}), signal.cloned().unwrap_or_default()).await.map_err(secret_error)?;
        Ok(())
    }
}
