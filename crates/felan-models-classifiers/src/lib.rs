//! One-shot classifier and image model adapters.

mod classifier;
mod discovery;
mod http;
mod images;
mod llama;
mod runtime;

pub use classifier::{
    Classification, ClassificationStopReason, ClassifierContext, ClassifierImage,
};
pub use discovery::{Selection, available_classifiers, available_image_models, select_classifier};
pub use runtime::{ClassifierRequestResolver, RuntimeClassifier};

use felan_extension::services::ImageModelInfo;
use felan_models::{ModelCost, ProviderHeaders, Usage};
use futures::future::BoxFuture;
use indexmap::IndexMap;
use serde::Deserialize;
use serde_json::Value;
use std::{
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderModel {
    #[serde(rename = "type")]
    pub kind: String,
    pub id: String,
    pub name: String,
    pub api: String,
    pub provider: String,
    pub base_url: String,
    pub input: Vec<String>,
    #[serde(default)]
    pub output: Vec<String>,
    pub context_window: Option<f64>,
    pub cost: ModelCost,
    #[serde(default)]
    pub headers: IndexMap<String, String>,
    #[serde(default)]
    pub compat: Option<SystemOneCompat>,
}

impl ProviderModel {
    pub fn image_info(&self) -> ImageModelInfo {
        ImageModelInfo {
            id: self.id.clone(),
            name: self.name.clone(),
            api: self.api.clone(),
            provider: self.provider.clone(),
            input: self.input.clone(),
            output: self.output.clone(),
            cost: self.cost.clone(),
        }
    }

    fn is_openrouter(&self) -> bool {
        self.provider == "openrouter" || self.base_url.contains("openrouter.ai")
    }
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SystemOneCompat {
    pub image_input: Option<SystemOneImageInput>,
    pub send_image_opt_in_header: Option<bool>,
}

#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SystemOneImageInput {
    Assets,
    Images,
    StateImageUrls,
}

pub type PayloadHook = Arc<
    dyn Fn(Value, ProviderModel) -> BoxFuture<'static, Result<Option<Value>, String>> + Send + Sync,
>;
pub type ResponseHook = Arc<
    dyn Fn(u16, IndexMap<String, String>, ProviderModel) -> BoxFuture<'static, Result<(), String>>
        + Send
        + Sync,
>;

#[derive(Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct RequestOptions {
    pub api_key: Option<String>,
    pub base_url: Option<String>,
    pub env: IndexMap<String, String>,
    pub headers: ProviderHeaders,
    pub identity: Value,
    pub timeout_ms: Option<u64>,
    pub temperature: Option<f64>,
    pub max_retries: Option<u32>,
    pub max_retry_delay_ms: Option<u64>,
    pub aspect_ratio: Option<String>,
    pub size: Option<String>,
    #[serde(skip)]
    pub on_payload: Option<PayloadHook>,
    #[serde(skip)]
    pub on_response: Option<ResponseHook>,
}

impl From<felan_catalog::registry::RequestAuth> for RequestOptions {
    fn from(auth: felan_catalog::registry::RequestAuth) -> Self {
        Self {
            api_key: auth.api_key,
            base_url: auth.base_url,
            env: auth.env.unwrap_or_default(),
            headers: auth
                .headers
                .into_iter()
                .map(|(name, value)| (name, Some(value)))
                .collect(),
            ..Self::default()
        }
    }
}

#[derive(Clone)]
pub struct ModelsClient(reqwest::Client, Arc<llama::LabelCache>);

impl ModelsClient {
    pub fn new() -> Result<Self, reqwest::Error> {
        http::client().map(Self::with_client)
    }

    /// Use a client with a redirect policy that does not forward credentials to other origins.
    pub fn with_client(client: reqwest::Client) -> Self {
        Self(client, Arc::default())
    }
}

fn timestamp() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|time| i64::try_from(time.as_millis()).ok())
        .unwrap_or_default()
}

fn js_trim(text: &str) -> &str {
    text.trim_matches(|c| matches!(c, '\u{9}'..='\u{d}' | ' ' | '\u{a0}' | '\u{1680}' | '\u{2000}'..='\u{200a}' | '\u{2028}' | '\u{2029}' | '\u{202f}' | '\u{205f}' | '\u{3000}' | '\u{feff}'))
}

fn js_truthy(value: &Value) -> bool {
    match value {
        Value::Null | Value::Bool(false) => false,
        Value::String(s) => !s.is_empty(),
        Value::Number(n) => n.as_f64().is_some_and(|x| x != 0.),
        _ => true,
    }
}

fn js_string(value: Option<&Value>) -> String {
    match value {
        None => "undefined".into(),
        Some(Value::String(s)) => s.clone(),
        Some(Value::Object(_)) => "[object Object]".into(),
        Some(Value::Array(a)) => a
            .iter()
            .map(|v| {
                if v.is_null() {
                    String::new()
                } else {
                    js_string(Some(v))
                }
            })
            .collect::<Vec<_>>()
            .join(","),
        Some(v) => felan_json::to_string(v),
    }
}

fn ordered_entries<V>(map: &IndexMap<String, V>) -> Vec<(&String, &V)> {
    let mut entries: Vec<_> = map.iter().collect();
    entries.sort_by_key(|(key, _)| {
        key.parse::<u32>()
            .ok()
            .filter(|_| {
                key.as_str() == "0"
                    || key
                        .as_bytes()
                        .first()
                        .is_some_and(|b| matches!(b, b'1'..=b'9'))
            })
            .unwrap_or(u32::MAX)
    });
    entries
}

fn apply_reported_cost(usage: &mut Usage, reported: &Value) {
    let valid = |v: &Value| v.as_f64().filter(|x| x.is_finite() && *x >= 0.);
    let Some(cost) = valid(&reported["cost"]) else {
        return;
    };
    let total = match reported["is_byok"].as_bool() {
        Some(false) => Some(cost),
        Some(true) => {
            let details = &reported["cost_details"];
            let upstream = match details.get("upstream_inference_cost") {
                Some(Value::Null) => valid(&details["upstream_inference_prompt_cost"])
                    .zip(valid(&details["upstream_inference_completions_cost"]))
                    .map(|(a, b)| a + b)
                    .filter(|n| n.is_finite()),
                Some(n) => valid(n),
                None => None,
            };
            upstream.map(|n| cost + n)
        }
        None => None,
    };
    if let Some(total) = total {
        usage.cost.total = total;
        usage.cost.total_from_provider = Some(true);
    }
}
