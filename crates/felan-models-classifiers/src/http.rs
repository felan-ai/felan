use crate::{ModelsClient, ProviderModel, RequestOptions, js_trim};
use felan_models::CancellationToken;
use reqwest::{
    Client, Url,
    header::{HeaderMap, HeaderName, HeaderValue},
    redirect::Policy,
};
use serde_json::Value;
use std::{
    borrow::Cow,
    time::{Duration, SystemTime},
};

#[derive(Clone, Copy)]
pub(crate) enum Transport {
    Json(&'static str),
    OpenRouterImages,
    Llama { observe: bool },
}

impl Transport {
    fn error(self, status: u16, text: &str, headers: HeaderMap) -> Failed {
        let label = match self {
            Self::Json(label) => label,
            Self::Llama { .. } => "llama.cpp",
            Self::OpenRouterImages => "OpenRouter Images",
        };
        Failed {
            message: format!("{label} returned {status}"),
            body: error_body(text),
            status: Some(status),
            headers,
            may_retry: true,
        }
    }

    fn display(self, err: Failed) -> String {
        let Some(status) = err.status else {
            return err.message;
        };
        if matches!(self, Self::Json("OpenAI Decisions")) && status == 504 {
            return "OpenAI Decisions error (504): the request timed out at the gateway. Very large inputs (above roughly 600K tokens) currently exceed its time limit.".into();
        }
        let unprinted = err.body.filter(|body| !err.message.contains(body));
        match self {
            Self::Json(label) => format!(
                "{label} error ({status}): {}",
                unprinted.unwrap_or(err.message)
            ),
            Self::Llama { .. } => format!(
                "llama.cpp error ({status}): {}",
                unprinted.unwrap_or(err.message)
            ),
            Self::OpenRouterImages => {
                unprinted.map_or(err.message, |body| format!("{status}: {body}"))
            }
        }
    }
}

struct Failed {
    message: String,
    body: Option<String>,
    status: Option<u16>,
    headers: HeaderMap,
    may_retry: bool,
}

impl Failed {
    fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            body: None,
            status: None,
            headers: HeaderMap::new(),
            may_retry: false,
        }
    }

    fn can_retry(&self) -> bool {
        self.may_retry
            && match header(&self.headers, "x-should-retry") {
                Some("true") => true,
                Some("false") => false,
                _ => self
                    .status
                    .is_none_or(|n| matches!(n, 408 | 409 | 429 | 500..)),
            }
    }
}

pub(crate) fn client() -> Result<Client, reqwest::Error> {
    felan_tls::http_client_builder()
        .referer(false)
        .redirect(Policy::custom(|attempt| match attempt.previous().first() {
            Some(origin)
                if origin.origin() == attempt.url().origin() && attempt.previous().len() < 20 =>
            {
                attempt.follow()
            }
            _ => attempt.stop(),
        }))
        .build()
}

pub(crate) fn endpoint(base: &str, route: &str) -> Result<Url, String> {
    let base = format!("{}/", base.trim_end_matches('/'));
    Url::parse(&base)
        .and_then(|u| u.join(route))
        .map_err(|_| "Invalid URL".into())
}

pub(crate) struct Post<'a> {
    pub model: &'a ProviderModel,
    pub options: &'a RequestOptions,
    pub signal: Option<&'a CancellationToken>,
    pub transport: Transport,
    pub image_opt_in: bool,
    pub no_retry: &'a [u16],
}

impl Post<'_> {
    pub async fn send(
        &self,
        client: &ModelsClient,
        url: Url,
        mut payload: Value,
    ) -> Result<Value, String> {
        let key = self.options.api_key.as_deref().filter(|s| !s.is_empty());
        if key.is_none() && !matches!(self.transport, Transport::Llama { .. }) {
            return Err(format!("No API key for provider: {}", self.model.provider));
        }
        if !matches!(self.transport, Transport::Llama { observe: false })
            && let Some(hook) = &self.options.on_payload
            && let Some(next) = hook(payload.clone(), self.model.clone()).await?
        {
            payload = next;
        }
        felan_json::order_keys(&mut payload);
        let request = client
            .0
            .post(url)
            .headers(self.headers(key)?)
            .body(felan_json::to_string(&payload))
            .build()
            .map_err(|_| "Invalid request")?;
        let maximum = self.options.max_retries.unwrap_or(match self.transport {
            Transport::OpenRouterImages => 0,
            _ => 2,
        });
        for attempt in 0..=maximum {
            let request = request
                .try_clone()
                .ok_or("Request body cannot be replayed")?;
            let outcome = tokio::select! {
                biased;
                _ = cancelled(self.signal) => return Err("Request aborted".into()),
                result = self.attempt(client, request) => result,
            };
            let err = match outcome {
                Ok(result) => return Ok(result),
                Err(err) => err,
            };
            if is_cancelled(self.signal) {
                return Err("Request aborted".into());
            }
            if attempt == maximum
                || !err.can_retry()
                || err
                    .status
                    .is_some_and(|status| self.no_retry.contains(&status))
            {
                return Err(self.transport.display(err));
            }
            let delay = retry_delay(
                &err,
                attempt,
                self.options.max_retry_delay_ms.unwrap_or(60_000),
            )?;
            if !delay.is_zero() {
                tokio::select! {
                    biased;
                    _ = cancelled(self.signal) => return Err("Request aborted".into()),
                    _ = tokio::time::sleep(delay) => {},
                }
            }
        }
        Err("Request failed".into())
    }

    fn headers(&self, key: Option<&str>) -> Result<HeaderMap, String> {
        let mut headers = HeaderMap::new();
        let identity = &self.options.identity;
        let default_agent = || {
            format!(
                "pi/{} ({}; rust; {})",
                identity["version"]
                    .as_str()
                    .unwrap_or(felan_models::PI_AI_VERSION),
                std::env::consts::OS,
                std::env::consts::ARCH
            )
        };
        let agent = match identity["userAgent"].as_str() {
            Some("short") => "pi".into(),
            _ => identity["userAgent"]["custom"]
                .as_str()
                .map_or_else(default_agent, str::to_owned),
        };
        set_request_header(&mut headers, "user-agent", Some(&agent))?;
        let attr = &identity["attribution"];
        if self.model.is_openrouter() {
            for (name, value) in [
                ("http-referer", attr["url"].as_str()),
                ("x-openrouter-title", attr["name"].as_str()),
            ] {
                set_request_header(&mut headers, name, value)?;
            }
            if let Some(categories) = attr["categories"].as_array().filter(|a| !a.is_empty()) {
                let categories = categories
                    .iter()
                    .filter_map(Value::as_str)
                    .collect::<Vec<_>>()
                    .join(",");
                set_request_header(&mut headers, "x-openrouter-categories", Some(&categories))?;
            }
        } else if let Some(name) = attr["name"].as_str() {
            let target = Url::parse(&self.model.base_url).ok();
            let host = target.as_ref().and_then(Url::host_str);
            if self.model.provider == "nvidia" || host == Some("integrate.api.nvidia.com") {
                let mut chars = name.chars();
                let capitalized: String = chars
                    .next()
                    .into_iter()
                    .flat_map(char::to_uppercase)
                    .chain(chars)
                    .collect();
                set_request_header(&mut headers, "x-billing-invoke-origin", Some(&capitalized))?;
            } else if matches!(self.model.provider.as_str(), "opencode" | "opencode-go")
                || host == Some("opencode.ai")
            {
                set_request_header(&mut headers, "x-opencode-client", Some(name))?;
            }
        }
        let bearer = key.map(|key| format!("Bearer {key}"));
        set_request_header(&mut headers, "authorization", bearer.as_deref())?;
        set_request_header(&mut headers, "content-type", Some("application/json"))?;
        for (name, value) in &self.model.headers {
            set_request_header(&mut headers, name, Some(value))?;
        }
        if self.image_opt_in {
            set_request_header(&mut headers, "typesafe-danger-zone-images", Some("true"))?;
        }
        for (name, value) in &self.options.headers {
            set_request_header(&mut headers, name, value.as_deref())?;
        }
        if !headers.contains_key("content-type") {
            set_request_header(
                &mut headers,
                "content-type",
                Some("text/plain;charset=UTF-8"),
            )?;
        }
        if !headers.contains_key("accept") {
            set_request_header(&mut headers, "accept", Some("*/*"))?;
        }
        if !headers.contains_key("user-agent") {
            // Removing Pi's identity leaves the original fetch implementation's own user agent.
            set_request_header(&mut headers, "user-agent", Some("node"))?;
        }
        Ok(headers)
    }

    async fn attempt(
        &self,
        client: &ModelsClient,
        mut request: reqwest::Request,
    ) -> Result<Value, Failed> {
        *request.timeout_mut() = self.options.timeout_ms.map(Duration::from_millis);
        let response = client
            .0
            .execute(request)
            .await
            .map_err(|e| self.network(&e))?;
        let status = response.status();
        if !matches!(self.transport, Transport::Llama { observe: false }) {
            self.notify(status.as_u16(), response.headers()).await?;
        }
        let headers = (!status.is_success()).then(|| response.headers().clone());
        let bytes = response.bytes().await.map_err(|e| self.network(&e))?;
        let text = String::from_utf8_lossy(&bytes);
        let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
        if let Some(headers) = headers {
            return Err(self.transport.error(status.as_u16(), text, headers));
        }
        felan_json::parse(text)
            .or_else(|err| match self.transport {
                Transport::OpenRouterImages
                    if err.to_string().starts_with("number out of range") =>
                {
                    felan_json::parse(&replace_infinite_numbers(text))
                }
                _ => Err(err),
            })
            .map_err(|error| Failed::new(json_error(text, &error)))
    }

    async fn notify(&self, status: u16, headers: &HeaderMap) -> Result<(), Failed> {
        if let Some(hook) = &self.options.on_response {
            let mut keys: Vec<_> = headers.keys().collect();
            keys.sort_unstable_by_key(|name| name.as_str());
            let headers = keys
                .into_iter()
                .map(|name| {
                    let values = headers
                        .get_all(name)
                        .iter()
                        .map(|v| {
                            v.as_bytes()
                                .iter()
                                .map(|b| char::from(*b))
                                .collect::<String>()
                        })
                        .collect::<Vec<_>>()
                        .join(", ");
                    (name.to_string(), values)
                })
                .collect();
            hook(status, headers, self.model.clone())
                .await
                .map_err(Failed::new)?;
        }
        Ok(())
    }

    fn timeout(&self, ms: u64) -> Failed {
        let mut error = Failed::new(format!("Request timed out after {ms}ms"));
        error.may_retry = true;
        error
    }

    fn network(&self, error: &reqwest::Error) -> Failed {
        if error.is_timeout() {
            return self.timeout(self.options.timeout_ms.unwrap_or(600_000));
        }
        Failed::new("fetch failed")
    }
}

pub(crate) async fn cancelled(signal: Option<&CancellationToken>) {
    match signal {
        Some(signal) => signal.cancelled().await,
        None => std::future::pending().await,
    }
}

pub(crate) fn is_cancelled(signal: Option<&CancellationToken>) -> bool {
    signal.is_some_and(CancellationToken::is_cancelled)
}

fn header<'a>(headers: &'a HeaderMap, key: &str) -> Option<&'a str> {
    headers.get(key)?.to_str().ok()
}

fn set_request_header(
    headers: &mut HeaderMap,
    name: &str,
    value: Option<&str>,
) -> Result<(), String> {
    let name =
        HeaderName::from_bytes(name.as_bytes()).map_err(|_| "Invalid request header name")?;
    let Some(value) = value else {
        headers.remove(name);
        return Ok(());
    };
    let text = value.trim_matches([' ', '\t', '\r', '\n']);
    let bytes = if text.is_ascii() {
        Cow::Borrowed(text.as_bytes())
    } else {
        let bytes = text
            .chars()
            .map(|c| u8::try_from(u32::from(c)))
            .collect::<Result<Vec<_>, _>>()
            .map_err(|_| format!("Invalid value for header {name}"))?;
        Cow::Owned(bytes)
    };
    let mut value =
        HeaderValue::from_bytes(&bytes).map_err(|_| format!("Invalid value for header {name}"))?;
    value.set_sensitive(matches!(
        name.as_str(),
        "authorization" | "api-key" | "x-api-key" | "cf-aig-authorization"
    ));
    headers.insert(name, value);
    Ok(())
}

fn retry_delay(err: &Failed, attempt: u32, maximum: u64) -> Result<Duration, String> {
    let now = SystemTime::now();
    let after = header(&err.headers, "retry-after-ms")
        .and_then(float_prefix)
        .or_else(|| {
            let value = header(&err.headers, "retry-after")?;
            float_prefix(value)
                .map(|seconds| seconds * 1000.)
                .or_else(|| {
                    let date = httpdate::parse_http_date(value).ok()?;
                    Some(date.duration_since(now).unwrap_or_default().as_secs_f64() * 1000.)
                })
        })
        .filter(|ms| ms.is_finite());
    if let Some(delay) = after
        && maximum > 0
        && delay > maximum as f64
    {
        return Err(format!(
            "Server requested {}s retry delay (max: {}s). {}",
            (delay / 1000.).ceil(),
            maximum.div_ceil(1000),
            err.message
        ));
    }
    let delay = after.unwrap_or_else(|| {
        (500_u64 << attempt.min(4)) as f64 * (1. - rand::random::<f64>() * 0.25)
    });
    let ms = if delay > f64::from(i32::MAX) {
        1
    } else {
        delay.max(0.) as u64
    };
    Ok(Duration::from_millis(ms))
}

fn float_prefix(text: &str) -> Option<f64> {
    fn sign(text: &str) -> &str {
        text.strip_prefix(['+', '-']).unwrap_or(text)
    }
    fn digits(text: &str) -> &str {
        text.trim_start_matches(|c: char| c.is_ascii_digit())
    }
    let text = js_trim(text);
    let whole = digits(sign(text));
    let decimal = whole.strip_prefix('.').map_or(whole, digits);
    let suffix = decimal.strip_prefix(['e', 'E']).map_or(decimal, |exp| {
        let exponent = sign(exp);
        let rest = digits(exponent);
        if rest.len() == exponent.len() {
            decimal
        } else {
            rest
        }
    });
    text[..text.len() - suffix.len()].parse().ok()
}

fn error_body(text: &str) -> Option<String> {
    let text = js_trim(text);
    let len = text.encode_utf16().count();
    match len {
        0 => None,
        1..=4000 => Some(text.into()),
        _ => {
            let units: Vec<_> = text.encode_utf16().take(4000).collect();
            Some(format!(
                "{}... [truncated {} chars]",
                String::from_utf16_lossy(&units),
                len - 4000
            ))
        }
    }
}

// Node parses overflowing numbers as infinity. OpenRouter's usage parser treats them like null.
fn replace_infinite_numbers(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut output = String::with_capacity(text.len());
    let (mut start, mut index) = (0, 0);
    while index < bytes.len() {
        match bytes[index] {
            b'"' => {
                index += 1;
                while let Some(&next) = bytes.get(index) {
                    index += 1;
                    if next == b'"' {
                        break;
                    }
                    if next == b'\\' {
                        index += 1;
                    }
                }
            }
            b'-' | b'0'..=b'9' => {
                let first = index;
                index += 1;
                while bytes.get(index).is_some_and(|next| {
                    matches!(next, b'.' | b'-' | b'+' | b'e' | b'E' | b'0'..=b'9')
                }) {
                    index += 1;
                }
                let number = &text[first..index];
                let unsigned = number.trim_start_matches('-');
                let significand = unsigned.split(['e', 'E']).next().unwrap_or_default();
                let integer = significand.split('.').next().unwrap_or_default();
                if !integer.is_empty()
                    && (integer.len() == 1 || !integer.starts_with('0'))
                    && !significand.ends_with('.')
                    && number.parse::<f64>().is_ok_and(f64::is_infinite)
                {
                    output.push_str(&text[start..first]);
                    output.push_str("null");
                    start = index;
                }
            }
            _ => index += 1,
        }
    }
    output.push_str(&text[start..]);
    output
}

fn json_error(text: &str, error: &serde_json::Error) -> String {
    let description = error.to_string();
    if error.is_eof() {
        if description.starts_with("EOF while parsing an object") && text.trim_end().ends_with('{')
        {
            let pos = text.encode_utf16().count();
            let (line, column) = text.split('\n').fold((0, 0), |(line, _), segment| {
                (line + 1, segment.encode_utf16().count() + 1)
            });
            return format!(
                "Expected property name or '}}' in JSON at position {pos} (line {line} column {column})"
            );
        }
        return "Unexpected end of JSON input".into();
    }
    let line = error.line();
    if description.starts_with("expected value")
        && line == 1
        && text.encode_utf16().count() <= 20
        && let Some(ch) = text
            .get(error.column().saturating_sub(1)..)
            .and_then(|tail| tail.chars().next())
    {
        return format!("Unexpected token '{ch}', \"{text}\" is not valid JSON");
    }
    if description.starts_with("key must be a string") {
        let prior: usize = text
            .split_inclusive('\n')
            .take(line.saturating_sub(1))
            .map(|l| l.len())
            .sum();
        let byte = prior + error.column().saturating_sub(1);
        if let (Some(prefix), Some(current)) = (text.get(..byte), text.get(prior..byte)) {
            let pos = prefix.encode_utf16().count();
            let column = current.encode_utf16().count() + 1;
            let what = if prefix.trim_end().ends_with(',') {
                "double-quoted property name"
            } else {
                "property name or '}'"
            };
            return format!(
                "Expected {what} in JSON at position {pos} (line {line} column {column})"
            );
        }
    }
    description
}
