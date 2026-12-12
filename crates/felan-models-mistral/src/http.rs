use crate::{request, trim};
use felan_models::{Model, StreamOptions};
use hyper::ext::ReasonPhrase;
use indexmap::IndexMap;
use reqwest::{
    Client, Response, Version,
    header::{HeaderMap, HeaderName, HeaderValue},
    redirect::Policy,
};
use serde_json::Value;
use std::time::Duration;
use url::Url;

const ABORTED: &str = "This operation was aborted";

pub(crate) async fn open(
    model: &Model,
    options: &StreamOptions,
    key: &str,
    payload: Value,
) -> Result<Response, String> {
    let url = endpoint(&model.base_url)?;
    let headers = request_headers(model, options, key, &url)?;
    let body = request::wire(payload)?;
    let client = match &options.http_client {
        Some(client) => client.clone(),
        None => client()?,
    };
    let timeout = options.timeout_ms.unwrap_or(60_000);
    let response = tokio::select! {
        biased;
        _ = options.signal.cancelled() => return Err(ABORTED.into()),
        value = tokio::time::timeout(Duration::from_millis(timeout), client.post(url).headers(headers).body(body).send()) =>
            value.map_err(|_| format!("Mistral response headers timed out after {timeout}ms"))?
                 .map_err(|_| "fetch failed")?,
    };
    let status = response.status();
    if let Some(hook) = &options.on_response {
        hook(
            status.as_u16(),
            headers_record(response.headers()),
            model.clone(),
        )
        .await?;
    }
    if !status.is_success() {
        let reason = response
            .extensions()
            .get::<ReasonPhrase>()
            .map(|r| {
                r.as_bytes()
                    .iter()
                    .map(|b| char::from(*b))
                    .collect::<String>()
            })
            .or_else(|| {
                (response.version() == Version::HTTP_11 || response.version() == Version::HTTP_10)
                    .then(|| status.canonical_reason().unwrap_or_default().into())
            });
        let text = tokio::select! {
            biased;
            _ = options.signal.cancelled() => return Err(ABORTED.into()),
            value = response.text() => value.map_err(|_| "terminated")?,
        };
        let text = trim(text.strip_prefix('\u{feff}').unwrap_or(&text));
        let detail = if text.is_empty() {
            reason.filter(|s| !s.is_empty()).unwrap_or_else(|| {
                format!(
                    "Request failed with status {status}",
                    status = status.as_u16()
                )
            })
        } else {
            excerpt(text)
        };
        return Err(format!("Mistral API error ({}): {detail}", status.as_u16()));
    }
    if matches!(status.as_u16(), 204 | 205) {
        return Err("Mistral response has no body".into());
    }
    Ok(response)
}

fn endpoint(base: &str) -> Result<Url, String> {
    let mut url = Url::parse(base).map_err(|_| "Invalid URL")?;
    // Join against a directory without decoding any percent-encoded path segments.
    let path = format!("{}/", url.path().trim_end_matches('/'));
    url.set_path(&path);
    url.join("v1/chat/completions")
        .map_err(|_| "Invalid URL".into())
}

fn client() -> Result<Client, String> {
    static CLIENT: felan_tls::PerRuntime<Result<Client, String>> = felan_tls::PerRuntime::new();
    CLIENT.get_or_init(|| {
        felan_tls::http_client_builder()
            .redirect(Policy::custom(|attempt| {
                if attempt.previous().len() >= 20 {
                    return attempt.error("too many redirects");
                }
                if attempt
                    .previous()
                    .last()
                    .is_some_and(|url| url.origin() == attempt.url().origin())
                {
                    attempt.follow()
                } else {
                    attempt.stop()
                }
            }))
            .build()
            .map_err(|_| "Unable to create Mistral HTTP client".into())
    })
}

fn headers_record(headers: &HeaderMap) -> IndexMap<String, String> {
    let mut names: Vec<_> = headers.keys().collect();
    names.sort_unstable_by_key(|name| name.as_str());
    names
        .into_iter()
        .map(|name| {
            let values = headers.get_all(name);
            let value = if name.as_str() == "set-cookie" {
                values
                    .iter()
                    .next_back()
                    .map(header_text)
                    .unwrap_or_default()
            } else {
                values
                    .iter()
                    .map(header_text)
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            (name.as_str().into(), value)
        })
        .collect()
}

fn header_text(value: &HeaderValue) -> String {
    value.as_bytes().iter().map(|b| char::from(*b)).collect()
}

fn set(headers: &mut HeaderMap, name: &str, value: Option<&str>) -> Result<(), String> {
    let method = if value.is_some() { "set" } else { "delete" };
    let header = HeaderName::from_bytes(name.as_bytes())
        .map_err(|_| format!("Headers.{method}: \"{name}\" is an invalid header name."))?;
    if let Some(value) = value {
        let trimmed = value.trim_matches([' ', '\t', '\r', '\n']);
        let bytes = if value.is_ascii() {
            std::borrow::Cow::Borrowed(trimmed.as_bytes())
        } else {
            for (index, unit) in value.encode_utf16().enumerate() {
                if unit > 255 {
                    return Err(format!(
                        "Cannot convert argument to a ByteString because the character at index {index} has a value of {unit} which is greater than 255."
                    ));
                }
            }
            std::borrow::Cow::Owned(trimmed.chars().map(|c| c as u8).collect())
        };
        let mut header_value = HeaderValue::from_bytes(&bytes)
            .map_err(|_| format!("Invalid value for header {header}"))?;
        header_value.set_sensitive(matches!(
            header.as_str(),
            "authorization" | "api-key" | "x-api-key"
        ));
        headers.insert(header, header_value);
    } else {
        headers.remove(header);
    }
    Ok(())
}

fn request_headers(
    model: &Model,
    options: &StreamOptions,
    key: &str,
    url: &Url,
) -> Result<HeaderMap, String> {
    let mut headers = HeaderMap::new();
    let identity = &options.identity;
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
    set(&mut headers, "user-agent", Some(&agent))?;
    attribution(&mut headers, model, url, &identity["attribution"])?;
    for (name, value) in [
        ("accept", "text/event-stream"),
        ("authorization", &format!("Bearer {key}")),
        ("content-type", "application/json"),
    ] {
        set(&mut headers, name, Some(value))?;
    }
    let mut explicit_affinity = false;
    for (name, value) in model
        .headers
        .iter()
        .flatten()
        .map(|(n, v)| (n, Some(v.as_str())))
        .chain(options.headers.iter().map(|(n, v)| (n, v.as_deref())))
    {
        explicit_affinity |= name.eq_ignore_ascii_case("x-affinity");
        set(&mut headers, name, value)?;
    }
    if let Some(id) = request::session(options).filter(|_| !explicit_affinity) {
        set(&mut headers, "x-affinity", Some(id))?;
    }
    for (name, default) in [
        ("accept", "*/*"),
        ("user-agent", "node"),
        (
            "accept-encoding",
            if url.scheme() == "https" {
                "br, gzip, deflate"
            } else {
                "gzip, deflate"
            },
        ),
    ] {
        if !headers.contains_key(name) {
            set(&mut headers, name, Some(default))?;
        }
    }
    Ok(headers)
}

fn attribution(
    headers: &mut HeaderMap,
    model: &Model,
    url: &Url,
    attribution: &Value,
) -> Result<(), String> {
    if !crate::truthy(attribution) {
        return Ok(());
    }
    let name = attribution["name"].as_str();
    if model.provider == "openrouter" || model.base_url.contains("openrouter.ai") {
        set(
            headers,
            "http-referer",
            Some(attribution["url"].as_str().unwrap_or("undefined")),
        )?;
        set(
            headers,
            "x-openrouter-title",
            Some(name.unwrap_or("undefined")),
        )?;
        if let Some(categories) = attribution["categories"]
            .as_array()
            .filter(|a| !a.is_empty())
        {
            let categories = categories
                .iter()
                .map(|v| v.as_str().unwrap_or_default())
                .collect::<Vec<_>>()
                .join(",");
            set(headers, "x-openrouter-categories", Some(&categories))?;
        }
    } else if model.provider == "nvidia" || url.host_str() == Some("integrate.api.nvidia.com") {
        let name = name.ok_or("Cannot read properties of undefined (reading 'charAt')")?;
        let mut chars = name.chars();
        let origin: String = chars
            .next()
            .into_iter()
            .flat_map(char::to_uppercase)
            .chain(chars)
            .collect();
        set(headers, "x-billing-invoke-origin", Some(&origin))?;
    } else if matches!(model.provider.as_str(), "opencode" | "opencode-go")
        || url.host_str() == Some("opencode.ai")
    {
        set(
            headers,
            "x-opencode-client",
            Some(name.unwrap_or("undefined")),
        )?;
    }
    Ok(())
}

fn excerpt(text: &str) -> String {
    let len = text.encode_utf16().count();
    if len <= 4000 {
        return text.into();
    }
    let head: String = char::decode_utf16(text.encode_utf16().take(4000))
        .map(|ch| ch.unwrap_or(char::REPLACEMENT_CHARACTER))
        .collect();
    format!("{head}... [truncated {} chars]", len - 4000)
}
