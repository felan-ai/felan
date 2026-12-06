use crate::{
    LlamaClient, Props,
    client::truthy,
    http::{self, Error, Result, Transport},
    llama_inference_url, normalize_llama_server_url,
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
        let selectable = catalog
            .iter()
            .filter(|model| is_selectable(model, router_autoload));
        let mut result = Self::default();
        for model in selectable.clone() {
            let arch = Architecture::new(model)?;
            if arch.is_chat() {
                result
                    .chat
                    .push(chat_model(model, server_url, None, None, arch.image)?);
            }
        }
        for model in selectable {
            result.classifiers.push(classifier_model(
                model,
                server_url,
                None,
                Architecture::new(model)?,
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
    mut publish: impl FnMut(Publication) -> bool,
) -> Result<()> {
    let signal = context.signal;
    let mut cached = HashMap::new();
    if let Some(stored) = context.stored_models {
        let restored = Catalog::restore(stored);
        for model in restored.all() {
            if let Some(id) = model["id"].as_str() {
                cached.insert(id.to_owned(), model["contextWindow"].clone());
            }
        }
        if !publish(Publication {
            catalog: restored,
            checked_at: None,
        }) {
            return Ok(());
        }
    }
    let Some(credential) = context
        .credential
        .filter(|c| c["type"] == "api_key" && context.allow_network && !signal.is_cancelled())
    else {
        return Ok(());
    };
    let Some(server_url) = credential_server_url(credential)? else {
        return Ok(());
    };
    let client = LlamaClient::new(
        transport,
        &server_url,
        credential["key"].as_str().map(str::to_owned),
    )?;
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
    for model in catalog
        .iter()
        .filter(|model| is_selectable(model, router_autoload))
    {
        selectable.push((
            model,
            Architecture::new(model)?,
            model["id"].as_str().and_then(|id| cached.get(id)),
        ));
    }
    let chat = try_join_all(selectable.iter().filter(|(_, arch, _)| arch.is_chat()).map(
        |&(model, arch, cached)| {
            let client = &client;
            let server_url = &server_url;
            async move {
                let props = if model["status"]["value"] == "loaded" {
                    Some(client.props(model["id"].as_str(), signal).await?)
                } else {
                    None
                };
                chat_model(model, server_url, props.as_ref(), cached, arch.image)
            }
        },
    ))
    .await?;
    let classifiers = selectable
        .into_iter()
        .map(|(model, arch, cached)| classifier_model(model, &server_url, cached, arch))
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
    matches!(
        model["status"]["value"].as_str(),
        Some("loaded" | "sleeping")
    ) || router_autoload && is_unloaded(model) && !truthy(&model["status"]["failed"])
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
    model: &Value,
    server_url: &str,
    cached: Option<&Value>,
    arch: Architecture,
) -> Result<Value> {
    let image = arch.decisions && arch.image;
    let mut definition = json!({
        "type": "classifier", "id": model["id"], "name": model["id"],
        "api": if arch.decisions { "typesafe-system-one" } else { "llama-cpp-classify" },
        "provider": LLAMA_PROVIDER_ID,
        "baseUrl": if arch.decisions { llama_inference_url(server_url)? } else { server_url.into() },
        "input": input(image), "cost": cost(), "contextWindow": window(model, cached),
    });
    if image {
        definition["compat"] = json!({"imageInput": "images", "sendImageOptInHeader": false});
    }
    Ok(definition)
}

fn chat_model(
    model: &Value,
    server_url: &str,
    props: Option<&Props>,
    cached: Option<&Value>,
    image: bool,
) -> Result<Value> {
    let reasoning = props
        .and_then(|p| p.chat_template.as_deref())
        .is_some_and(|s| s.contains("enable_thinking"));
    let window = window(model, cached);
    let mut definition = json!({
        "id": model["id"], "name": model["id"], "api": "openai-completions", "provider": LLAMA_PROVIDER_ID,
        "baseUrl": llama_inference_url(server_url)?, "reasoning": reasoning,
    });
    if reasoning {
        definition["thinkingLevelMap"] = json!({"off": "off", "minimal": null, "low": null, "medium": "medium", "high": null, "xhigh": null});
    }
    definition["input"] = input(image);
    definition["cost"] = cost();
    definition["contextWindow"] = window.clone();
    definition["maxTokens"] = window;
    definition["compat"] = json!({
        "supportsStore": false, "supportsReasoningEffort": false, "supportsUsageInStreaming": true,
        "supportsStrictMode": false, "maxTokensField": "max_tokens",
    });
    if reasoning {
        definition["compat"]["thinkingFormat"] = json!("qwen-chat-template");
    }
    Ok(definition)
}
