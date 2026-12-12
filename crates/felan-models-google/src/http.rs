use crate::{GoogleOptions, auth, endpoint::Target};
use felan_models::{Model, StreamOptions, http::set_request_header};
use reqwest::{Client, Response, StatusCode, header::HeaderMap};
use serde_json::{Value, json};
use std::time::Duration;
use url::Url;

pub(crate) async fn open(
    target: &Target,
    url: Url,
    body: String,
    model: &Model,
    o: &GoogleOptions,
) -> Result<Response, String> {
    let common = &o.common;
    let client = common.http_client.clone().map(Ok).unwrap_or_else(client)?;
    let mut headers = request_headers(model, common)?;
    if let Some(key) = &target.key {
        if key.starts_with("auth_tokens/") {
            return Err("Ephemeral tokens are only supported by the live API.".into());
        }
        if !headers.contains_key("x-goog-api-key") {
            set_request_header(&mut headers, "x-goog-api-key", Some(key))?;
        }
        if let Some(key) = headers.get_mut("x-goog-api-key") {
            key.set_sensitive(true);
        }
    } else {
        let token = tokio::select! {
            biased;
            _ = common.signal.cancelled() => return Err("Request aborted".into()),
            value = auth::token(&client, o) => value?,
        };
        if !headers.contains_key("authorization") {
            set_request_header(&mut headers, "authorization", Some(&token.authorization))?;
        }
        if let Some(quota) = token.quota_project.as_deref()
            && !headers.contains_key("x-goog-user-project")
        {
            set_request_header(&mut headers, "x-goog-user-project", Some(quota))?;
        }
    }
    let request = client
        .post(url)
        .headers(headers)
        .body(body)
        .build()
        .map_err(|_| "Invalid Google request")?;
    let mut attempt: u32 = 0;
    loop {
        let next = request
            .try_clone()
            .ok_or("Google request body cannot be replayed")?;
        let response = tokio::select! {
            biased;
            _ = common.signal.cancelled() => return Err("Request aborted".into()),
            value = client.execute(next) => value.map_err(|_| "fetch failed")?,
        };
        let status = response.status();
        if status.is_success() {
            return Ok(response);
        }
        let error = tokio::select! {
            biased;
            _ = common.signal.cancelled() => return Err("Request aborted".into()),
            value = error_body(response, status) => value?,
        };
        let status = status.as_u16();
        if (400..600).contains(&status)
            && let Some(hook) = &common.on_response
        {
            hook(status, Default::default(), model.clone()).await?;
        }
        if attempt >= common.max_retries.unwrap_or(0)
            || !(matches!(status, 408 | 409 | 429) || (500..600).contains(&status))
        {
            return Err(error);
        }
        let ratio = 1. - rand::random::<f64>() * 0.25;
        let wait = Duration::from_secs_f64(0.5 * (1_u32 << attempt.min(4)) as f64 * ratio);
        tokio::select! {
            biased;
            _ = common.signal.cancelled() => return Err("Request aborted".into()),
            _ = tokio::time::sleep(wait) => {}
        }
        attempt += 1;
    }
}

fn client() -> Result<Client, String> {
    static CLIENT: felan_tls::PerRuntime<Result<Client, String>> = felan_tls::PerRuntime::new();
    CLIENT.get_or_init(|| {
        felan_tls::http_client_builder()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|_| "Unable to create Google HTTP client".into())
    })
}

async fn error_body(response: Response, status: StatusCode) -> Result<String, String> {
    let json_type = response
        .headers()
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|s| s.contains("application/json"));
    let text = response.text().await.map_err(|_| "terminated")?;
    let body = if json_type {
        felan_json::parse(&text).map_err(|err| syntax_error(&text, &err))?
    } else {
        json!({"error":{"message":text,"code":status.as_u16(),"status":status.canonical_reason().unwrap_or_default()}})
    };
    Ok(felan_json::to_string(&body))
}

pub(crate) fn syntax_error(text: &str, error: &serde_json::Error) -> String {
    if matches!(text, "undefined" | "NaN" | "Infinity" | "[object Object]") {
        return format!("\"{text}\" is not valid JSON");
    }
    let message = error.to_string();
    let token = text
        .split('\n')
        .nth(error.line().saturating_sub(1))
        .and_then(|line| line.get(error.column().saturating_sub(1)..)?.chars().next());
    if (message.starts_with("expected value") || message.starts_with("expected ident"))
        && text.encode_utf16().count() <= 20
        && let Some(token) = token
    {
        return format!("Unexpected token '{token}', \"{text}\" is not valid JSON");
    }
    felan_models::arguments::format_syntax_error(text, error)
}

fn request_headers(model: &Model, options: &StreamOptions) -> Result<HeaderMap, String> {
    const SDK: &str = "google-genai-sdk/3.6.1 gl-node/v22.23.4";
    let mut headers = HeaderMap::new();
    for (name, value) in [
        ("user-agent", SDK),
        ("x-goog-api-client", SDK),
        ("content-type", "application/json"),
    ] {
        set_request_header(&mut headers, name, Some(value))?;
    }
    let identity = &options.identity;
    let user_agent = user_agent(identity);
    let mut custom = HeaderMap::new();
    set_request_header(&mut custom, "user-agent", Some(&user_agent))?;
    let host = Url::parse(&model.base_url).ok();
    let host = host.as_ref().and_then(Url::host_str);
    let attribution = &identity["attribution"];
    if let Some(name) = attribution["name"].as_str() {
        if model.provider == "openrouter" || model.base_url.contains("openrouter.ai") {
            set_request_header(&mut custom, "http-referer", attribution["url"].as_str())?;
            set_request_header(&mut custom, "x-openrouter-title", Some(name))?;
            if let Some(categories) = attribution["categories"]
                .as_array()
                .filter(|v| !v.is_empty())
            {
                let joined = categories
                    .iter()
                    .filter_map(Value::as_str)
                    .collect::<Vec<_>>()
                    .join(",");
                set_request_header(&mut custom, "x-openrouter-categories", Some(&joined))?;
            }
        } else if model.provider == "nvidia" || host == Some("integrate.api.nvidia.com") {
            let capitalized = match name.char_indices().nth(1) {
                Some((i, _)) => format!("{}{}", name[..i].to_uppercase(), &name[i..]),
                None => name.to_uppercase(),
            };
            set_request_header(&mut custom, "x-billing-invoke-origin", Some(&capitalized))?;
        } else if matches!(model.provider.as_str(), "opencode" | "opencode-go")
            || host == Some("opencode.ai")
        {
            set_request_header(&mut custom, "x-opencode-client", Some(name))?;
        }
    }
    for (name, value) in model.headers.iter().flatten() {
        set_request_header(&mut custom, name, Some(value))?;
    }
    for (name, value) in &options.headers {
        set_request_header(&mut custom, name, value.as_deref())?;
    }
    headers.extend(custom);
    if let Some(key) = headers.get_mut("x-goog-api-key") {
        key.set_sensitive(true);
    }
    Ok(headers)
}

fn user_agent(identity: &Value) -> String {
    let mode = &identity["userAgent"];
    if let Some(custom) = mode["custom"].as_str() {
        return custom.into();
    }
    if mode == "short" {
        return "pi".into();
    }
    let os = match std::env::consts::OS {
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
    format!("pi/{version} ({os}; node/v22.23.4; {arch})")
}
