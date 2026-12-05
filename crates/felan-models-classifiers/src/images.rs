use crate::{
    ModelsClient, ProviderModel, RequestOptions, apply_reported_cost,
    classifier::data_url,
    discovery::OPENROUTER_IMAGES,
    http::{Post, Transport, is_cancelled},
    js_string, js_trim, js_truthy, timestamp,
};
use felan_extension::services::{AssistantImages, ImagesContext, ImagesStopReason};
use felan_models::{CancellationToken, ContentBlock, Usage, pricing::price_usage};
use serde_json::{Value, json};
use std::borrow::Cow;
use url::Url;

impl ModelsClient {
    pub async fn generate_images(
        &self,
        model: &ProviderModel,
        context: &ImagesContext,
        options: &RequestOptions,
        signal: Option<&CancellationToken>,
    ) -> AssistantImages {
        let mut output = AssistantImages {
            api: model.api.clone(),
            provider: model.provider.clone(),
            model: model.id.clone(),
            output: Vec::new(),
            response_id: None,
            usage: None,
            stop_reason: ImagesStopReason::Stop,
            error_message: None,
            timestamp: timestamp(),
        };
        let model = options.base_url.as_ref().map_or_else(
            || Cow::Borrowed(model),
            |url| {
                Cow::Owned(ProviderModel {
                    base_url: url.clone(),
                    ..model.clone()
                })
            },
        );
        if let Err(message) = self
            .run_images(&model, context, options, signal, &mut output)
            .await
        {
            output.stop_reason = if is_cancelled(signal) {
                ImagesStopReason::Aborted
            } else {
                ImagesStopReason::Error
            };
            output.error_message = Some(message);
        }
        output
    }

    async fn run_images(
        &self,
        model: &ProviderModel,
        context: &ImagesContext,
        options: &RequestOptions,
        signal: Option<&CancellationToken>,
        output: &mut AssistantImages,
    ) -> Result<(), String> {
        if model.api != OPENROUTER_IMAGES {
            return Err(format!("Unsupported image API: {}", model.api));
        }
        if options.api_key.as_deref().is_none_or(str::is_empty) {
            return Err(format!("No API key for provider: {}", model.provider));
        }
        let body = image_request(model, context, options)?;
        let mut url = Url::parse(&model.base_url).map_err(|_| "Invalid URL")?;
        let path = format!(
            "{}/chat/completions",
            url.path().strip_suffix('/').unwrap_or(url.path())
        );
        url.set_path(&path);
        let response = Post {
            model,
            options,
            signal,
            transport: Transport::Images,
            image_opt_in: false,
            no_retry: &[],
        }
        .send(self, url, body)
        .await?;
        extract_images(&response, model, output)
    }
}

fn image_request(
    model: &ProviderModel,
    context: &ImagesContext,
    options: &RequestOptions,
) -> Result<Value, String> {
    let content: Vec<_> = context
        .input
        .iter()
        .map(|item| match item {
            ContentBlock::Text { text, .. } => Ok(json!({"type":"text","text":text})),
            ContentBlock::Image { data, mime_type } => {
                Ok(json!({"type":"image_url","image_url":{"url":data_url(mime_type,data)}}))
            }
            _ => Err("Image input must contain only text and images"),
        })
        .collect::<Result<_, _>>()?;
    let modalities = if model.output.iter().any(|kind| kind == "text") {
        &(["image", "text"])[..]
    } else {
        &["image"]
    };
    let mut body = json!({"model":model.id,"messages":[{"role":"user","content":content}],"stream":false,"modalities":modalities});
    let mut config = serde_json::Map::new();
    for (name, value) in [
        ("aspect_ratio", &options.aspect_ratio),
        ("image_size", &options.size),
    ] {
        if let Some(value) = value.as_deref().filter(|s| !s.is_empty()) {
            config.insert(name.into(), json!(value));
        }
    }
    if !config.is_empty() {
        body["image_config"] = Value::Object(config);
    }
    Ok(body)
}

fn extract_images(
    body: &Value,
    model: &ProviderModel,
    output: &mut AssistantImages,
) -> Result<(), String> {
    if body.is_null() {
        return Err("Cannot read properties of null (reading 'id')".into());
    }
    output.response_id = body["id"].as_str().map(str::to_owned);
    if js_truthy(&body["usage"]) {
        output.usage = Some(image_usage(&body["usage"], model));
    }
    let choice = body["choices"].get(0).or_else(|| body["choices"].get("0"));
    let Some(choice) = choice.filter(|v| js_truthy(v)) else {
        return Err(
            provider_error(&body["error"]).unwrap_or_else(|| "Provider returned no choices".into())
        );
    };
    if let Some(message) =
        provider_error(&choice["error"]).or_else(|| provider_error(&body["error"]))
    {
        return Err(message);
    }
    if js_truthy(&choice["finish_reason"])
        && !matches!(choice["finish_reason"].as_str(), Some("stop" | "end"))
    {
        let reason = js_string(choice.get("finish_reason"));
        let mut message = format!("Provider finish_reason: {reason}");
        if let Some(native) = choice["native_finish_reason"]
            .as_str()
            .filter(|s| !s.is_empty() && *s != reason)
        {
            message.push_str(&format!(" (native_finish_reason: {native})"));
        }
        return Err(message);
    }
    let message = choice.get("message");
    if message.is_none_or(Value::is_null) {
        return Err(format!(
            "Cannot read properties of {} (reading 'content')",
            js_string(message)
        ));
    }
    let content = &choice["message"];
    if let Some(text) = content["content"].as_str().filter(|s| !s.is_empty()) {
        output.output.push(ContentBlock::Text {
            text: text.into(),
            text_signature: None,
        });
    }
    let images = &content["images"];
    if !images.is_null() && !images.is_string() && !images.is_array() {
        let value = match images {
            Value::Number(_) => format!("number {}", js_string(Some(images))),
            Value::Bool(v) => format!("boolean {v}"),
            _ => "object".into(),
        };
        return Err(format!(
            "{value} is not iterable (cannot read property Symbol(Symbol.iterator))"
        ));
    }
    for image in images.as_array().into_iter().flatten() {
        if image.is_null() {
            return Err("Cannot read properties of null (reading 'image_url')".into());
        }
        let image_url = &image["image_url"];
        let url = if image_url.is_string() {
            image_url
        } else {
            &image_url["url"]
        };
        if !url.is_null() && !url.is_string() {
            return Err("imageUrl?.startsWith is not a function".into());
        }
        if let Some((mime, data)) = url.as_str().and_then(split_data_url) {
            output.output.push(ContentBlock::Image {
                data: data.into(),
                mime_type: mime.into(),
            });
        }
    }
    Ok(())
}

fn split_data_url(url: &str) -> Option<(&str, &str)> {
    let (mime, data) = url.strip_prefix("data:")?.split_once(';')?;
    let data = data.strip_prefix("base64,")?;
    (!mime.is_empty() && !data.is_empty() && !data.contains(['\n', '\r', '\u{2028}', '\u{2029}']))
        .then_some((mime, data))
}

fn provider_error(error: &Value) -> Option<String> {
    if let Some(message) = error["message"]
        .as_str()
        .map(js_trim)
        .filter(|s| !s.is_empty())
    {
        return Some(message.into());
    }
    let code = error.get("code").filter(|c| !c.is_null())?;
    let code = js_string(Some(code));
    let code = js_trim(&code);
    (!code.is_empty()).then(|| format!("Provider error ({code})"))
}

fn image_usage(raw: &Value, model: &ProviderModel) -> Usage {
    let count = |v: &Value| v.as_f64().unwrap_or(0.);
    let prompt = count(&raw["prompt_tokens"]);
    let cached = count(&raw["prompt_tokens_details"]["cached_tokens"]);
    let cache_write = count(&raw["prompt_tokens_details"]["cache_write_tokens"]);
    let cache_read = if cache_write > 0. {
        (cached - cache_write).max(0.)
    } else {
        cached
    };
    let input = (prompt - cache_read - cache_write).max(0.);
    let output = count(&raw["completion_tokens"]);
    let details = &raw["completion_tokens_details"];
    let mut usage = Usage {
        input,
        output,
        cache_read,
        cache_write,
        reasoning: Some(count(&details["reasoning_tokens"])),
        image_output: details["image_tokens"].as_f64(),
        total_tokens: input + output + cache_read + cache_write,
        ..Usage::default()
    };
    price_usage(&mut usage, &model.cost, None);
    apply_reported_cost(&mut usage, raw);
    usage
}
