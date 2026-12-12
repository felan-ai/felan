use crate::{
    Bedrock, BedrockOptions,
    auth::{self, Authentication, Target, set},
    history::s,
};
use felan_models::{Model, arguments::format_syntax_error, http::set_request_header};
use indexmap::IndexMap;
use reqwest::{Client, Response, header::HeaderMap};
use serde_json::{Value, json};
use std::time::Duration;
use url::Url;

pub(crate) struct Failure {
    pub(crate) message: String,
    pub(crate) status: Option<u16>,
    pub(crate) code: Option<String>,
    pub(crate) request_id: Option<String>,
    pub(crate) service: bool,
}

impl From<String> for Failure {
    fn from(message: String) -> Self {
        Self {
            message,
            status: None,
            code: None,
            request_id: None,
            service: false,
        }
    }
}
impl From<&str> for Failure {
    fn from(message: &str) -> Self {
        message.to_owned().into()
    }
}

impl Failure {
    pub(crate) fn strict_limit(&self) -> bool {
        self.service
            && self.code.as_deref() == Some("ValidationException")
            && [
                "The compiled grammar is too large",
                "Too many strict tools (",
                "Schemas contains too many parameters with union types (",
            ]
            .iter()
            .any(|text| self.message.contains(text))
    }

    pub(crate) fn formatted(&self) -> String {
        let prefix = self
            .service
            .then(|| self.code.as_deref().unwrap_or("Unknown"))
            .map(|code| match code {
                "InternalServerException" => "Internal server error",
                "ModelStreamErrorException" => "Model stream error",
                "ValidationException" => "Validation error",
                "ThrottlingException" => "Throttling error",
                "ServiceUnavailableException" => "Service unavailable",
                _ => code,
            });
        let mut message = match prefix {
            Some(prefix) => format!("{prefix}: {}", self.message),
            None => self.message.clone(),
        };
        if self
            .message
            .to_ascii_lowercase()
            .contains("data retention mode")
        {
            message.push_str(" See https://docs.aws.amazon.com/bedrock/latest/userguide/data-retention.html for supported data retention modes.");
        }
        message
    }

    pub(crate) fn diagnostic(&self, timestamp: i64) -> Option<Value> {
        let mut details = json!({});
        if let Some(status) = self.status {
            details["status"] = json!(status);
        }
        if let Some(code) = self
            .code
            .as_deref()
            .filter(|v| v.ends_with("Exception"))
            .and_then(diagnostic_value)
        {
            details["errorCode"] = json!(code);
        }
        if let Some(request_id) = &self.request_id {
            details["requestId"] = json!(request_id);
        }
        details.as_object().filter(|d| !d.is_empty()).map(
            |_| json!({"type":"bedrock_response_failure","timestamp":timestamp,"details":details}),
        )
    }
}

fn diagnostic_value(value: &str) -> Option<String> {
    let value = value.trim();
    (!value.is_empty() && value.encode_utf16().count() <= 200).then(|| value.to_owned())
}

pub(crate) fn request_id(response: &Response) -> Option<String> {
    ["x-amzn-requestid", "x-amzn-request-id", "x-amz-request-id"]
        .into_iter()
        .find_map(|k| response.headers().get(k)?.to_str().ok())
        .and_then(diagnostic_value)
}

pub(crate) fn syntax_error(text: &str, error: &serde_json::Error) -> String {
    if matches!(text, "undefined" | "NaN" | "Infinity" | "[object Object]") {
        return format!("\"{text}\" is not valid JSON");
    }
    let msg = error.to_string();
    if (msg.starts_with("expected value") || msg.starts_with("expected ident"))
        && text.encode_utf16().count() <= 20
        && let Some(ch) = text
            .split('\n')
            .nth(error.line().saturating_sub(1))
            .and_then(|line| line.get(error.column().saturating_sub(1)..)?.chars().next())
    {
        return format!("Unexpected token '{ch}', \"{text}\" is not valid JSON");
    }
    format_syntax_error(text, error)
}

fn custom_agent(identity: &Value) -> String {
    fn escape(s: &str, slash: bool) -> String {
        s.encode_utf16()
            .map(|u| match u {
                33
                | 36
                | 37
                | 38
                | 39
                | 42
                | 43
                | 45
                | 46
                | 48..=57
                | 65..=90
                | 94
                | 95
                | 96
                | 97..=122
                | 124
                | 126 => (u as u8).into(),
                47 if slash => '/',
                35 if !slash => '#',
                _ => '-',
            })
            .collect()
    }
    let mode = &identity["userAgent"];
    if mode == "short" {
        return "pi".into();
    }
    if let Some(custom) = mode["custom"].as_array() {
        return custom
            .iter()
            .filter_map(|pair| {
                let name = escape(pair.get(0)?.as_str()?, true);
                let (prefix, name) = name.split_once('/').unwrap_or(("", name.as_str()));
                let name = if prefix == "api" {
                    name.to_ascii_lowercase()
                } else {
                    name.into()
                };
                let version = escape(s(&pair[1]), false);
                let mut fields = [prefix, &name, &version]
                    .into_iter()
                    .filter(|value| !value.is_empty());
                let mut result = fields.next()?.to_owned();
                for (separator, field) in ["/", "#"].into_iter().zip(fields) {
                    result.push_str(separator);
                    result.push_str(field);
                }
                Some(result)
            })
            .collect::<Vec<_>>()
            .join(" ");
    }
    format!(
        "pi/{}",
        escape(
            identity["version"]
                .as_str()
                .unwrap_or(felan_models::PI_AI_VERSION),
            false
        )
    )
}

fn base_headers(
    url: &Url,
    body: &str,
    options: &BedrockOptions,
    target: &Target,
) -> Result<HeaderMap, Failure> {
    const SDK: &str = "aws-sdk-js/3.1126.0";
    let mut headers = HeaderMap::new();
    let custom = custom_agent(&options.common.identity);
    let sdk = if custom.is_empty() {
        SDK.into()
    } else {
        format!("{SDK} {custom}")
    };
    set(&mut headers, "x-amz-user-agent", &sdk)?;
    let os = match std::env::consts::OS {
        "macos" => "darwin",
        "windows" => "win32",
        other => other,
    };
    let mut features = if target.custom_endpoint {
        "N,E".to_owned()
    } else {
        "E".to_owned()
    };
    if let Authentication::Signed(_, source) = &target.auth {
        features.push(',');
        features.push_str(source);
    }
    let mut user_agent = format!(
        "{SDK} ua/2.1 os/{os} lang/js md/nodejs#22.23.4 api/bedrock-runtime#3.1126.0 m/{features}"
    );
    if let Some(app) = auth::ambient(options, "AWS_SDK_UA_APP_ID") {
        user_agent.push_str(" app/");
        user_agent.push_str(&app.replace(char::is_whitespace, "-"));
    }
    if !custom.is_empty() {
        user_agent.push(' ');
        user_agent.push_str(&custom);
    }
    set(&mut headers, "user-agent", &user_agent)?;
    set(&mut headers, "content-type", "application/json")?;
    set(&mut headers, "content-length", &body.len().to_string())?;
    let host = &url[url::Position::BeforeHost..url::Position::AfterPort];
    set(&mut headers, "host", host)?;
    set(&mut headers, "connection", "keep-alive")?;
    let mut custom_headers = IndexMap::new();
    for (name, value) in &options.common.headers {
        let lower = name.to_ascii_lowercase();
        if matches!(
            lower.as_str(),
            "host" | "authorization" | "content-length" | "transfer-encoding"
        ) || lower.starts_with("x-amz-")
        {
            continue;
        }
        custom_headers.shift_remove(&lower);
        if let Some(value) = value.as_deref() {
            custom_headers.insert(lower, value);
        }
    }
    for (name, value) in custom_headers {
        set_request_header(&mut headers, &name, Some(value))?;
    }
    Ok(headers)
}

fn client(options: &BedrockOptions, target: &Url) -> Result<Client, Failure> {
    if let Some(client) = &options.common.http_client {
        return Ok(client.clone());
    }
    static DIRECT: felan_tls::PerRuntime<Result<Client, String>> = felan_tls::PerRuntime::new();
    let scheme = target.scheme();
    let variable = format!("{scheme}_proxy");
    let proxy = proxy_env(options, &variable).or_else(|| proxy_env(options, "all_proxy"));
    let bypass = proxy_env(options, "no_proxy").is_some_and(|no_proxy| {
        no_proxy
            .split(|c: char| c == ',' || c.is_whitespace())
            .any(|entry| bypass_proxy(entry, target))
    });
    if let Some(mut proxy) = proxy.filter(|_| !bypass) {
        if !proxy.contains("://") {
            proxy = format!("{scheme}://{proxy}");
        }
        let proxy = Url::parse(&proxy).map_err(|_| "Invalid Bedrock proxy URL")?;
        if !matches!(proxy.scheme(), "http" | "https") {
            return Err("Unsupported proxy protocol. SOCKS and PAC proxy URLs are not supported; use an HTTP or HTTPS proxy URL.".into());
        }
        let proxy = reqwest::Proxy::all(proxy).map_err(|_| "Invalid Bedrock proxy URL")?;
        return builder()
            .proxy(proxy)
            .build()
            .map_err(|_| "Unable to create Bedrock proxy client".into());
    }
    DIRECT
        .get_or_init(|| {
            builder()
                .build()
                .map_err(|_| "Unable to create Bedrock HTTP client".into())
        })
        .map_err(Failure::from)
}

fn proxy_env(options: &BedrockOptions, lower: &str) -> Option<String> {
    let upper = lower.to_ascii_uppercase();
    options
        .common
        .env
        .get(lower)
        .filter(|v| !v.is_empty())
        .or_else(|| options.common.env.get(&upper).filter(|v| !v.is_empty()))
        .cloned()
        .or_else(|| auth::ambient(options, lower))
        .or_else(|| auth::ambient(options, &upper))
}

fn bypass_proxy(entry: &str, url: &Url) -> bool {
    let entry = entry.trim();
    if entry == "*" {
        return true;
    }
    let Some(host) = url.host_str() else {
        return false;
    };
    let host = host.trim_matches(['[', ']']);
    let (entry, port) =
        if let Some((addr, port)) = entry.strip_prefix('[').and_then(|v| v.split_once(']')) {
            (
                addr,
                port.strip_prefix(':').and_then(|p| p.parse::<u16>().ok()),
            )
        } else if let Some((addr, p)) = entry.split_once(':').filter(|(_, p)| !p.contains(':'))
            && let Ok(port) = p.parse()
        {
            (addr, Some(port))
        } else {
            (entry, None)
        };
    if port.is_some_and(|p| url.port_or_known_default() != Some(p)) {
        return false;
    }
    let entry = entry.trim_start_matches(['*', '.']).to_ascii_lowercase();
    !entry.is_empty() && (host == entry || host.ends_with(&format!(".{entry}")))
}

pub(crate) fn builder() -> reqwest::ClientBuilder {
    felan_tls::http_client_builder()
        .no_proxy()
        .no_gzip()
        .no_brotli()
        .no_deflate()
        .no_zstd()
        .redirect(reqwest::redirect::Policy::none())
}

fn response_headers(headers: &HeaderMap) -> IndexMap<String, String> {
    let mut result = IndexMap::<String, String>::new();
    for (name, value) in headers {
        let value = String::from_utf8_lossy(value.as_bytes());
        result
            .entry(name.to_string())
            .and_modify(|v| {
                v.push_str(", ");
                v.push_str(&value);
            })
            .or_insert_with(|| value.into_owned());
    }
    result
}

async fn http_error(mut response: Response) -> Failure {
    let status = response.status().as_u16();
    let request_id = request_id(&response);
    let header = response
        .headers()
        .get("x-amzn-errortype")
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned);
    let mut bytes = Vec::new();
    loop {
        match response.chunk().await {
            Ok(Some(chunk)) if bytes.len() + chunk.len() <= 1_048_576 => {
                bytes.extend_from_slice(&chunk)
            }
            Ok(Some(_)) => {
                return Failure {
                    message: "Bedrock error body exceeds 1 MiB".into(),
                    status: Some(status),
                    request_id,
                    .."".into()
                };
            }
            Ok(None) => break,
            Err(_) => {
                return Failure {
                    message: "aborted".into(),
                    status: Some(status),
                    request_id,
                    .."".into()
                };
            }
        }
    }
    let text = String::from_utf8_lossy(&bytes);
    let value = if text.is_empty() {
        Ok(json!({}))
    } else {
        felan_json::parse(&text)
    };
    match value {
        Ok(data) => {
            let code = header
                .as_deref()
                .or_else(|| data["code"].as_str())
                .or_else(|| data["__type"].as_str())
                .unwrap_or("Unknown");
            let code = code
                .split(':')
                .next()
                .unwrap_or(code)
                .rsplit('#')
                .next()
                .unwrap_or(code)
                .to_owned();
            let message = data["message"]
                .as_str()
                .or_else(|| data["Message"].as_str())
                .unwrap_or("UnknownError");
            Failure {
                message: message.into(),
                status: Some(status),
                code: Some(code),
                request_id,
                service: true,
            }
        }
        Err(error) => Failure {
            message: format!(
                "{}\n  Deserialization error: to see the raw response, inspect the hidden field {{error}}.$response on this object.",
                syntax_error(&text, &error)
            ),
            status: Some(status),
            request_id,
            .."".into()
        },
    }
}

fn retry_hint(headers: &HeaderMap, now: time::OffsetDateTime) -> f64 {
    let millis = |text: &reqwest::header::HeaderValue| text.to_str().ok()?.parse::<f64>().ok();
    if let Some(delay) = headers.get("x-amz-retry-after").and_then(millis) {
        return delay;
    }
    let Some(retry) = headers.get("retry-after") else {
        return 0.;
    };
    if let Some(seconds) = millis(retry) {
        return seconds * 1000.;
    }
    retry
        .to_str()
        .ok()
        .and_then(|date| {
            time::OffsetDateTime::parse(date, &time::format_description::well_known::Rfc2822).ok()
        })
        .map_or(0., |date| (date - now).as_seconds_f64() * 1000.)
}

fn throttle(error: &Failure) -> bool {
    error.status == Some(429)
        || error.code.as_deref().is_some_and(|code| {
            matches!(
                code,
                "ThrottlingException"
                    | "Throttling"
                    | "TooManyRequestsException"
                    | "RequestLimitExceeded"
                    | "SlowDown"
                    | "BandwidthLimitExceeded"
                    | "LimitExceededException"
                    | "RequestThrottledException"
                    | "ProvisionedThroughputExceededException"
            )
        })
}

async fn wait(
    options: &BedrockOptions,
    attempt: u32,
    throttled: bool,
    hint: f64,
) -> Result<(), Failure> {
    let base = if throttled { 500. } else { 100. };
    let jitter =
        (rand::random::<f64>() * base * f64::from(1_u32 << attempt.saturating_sub(1).min(16)))
            .min(20_000.);
    let delay = jitter.max(hint.min(jitter + 5000.));
    tokio::select! {
        biased;
        _ = options.common.signal.cancelled() => Err("Request aborted: This operation was aborted (20)".into()),
        _ = tokio::time::sleep(Duration::from_secs_f64(delay / 1000.)) => Ok(()),
    }
}

pub(crate) async fn send(
    adapter: &Bedrock,
    model: &Model,
    options: &BedrockOptions,
    target: &Target,
    id: &str,
    body: String,
) -> Result<Response, Failure> {
    let signal = &options.common.signal;
    if signal.is_cancelled() {
        return Err("Request aborted: This operation was aborted (20)".into());
    }
    let url = target.url(id);
    let client = client(options, &url)?;
    let mut headers = base_headers(&url, &body, options, target)?;
    set(
        &mut headers,
        "amz-sdk-invocation-id",
        &(adapter.invocation)(),
    )?;
    let request_url = url.clone();
    #[cfg(test)]
    let request_url = {
        let mut request_url = request_url;
        if let Some(port) = adapter.route_port {
            request_url
                .set_scheme("http")
                .map_err(|_| "Invalid loopback replay scheme")?;
            request_url
                .set_host(Some("127.0.0.1"))
                .map_err(|_| "Invalid loopback replay host")?;
            request_url
                .set_port(Some(port))
                .map_err(|_| "Invalid loopback replay port")?;
        }
        request_url
    };
    let request = client
        .post(request_url)
        .body(body)
        .build()
        .map_err(|_| "Invalid Bedrock request")?;
    let body = request
        .body()
        .and_then(reqwest::Body::as_bytes)
        .and_then(|b| std::str::from_utf8(b).ok())
        .ok_or("Invalid Bedrock request body")?;
    let mut credits: u32 = 500;
    for attempt in 1..=target.attempts {
        let mut current = headers.clone();
        set(
            &mut current,
            "amz-sdk-request",
            &format!("attempt={attempt}; max={}", target.attempts),
        )?;
        auth::sign(target, (adapter.clock)(), &url, &mut current, body)?;
        let mut next = request
            .try_clone()
            .ok_or("Bedrock request body cannot be replayed")?;
        *next.headers_mut() = current;
        let response = tokio::select! {
            biased;
            _ = signal.cancelled() => return Err("Request aborted: This operation was aborted (20)".into()),
            result = client.execute(next) => result,
        };
        let response = match response {
            Ok(response) => response,
            Err(error) => {
                let cost = if error.is_timeout() { 10 } else { 5 };
                if attempt < target.attempts
                    && credits >= cost
                    && (error.is_timeout() || error.is_connect() || error.is_request())
                {
                    credits -= cost;
                    wait(options, attempt, false, 0.).await?;
                    continue;
                }
                return Err(if error.is_timeout() {
                    "Bedrock request timed out"
                } else {
                    "Bedrock connection failed"
                }
                .into());
            }
        };
        let status = response.status().as_u16();
        let id = request_id(&response);
        let hint = retry_hint(response.headers(), (adapter.clock)());
        if let Some(hook) = &options.common.on_response {
            hook(status, response_headers(response.headers()), model.clone())
                .await
                .map_err(|message| Failure {
                    message,
                    request_id: id,
                    .."".into()
                })?;
        }
        if status == 200 {
            return Ok(response);
        }
        let error = tokio::select! {
            biased;
            _ = signal.cancelled() => return Err("Request aborted: This operation was aborted (20)".into()),
            error = http_error(response) => error,
        };
        let throttled = throttle(&error);
        let retry = throttled
            || matches!(status, 500 | 502 | 503 | 504)
            || error.code.as_deref().is_some_and(|code| {
                matches!(
                    code,
                    "TimeoutError" | "RequestTimeout" | "RequestTimeoutException"
                )
            });
        if !retry || attempt == target.attempts || credits < 5 {
            return Err(error);
        }
        credits -= 5;
        wait(options, attempt, throttled, hint).await?;
    }
    Err("Invalid AWS retry configuration".into())
}
