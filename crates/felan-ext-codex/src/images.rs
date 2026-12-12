use async_trait::async_trait;
use base64::{
    Engine as _, alphabet,
    engine::{
        DecodePaddingMode,
        general_purpose::{GeneralPurpose, GeneralPurposeConfig},
    },
};
use felan_extension::{
    Init, Result,
    hooks::SessionStart,
    providers::{ModelProvider, SessionModels},
    services::{AssistantImages, ImageModelInfo, ImagesContext, ImagesStopReason, MODELS_SERVICE},
};
use felan_models::{
    AssistantMessage, AssistantMessageEvent, AssistantMessageEventStream, CancellationToken,
    ContentBlock, Context, Model, RequestAuth, StopReason, StreamFn, StreamOptions, Usage,
};
use serde_json::{Value, json};
use std::{
    sync::{Arc, Mutex},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
const PROVIDER: &str = "openai-codex-images";
const LOGIN: &str = "openai-codex";
const BASE: &str = "https://chatgpt.com/backend-api/codex";
const NO_DATA: &str = "Codex returned no image data.";
struct Images {
    client: reqwest::Client,
    models: Vec<ImageModelInfo>,
    initial: tokio::sync::watch::Receiver<Option<bool>>,
    lookup: tokio::task::JoinHandle<()>,
    registry: Mutex<Option<Arc<SessionModels>>>,
}
fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64
}
impl Drop for Images {
    fn drop(&mut self) {
        self.lookup.abort();
    }
}
impl Images {
    async fn auth(&self) -> Result<RequestAuth> {
        let registry = self.registry.lock().unwrap().clone();
        let Some(registry) = registry else {
            return Ok(Default::default());
        };
        let token = registry
            .get_provider_auth(LOGIN)
            .await?
            .and_then(|a| a.api_key)
            .map(|s| s.trim().into())
            .filter(|s: &String| !s.is_empty());
        Ok(RequestAuth {
            api_key: token,
            ..Default::default()
        })
    }
}
#[async_trait]
impl ModelProvider for Images {
    fn id(&self) -> &str {
        PROVIDER
    }
    fn models(&self) -> &[Model] {
        &[]
    }
    fn image_models(&self) -> &[ImageModelInfo] {
        &self.models
    }
    async fn configured(&self) -> Result<bool> {
        let registry = self.registry.lock().unwrap().clone();
        Ok(match registry {
            Some(r) => r.has_configured_auth(LOGIN).await.unwrap_or(false),
            None => *self
                .initial
                .clone()
                .wait_for(|v| v.is_some())
                .await
                .map_err(|_| "Image availability lookup closed")?
                .as_ref()
                .unwrap(),
        })
    }
    async fn resolve_auth(&self, _: &Model, _: &StreamOptions) -> Result<RequestAuth> {
        self.auth().await
    }
    async fn generate_images(
        &self,
        id: &str,
        context: ImagesContext,
        signal: CancellationToken,
    ) -> Result<AssistantImages> {
        let client = &self.client;
        generate(
            id,
            context,
            signal,
            self.auth(),
            client,
            |request| async move {
                let response = client.execute(request).await.map_err(|_| ())?;
                let status = response.status();
                let id = response
                    .headers()
                    .get("x-codex-imagegen-request-id")
                    .and_then(|id| id.to_str().ok())
                    .map(String::from);
                let text = if status.is_success() {
                    response.text().await.map_err(|_| ())?
                } else {
                    String::new()
                };
                Ok((status.as_u16(), text, id))
            },
        )
        .await
    }
}
async fn generate<Auth, Send, Response>(
    id: &str,
    context: ImagesContext,
    signal: CancellationToken,
    auth: Auth,
    client: &reqwest::Client,
    send: Send,
) -> Result<AssistantImages>
where
    Auth: Future<Output = Result<RequestAuth>>,
    Send: FnOnce(reqwest::Request) -> Response,
    Response: Future<Output = std::result::Result<(u16, String, Option<String>), ()>>,
{
    let mut out = AssistantImages {
        api: PROVIDER.into(),
        provider: PROVIDER.into(),
        model: id.into(),
        output: vec![],
        response_id: None,
        usage: None,
        stop_reason: ImagesStopReason::Error,
        error_message: None,
        timestamp: now(),
    };
    let work = async {
        let (path, body) = body(id, &context)?;
        let token = auth
            .await
            .map_err(|_| "Codex image request failed.")?
            .api_key
            .filter(|s| !s.trim().is_empty())
            .ok_or("Run /login openai-codex to generate images.")?;
        let account =
            account(&token).ok_or("Log in again with /login openai-codex to generate images.")?;
        let request = client
            .post(format!("{BASE}/images/{path}"))
            .bearer_auth(token)
            .header("chatgpt-account-id", account)
            .header("originator", "pi")
            .header("accept", "application/json")
            .header("content-type", "application/json")
            .body(felan_json::to_string(&body))
            .build()
            .map_err(|_| "Codex image request failed.")?;
        let (status, text, rid) = send(request)
            .await
            .map_err(|_| "Codex image request failed.")?;
        if !(200..300).contains(&status) {
            return Err(status_error(status));
        }
        let data = felan_json::parse(&text).map_err(|_| "Codex image request failed.")?;
        let images = output(&data)?;
        Ok((images, usage(&data["usage"]), rid))
    };
    let result = tokio::select! {
        biased;
        _ = signal.cancelled() => None,
        result = tokio::time::timeout(Duration::from_secs(300),work) => Some(result),
    };
    if let Some(result) = result.filter(|_| !signal.is_cancelled()) {
        match result {
            Err(_) => out.error_message = Some("Codex image request timed out.".into()),
            Ok(Err(e)) => out.error_message = Some(e),
            Ok(Ok((images, usage, id))) => {
                out.stop_reason = ImagesStopReason::Stop;
                out.output = images;
                out.usage = usage;
                out.response_id = id;
            }
        }
    } else {
        out.stop_reason = ImagesStopReason::Aborted;
        out.error_message = Some("Codex image request aborted.".into());
    }
    Ok(out)
}
fn status_error(code: u16) -> String {
    match code {
        401 | 403 => "The Codex login was rejected. Run /login openai-codex.".into(),
        429 => "Codex usage limit reached.".into(),
        _ => format!("Codex image request failed (HTTP {code})."),
    }
}
impl StreamFn for Images {
    fn stream(
        &self,
        m: &Model,
        _: &Context,
        _: StreamOptions,
    ) -> Result<AssistantMessageEventStream> {
        let (sender, stream) = AssistantMessageEventStream::channel();
        let message:AssistantMessage=serde_json::from_value(json!({"role":"assistant","content":[],"api":m.api,"provider":m.provider,"model":m.id,"usage":Usage::default(),"stopReason":"error","timestamp":now(),"errorMessage":"The OpenAI Codex images provider has no chat models."})).map_err(|e|e.to_string())?;
        sender.push(AssistantMessageEvent::Error {
            reason: StopReason::Error,
            error: message,
        });
        Ok(stream)
    }
}
fn decoder(alphabet: &alphabet::Alphabet) -> GeneralPurpose {
    GeneralPurpose::new(
        alphabet,
        GeneralPurposeConfig::new()
            .with_decode_allow_trailing_bits(true)
            .with_decode_padding_mode(DecodePaddingMode::Indifferent),
    )
}
fn account(token: &str) -> Option<String> {
    let mut parts = token.split('.');
    parts.next()?;
    let payload = parts.next()?;
    parts.next()?;
    if parts.next().is_some() || payload.contains('=') {
        return None;
    }
    let bytes = decoder(&alphabet::URL_SAFE).decode(payload).ok()?;
    let v = felan_json::parse(&String::from_utf8_lossy(&bytes)).ok()?;
    v["https://api.openai.com/auth"]["chatgpt_account_id"]
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .map(String::from)
}
fn body(id: &str, c: &ImagesContext) -> Result<(&'static str, Value)> {
    let mut prompt = vec![];
    let mut images = vec![];
    for block in &c.input {
        match block {
            ContentBlock::Text { text, .. } => prompt.push(text.as_str()),
            ContentBlock::Image { mime_type, data } => {
                images.push(json!({"image_url":format!("data:{mime_type};base64,{data}")}))
            }
            _ => {}
        }
    }
    let prompt = prompt.join("\n\n");
    let prompt = prompt.trim();
    if prompt.is_empty() {
        return Err("A prompt is required to generate Codex images.".into());
    }
    if images.len() > 5 {
        return Err("Codex image edits support at most 5 reference images.".into());
    }
    let mut body = json!({});
    let path = if images.is_empty() {
        "generations"
    } else {
        body["images"] = images.into();
        "edits"
    };
    body["prompt"] = prompt.into();
    body["model"] = id.into();
    body["background"] = "opaque".into();
    body["quality"] = "auto".into();
    body["size"] = "auto".into();
    Ok((path, body))
}
fn usage(u: &Value) -> Option<Usage> {
    let n = |k: &str| u[k].as_f64().filter(|n| *n >= 0.0);
    Some(Usage {
        input: n("input_tokens")?,
        output: n("output_tokens")?,
        total_tokens: n("total_tokens")?,
        ..Default::default()
    })
}
fn output(payload: &Value) -> Result<Vec<ContentBlock>> {
    payload["data"]
        .as_array()
        .filter(|a| !a.is_empty())
        .ok_or(NO_DATA)?
        .iter()
        .map(|v| {
            let data = v["b64_json"]
                .as_str()
                .filter(|s| !s.is_empty() && s.len() % 4 == 0)
                .ok_or(NO_DATA)?;
            let bytes = decoder(&alphabet::STANDARD)
                .decode(data)
                .map_err(|_| NO_DATA)?;
            let mime = if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
                "png"
            } else if bytes.starts_with(&[255, 216, 255]) {
                "jpeg"
            } else if bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP") {
                "webp"
            } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
                "gif"
            } else {
                payload["output_format"]
                    .as_str()
                    .filter(|s| matches!(*s, "png" | "jpeg" | "gif" | "webp"))
                    .unwrap_or("png")
            };
            Ok(ContentBlock::Image {
                mime_type: format!("image/{mime}"),
                data: data.into(),
            })
        })
        .collect()
}
pub(super) async fn register(init: &Init<'_>) -> Result<()> {
    let Some(service) = init.api.services.get(&MODELS_SERVICE)? else {
        return Ok(());
    };
    if init.api.config.get("imageGeneration") == Some(&Value::Bool(false)) {
        return Ok(());
    }
    let (sender, initial) = tokio::sync::watch::channel(None);
    let lookup = tokio::spawn(async move {
        let available = service
            .get_available(Some(LOGIN), None)
            .await
            .is_ok_and(|list| !list.is_empty());
        sender.send_replace(Some(available));
    });
    let models = [
        ("gpt-image-2", "GPT Image 2"),
        ("gpt-image-2.5", "GPT Image 2.5"),
    ]
    .into_iter()
    .map(|(id, name)| ImageModelInfo {
        id: id.into(),
        name: format!("{name} (Codex subscription)"),
        api: PROVIDER.into(),
        provider: PROVIDER.into(),
        input: vec!["text".into(), "image".into()],
        output: vec!["image".into()],
        cost: Default::default(),
    })
    .collect();
    let images = Arc::new(Images {
        client: felan_tls::http_client_builder()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|_| "Codex image request failed.")?,
        models,
        initial,
        lookup,
        registry: Default::default(),
    });
    init.api.registration.register_provider(images.clone())?;
    init.api.registration.on::<SessionStart>(move |_, ctx| {
        *images.registry.lock().unwrap() = ctx.model_registry.clone();
        Box::pin(async { Ok(None) })
    })?;
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    fn value(r: AssistantImages) -> Value {
        let mut v = json!({"api":r.api,"provider":r.provider,"model":r.model,"output":r.output,"stopReason":match r.stop_reason{ImagesStopReason::Aborted=>"aborted",ImagesStopReason::Error=>"error",ImagesStopReason::Stop=>"stop"}});
        if let Some(e) = r.error_message {
            v["errorMessage"] = e.into();
        }
        if let Some(u) = r.usage {
            v["usage"] = json!(u);
        }
        if let Some(id) = r.response_id {
            v["responseId"] = id.into();
        }
        v
    }
    #[tokio::test(start_paused = true)]
    async fn recorded_image_requests() {
        let cases = felan_json::parse(include_str!("../tests/images.json")).unwrap();
        let client = felan_tls::http_client_builder().build().unwrap();
        for c in cases.as_array().unwrap() {
            let input = serde_json::from_value(c["input"].clone()).unwrap();
            let signal = CancellationToken::new();
            if c["abort"] == "before" {
                signal.cancel();
            }
            let mut sent = None;
            let auth = async {
                Ok(RequestAuth {
                    api_key: c["apiKey"].as_str().map(String::from),
                    ..Default::default()
                })
            };
            let send = |req: reqwest::Request| {
                let headers = req
                    .headers()
                    .iter()
                    .map(|(k, v)| (k.as_str(), v.to_str().unwrap()))
                    .collect::<std::collections::BTreeMap<_, _>>();
                let body = std::str::from_utf8(req.body().unwrap().as_bytes().unwrap()).unwrap();
                sent = Some(
                    json!({"url":req.url().as_str(),"method":req.method().as_str(),"headers":headers,"body":body}),
                );
                if c["abort"] == "during" {
                    signal.cancel();
                }
                async {
                    if c["timeout"] == true {
                        std::future::pending::<()>().await;
                    }
                    if c["netError"] == true {
                        return Err(());
                    }
                    let status = c["status"].as_u64().unwrap() as u16;
                    let body = c["raw"]
                        .as_str()
                        .map(String::from)
                        .unwrap_or_else(|| felan_json::to_string(&c["payload"]));
                    let id = (c["hasId"] == true).then(|| "fixture-id".into());
                    Ok((status, body, id))
                }
            };
            let r = generate(
                c["id"].as_str().unwrap(),
                ImagesContext { input },
                signal.clone(),
                auth,
                &client,
                send,
            )
            .await
            .unwrap();
            assert_eq!(sent.as_ref(), c.get("sent"));
            assert_eq!(
                felan_json::to_string(&value(r)),
                felan_json::to_string(&c["result"])
            );
        }
    }
}
