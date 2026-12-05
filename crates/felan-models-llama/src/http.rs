use async_trait::async_trait;
use felan_models::CancellationToken;
use futures::{StreamExt, stream::BoxStream};
use hyper::body::Bytes;
use serde::Serialize;
use serde_json::Value;
use std::{collections::BTreeMap, error, fmt, future::Future, io, time::Duration};
use tokio::time::Instant;
use url::Url;

pub(crate) const TIMEOUT: Duration = Duration::from_secs(15);

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct Error {
    pub name: &'static str,
    pub message: String,
}

impl Error {
    pub fn new(name: &'static str, message: impl Into<String>) -> Self {
        Self {
            name,
            message: message.into(),
        }
    }

    pub(crate) fn message(message: impl Into<String>) -> Self {
        Self::new("Error", message)
    }
}

impl fmt::Display for Error {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.write_str(&self.message)
    }
}

impl error::Error for Error {}

pub type Result<T> = std::result::Result<T, Error>;
pub type Body = BoxStream<'static, Result<Bytes>>;

pub struct Request {
    pub method: &'static str,
    pub url: String,
    pub headers: BTreeMap<String, String>,
    pub body: Option<String>,
}

pub struct Response {
    pub status: u16,
    pub headers: BTreeMap<String, String>,
    pub body: Option<Body>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct FetchError {
    pub error: Error,
    pub cause: Option<String>,
}

#[async_trait]
pub trait Transport: Send + Sync {
    async fn fetch(&self, request: Request) -> std::result::Result<Response, FetchError>;
}

#[async_trait]
impl Transport for reqwest::Client {
    async fn fetch(&self, request: Request) -> std::result::Result<Response, FetchError> {
        let fetch_error = |err: reqwest::Error| FetchError {
            cause: connection_cause(&err),
            error: Error::new("TypeError", "fetch failed"),
        };
        let method =
            reqwest::Method::from_bytes(request.method.as_bytes()).map_err(|_| FetchError {
                cause: None,
                error: Error::new("TypeError", "Invalid HTTP method"),
            })?;
        let mut builder = self.request(method, &request.url);
        let mut headers = reqwest::header::HeaderMap::new();
        for (name, value) in request.headers {
            felan_models::http::set_request_header(&mut headers, &name, Some(&value)).map_err(
                |message| FetchError {
                    error: Error::new("TypeError", message),
                    cause: None,
                },
            )?;
        }
        builder = builder.headers(headers);
        if let Some(body) = request.body {
            builder = builder.body(body);
        }
        let response = builder.send().await.map_err(fetch_error)?;
        let status = response.status().as_u16();
        let mut headers = BTreeMap::<String, String>::new();
        for (key, val) in response.headers() {
            let Ok(val) = val.to_str() else { continue };
            headers
                .entry(key.to_string())
                .and_modify(|entry| {
                    entry.push_str(", ");
                    entry.push_str(val);
                })
                .or_insert_with(|| val.into());
        }
        let body = (!matches!(status, 204 | 205 | 304)).then(|| {
            response
                .bytes_stream()
                .map(|chunk| chunk.map_err(|_| Error::new("TypeError", "terminated")))
                .boxed()
        });
        Ok(Response {
            status,
            headers,
            body,
        })
    }
}

fn connection_cause(error: &reqwest::Error) -> Option<String> {
    let mut cause = error::Error::source(error);
    while let Some(inner) = cause {
        if let Some(io) = inner.downcast_ref::<io::Error>() {
            if io.kind() == io::ErrorKind::ConnectionRefused
                && let Some(url) = error.url()
                && let (Some(host), Some(port)) = (url.host_str(), url.port_or_known_default())
                && let Ok(ip) = host.trim_matches(['[', ']']).parse::<std::net::IpAddr>()
            {
                return Some(format!("connect ECONNREFUSED {ip}:{port}"));
            }
            return Some(io.to_string());
        }
        cause = inner.source();
    }
    error::Error::source(error).map(ToString::to_string)
}

pub(crate) fn wire_request(
    base_url: &str,
    path: &str,
    key: Option<&str>,
    body: Option<String>,
) -> Result<Request> {
    let url = format!("{base_url}{path}");
    if Url::parse(&url).is_ok_and(|url| !url.username().is_empty() || url.password().is_some()) {
        return Err(Error::new(
            "TypeError",
            "Request cannot be constructed from a URL that includes credentials",
        ));
    }
    let mut headers = BTreeMap::new();
    if body.is_some() {
        headers.insert("content-type".into(), "application/json".into());
    }
    if let Some(key) = key.filter(|key| !key.is_empty()) {
        headers.insert(
            "authorization".into(),
            format!("Bearer {key}")
                .trim_end_matches([' ', '\t', '\r', '\n'])
                .into(),
        );
    }
    Ok(Request {
        method: if body.is_some() { "POST" } else { "GET" },
        url,
        headers,
        body,
    })
}

pub(crate) fn normalize_url(value: &str) -> Result<String> {
    let mut url = Url::parse(js_trim(value)).map_err(|_| Error::new("TypeError", "Invalid URL"))?;
    if !matches!(url.scheme(), "http" | "https") {
        return Err(Error::message("Server URL must use http or https"));
    }
    url.set_fragment(None);
    url.set_query(None);
    let path = url.path().trim_end_matches('/');
    let path = path.strip_suffix("/v1").unwrap_or(path).to_owned();
    url.set_path(&path);
    let url = url.as_str();
    Ok(url.strip_suffix('/').unwrap_or(url).into())
}

pub(crate) fn js_trim(value: &str) -> &str {
    value.trim_matches(|c: char| (c.is_whitespace() && c != '\u{0085}') || c == '\u{feff}')
}

pub(crate) async fn within<T>(
    signal: &CancellationToken,
    deadline: Option<Instant>,
    future: impl Future<Output = T>,
) -> Result<T> {
    tokio::select! {
        biased;
        _ = signal.cancelled() => Err(Error::new("AbortError", "This operation was aborted")),
        _ = async { if let Some(end) = deadline { tokio::time::sleep_until(end).await } else { std::future::pending().await } } => {
            Err(Error::new("TimeoutError", "The operation was aborted due to timeout"))
        }
        value = future => Ok(value),
    }
}

pub(crate) fn ok(status: u16) -> bool {
    (200..300).contains(&status)
}

pub(crate) async fn json_body(
    body: Option<Body>,
    signal: &CancellationToken,
    deadline: Instant,
) -> Option<Value> {
    let mut stream = body?;
    let mut bytes = Vec::new();
    within(signal, Some(deadline), async {
        while let Some(chunk) = stream.next().await {
            bytes.extend_from_slice(&chunk.ok()?);
        }
        let text = String::from_utf8_lossy(&bytes);
        felan_json::parse(text.strip_prefix('\u{feff}').unwrap_or(&text)).ok()
    })
    .await
    .ok()
    .flatten()
}

pub(crate) fn js_number(value: &str) -> Option<f64> {
    let value = js_trim(value);
    if value.is_empty() {
        return Some(0.0);
    }
    let radix = match value.get(..2) {
        Some("0x" | "0X") => 16,
        Some("0o" | "0O") => 8,
        Some("0b" | "0B") => 2,
        _ => 0,
    };
    if radix != 0 {
        let digits = value.get(2..).filter(|s| !s.is_empty())?;
        return digits.chars().try_fold(0.0, |acc, digit| {
            Some(acc * f64::from(radix) + f64::from(digit.to_digit(radix)?))
        });
    }
    match value {
        "Infinity" | "+Infinity" => Some(f64::INFINITY),
        "-Infinity" => Some(f64::NEG_INFINITY),
        _ if value
            .bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b'+' | b'-' | b'.' | b'e' | b'E')) =>
        {
            value.parse().ok()
        }
        _ => None,
    }
}

pub(crate) fn js_number_string(value: f64) -> String {
    if value.is_nan() {
        "NaN".into()
    } else if value == f64::INFINITY {
        "Infinity".into()
    } else if value == f64::NEG_INFINITY {
        "-Infinity".into()
    } else {
        felan_json::number_to_string(value)
    }
}
