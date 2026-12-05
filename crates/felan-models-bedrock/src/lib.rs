//! Amazon Bedrock Converse adapter.
mod auth;
mod eventstream;
mod history;
mod http;
mod request;
mod response;

use felan_models::{AssistantMessageEventStream, Context, Model, StreamFn, StreamOptions};
use indexmap::{IndexMap, IndexSet};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    sync::{Arc, Mutex},
    time::Instant,
};
use time::OffsetDateTime;

pub const API: &str = "bedrock-converse-stream";

#[derive(Clone)]
pub struct StaticCredentials {
    pub access_key_id: String,
    pub secret_access_key: String,
    pub session_token: Option<String>,
}

#[derive(Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct BedrockOptions {
    #[serde(flatten)]
    pub common: StreamOptions,
    pub bearer_token: Option<String>,
    pub profile: Option<String>,
    pub region: Option<String>,
    pub thinking_display: Option<String>,
    pub interleaved_thinking: Option<bool>,
    pub request_metadata: Option<Value>,
    #[serde(skip)]
    pub credentials: Option<StaticCredentials>,
    #[serde(skip)]
    pub ambient_env: Option<IndexMap<String, String>>,
}

impl From<StreamOptions> for BedrockOptions {
    fn from(common: StreamOptions) -> Self {
        Self {
            common,
            ..Self::default()
        }
    }
}

#[derive(Clone)]
pub struct Bedrock {
    clock: Arc<dyn Fn() -> OffsetDateTime + Send + Sync>,
    invocation: Arc<dyn Fn() -> String + Send + Sync>,
    strict_limits: Arc<Mutex<IndexSet<String>>>,
    #[cfg(test)]
    route_port: Option<u16>,
}

impl Default for Bedrock {
    fn default() -> Self {
        Self::with_clock(OffsetDateTime::now_utc)
    }
}

impl StreamFn for Bedrock {
    fn stream(
        &self,
        model: &Model,
        context: &Context,
        options: StreamOptions,
    ) -> Result<AssistantMessageEventStream, String> {
        Ok(self.launch(model, context, options.into(), true))
    }
}

impl Bedrock {
    pub fn with_clock(clock: impl Fn() -> OffsetDateTime + Send + Sync + 'static) -> Self {
        Self {
            clock: Arc::new(clock),
            invocation: Arc::new(invocation_id),
            strict_limits: Default::default(),
            #[cfg(test)]
            route_port: None,
        }
    }

    pub fn stream_full(
        &self,
        model: &Model,
        context: &Context,
        options: impl Into<BedrockOptions>,
    ) -> AssistantMessageEventStream {
        self.launch(model, context, options.into(), false)
    }

    pub fn clear_session(&self, session_id: Option<&str>) {
        let mut limits = self
            .strict_limits
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(id) = session_id {
            limits.shift_remove(id);
        } else {
            limits.clear();
        }
    }

    fn mark_strict_limit(&self, id: &str) {
        let mut limits = self
            .strict_limits
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if limits.insert(id.into()) && limits.len() > 10_000 {
            limits.shift_remove_index(0);
        }
    }

    fn timestamp(&self) -> i64 {
        ((self.clock)().unix_timestamp_nanos() / 1_000_000) as i64
    }

    fn launch(
        &self,
        model: &Model,
        context: &Context,
        mut options: BedrockOptions,
        simple: bool,
    ) -> AssistantMessageEventStream {
        let started = Instant::now();
        let (sender, stream) = AssistantMessageEventStream::channel();
        let adapter = self.clone();
        let mut output = response::Output::new(model, self.timestamp(), sender);
        let request = request::Request::new(model, context, &mut options, simple);
        let model = model.clone();
        tokio::spawn(async move {
            let result = async {
                let mut request = request?;
                let session = options.common.session_id.as_deref();
                let mut disable = session.is_some_and(|id| adapter.strict_limits.lock().unwrap_or_else(std::sync::PoisonError::into_inner).contains(id));
                let mut target = None;
                loop {
                    let (mut command, preferred) = request.command(&model, &options, disable)?;
                    if let Some(hook) = &options.common.on_payload && let Some(replacement) = hook(command.clone(), model.clone()).await? { command = replacement; }
                    let (id, body) = request::wire(command)?;
                    if target.is_none() {
                        target = Some(auth::Target::new(&model, &options).await?);
                    }
                    let request_target = target.as_ref().ok_or("Missing Bedrock target")?;
                    match http::send(&adapter, &model, &options, request_target, &id, body).await {
                        Ok(reply) => break output.read(&model, &options.common, reply).await,
                        Err(error) if !disable && preferred && !options.common.signal.is_cancelled() && error.strict_limit() => {
                            disable = true;
                            if let Some(id) = session { adapter.mark_strict_limit(id); }
                            output.add_diagnostic(json!({"type":"bedrock_strict_tools_fallback","timestamp":adapter.timestamp(),"error":{"message":error.message},"details":{"reason":"strict_tool_limits_exceeded"}}));
                        }
                        Err(error) => break Err(error),
                    }
                }
            }.await;
            output.finish(
                result,
                options.common.signal.is_cancelled(),
                adapter.timestamp(),
                (started.elapsed().as_secs_f64() * 1000.).round() as u64,
            );
        });
        stream
    }
}

fn invocation_id() -> String {
    let mut bytes = rand::random::<[u8; 16]>();
    bytes[6] = (bytes[6] & 15) | 64;
    bytes[8] = (bytes[8] & 63) | 128;
    format!(
        "{}-{}-{}-{}-{}",
        hex::encode(&bytes[..4]),
        hex::encode(&bytes[4..6]),
        hex::encode(&bytes[6..8]),
        hex::encode(&bytes[8..10]),
        hex::encode(&bytes[10..])
    )
}

fn select(value: &mut Value, fields: &[&str]) {
    if let Value::Object(object) = value {
        let mut rest = std::mem::take(object);
        for &key in fields {
            if let Some(v) = rest.shift_remove(key).filter(|v| !v.is_null()) {
                object.insert(key.into(), v);
            }
        }
    }
}

#[cfg(test)]
#[path = "../tests/replay/mod.rs"]
mod replay;
