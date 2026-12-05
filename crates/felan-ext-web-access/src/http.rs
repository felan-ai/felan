use std::future::{Future, pending};
use std::pin::Pin;
use std::time::Duration;

use felan_runtime::CancellationToken;
use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use reqwest::{Method, Response};
use serde_json::Value;
use tokio::time::{Instant, sleep_until};

use crate::providers::{ProviderHttpResponse, ProviderRequest, ProviderTransport};
use crate::ssrf::{RemoteRequest, endpoint_ssrf_settings, fetch_remote_url};

const CANCELLED: &str = "This operation was aborted";
const TIMED_OUT: &str = "The operation was aborted due to timeout";

pub struct RequestSignal<'a> {
    signal: Option<&'a CancellationToken>,
    deadline: Instant,
}

pub fn combined_signal(signal: Option<&CancellationToken>, timeout_ms: u64) -> RequestSignal<'_> {
    let now = Instant::now();
    RequestSignal {
        signal,
        deadline: now
            .checked_add(Duration::from_millis(timeout_ms))
            .unwrap_or(now),
    }
}

impl RequestSignal<'_> {
    pub(crate) fn check(&self) -> Result<(), String> {
        if self.signal.is_some_and(CancellationToken::is_cancelled) {
            Err(CANCELLED.to_owned())
        } else if Instant::now() >= self.deadline {
            Err(TIMED_OUT.to_owned())
        } else {
            Ok(())
        }
    }

    pub(crate) async fn run<T>(&self, future: impl Future<Output = T>) -> Result<T, String> {
        self.check()?;
        tokio::select! {
            biased;
            () = async {
                match self.signal {
                    Some(signal) => signal.cancelled().await,
                    None => pending().await,
                }
            } => Err(CANCELLED.to_owned()),
            () = sleep_until(self.deadline) => Err(TIMED_OUT.to_owned()),
            result = future => Ok(result),
        }
    }
}

pub async fn read_response_bytes(
    mut response: Response,
    maximum_bytes: usize,
    signal: &RequestSignal<'_>,
) -> Result<Vec<u8>, String> {
    let mut bytes = Vec::new();
    while let Some(chunk) = signal
        .run(response.chunk())
        .await?
        .map_err(|_| "terminated")?
    {
        if chunk.len() > maximum_bytes - bytes.len() {
            return Err(format!("Response exceeds the {maximum_bytes}-byte limit"));
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

pub fn decode_text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes)).into_owned()
}

pub async fn read_response_text(
    response: Response,
    maximum_bytes: usize,
    signal: &RequestSignal<'_>,
) -> Result<String, String> {
    Ok(decode_text(
        &read_response_bytes(response, maximum_bytes, signal).await?,
    ))
}

#[cfg(test)]
pub async fn read_json_response(
    response: Response,
    maximum_bytes: usize,
    label: &str,
    signal: &RequestSignal<'_>,
) -> Result<Value, String> {
    let text = read_response_text(response, maximum_bytes, signal).await?;
    felan_json::parse(&text).map_err(|_| format!("{label} returned invalid JSON"))
}

pub struct EndpointTransport<'a> {
    pub config: &'a Value,
    pub signal: &'a CancellationToken,
}

impl ProviderTransport for EndpointTransport<'_> {
    fn send(
        &self,
        request: ProviderRequest,
    ) -> Pin<Box<dyn Future<Output = Result<ProviderHttpResponse, String>> + Send + '_>> {
        Box::pin(self.send_request(request))
    }

    fn is_cancelled(&self) -> bool {
        self.signal.is_cancelled()
    }
}

impl EndpointTransport<'_> {
    async fn send_request(&self, request: ProviderRequest) -> Result<ProviderHttpResponse, String> {
        let signal = combined_signal(Some(self.signal), request.timeout_ms);
        let settings = endpoint_ssrf_settings(self.config)?;
        let method =
            Method::from_bytes(request.method.as_bytes()).map_err(|_| "Invalid request method")?;
        let mut headers = HeaderMap::new();
        for (name, value) in request.headers {
            let name = HeaderName::from_bytes(name.as_bytes())
                .map_err(|_| "Invalid request header name")?;
            let value = value.trim_matches([' ', '\t', '\r', '\n']);
            let bytes = value
                .chars()
                .map(|ch| u8::try_from(u32::from(ch)))
                .collect::<Result<Vec<_>, _>>()
                .map_err(|_| "Invalid request header value")?;
            let value =
                HeaderValue::from_bytes(&bytes).map_err(|_| "Invalid request header value")?;
            headers.insert(name, value);
        }
        let response = fetch_remote_url(
            &request.url,
            RemoteRequest {
                method,
                headers,
                body: request.body,
                allow_cross_origin_redirects: false,
            },
            &settings,
            &signal,
        )
        .await?;
        let status = response.status();
        let body = if status.is_success() {
            read_response_text(response, request.max_response_bytes, &signal).await?
        } else {
            String::new()
        };
        Ok(ProviderHttpResponse {
            status: status.as_u16(),
            body,
        })
    }
}
