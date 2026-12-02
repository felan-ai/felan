use crate::{
    AssistantMessageEventStream, Context, Model, StreamFn, StreamOptions,
    compat::{arr, detect, s},
    history::{normalized, resolved},
    request::{build_normalized, retention},
    response::Response,
    tools::grammar_property,
};
use eventsource_stream::Eventsource;
use futures::StreamExt;
use indexmap::IndexMap;
use reqwest::{
    Client,
    header::{HeaderMap, HeaderName, HeaderValue},
};
use serde_json::Value;
use std::{
    collections::HashMap,
    time::{Duration, SystemTime},
};

#[derive(Clone, Default)]
pub struct OpenAiCompletions;
fn key(m: &Model, o: &StreamOptions) -> Result<String, String> {
    if let Some(k) = o.api_key.as_ref().filter(|k| !k.is_empty()) {
        Ok(k.clone())
    } else if o.headers.iter().any(|(k, v)| {
        matches!(
            k.to_ascii_lowercase().as_str(),
            "authorization" | "cf-aig-authorization"
        ) && v.as_ref().is_some_and(|s| !s.trim().is_empty())
    }) {
        Ok("unused".into())
    } else {
        Err(format!("No API key for provider: {}", m.provider))
    }
}
impl StreamFn for OpenAiCompletions {
    fn stream(
        &self,
        model: &Model,
        context: &Context,
        o: StreamOptions,
    ) -> Result<AssistantMessageEventStream, String> {
        key(model, &o)?;
        Ok(self.launch(model, context, o, true))
    }
}
impl OpenAiCompletions {
    pub fn session_http_client() -> Result<Client, String> {
        client(&StreamOptions::default())
    }
    pub fn stream_full(
        &self,
        m: &Model,
        ctx: &Context,
        o: StreamOptions,
    ) -> AssistantMessageEventStream {
        self.launch(m, ctx, o, false)
    }
    fn launch(
        &self,
        m: &Model,
        ctx: &Context,
        o: StreamOptions,
        simple: bool,
    ) -> AssistantMessageEventStream {
        let (tx, rx) = AssistantMessageEventStream::channel();
        let m = m.clone();
        let ctx = ctx.clone();
        tokio::spawn(async move {
            let mut response = Response::new(&m, &tx);
            if let Err(err) = run(&m, &ctx, &o, simple, &mut response).await {
                response.error(err, o.signal.is_cancelled());
            }
        });
        rx
    }
}
pub(crate) fn headers(
    m: &Model,
    o: &StreamOptions,
    chat: Option<(&Value, &[Value])>,
) -> Result<HeaderMap, String> {
    let k = key(m, o)?;
    let mut h = HeaderMap::new();
    let mut set = |name: &str, value: Option<&str>| -> Result<(), String> {
        let name =
            HeaderName::from_bytes(name.as_bytes()).map_err(|_| "Invalid request header name")?;
        if let Some(v) = value {
            let value = HeaderValue::from_str(v.trim())
                .map_err(|_| format!("Invalid value for header {}", name.as_str()))?;
            h.insert(name, value);
        } else {
            h.remove(name);
        }
        Ok(())
    };
    let (os, platform) = match std::env::consts::OS {
        "macos" => ("MacOS", "darwin"),
        "windows" => ("Windows", "win32"),
        "linux" => ("Linux", "linux"),
        s => (s, s),
    };
    let arch = match std::env::consts::ARCH {
        "aarch64" => "arm64",
        "x86_64" => "x64",
        "x86" => "x32",
        s => s,
    };
    let vers = o.identity["version"].as_str().unwrap_or("1.7.0");
    let identity = &o.identity["userAgent"];
    let ua = if identity == "short" {
        "pi".into()
    } else if let Some(custom) = identity["custom"].as_str() {
        custom.into()
    } else {
        format!("pi/{vers} ({platform}; node/v22.23.4; {arch})")
    };
    if chat.is_some() {
        for (k, v) in [
            ("x-stainless-retry-count", "0"),
            ("x-stainless-lang", "js"),
            ("x-stainless-package-version", "7.59.0"),
            ("x-stainless-os", os),
            ("x-stainless-arch", arch),
            ("x-stainless-runtime", "node"),
            ("x-stainless-runtime-version", "v22.23.4"),
        ] {
            set(k, Some(v))?;
        }
    }
    for (k, v) in [
        ("connection", "keep-alive"),
        (
            "accept",
            if chat.is_some() {
                "application/json"
            } else {
                "*/*"
            },
        ),
        ("authorization", &format!("Bearer {k}")),
        ("user-agent", &ua),
        ("content-type", "application/json"),
        ("accept-language", "*"),
        ("sec-fetch-mode", "cors"),
        (
            "accept-encoding",
            if m.base_url.starts_with("https:") {
                "br, gzip, deflate"
            } else {
                "gzip, deflate"
            },
        ),
    ] {
        set(k, Some(v))?;
    }
    if chat.is_some()
        && let Some(t) = o.timeout_ms.filter(|t| *t > 0)
    {
        set("x-stainless-timeout", Some(&(t / 1000).to_string()))?;
    }
    if let Some(a) = o.identity.get("attribution").filter(|v| v.is_object()) {
        let name = s(&a["name"]);
        let url = reqwest::Url::parse(&m.base_url).ok();
        let host = url.as_ref().and_then(reqwest::Url::host_str);
        if m.provider == "openrouter" || m.base_url.contains("openrouter.ai") {
            set("http-referer", a["url"].as_str())?;
            set("x-openrouter-title", Some(name))?;
            let cats = arr(&a["categories"]);
            if !cats.is_empty() {
                set(
                    "x-openrouter-categories",
                    Some(&cats.iter().map(s).collect::<Vec<_>>().join(",")),
                )?;
            }
        } else if m.provider == "nvidia" || host == Some("integrate.api.nvidia.com") {
            let mut cs = name.chars();
            set(
                "x-billing-invoke-origin",
                Some(
                    &(cs.next()
                        .map(|c| c.to_uppercase().collect::<String>())
                        .unwrap_or_default()
                        + cs.as_str()),
                ),
            )?;
        } else if matches!(m.provider.as_str(), "opencode" | "opencode-go")
            || host == Some("opencode.ai")
        {
            set("x-opencode-client", Some(name))?;
        }
    }
    for (k, v) in m.headers.iter().flatten() {
        set(k, Some(v))?;
    }
    if let Some((c, msgs)) = chat {
        if m.provider == "github-copilot" {
            set(
                "x-initiator",
                Some(if msgs.last().is_some_and(|m| m["role"] != "user") {
                    "agent"
                } else {
                    "user"
                }),
            )?;
            set("openai-intent", Some("conversation-edits"))?;
            if msgs.iter().any(|m| {
                matches!(s(&m["role"]), "user" | "toolResult")
                    && arr(&m["content"]).iter().any(|b| b["type"] == "image")
            }) {
                set("copilot-vision-request", Some("true"))?;
            }
        }
        if retention(o) != "none"
            && c["sendSessionAffinityHeaders"] == true
            && let Some(sid) = o.session_id.as_deref().filter(|s| !s.is_empty())
        {
            if c["sessionAffinityFormat"] == "openrouter" {
                set("x-session-id", Some(sid))?;
            } else {
                if c["sessionAffinityFormat"] == "openai" {
                    set("session_id", Some(sid))?;
                }
                set("x-client-request-id", Some(sid))?;
                set("x-session-affinity", Some(sid))?;
            }
        }
    }
    for (k, v) in &o.headers {
        set(k, v.as_deref())?;
    }
    Ok(h)
}
fn header<'a>(h: &'a HeaderMap, k: &str) -> Option<&'a str> {
    h.get(k).and_then(|v| v.to_str().ok())
}
fn sdk_message(e: &Value) -> String {
    if let Some(m) = e.get("message").filter(|v| !v.is_null() && *v != "") {
        m.as_str()
            .map(str::to_owned)
            .unwrap_or_else(|| felan_json::to_string(m))
    } else {
        felan_json::to_string(e)
    }
}
fn http_error(status: u16, text: &str) -> (String, String) {
    let json = felan_json::parse(text).ok();
    let error = json
        .as_ref()
        .and_then(|v| v.get("error"))
        .filter(|v| !v.is_null());
    let msg = if let Some(e) = error {
        sdk_message(e)
    } else if json.is_none() {
        text.into()
    } else {
        String::new()
    };
    let sdk = if msg.is_empty() {
        format!("{status} status code (no body)")
    } else {
        format!("{status} {msg}")
    };
    let mut display = sdk.clone();
    if let Some(e) = error.filter(|v| v.as_object().is_some_and(|o| !o.is_empty())) {
        let body = felan_json::to_string(e);
        let len = body.encode_utf16().count();
        let body = if len > 4000 {
            format!(
                "{}... [truncated {} chars]",
                String::from_utf16_lossy(&body.encode_utf16().take(4000).collect::<Vec<_>>()),
                len - 4000
            )
        } else {
            body
        };
        if !sdk.contains(&body) {
            display = format!("{status}: {body}");
        }
        if let Some(raw) = e["metadata"]["raw"]
            .as_str()
            .filter(|s| !s.is_empty() && !display.contains(*s))
        {
            display.push('\n');
            display.push_str(raw);
        }
    }
    (sdk, display)
}
pub(crate) fn delay(
    h: &HeaderMap,
    attempt: u32,
    limit: u64,
    msg: &str,
) -> Result<Duration, String> {
    let numeric = |s: &str| s.trim().parse::<f64>().ok().filter(|n| n.is_finite());
    let server = header(h, "retry-after-ms").and_then(numeric).or_else(|| {
        header(h, "retry-after").and_then(|s| {
            numeric(s).map(|t| t * 1000.).or_else(|| {
                httpdate::parse_http_date(s).ok().map(|d| {
                    d.duration_since(SystemTime::now())
                        .unwrap_or_default()
                        .as_secs_f64()
                        * 1000.
                })
            })
        })
    });
    if let Some(ms) = server
        && limit > 0
        && ms > limit as f64
    {
        return Err(format!(
            "Server requested {}s retry delay (max: {}s). {msg}",
            (ms / 1000.).ceil(),
            limit.div_ceil(1000)
        ));
    }
    let ms = server.unwrap_or_else(|| {
        (500. * 2f64.powi(attempt.min(4) as i32)) * (1. - rand::random::<f64>() * 0.25)
    });
    Ok(Duration::from_millis(ms.clamp(0., i32::MAX as f64) as u64))
}
pub(crate) async fn notify(
    o: &StreamOptions,
    m: &Model,
    response: &reqwest::Response,
) -> Result<(), String> {
    if let Some(hook) = &o.on_response {
        let h = response
            .headers()
            .iter()
            .filter_map(|(k, v)| v.to_str().ok().map(|s| (k.to_string(), s.to_owned())))
            .collect::<IndexMap<_, _>>();
        hook(response.status().as_u16(), h, m.clone()).await?;
    }
    Ok(())
}
async fn run(
    m: &Model,
    ctx: &Context,
    o: &StreamOptions,
    simple: bool,
    out: &mut Response<'_>,
) -> Result<(), String> {
    if m.api != "openai-completions" {
        return Err(format!("Unsupported API: {}", m.api));
    }
    let c = detect(m);
    let normalized = normalized(ctx)?;
    let msgs = resolved(normalized.clone(), &c);
    let headers = headers(m, o, Some((&c, &msgs)))?;
    let mut payload = build_normalized(m, normalized, o, simple)?;
    if let Some(hook) = &o.on_payload
        && let Some(v) = hook(payload.clone(), m.clone()).await?
    {
        payload = v;
    }
    felan_json::order_keys(&mut payload);
    let body = felan_json::to_string(&payload);
    let url = format!("{}/chat/completions", m.base_url.trim_end_matches('/'));
    let mut grammar = HashMap::new();
    for msg in msgs {
        for t in arr(&msg["toolsAdded"]) {
            if let Some(k) = grammar_property(t, &c)? {
                grammar.insert(s(&t["name"]).into(), k);
            }
        }
    }
    let client = client(o)?;
    let mut attempt = 0;
    let resp = loop {
        let req = client
            .post(&url)
            .headers(headers.clone())
            .body(body.clone());
        let send = tokio::time::timeout(
            Duration::from_millis(o.timeout_ms.unwrap_or(600000)),
            req.send(),
        );
        let response = tokio::select! {biased;_=o.signal.cancelled()=>return Err("Request aborted".into()),r=send=>r};
        let (h, status, raw, display) = match response {
            Ok(Ok(r)) => {
                let st = r.status().as_u16();
                notify(o, m, &r).await?;
                if r.status().is_success() {
                    break r;
                }
                let h = r.headers().clone();
                let body = tokio::select! {_=o.signal.cancelled()=>return Err("Request aborted".into()),b=r.text()=>b.unwrap_or_default()};
                let (raw, display) = http_error(st, &body);
                (h, Some(st), raw, display)
            }
            other => {
                let msg = if other.is_err() {
                    "Request timed out."
                } else {
                    "Connection error."
                }
                .to_owned();
                (HeaderMap::new(), None, msg.clone(), msg)
            }
        };
        if attempt >= o.max_retries.unwrap_or(0) || !retryable(&h, status) {
            return Err(display);
        }
        let wait = delay(&h, attempt, o.max_retry_delay_ms.unwrap_or(60000), &raw)?;
        tokio::select! {_=o.signal.cancelled()=>return Err("Request aborted".into()),_=tokio::time::sleep(wait)=>{}}
        attempt += 1;
    };
    out.start();
    let mut stream = resp.bytes_stream().eventsource();
    loop {
        let next = tokio::select! {biased;_=o.signal.cancelled()=>break,v=stream.next()=>v};
        let Some(ev) = next else { break };
        let ev = ev.map_err(|e| e.to_string())?;
        if ev.data == "[DONE]" {
            break;
        }
        let mut data = felan_json::parse(&ev.data)
            .map_err(|_| "Error reading response: malformed server-sent event JSON.")?;
        if ev.event.starts_with("thread.") {
            data = serde_json::json!({"event":ev.event,"data":data});
        } else if ev.event == "error" || !data["error"].is_null() {
            return Err(sdk_message(data.get("error").unwrap_or(&data)));
        }
        if let Some(choices) = data.get_mut("choices").and_then(Value::as_array_mut) {
            for choice in choices {
                if let Some(obj) = choice.as_object_mut() {
                    obj.entry("finish_reason").or_insert(Value::Null);
                }
            }
        }
        if let Some(hook) = &o.on_provider_stream_event {
            hook(data.clone(), m.clone()).await?;
        }
        out.chunk(&data, &grammar);
    }
    out.finish_blocks();
    if o.signal.is_cancelled() {
        return Err("Request was aborted".into());
    }
    out.done(c["supportsFinishReason"] == true)
}

pub(crate) fn client(o: &StreamOptions) -> Result<Client, String> {
    if let Some(c) = &o.http_client {
        return Ok(c.clone());
    }
    Client::builder()
        .redirect(reqwest::redirect::Policy::custom(|a| {
            if a.previous().len() < 10
                && a.previous()
                    .first()
                    .is_some_and(|u| u.origin() == a.url().origin())
            {
                a.follow()
            } else {
                a.stop()
            }
        }))
        .build()
        .map_err(|e| e.to_string())
}

pub(crate) fn retryable(h: &HeaderMap, status: Option<u16>) -> bool {
    match header(h, "x-should-retry") {
        Some("true") => true,
        Some("false") => false,
        _ => status.is_none_or(|s| matches!(s, 408 | 409 | 429) || s >= 500),
    }
}
