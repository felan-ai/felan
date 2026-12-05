use crate::{ModelsClient, ProviderModel, RequestOptions, js_trim, js_truthy};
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
    Classifier(&'static str),
    Images,
    Llama { observe: bool },
}

impl Transport {
    fn error(self, status: u16, text: &str, headers: HeaderMap) -> Failed {
        let (message, body) = match self {
            Self::Classifier(label) => (format!("{label} returned {status}"), error_body(text)),
            Self::Llama { .. } => (format!("llama.cpp returned {status}"), error_body(text)),
            Self::Images => {
                let object = felan_json::parse(text).ok().filter(js_truthy);
                let error = object.as_ref().and_then(|body| body.get("error"));
                let message = error
                    .filter(|v| js_truthy(&v["message"]))
                    .map(|v| {
                        let v = &v["message"];
                        v.as_str()
                            .map(str::to_owned)
                            .unwrap_or_else(|| felan_json::to_string(v))
                    })
                    .or_else(|| error.filter(|v| js_truthy(v)).map(felan_json::to_string))
                    .or_else(|| object.is_none().then(|| text.to_owned()))
                    .filter(|s| !s.is_empty());
                let message = match message {
                    Some(message) => format!("{status} {message}"),
                    None => format!("{status} status code (no body)"),
                };
                let body = error
                    .and_then(Value::as_object)
                    .filter(|m| !m.is_empty())
                    .and_then(|_| error.and_then(|v| error_body(&felan_json::to_string(v))));
                (message, body)
            }
        };
        Failed {
            message,
            body,
            status: Some(status),
            headers,
            may_retry: true,
        }
    }

    fn display(self, err: Failed) -> String {
        let Some(status) = err.status else {
            return err.message;
        };
        if matches!(self, Self::Classifier("OpenAI Decisions")) && status == 504 {
            return "OpenAI Decisions error (504): the request timed out at the gateway. Very large inputs (above roughly 600K tokens) currently exceed its time limit.".into();
        }
        let unprinted = err.body.filter(|body| !err.message.contains(body));
        match self {
            Self::Classifier(label) => format!(
                "{label} error ({status}): {}",
                unprinted.unwrap_or(err.message)
            ),
            Self::Llama { .. } => format!(
                "llama.cpp error ({status}): {}",
                unprinted.unwrap_or(err.message)
            ),
            Self::Images => unprinted.map_or(err.message, |body| format!("{status}: {body}")),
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
    Client::builder()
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
        let sdk = matches!(self.transport, Transport::Images);
        if sdk && payload.is_null() {
            return Err("Cannot read properties of null (reading 'stream')".into());
        }
        felan_json::order_keys(&mut payload);
        let mut request = client.0.post(url).headers(self.headers(key)?);
        if !sdk || js_truthy(&payload) {
            request = request.body(felan_json::to_string(&payload));
        }
        let request = request.build().map_err(|_| "Invalid request")?;
        let maximum = self.options.max_retries.unwrap_or(if sdk { 0 } else { 2 });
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
        let sdk = matches!(self.transport, Transport::Images);
        let mut headers = HeaderMap::new();
        let identity = &self.options.identity;
        let default_agent = || {
            format!(
                "pi/{} ({}; rust; {})",
                identity["version"].as_str().unwrap_or("1.7.0"),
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
        set_request_header(
            &mut headers,
            "accept",
            Some(if sdk { "application/json" } else { "*/*" }),
        )?;
        let timeout_header = self.options.timeout_ms.map(|ms| (ms / 1000).to_string());
        if sdk {
            set_request_header(&mut headers, "x-stainless-retry-count", Some("0"))?;
            set_request_header(
                &mut headers,
                "x-stainless-timeout",
                timeout_header.as_deref(),
            )?;
        }
        for (name, value) in &self.model.headers {
            set_request_header(&mut headers, name, Some(value))?;
        }
        if self.image_opt_in {
            set_request_header(&mut headers, "typesafe-danger-zone-images", Some("true"))?;
        }
        for (name, value) in &self.options.headers {
            if sdk && value.is_none() {
                match name.to_ascii_lowercase().as_str() {
                    "authorization" => set_request_header(&mut headers, name, bearer.as_deref())?,
                    "content-type" | "accept" => {
                        set_request_header(&mut headers, name, Some("application/json"))?
                    }
                    "x-stainless-retry-count" => set_request_header(&mut headers, name, Some("0"))?,
                    "x-stainless-timeout" => {
                        set_request_header(&mut headers, name, timeout_header.as_deref())?
                    }
                    "user-agent" => {
                        set_request_header(&mut headers, name, Some("OpenAI/JS 7.59.0"))?
                    }
                    _ => set_request_header(&mut headers, name, None)?,
                }
            } else {
                set_request_header(&mut headers, name, value.as_deref())?;
            }
        }
        if sdk {
            set_request_header(&mut headers, "content-type", Some("application/json"))?;
        } else {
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
        }
        Ok(headers)
    }

    async fn attempt(
        &self,
        client: &ModelsClient,
        mut request: reqwest::Request,
    ) -> Result<Value, Failed> {
        let sdk = matches!(self.transport, Transport::Images);
        let timeout = self.options.timeout_ms.or(sdk.then_some(600_000));
        // The SDK clears its timeout when fetch returns headers. The classifier timeout also covers the body.
        if !sdk {
            *request.timeout_mut() = timeout.map(Duration::from_millis);
        }
        let send = client.0.execute(request);
        let response = match timeout.filter(|_| sdk) {
            Some(ms) => tokio::time::timeout(Duration::from_millis(ms), send)
                .await
                .map_err(|_| self.timeout(ms))?,
            None => send.await,
        }
        .map_err(|e| self.network(&e))?;
        let status = response.status();
        let headers = response.headers().clone();
        if !sdk && !matches!(self.transport, Transport::Llama { observe: false }) {
            self.notify(status.as_u16(), &headers).await?;
        }
        let bytes = response.bytes().await.map_err(|e| self.network(&e))?;
        let text = String::from_utf8_lossy(&bytes);
        let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
        if !status.is_success() {
            if sdk {
                self.notify(status.as_u16(), &headers).await?;
            }
            return Err(self.transport.error(status.as_u16(), text, headers));
        }
        let json_content = header(&headers, "content-type").is_some_and(|mime| {
            let mime = mime
                .split(';')
                .next()
                .unwrap_or("")
                .trim()
                .to_ascii_lowercase();
            mime.contains("application/json") || mime.ends_with("+json")
        });
        let result = if sdk && status.as_u16() == 204 {
            Value::Null
        } else if sdk && !json_content {
            Value::String(text.to_owned())
        } else if sdk && text.is_empty() {
            self.notify(status.as_u16(), &headers).await?;
            return Err(Failed::new(
                "Cannot read properties of undefined (reading 'id')",
            ));
        } else {
            felan_json::parse(text).map_err(|error| Failed::new(json_error(text, &error)))?
        };
        if sdk {
            self.notify(status.as_u16(), &headers).await?;
        }
        Ok(result)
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
        let mut error = Failed::new(match self.transport {
            Transport::Classifier(_) | Transport::Llama { .. } => {
                format!("Request timed out after {ms}ms")
            }
            Transport::Images => "Request timed out.: This operation was aborted (20)".into(),
        });
        error.may_retry = true;
        error
    }

    fn network(&self, error: &reqwest::Error) -> Failed {
        if error.is_timeout() {
            return self.timeout(self.options.timeout_ms.unwrap_or(600_000));
        }
        let mut error = Failed::new(match self.transport {
            Transport::Classifier(_) | Transport::Llama { .. } => "fetch failed",
            Transport::Images => "Connection error.",
        });
        error.may_retry = matches!(self.transport, Transport::Images);
        error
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
