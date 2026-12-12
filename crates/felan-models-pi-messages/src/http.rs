use crate::now;
use felan_models::{Model, StreamOptions};
use hyper::ext::ReasonPhrase;
use indexmap::IndexMap;
use reqwest::{
    Client, Response, Version,
    header::{HeaderMap, HeaderName, HeaderValue},
    redirect::Policy,
};
use serde_json::{Value, json};
use std::borrow::Cow;
use url::Url;

pub(crate) const ABORTED: &str = "This operation was aborted";

pub(crate) struct Failure {
    pub(crate) message: String,
    pub(crate) diagnostic: Option<Value>,
}

impl From<String> for Failure {
    fn from(message: String) -> Self {
        Self {
            message,
            diagnostic: None,
        }
    }
}

impl From<&str> for Failure {
    fn from(message: &str) -> Self {
        message.to_owned().into()
    }
}

pub(crate) async fn open(
    model: &Model,
    options: &StreamOptions,
    url: Url,
    key: &str,
    payload: Value,
) -> Result<Response, Failure> {
    let headers = request_headers(model, options, key, &url)?;
    if !url.username().is_empty() || url.password().is_some() {
        return Err("Request cannot be constructed from a URL that includes credentials".into());
    }
    let body = felan_json::to_string(&payload);
    let client = match &options.http_client {
        Some(client) => client.clone(),
        None => client()?,
    };
    let response = tokio::select! {
        biased;
        _ = options.signal.cancelled() => return Err(ABORTED.into()),
        value = client.post(url.clone()).headers(headers).body(body).send() =>
            value.map_err(|_| "fetch failed")?,
    };
    let status = response.status().as_u16();
    if let Some(hook) = &options.on_response {
        hook(status, response_headers(response.headers()), model.clone()).await?;
    }
    if !response.status().is_success() {
        return Err(http_failure(model, options, &url, response).await);
    }
    if matches!(status, 204 | 205) {
        return Err(format!("{} response has no body", model.provider).into());
    }
    Ok(response)
}

fn client() -> Result<Client, String> {
    static CLIENT: felan_tls::PerRuntime<Result<Client, String>> = felan_tls::PerRuntime::new();
    CLIENT.get_or_init(|| {
        felan_tls::http_client_builder()
            .no_proxy()
            .referer(false)
            .retry(reqwest::retry::never())
            .redirect(Policy::custom(|attempt| {
                if attempt.previous().len() > 20 {
                    return attempt.error("too many redirects");
                }
                if attempt
                    .previous()
                    .first()
                    .is_some_and(|url| url.origin() == attempt.url().origin())
                    && attempt.url().username().is_empty()
                    && attempt.url().password().is_none()
                {
                    attempt.follow()
                } else {
                    attempt.stop()
                }
            }))
            .build()
            .map_err(|_| "Unable to create Pi messages HTTP client".into())
    })
}

async fn http_failure(
    model: &Model,
    options: &StreamOptions,
    url: &Url,
    response: Response,
) -> Failure {
    let status = response.status();
    let status_text = response
        .extensions()
        .get::<ReasonPhrase>()
        .map(|phrase| latin1(phrase.as_bytes()))
        .unwrap_or_else(|| {
            if matches!(response.version(), Version::HTTP_10 | Version::HTTP_11) {
                status.canonical_reason().unwrap_or_default().into()
            } else {
                String::new()
            }
        });
    let result = tokio::select! {
        biased;
        _ = options.signal.cancelled() => return ABORTED.into(),
        value = response.bytes() => value,
    };
    let Ok(bytes) = result else {
        return "terminated".into();
    };
    let body = String::from_utf8_lossy(&bytes);
    let body = body.strip_prefix('\u{feff}').unwrap_or(&body);
    let error = felan_json::parse(body).ok().and_then(|mut data| {
        data.get_mut("error")
            .filter(|error| error.is_object())
            .map(Value::take)
    });
    let code = error.as_ref().and_then(|e| e["code"].as_str());
    let detail = error
        .as_ref()
        .and_then(|e| e["message"].as_str())
        .unwrap_or(body);
    let mut message = format!("{} {status_text}: {detail}", status.as_u16());
    if let Some(code) = code.filter(|code| !code.is_empty()) {
        message.push_str(" (");
        message.push_str(code);
        message.push(')');
    }
    let mut info = json!({"name":"PiMessagesResponseError", "message":message});
    if let Some(code) = code {
        info["code"] = json!(code);
    }
    let mut details = json!({
        "version":1, "provider":model.provider, "model":model.id,
        "url":url.as_str(), "status":status.as_u16(), "statusText":status_text,
    });
    if let Some(error) = error {
        details["error"] = error;
    } else {
        let mut units = body.encode_utf16();
        let prefix: Vec<_> = units.by_ref().take(8192).collect();
        details["body"] = if units.next().is_some() {
            json!(format!("{}…", String::from_utf16_lossy(&prefix)))
        } else {
            json!(body)
        };
    }
    details["timestampMs"] = json!(now());
    let diagnostic = json!({"type":"pi_messages_response_failure", "timestamp":now(), "error":info, "details":details});
    Failure {
        message,
        diagnostic: Some(diagnostic),
    }
}

fn request_headers(
    model: &Model,
    options: &StreamOptions,
    key: &str,
    url: &Url,
) -> Result<HeaderMap, String> {
    let identity = &options.identity;
    let mut merged = IndexMap::new();
    let platform = match std::env::consts::OS {
        "macos" => "darwin",
        "windows" => "win32",
        other => other,
    };
    let arch = match std::env::consts::ARCH {
        "aarch64" => "arm64",
        "x86_64" => "x64",
        "x86" => "ia32",
        other => other,
    };
    let version = identity["version"]
        .as_str()
        .unwrap_or(felan_models::PI_AI_VERSION);
    let agent = match &identity["userAgent"] {
        Value::String(mode) if mode == "short" => "pi".into(),
        Value::Object(object) => object
            .get("custom")
            .and_then(Value::as_str)
            .unwrap_or("undefined")
            .into(),
        _ => format!("pi/{version} ({platform}; node/v22.23.4; {arch})"),
    };
    merged.insert("user-agent".into(), ("user-agent", agent));
    for (name, value) in attribution(model, &identity["attribution"]) {
        merged.insert(name.into(), (name, value));
    }
    for (name, value) in [
        ("authorization", format!("Bearer {key}")),
        ("accept", "text/event-stream".into()),
        ("content-type", "application/json".into()),
    ] {
        merged.insert(name.into(), (name, value));
    }
    for (name, value) in &options.headers {
        let normalized: String = name.to_ascii_lowercase();
        merged.shift_remove(&normalized);
        if let Some(value) = value {
            merged.insert(normalized, (name.as_str(), value.clone()));
        }
    }
    for (name, value) in [
        ("accept", "*/*"),
        ("user-agent", "node"),
        ("content-type", "text/plain;charset=UTF-8"),
        (
            "accept-encoding",
            if url.scheme() == "https" {
                "br, gzip, deflate"
            } else {
                "gzip, deflate"
            },
        ),
    ] {
        merged
            .entry(name.into())
            .or_insert_with(|| (name, value.into()));
    }
    merged
        .into_values()
        .map(|(name, value)| make_header(name, &value))
        .collect()
}

fn attribution(model: &Model, value: &Value) -> Vec<(&'static str, String)> {
    if !value.is_object() {
        return Vec::new();
    }
    let name = value["name"].as_str().unwrap_or("undefined");
    let base_host = Url::parse(&model.base_url)
        .ok()
        .and_then(|url| url.host_str().map(str::to_owned));
    if model.provider == "openrouter" || model.base_url.contains("openrouter.ai") {
        let mut headers = vec![
            (
                "http-referer",
                value["url"].as_str().unwrap_or("undefined").into(),
            ),
            ("x-openrouter-title", name.into()),
        ];
        if let Some(categories) = value["categories"].as_array().filter(|a| !a.is_empty()) {
            headers.push((
                "x-openrouter-categories",
                categories
                    .iter()
                    .map(|category| category.as_str().unwrap_or_default())
                    .collect::<Vec<_>>()
                    .join(","),
            ));
        }
        headers
    } else if model.provider == "nvidia" || base_host.as_deref() == Some("integrate.api.nvidia.com")
    {
        let mut chars = name.chars();
        let origin = chars
            .next()
            .into_iter()
            .flat_map(char::to_uppercase)
            .chain(chars)
            .collect();
        vec![("x-billing-invoke-origin", origin)]
    } else if matches!(model.provider.as_str(), "opencode" | "opencode-go")
        || base_host.as_deref() == Some("opencode.ai")
    {
        vec![("x-opencode-client", name.into())]
    } else {
        Vec::new()
    }
}

fn make_header(name: &str, value: &str) -> Result<(HeaderName, HeaderValue), String> {
    let header = HeaderName::from_bytes(name.as_bytes())
        .map_err(|_| format!("Headers.append: \"{name}\" is an invalid header name."))?;
    let trimmed = value.trim_matches([' ', '\t', '\r', '\n']);
    let bytes = if value.is_ascii() {
        Cow::Borrowed(trimmed.as_bytes())
    } else {
        for (index, unit) in value.encode_utf16().enumerate() {
            if unit > 255 {
                return Err(format!(
                    "Cannot convert argument to a ByteString because the character at index {index} has a value of {unit} which is greater than 255."
                ));
            }
        }
        Cow::Owned(trimmed.chars().map(|c| c as u8).collect())
    };
    let sensitive = matches!(
        header.as_str(),
        "authorization" | "proxy-authorization" | "cookie" | "api-key" | "x-api-key"
    );
    let mut next = HeaderValue::from_bytes(&bytes).map_err(|_| {
        let display = if sensitive { "[redacted]" } else { trimmed };
        format!("Headers.append: \"{display}\" is an invalid header value.")
    })?;
    next.set_sensitive(sensitive);
    Ok((header, next))
}

fn response_headers(headers: &HeaderMap) -> IndexMap<String, String> {
    let mut names: Vec<_> = headers.keys().collect();
    names.sort_unstable_by_key(|name| name.as_str());
    names
        .into_iter()
        .map(|name| {
            let all = headers.get_all(name);
            let value = if name == "set-cookie" {
                all.iter()
                    .next_back()
                    .map(|v| latin1(v.as_bytes()))
                    .unwrap_or_default()
            } else {
                all.iter()
                    .map(|v| latin1(v.as_bytes()))
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            (name.as_str().into(), value)
        })
        .collect()
}

fn latin1(bytes: &[u8]) -> String {
    bytes.iter().copied().map(char::from).collect()
}
