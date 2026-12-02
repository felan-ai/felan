//! Host-injected HTTP transport for the Felan Platform service. Fetch implementations must not follow redirects.
use crate::{boundary::formatted, method_name, trim, urls};
use async_trait::async_trait;
use felan_agent::CancellationToken;
use felan_extension::{Result, services::*};
use futures::{StreamExt, stream::BoxStream};
use indexmap::IndexMap;
use serde::Deserialize;
use serde_json::Value;
use std::{sync::Arc, time::Duration};
use url::Url;

const MAX_BYTES: usize = 1024 * 1024;

#[derive(Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Options {
    pub api_key: Option<String>,
    pub base_url: Option<String>,
    pub docs_base_url: Option<String>,
    pub team_slug: Option<String>,
    pub timeout_ms: Option<f64>,
}

pub struct FetchRequest {
    pub url: Url,
    pub method: &'static str,
    pub headers: IndexMap<&'static str, String>,
    pub body: Option<String>,
}

pub struct FetchResponse {
    pub status: u16,
    pub content_type: Option<String>,
    pub body: BoxStream<'static, Result<Vec<u8>>>,
}

#[async_trait]
pub trait Fetch: Send + Sync {
    /// Reject redirects. Dropping this future or its response stream must stop the transfer.
    async fn fetch_without_redirects(
        &self,
        request: FetchRequest,
        signal: &CancellationToken,
    ) -> Result<FetchResponse>;
}

pub struct PlatformService {
    key: String,
    api: Url,
    docs: Url,
    slug: Option<String>,
    timeout: Duration,
    fetch: Arc<dyn Fetch>,
}
fn normalized(value: Option<String>) -> Option<String> {
    value
        .map(|s| trim(&s).to_string())
        .filter(|s| !s.is_empty())
}

impl PlatformService {
    pub fn explicit(options: Options, fetch: Option<Arc<dyn Fetch>>) -> Result<Self> {
        for (name, value) in [
            ("apiKey", &options.api_key),
            ("baseUrl", &options.base_url),
            ("docsBaseUrl", &options.docs_base_url),
        ] {
            if value.as_ref().is_none_or(|s| trim(s).is_empty()) {
                return Err(format!(
                    "Felan Platform service requires an explicit {name}."
                ));
            }
        }
        let fetch = fetch.ok_or("Felan Platform service requires an explicit fetch.")?;
        Self::from_options(options, |_| None, fetch)?
            .ok_or_else(|| "Felan API key is unavailable".into())
    }

    pub(crate) fn from_options(
        options: Options,
        env: impl Fn(&str) -> Option<String>,
        fetch: Arc<dyn Fetch>,
    ) -> Result<Option<Self>> {
        let Some(key) = normalized(options.api_key.or_else(|| env("FELAN_API_KEY"))) else {
            return Ok(None);
        };
        if key.len() > 16384 || key.bytes().any(|b| b.is_ascii_control()) {
            return Err("Felan API key is invalid".into());
        }
        let api = normalized(options.base_url)
            .or_else(|| normalized(env("FELAN_API_URL")))
            .unwrap_or_else(|| "https://app.felan.ai".into());
        let docs = normalized(options.docs_base_url)
            .or_else(|| normalized(env("FELAN_DOCS_URL")))
            .unwrap_or_else(|| "https://felan.ai/docs".into());
        let api = urls::base(&api, false)?;
        let docs = urls::base(&docs, true)?;
        let timeout = options.timeout_ms.unwrap_or(30_000.0);
        if !(1.0..=300_000.0).contains(&timeout) || timeout.fract() != 0.0 {
            return Err(
                "Felan API timeout must be an integer between 1 and 300000 milliseconds".into(),
            );
        }
        Ok(Some(Self {
            key,
            api,
            docs,
            slug: options.team_slug.or_else(|| env("FELAN_TEAM_SLUG")),
            timeout: Duration::from_millis(timeout as u64),
            fetch,
        }))
    }
}

pub(crate) fn failure(
    method: ApiMethod,
    path: String,
    error: PlatformError,
    msg: impl Into<String>,
    status: Option<u16>,
) -> PlatformResponse {
    PlatformResponse {
        method,
        target: None,
        path,
        status,
        ok: false,
        truncated: false,
        error: Some(error),
        text: vec![msg.into()],
        is_error: true,
    }
}

enum TransferError {
    Network(String),
    Read(u16, String),
}
struct ResponseBody {
    status: u16,
    content_type: Option<String>,
    text: String,
    truncated: bool,
}

async fn transfer(
    fetch: &dyn Fetch,
    request: FetchRequest,
    signal: &CancellationToken,
) -> std::result::Result<ResponseBody, TransferError> {
    let mut res = fetch
        .fetch_without_redirects(request, signal)
        .await
        .map_err(TransferError::Network)?;
    let mut bytes = Vec::new();
    let mut truncated = false;
    while let Some(chunk) = res.body.next().await {
        let chunk = chunk.map_err(|e| TransferError::Read(res.status, e))?;
        let remaining = MAX_BYTES - bytes.len();
        bytes.extend_from_slice(&chunk[..remaining.min(chunk.len())]);
        if remaining == 0 || remaining < chunk.len() {
            truncated = true;
            break;
        }
    }
    let bytes = bytes.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(&bytes);
    Ok(ResponseBody {
        status: res.status,
        content_type: res.content_type,
        text: String::from_utf8_lossy(bytes).into_owned(),
        truncated,
    })
}

#[async_trait]
impl FelanPlatform for PlatformService {
    fn team_slug(&self) -> Option<&str> {
        self.slug.as_deref()
    }
    async fn execute(
        &self,
        request: PlatformRequest,
        signal: Option<&CancellationToken>,
    ) -> Result<PlatformResponse> {
        let method = request.method.unwrap_or(ApiMethod::Get);
        let docs = matches!(request.target, Some(ApiTarget::Docs));
        let path = request.path.as_deref();
        if docs && !matches!(method, ApiMethod::Get) {
            return Ok(failure(
                method,
                urls::safe_path(path),
                PlatformError::InvalidRequest,
                "Documentation requests only support GET.",
                None,
            ));
        }
        let mut safe_path = urls::safe_path(if docs {
            Some(path.unwrap_or("llms.txt"))
        } else {
            path
        });
        let url = match if docs {
            urls::docs_url(&self.docs, path)
        } else {
            urls::api_url(&self.api, path, request.query)
        } {
            Ok(url) => url,
            Err(e) => {
                return Ok(failure(
                    method,
                    safe_path,
                    PlatformError::InvalidRequest,
                    e,
                    None,
                ));
            }
        };
        let mut headers = IndexMap::new();
        let mut body = None;
        if docs {
            headers.insert(
                "Accept",
                if trim(path.unwrap_or("")).is_empty() {
                    "text/plain"
                } else {
                    "text/markdown"
                }
                .into(),
            );
        } else {
            safe_path = format!(
                "{}{}",
                url.path(),
                if url.query().is_some_and(|s| !s.is_empty()) {
                    "?…"
                } else {
                    ""
                }
            );
            headers.insert("Accept", "application/json".into());
            headers.insert("Authorization", format!("Bearer {}", self.key));
            if let Some(data) = request.body {
                if matches!(method, ApiMethod::Get) {
                    return Ok(failure(
                        method,
                        safe_path,
                        PlatformError::InvalidRequest,
                        "GET requests cannot include a body.",
                        None,
                    ));
                }
                let encoded = felan_json::to_string(&data);
                if encoded.len() > MAX_BYTES {
                    return Ok(failure(
                        method,
                        safe_path,
                        PlatformError::RequestTooLarge,
                        "Felan API request body is too large.",
                        None,
                    ));
                }
                headers.insert("Content-Type", "application/json".into());
                body = Some(encoded);
            }
        }
        let http = FetchRequest {
            url,
            method: method_name(&method),
            headers,
            body,
        };
        let local = CancellationToken::new();
        let signal = signal.unwrap_or(&local);
        let child = signal.child_token();
        let _cancel = child.clone().drop_guard();
        let prefix = if docs {
            "Felan documentation"
        } else {
            "Felan API"
        };
        let received = tokio::select! {
            biased;
            () = signal.cancelled() => return Err("This operation was aborted".into()),
            result = tokio::time::timeout(self.timeout, transfer(self.fetch.as_ref(),http,&child)) => result,
        };
        let res = match received {
            Ok(Ok(response)) => response,
            Ok(Err(TransferError::Network(e) | TransferError::Read(_, e)))
                if signal.is_cancelled() =>
            {
                return Err(e);
            }
            Ok(Err(TransferError::Network(_))) => {
                return Ok(failure(
                    method,
                    safe_path,
                    PlatformError::NetworkError,
                    format!("{prefix} request failed before receiving a response."),
                    None,
                ));
            }
            Ok(Err(TransferError::Read(status, _))) => {
                return Ok(failure(
                    method,
                    safe_path,
                    PlatformError::ResponseError,
                    format!("{prefix} response could not be read."),
                    Some(status),
                ));
            }
            Err(_) => {
                return Ok(failure(
                    method,
                    safe_path,
                    PlatformError::Timeout,
                    format!("{prefix} request timed out."),
                    None,
                ));
            }
        };
        let data = if !docs && res.text.is_empty() {
            Value::Null
        } else if !docs
            && res
                .content_type
                .as_deref()
                .is_some_and(|s| s.to_ascii_lowercase().contains("json"))
        {
            felan_json::parse(&res.text).unwrap_or_else(|_| Value::String(res.text))
        } else {
            Value::String(res.text)
        };
        let (text, truncated) = formatted(res.status, data, res.truncated, &self.key);
        let ok = (200..300).contains(&res.status);
        Ok(PlatformResponse {
            text: vec![text],
            method,
            target: docs.then_some(ApiTarget::Docs),
            path: safe_path,
            status: Some(res.status),
            ok,
            truncated,
            error: (!ok).then_some(PlatformError::HttpError),
            is_error: !ok,
        })
    }
}
