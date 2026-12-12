use crate::{Error, Result};
use async_trait::async_trait;
use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use serde_json::Value;
use std::{
    collections::BTreeMap,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use url::Url;

pub struct Request {
    pub method: String,
    pub url: String,
    pub headers: BTreeMap<String, String>,
    pub body: Option<String>,
}

pub struct Response {
    pub status: u16,
    pub headers: BTreeMap<String, String>,
    pub body: String,
}

impl Response {
    pub fn ok(&self) -> bool {
        (200..300).contains(&self.status)
    }
    pub fn json(&self) -> Result<Value> {
        Ok(felan_json::parse(&self.body)?)
    }
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .get(&name.to_ascii_lowercase())
            .map(String::as_str)
    }
}

#[async_trait]
pub trait OAuthRuntime: Send + Sync {
    async fn request(&self, request: Request) -> Result<Response>;
    fn now(&self) -> i64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as i64
    }
    fn random(&self, count: usize) -> Result<Vec<u8>> {
        let mut bytes = vec![0; count];
        rand::fill(&mut bytes[..]);
        Ok(bytes)
    }
    async fn sleep(&self, ms: u64) {
        tokio::time::sleep(Duration::from_millis(ms)).await;
    }
}

pub struct HttpRuntime {
    client: reqwest::Client,
}

impl HttpRuntime {
    pub fn new() -> Result<Self> {
        let client = felan_tls::http_client_builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(30))
            .build()
            .map_err(http_error)?;
        Ok(Self { client })
    }

    fn build(&self, request: Request) -> Result<reqwest::Request> {
        let url = Url::parse(&request.url).map_err(|_| Error::msg("Invalid OAuth endpoint URL"))?;
        let local = matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"));
        if !(url.scheme() == "https" || local && url.scheme() == "http")
            || !url.username().is_empty()
            || url.password().is_some()
        {
            return Err(Error::msg(
                "OAuth endpoints must use HTTPS or loopback HTTP",
            ));
        }
        let mut headers = HeaderMap::new();
        for (k, v) in request.headers {
            headers.insert(
                HeaderName::from_bytes(k.as_bytes())
                    .map_err(|_| Error::msg("Invalid HTTP header name"))?,
                HeaderValue::from_str(&v).map_err(|_| Error::msg("Invalid HTTP header value"))?,
            );
        }
        for (name, value) in [
            ("connection", "keep-alive"),
            ("accept", "*/*"),
            ("accept-language", "*"),
            ("sec-fetch-mode", "cors"),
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
            headers
                .entry(name)
                .or_insert(HeaderValue::from_static(value));
        }
        let method = reqwest::Method::from_bytes(request.method.as_bytes())
            .map_err(|_| Error::msg("Invalid HTTP method"))?;
        let mut req = self.client.request(method, url).headers(headers);
        if let Some(body) = request.body {
            req = req.body(body);
        }
        req.build().map_err(http_error)
    }

    async fn execute(&self, req: reqwest::Request, max_bytes: usize) -> Result<Response> {
        let mut response = self.client.execute(req).await.map_err(http_error)?;
        let status = response.status().as_u16();
        let headers = response
            .headers()
            .iter()
            .filter_map(|(k, v)| {
                v.to_str()
                    .ok()
                    .map(|s| (k.as_str().to_owned(), s.to_owned()))
            })
            .collect();
        if response
            .content_length()
            .is_some_and(|size| size > max_bytes as u64)
        {
            return Err(Error::msg("OAuth response is too large"));
        }
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(http_error)? {
            if bytes.len() + chunk.len() > max_bytes {
                return Err(Error::msg("OAuth response is too large"));
            }
            bytes.extend_from_slice(&chunk);
        }
        Ok(Response {
            status,
            headers,
            body: String::from_utf8_lossy(&bytes).into_owned(),
        })
    }
}

fn http_error(err: reqwest::Error) -> Error {
    Error::msg(err.without_url().to_string())
}

#[async_trait]
impl OAuthRuntime for HttpRuntime {
    async fn request(&self, request: Request) -> Result<Response> {
        self.execute(self.build(request)?, 8 * 1024 * 1024).await
    }
}

#[async_trait]
impl crate::host::subscription::UsageHttp for HttpRuntime {
    async fn get(
        &self,
        request: crate::host::subscription::UsageRequest,
    ) -> Result<crate::host::subscription::UsageResponse> {
        let req = self.build(Request {
            method: "GET".into(),
            url: request.url.into(),
            headers: request.headers,
            body: None,
        })?;
        let res = self
            .execute(req, request.max_body_bytes.unwrap_or(8 * 1024 * 1024))
            .await?;
        if request.reject_redirects && (300..400).contains(&res.status) {
            return Err(Error::msg("Unexpected redirect"));
        }
        Ok(crate::host::subscription::UsageResponse {
            status: res.status,
            retry_after: res.header("retry-after").map(str::to_owned),
            body: res.body.into_bytes(),
        })
    }
}

#[cfg(test)]
#[path = "../tests/support/replay.rs"]
mod replay;
