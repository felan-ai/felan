use crate::{
    LlamaClient, Props,
    client::truthy,
    http::{self, Error, Result, Transport},
    llama_inference_url,
    model_kind::{self, Entry, llama_model_is_loaded},
    normalize_llama_server_url,
};
use felan_models::CancellationToken;
use futures::future::try_join_all;
use serde::Serialize;
use serde_json::{Value, json};
use std::collections::HashMap;

pub const LLAMA_PROVIDER_ID: &str = "llama.cpp";
pub const DEFAULT_LLAMA_SERVER_URL: &str = "http://127.0.0.1:9931";

pub async fn login(
    transport: &dyn Transport,
    entered_url: &str,
    env_url: Option<&str>,
    entered_key: &str,
    signal: &CancellationToken,
) -> Result<Value> {
    let url = normalize_llama_server_url(
        nonempty(http::js_trim(entered_url))
            .or_else(|| env_url.and_then(nonempty))
            .unwrap_or(DEFAULT_LLAMA_SERVER_URL),
    )?;
    let key = nonempty(http::js_trim(entered_key));
    LlamaClient::new(transport, &url, key.map(str::to_owned))?
        .list(false, signal)
        .await?;
    let mut credential = json!({"type": "api_key"});
    if let Some(key) = key {
        credential["key"] = json!(key);
    }
    credential["env"] = json!({"LLAMA_BASE_URL": url});
    Ok(credential)
}

fn nonempty(value: &str) -> Option<&str> {
    (!value.is_empty()).then_some(value)
}

fn credential_server_url(credential: &Value) -> Result<Option<String>> {
    credential["env"]["LLAMA_BASE_URL"]
        .as_str()
        .map(http::js_trim)
        .and_then(nonempty)
        .map(normalize_llama_server_url)
        .transpose()
}

fn resolve_server_url(credential: Option<&Value>, env_url: Option<&str>) -> Result<Option<String>> {
    if let Some(url) = credential.map(credential_server_url).transpose()?.flatten() {
        return normalize_llama_server_url(&url).map(Some);
    }
    env_url
        .map(http::js_trim)
        .and_then(nonempty)
        .map(normalize_llama_server_url)
        .transpose()
}

pub fn check_auth(credential: Option<&Value>, env_url: Option<&str>) -> Result<Option<Value>> {
    Ok(resolve_server_url(credential, env_url)?
        .map(|_| json!({"type": "api_key", "source": auth_source(credential)})))
}

pub fn resolve_auth(
    credential: Option<&Value>,
    env_url: Option<&str>,
    env_key: Option<&str>,
) -> Result<Option<Value>> {
    let Some(url) = resolve_server_url(credential, env_url)? else {
        return Ok(None);
    };
    let key = credential
        .and_then(|c| c["key"].as_str())
        .or(env_key)
        .unwrap_or("local");
    let mut env = credential
        .and_then(|c| c["env"].as_object())
        .cloned()
        .unwrap_or_default();
    env.insert("LLAMA_BASE_URL".into(), json!(url));
    Ok(Some(
        json!({"auth": {"apiKey": key, "baseUrl": llama_inference_url(&url)?}, "env": env, "source": auth_source(credential)}),
    ))
}

fn auth_source(credential: Option<&Value>) -> &'static str {
    if credential.is_some() {
        "stored credential"
    } else {
        "LLAMA_BASE_URL"
    }
}

#[derive(Debug, Default, PartialEq, Serialize)]
pub struct Catalog {
    pub chat: Vec<Value>,
    pub classifiers: Vec<Value>,
}

impl Catalog {
    pub fn all(&self) -> impl Iterator<Item = &Value> {
        self.chat.iter().chain(&self.classifiers)
    }

    pub fn from_list(catalog: &[Value], server_url: &str, router_autoload: bool) -> Result<Self> {
        let selectable = selectable_entries(catalog, router_autoload)?;
        let mut result = Self::default();
        for entry in &selectable {
            let arch = Architecture::new(entry.model)?;
            if arch.is_chat() {
                result.chat.push(chat_model(
                    entry,
                    server_url,
                    Thinking::default(),
                    None,
                    arch.image,
                )?);
            }
        }
        for entry in &selectable {
            result.classifiers.push(classifier_model(
                entry,
                server_url,
                None,
                Architecture::new(entry.model)?,
            )?);
        }
        Ok(result)
    }

    pub fn restore(stored: &[Value]) -> Self {
        let mut result = Self::default();
        for model in stored
            .iter()
            .filter(|model| model["provider"] == LLAMA_PROVIDER_ID)
        {
            match (model["type"].as_str(), model["api"].as_str()) {
                (None | Some("chat"), Some("openai-completions")) => {
                    result.chat.push(model.clone())
                }
                (Some("classifier"), Some("llama-cpp-classify" | "typesafe-system-one")) => {
                    result.classifiers.push(model.clone())
                }
                _ => {}
            }
        }
        result
    }
}

pub struct RefreshContext<'a> {
    pub stored_models: Option<&'a [Value]>,
    pub allow_network: bool,
    pub credential: Option<&'a Value>,
    pub signal: &'a CancellationToken,
    pub now_ms: fn() -> u64,
}

pub struct Publication {
    pub catalog: Catalog,
    pub checked_at: Option<u64>,
}

pub async fn refresh_models(
    transport: &dyn Transport,
    context: RefreshContext<'_>,
    publish: impl FnMut(Publication) -> bool,
) -> Result<()> {
    refresh_models_with_env(transport, context, None, None, publish).await
}

pub async fn refresh_models_with_env(
    transport: &dyn Transport,
    context: RefreshContext<'_>,
    env_url: Option<&str>,
    env_key: Option<&str>,
    mut publish: impl FnMut(Publication) -> bool,
) -> Result<()> {
    let signal = context.signal;
    let mut cached = HashMap::new();
    let mut cached_thinking = HashMap::new();
    if let Some(stored) = context.stored_models {
        let restored = Catalog::restore(stored);
        for model in restored.all() {
            if let Some(id) = model["id"].as_str() {
                cached.insert(id.to_owned(), model["contextWindow"].clone());
            }
        }
        for model in &restored.chat {
            if let Some(id) = model["id"].as_str() {
                cached_thinking.insert(id.to_owned(), Thinking::from_stored(model));
            }
        }
        if !publish(Publication {
            catalog: restored,
            checked_at: None,
        }) {
            return Ok(());
        }
    }
    if !context.allow_network || signal.is_cancelled() {
        return Ok(());
    }
    let credential = context.credential.filter(|c| c["type"] == "api_key");
    let Some(server_url) = resolve_server_url(credential, env_url)? else {
        return Ok(());
    };
    let key = credential.and_then(|c| c["key"].as_str()).or(env_key);
    let client = LlamaClient::new(transport, &server_url, key.map(str::to_owned))?;
    let catalog = client.list(false, signal).await?;
    if signal.is_cancelled() {
        return Ok(());
    }
    let router_autoload = catalog.iter().any(is_unloaded)
        && client
            .props(None, signal)
            .await
            .is_ok_and(|props| props.models_autoload == Some(true));
    if signal.is_cancelled() {
        return Ok(());
    }
    let mut selectable = Vec::new();
    for entry in selectable_entries(&catalog, router_autoload)? {
        selectable.push((
            Architecture::new(entry.model)?,
            entry.model["id"].as_str().and_then(|id| cached.get(id)),
            entry,
        ));
    }
    let chat = try_join_all(selectable.iter().filter(|(arch, ..)| arch.is_chat()).map(
        |(arch, cached, entry)| {
            let client = &client;
            let server_url = &server_url;
            let cached_thinking = &cached_thinking;
            async move {
                let id = entry.model["id"].as_str();
                let thinking = if llama_model_is_loaded(entry.model) {
                    // A sleeping model answers /props from its cache without waking.
                    let props = client.props(id, signal).await?;
                    Thinking::from_props(&props)
                } else {
                    id.and_then(|id| cached_thinking.get(id))
                        .cloned()
                        .unwrap_or_default()
                };
                chat_model(entry, server_url, thinking, *cached, arch.image)
            }
        },
    ))
    .await?;
    let classifiers = selectable
        .into_iter()
        .map(|(arch, cached, entry)| classifier_model(&entry, &server_url, cached, arch))
        .collect::<Result<_>>()?;
    if !signal.is_cancelled() {
        publish(Publication {
            catalog: Catalog { chat, classifiers },
            checked_at: Some((context.now_ms)()),
        });
    }
    Ok(())
}

fn is_unloaded(model: &Value) -> bool {
    model["status"]["value"] == "unloaded"
}

pub fn is_selectable(model: &Value, router_autoload: bool) -> bool {
    llama_model_is_loaded(model)
        || router_autoload && is_unloaded(model) && !truthy(&model["status"]["failed"])
}

fn selectable_entries(catalog: &[Value], router_autoload: bool) -> Result<Vec<Entry<'_>>> {
    let mut entries = model_kind::classify(catalog)?;
    entries.retain(|entry| is_selectable(entry.model, router_autoload));
    entries.sort_by(Entry::compare);
    Ok(entries)
}

#[derive(Clone, Copy)]
struct Architecture {
    decisions: bool,
    text: bool,
    image: bool,
}

impl Architecture {
    fn new(model: &Value) -> Result<Self> {
        Ok(Self {
            decisions: has_modality(model, "output_modalities", "decisions")?,
            text: has_modality(model, "output_modalities", "text")?,
            image: has_modality(model, "input_modalities", "image")?,
        })
    }

    fn is_chat(self) -> bool {
        !self.decisions || self.text
    }
}

fn has_modality(model: &Value, field: &str, modality: &str) -> Result<bool> {
    match &model["architecture"][field] {
        Value::Array(values) => Ok(values.iter().any(|entry| entry == modality)),
        Value::String(values) => Ok(values.contains(modality)),
        Value::Null => Ok(false),
        _ => Err(Error::new(
            "TypeError",
            format!("model.architecture?.{field}?.includes is not a function"),
        )),
    }
}

fn window(model: &Value, cached: Option<&Value>) -> Value {
    let positive = |v: &Value| match v {
        Value::String(s) => http::js_number(s).is_some_and(|n| n > 0.0),
        Value::Bool(v) => *v,
        _ => v.as_f64().is_some_and(|n| n > 0.0),
    };
    if positive(&model["meta"]["n_ctx"]) {
        return model["meta"]["n_ctx"].clone();
    }
    if let Some(args) = model["status"]["args"].as_array() {
        for pair in args.windows(2) {
            if matches!(pair[0].as_str(), Some("--ctx-size" | "-c" | "-ctx")) {
                let size = pair[1].as_f64().or_else(|| match &pair[1] {
                    Value::String(s) => http::js_number(s),
                    Value::Array(_) => http::js_number(&crate::client::js_string(&pair[1])),
                    Value::Bool(v) => Some(f64::from(*v)),
                    _ => None,
                });
                if let Some(size) =
                    size.filter(|v| *v > 0.0 && *v <= 9_007_199_254_740_991.0 && v.fract() == 0.0)
                {
                    return json!(size as u64);
                }
            }
        }
    }
    if let Some(cached) = cached.filter(|value| positive(value)) {
        return cached.clone();
    }
    let training = &model["meta"]["n_ctx_train"];
    let training = if training.is_null() {
        &model["context_length"]
    } else {
        training
    };
    if positive(training) {
        return training.clone();
    }
    json!(128000)
}

fn input(image: bool) -> Value {
    if image {
        json!(["text", "image"])
    } else {
        json!(["text"])
    }
}

fn cost() -> Value {
    json!({"input": 0, "output": 0, "cacheRead": 0, "cacheWrite": 0})
}

fn classifier_model(
    entry: &Entry<'_>,
    server_url: &str,
    cached: Option<&Value>,
    arch: Architecture,
) -> Result<Value> {
    let model = entry.model;
    let image = arch.decisions && arch.image;
    let mut definition = json!({
        "type": "classifier", "id": model["id"], "name": model["id"],
        "api": if arch.decisions { "typesafe-system-one" } else { "llama-cpp-classify" },
        "provider": LLAMA_PROVIDER_ID,
        "baseUrl": if arch.decisions { llama_inference_url(server_url)? } else { server_url.into() },
        "input": input(image), "cost": cost(), "contextWindow": window(model, cached),
    });
    entry.add_metadata(&mut definition);
    if image {
        definition["compat"] = json!({"imageInput": "images", "sendImageOptInHeader": false});
    }
    Ok(definition)
}

#[derive(Clone)]
struct Thinking {
    reasoning: Option<Value>,
    level_map: Option<Value>,
    supports_reasoning_effort: Value,
    format: Option<Value>,
    kwargs: Option<Value>,
}

impl Default for Thinking {
    fn default() -> Self {
        Self {
            reasoning: Some(Value::Bool(false)),
            level_map: None,
            supports_reasoning_effort: Value::Bool(false),
            format: None,
            kwargs: None,
        }
    }
}

impl Thinking {
    fn from_props(props: &Props) -> Self {
        const EFFORTS: [&str; 6] = ["minimal", "low", "medium", "high", "xhigh", "max"];
        let reported = props
            .chat_template_caps
            .as_ref()
            .map(|caps| caps.reasoning_effort_levels.as_slice())
            .unwrap_or_default();
        let has_effort = |effort: &str| reported.iter().any(|level| level == effort);
        if EFFORTS.iter().any(|effort| has_effort(effort)) {
            let mut level_map = json!({});
            if has_effort("none") {
                level_map["off"] = json!("none");
            }
            for effort in EFFORTS {
                level_map[effort] = json!(has_effort(effort).then_some(effort));
            }
            Self {
                reasoning: Some(Value::Bool(true)),
                level_map: Some(level_map),
                format: Some(json!("chat-template")),
                kwargs: Some(json!({
                    "enable_thinking": {"$var": "thinking.enabled"},
                    "reasoning_effort": {"$var": "thinking.effort"},
                })),
                ..Self::default()
            }
        } else if props
            .chat_template
            .as_ref()
            .is_some_and(|s| s.contains("enable_thinking"))
        {
            Self {
                reasoning: Some(Value::Bool(true)),
                level_map: Some(
                    json!({"off": "off", "minimal": null, "low": null, "medium": "medium", "high": null, "xhigh": null}),
                ),
                format: Some(json!("qwen-chat-template")),
                ..Self::default()
            }
        } else {
            Self::default()
        }
    }

    fn from_stored(model: &Value) -> Self {
        let compat = &model["compat"];
        let truthy_field = |value: &Value, key| value.get(key).filter(|v| truthy(v)).cloned();
        Self {
            reasoning: model.get("reasoning").cloned(),
            level_map: truthy_field(model, "thinkingLevelMap"),
            supports_reasoning_effort: compat
                .get("supportsReasoningEffort")
                .filter(|value| !value.is_null())
                .cloned()
                .unwrap_or(Value::Bool(false)),
            format: truthy_field(compat, "thinkingFormat"),
            kwargs: truthy_field(compat, "chatTemplateKwargs"),
        }
    }
}

fn chat_model(
    entry: &Entry<'_>,
    server_url: &str,
    thinking: Thinking,
    cached: Option<&Value>,
    image: bool,
) -> Result<Value> {
    let model = entry.model;
    let window = window(model, cached);
    let mut definition = json!({
        "id": model["id"], "name": model["id"], "api": "openai-completions", "provider": LLAMA_PROVIDER_ID,
        "baseUrl": llama_inference_url(server_url)?,
    });
    if let Some(reasoning) = thinking.reasoning {
        definition["reasoning"] = reasoning;
    }
    if let Some(level_map) = thinking.level_map {
        definition["thinkingLevelMap"] = level_map;
    }
    definition["input"] = input(image);
    definition["cost"] = cost();
    definition["contextWindow"] = window.clone();
    definition["maxTokens"] = window;
    entry.add_metadata(&mut definition);
    definition["compat"] = json!({
        "supportsStore": false, "supportsUsageInStreaming": true,
        "supportsStrictMode": false, "maxTokensField": "max_tokens", "supportsReasoningEffort": thinking.supports_reasoning_effort,
    });
    if let Some(format) = thinking.format {
        definition["compat"]["thinkingFormat"] = format;
    }
    if let Some(kwargs) = thinking.kwargs {
        definition["compat"]["chatTemplateKwargs"] = kwargs;
    }
    Ok(definition)
}
