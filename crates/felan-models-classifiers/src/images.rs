use crate::{
    ModelsClient, ProviderModel, RequestOptions, apply_reported_cost,
    classifier::data_url,
    discovery::{OPENROUTER_CHAT_IMAGES, OPENROUTER_IMAGES, PI_IMAGE},
    finite_nonnegative,
    http::{Post, Transport, endpoint, is_cancelled},
    js_string, js_trim, pi, timestamp,
};
use felan_extension::services::{AssistantImages, ImagesContext, ImagesStopReason};
use felan_models::{CancellationToken, ContentBlock, Usage, pricing::price_usage};
use serde_json::{Value, json};
use std::borrow::Cow;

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
        let (route, transport) = match model.api.as_str() {
            OPENROUTER_CHAT_IMAGES => ("chat/completions", Transport::OpenRouterImages),
            OPENROUTER_IMAGES => ("images", Transport::OpenRouterImages),
            PI_IMAGE => ("image", Transport::Json(pi::IMAGE_LABEL)),
            api => return Err(format!("Unsupported image API: {api}")),
        };
        let url = endpoint(&model.base_url, route)?;
        let body = match model.api.as_str() {
            OPENROUTER_CHAT_IMAGES => chat_request(model, context, options)?,
            OPENROUTER_IMAGES => images_request(model, context, options)?,
            _ => pi::image_request(model, context, options)?,
        };
        let response = Post {
            model,
            options,
            signal,
            transport,
            image_opt_in: false,
            no_retry: &[],
        }
        .send(self, url, body)
        .await?;
        match model.api.as_str() {
            OPENROUTER_CHAT_IMAGES => parse_chat(&response, model, output),
            OPENROUTER_IMAGES => parse_images(&response, model, output),
            _ => pi::parse_image(&response, model, output),
        }
    }
}

fn chat_request(
    model: &ProviderModel,
    context: &ImagesContext,
    options: &RequestOptions,
) -> Result<Value, String> {
    let content: Vec<_> = context
        .input
        .iter()
        .map(|item| match item {
            ContentBlock::Text { text, .. } => Ok(json!({"type":"text","text":text})),
            ContentBlock::Image { data, mime_type } => Ok(image_reference(mime_type, data)),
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

fn images_request(
    model: &ProviderModel,
    context: &ImagesContext,
    options: &RequestOptions,
) -> Result<Value, String> {
    let mut parts = Vec::new();
    let mut references = Vec::new();
    for block in &context.input {
        match block {
            ContentBlock::Text { text, .. } => parts.push(text.as_str()),
            ContentBlock::Image { data, mime_type } => {
                references.push(image_reference(mime_type, data));
            }
            _ => return Err("Image input must contain only text and images".into()),
        }
    }
    let prompt = parts.join("\n\n");
    let prompt = js_trim(&prompt);
    if prompt.is_empty() {
        return Err("Image generation request requires a text prompt".into());
    }
    let mut body = json!({"model":model.id,"prompt":prompt,"response_format":"b64_json"});
    for (name, value) in [
        ("aspect_ratio", &options.aspect_ratio),
        ("resolution", &options.size),
    ] {
        if let Some(value) = value.as_deref().filter(|s| !s.is_empty()) {
            body[name] = json!(value);
        }
    }
    if !references.is_empty() {
        body["input_references"] = Value::Array(references);
    }
    Ok(body)
}

fn image_reference(mime_type: &str, data: &str) -> Value {
    json!({"type":"image_url","image_url":{"url":data_url(mime_type,data)}})
}

fn parse_chat(
    body: &Value,
    model: &ProviderModel,
    output: &mut AssistantImages,
) -> Result<(), String> {
    let body = image_response(body)?;
    output.response_id = nonempty_str(&body["id"]).map(str::to_owned);
    output.usage = image_usage(&body["usage"], model, false);
    let Some(choice) = body["choices"].get(0).filter(|v| v.is_object()) else {
        return Err(
            provider_error(&body["error"]).unwrap_or_else(|| "Provider returned no choices".into())
        );
    };
    if let Some(message) =
        provider_error(&choice["error"]).or_else(|| provider_error(&body["error"]))
    {
        return Err(message);
    }
    if let Some(reason) = nonempty_str(&choice["finish_reason"])
        && !matches!(reason, "stop" | "end")
    {
        let mut message = format!("Provider finish_reason: {reason}");
        if let Some(native) = choice["native_finish_reason"]
            .as_str()
            .filter(|s| !s.is_empty() && *s != reason)
        {
            message.push_str(&format!(" (native_finish_reason: {native})"));
        }
        return Err(message);
    }
    let content = &choice["message"];
    if let Some(text) = nonempty_str(&content["content"]) {
        output.output.push(ContentBlock::Text {
            text: text.into(),
            text_signature: None,
        });
    }
    for image in content["images"].as_array().into_iter().flatten() {
        let image_url = &image["image_url"];
        let url = image_url.as_str().or_else(|| image_url["url"].as_str());
        if let Some((mime, data)) = url.and_then(split_data_url) {
            output.output.push(image_block(mime, data));
        }
    }
    Ok(())
}

fn parse_images(
    body: &Value,
    model: &ProviderModel,
    output: &mut AssistantImages,
) -> Result<(), String> {
    let body = image_response(body)?;
    output.usage = image_usage(&body["usage"], model, true);
    if let Some(message) = provider_error(&body["error"]) {
        return Err(message);
    }
    let items = body["data"]
        .as_array()
        .filter(|items| !items.is_empty())
        .ok_or("Provider returned no images")?;
    let images = items
        .iter()
        .filter_map(|item| Some((nonempty_str(&item["b64_json"])?, &item["media_type"])))
        .map(|(data, media_type)| {
            let (mime, data) = if let Some(inline) = split_data_url(data) {
                inline
            } else {
                let mime = media_type
                    .as_str()
                    .map(js_trim)
                    .filter(|mime| !mime.is_empty())
                    .ok_or("Provider returned an image without a media type")?;
                (mime, data)
            };
            Ok(image_block(mime, data))
        })
        .collect::<Result<Vec<_>, &str>>()?;
    if images.is_empty() {
        return Err("Provider returned no inline image data".into());
    }
    output.output = images;
    Ok(())
}

fn image_response(body: &Value) -> Result<&Value, &str> {
    body.is_object()
        .then_some(body)
        .ok_or("Provider returned an unexpected response")
}

pub(crate) fn nonempty_str(value: &Value) -> Option<&str> {
    value.as_str().filter(|s| !s.is_empty())
}

pub(crate) fn image_block(mime: &str, data: &str) -> ContentBlock {
    ContentBlock::Image {
        data: data.into(),
        mime_type: mime.into(),
    }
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
    let code = error
        .get("code")
        .filter(|c| c.is_number() || c.is_string())?;
    let code = js_string(Some(code));
    let code = js_trim(&code);
    (!code.is_empty()).then(|| format!("Provider error ({code})"))
}

fn image_usage(raw: &Value, model: &ProviderModel, allow_direct_cost: bool) -> Option<Usage> {
    raw.as_object()?;
    let count = |v: &Value| finite_nonnegative(v).unwrap_or(0.);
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
        image_output: finite_nonnegative(&details["image_tokens"]),
        total_tokens: (input + output + cache_read + cache_write).max(count(&raw["total_tokens"])),
        ..Usage::default()
    };
    price_usage(&mut usage, &model.cost, None);
    if raw["is_byok"].is_boolean() {
        apply_reported_cost(&mut usage, raw);
    } else if allow_direct_cost && let Some(cost) = finite_nonnegative(&raw["cost"]) {
        usage.cost.total = cost;
        usage.cost.total_from_provider = Some(true);
    }
    Some(usage)
}
