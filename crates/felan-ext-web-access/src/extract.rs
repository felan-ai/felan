mod html;

use std::borrow::Cow;
use std::collections::HashMap;
use std::future::ready;
use std::sync::Arc;

use felan_agent::CancellationToken;
use felan_extension::Registration;
use futures::{StreamExt, stream};
use reqwest::Response;
use reqwest::header::{ACCEPT, CONTENT_LENGTH, CONTENT_TYPE, HeaderMap, HeaderValue, USER_AGENT};
use serde_json::Value;
use tokio::sync::{Mutex, OnceCell};
use url::{Origin, Url};

use crate::config::pdf_maximum_bytes;
use crate::http::{combined_signal, decode_text, read_response_bytes};
use crate::pdf;
use crate::ssrf::{
    RemoteRequest, SsrfSettings, fetch_remote_url, ssrf_settings, validate_remote_url,
};

const MAX_HTTP_RESPONSE_BYTES: usize = 5 * 1024 * 1024;
const MAX_LLMS_TXT_RESPONSE_BYTES: usize = 1024 * 1024;
const MAX_EXTRACTED_CHARACTERS: usize = 750_000;
const HTTP_TIMEOUT_MS: u64 = 30_000;
const CONCURRENCY: usize = 3;
const CANCELLED: &str = "This operation was aborted";

#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Page {
    pub(crate) url: String,
    pub(crate) title: String,
    pub(crate) content: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) content_type: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) converter: Option<String>,
    pub(crate) error: Option<String>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(crate) truncated: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(crate) llms_txt_replacement: bool,
}

impl Page {
    pub(super) fn new(url: &Url, title: String, mut content: String, content_type: String) -> Self {
        let length = utf16_prefix(&content, MAX_EXTRACTED_CHARACTERS).len();
        let truncated = length < content.len();
        content.truncate(length);
        Self {
            url: url.to_string(),
            title,
            content,
            content_type: Some(content_type),
            truncated,
            ..Self::default()
        }
    }
}

type Probe = Arc<OnceCell<Option<Page>>>;

struct Extraction<'a> {
    config: &'a Value,
    events: &'a Registration,
    ignore_llms_txt: bool,
    signal: &'a CancellationToken,
    timeout_ms: u64,
    probes: Mutex<HashMap<Origin, Probe>>,
}

pub(crate) async fn pages(
    urls: Vec<String>,
    config: &Value,
    events: &Registration,
    ignore_llms_txt: bool,
    signal: &CancellationToken,
) -> Result<Vec<Page>, String> {
    let extraction = Extraction {
        config,
        events,
        ignore_llms_txt,
        signal,
        timeout_ms: HTTP_TIMEOUT_MS,
        probes: Mutex::default(),
    };
    extraction.pages(urls).await
}

impl Extraction<'_> {
    async fn pages(&self, urls: Vec<String>) -> Result<Vec<Page>, String> {
        if urls.is_empty() {
            return Ok(Vec::new());
        }
        let mut results = stream::iter(urls.into_iter().enumerate())
            .take_while(|_| ready(!self.signal.is_cancelled()))
            .map(|(index, url)| async move {
                let page = self.extract_one(&url).await.unwrap_or_else(|error| Page {
                    url,
                    error: Some(error),
                    ..Page::default()
                });
                (index, page)
            })
            .buffer_unordered(CONCURRENCY)
            .collect::<Vec<_>>()
            .await;
        cancelled(self.signal)?;
        results.sort_unstable_by_key(|(index, _)| *index);
        Ok(results.into_iter().map(|(_, page)| page).collect())
    }

    async fn extract_one(&self, raw_url: &str) -> Result<Page, String> {
        let settings = ssrf_settings(self.config)?;
        let request_signal = combined_signal(Some(self.signal), self.timeout_ms);
        let validated_url = validate_remote_url(raw_url, &settings, &request_signal).await?;
        let response = fetch_remote_url(
            validated_url.as_str(),
            request("text/html,application/xhtml+xml,application/json,application/pdf,text/plain;q=0.9,text/*;q=0.8", true),
            &settings,
            &request_signal,
        )
        .await?;
        let url = response.url().clone();
        if !response.status().is_success() {
            return Ok(Page {
                url: url.to_string(),
                title: hostname(&url).to_owned(),
                error: Some(format!("HTTP {}", response.status().as_u16())),
                ..Page::default()
            });
        }

        let content_type = normalized_content_type(&response);
        if matches!(
            content_type.as_str(),
            "application/pdf" | "application/octet-stream"
        ) {
            let maximum_bytes = pdf_maximum_bytes(self.config)?;
            return pdf::extract(
                response,
                url,
                content_type,
                maximum_bytes,
                self.events,
                self.signal,
                &request_signal,
            )
            .await;
        }
        if !supported_content_type(&content_type) {
            return Err(format!("Unsupported content type: {content_type}"));
        }
        if declared_length_exceeds(&response, MAX_HTTP_RESPONSE_BYTES) {
            return Err(format!(
                "Response exceeds the {MAX_HTTP_RESPONSE_BYTES}-byte limit"
            ));
        }
        let bytes = read_response_bytes(response, MAX_HTTP_RESPONSE_BYTES, &request_signal).await?;
        if pdf::has_signature(&bytes) {
            return Err(format!(
                "PDF file signature does not match content type: {}",
                or_default(&content_type, "unknown")
            ));
        }
        let text = decode_text(&bytes);
        if html::is_html(&content_type, &text) {
            if !self.ignore_llms_txt
                && !is_direct_llms_txt(&validated_url)
                && !is_direct_llms_txt(&url)
                && (content_type.contains("html") || content_type.is_empty())
                && let Some(page) = self.llms_replacement(&url, &settings).await?
            {
                return Ok(page);
            }
            cancelled(self.signal)?;
            return html::extract(&text, &url, or_default(&content_type, "text/html").into());
        }
        let is_json = content_type.contains("json")
            || text
                .trim_start_matches(crate::js_space)
                .starts_with(['{', '[']);
        let title = file_title(&url, hostname(&url))?;
        if is_json {
            let text =
                felan_json::parse(&text).map_or(text, |json| felan_json::to_string_pretty(&json));
            Ok(Page::new(
                &url,
                title,
                text,
                or_default(&content_type, "application/json").into(),
            ))
        } else {
            Ok(Page::new(
                &url,
                title,
                text,
                or_default(&content_type, "text/plain").into(),
            ))
        }
    }

    async fn llms_replacement(
        &self,
        url: &Url,
        settings: &SsrfSettings,
    ) -> Result<Option<Page>, String> {
        let probe = self
            .probes
            .lock()
            .await
            .entry(url.origin())
            .or_default()
            .clone();
        let page = probe
            .get_or_init(|| async {
                let llms_url = url.join("/llms.txt").ok()?;
                self.probe_llms_txt(llms_url, settings).await.ok().flatten()
            })
            .await;
        cancelled(self.signal)?;
        Ok(page.clone())
    }

    async fn probe_llms_txt(
        &self,
        url: Url,
        settings: &SsrfSettings,
    ) -> Result<Option<Page>, String> {
        let signal = combined_signal(Some(self.signal), self.timeout_ms);
        let validated = validate_remote_url(url.as_str(), settings, &signal).await?;
        let response = fetch_remote_url(
            validated.as_str(),
            request("text/plain,text/markdown,text/*;q=0.9", false),
            settings,
            &signal,
        )
        .await?;
        let final_url = response.url().clone();
        if final_url.origin() != url.origin() || !response.status().is_success() {
            return Ok(None);
        }
        let content_type = normalized_content_type(&response);
        if !(content_type.is_empty()
            || (content_type.starts_with("text/") && !content_type.contains("html")))
            || declared_length_exceeds(&response, MAX_LLMS_TXT_RESPONSE_BYTES)
        {
            return Ok(None);
        }
        let bytes = read_response_bytes(response, MAX_LLMS_TXT_RESPONSE_BYTES, &signal).await?;
        if bytes
            .iter()
            .any(|&byte| byte < b' ' && !matches!(byte, b'\t' | b'\n' | b'\r'))
        {
            return Ok(None);
        }
        let bytes = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&bytes);
        let Ok(content) = std::str::from_utf8(bytes) else {
            return Ok(None);
        };
        if crate::js_trim(content).is_empty() || html::is_html(&content_type, content) {
            return Ok(None);
        }
        let title = file_title(&final_url, "llms.txt")?;
        let mut page = Page::new(
            &final_url,
            title,
            content.to_owned(),
            or_default(&content_type, "text/plain").into(),
        );
        page.llms_txt_replacement = true;
        Ok(Some(page))
    }
}

fn cancelled(signal: &CancellationToken) -> Result<(), String> {
    if signal.is_cancelled() {
        Err(CANCELLED.into())
    } else {
        Ok(())
    }
}

fn request(accept: &'static str, allow_cross_origin_redirects: bool) -> RemoteRequest {
    RemoteRequest {
        headers: HeaderMap::from_iter([
            (ACCEPT, HeaderValue::from_static(accept)),
            (USER_AGENT, HeaderValue::from_static("Felan-Web-Access/0.1")),
        ]),
        allow_cross_origin_redirects,
        ..RemoteRequest::default()
    }
}

fn supported_content_type(content_type: &str) -> bool {
    matches!(
        content_type,
        "" | "application/json" | "application/xhtml+xml"
    ) || content_type.starts_with("text/")
        || content_type.ends_with("+json")
}

fn normalized_content_type(response: &Response) -> String {
    response
        .headers()
        .get(CONTENT_TYPE)
        .map_or_else(String::new, |value| {
            let value = value.to_str().map_or_else(
                |_| Cow::Owned(value.as_bytes().iter().copied().map(char::from).collect()),
                Cow::Borrowed,
            );
            crate::js_trim(value.split(';').next().unwrap_or_default()).to_lowercase()
        })
}

pub(super) fn declared_length_exceeds(response: &Response, maximum: usize) -> bool {
    response
        .headers()
        .get(CONTENT_LENGTH)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| {
            !value.is_empty()
                && value.bytes().all(|byte| byte.is_ascii_digit())
                && value
                    .parse::<usize>()
                    .map_or(true, |length| length > maximum)
        })
}

fn is_direct_llms_txt(url: &Url) -> bool {
    url.path().eq_ignore_ascii_case("/llms.txt")
}

fn or_default<'a>(value: &'a str, fallback: &'a str) -> &'a str {
    if value.is_empty() { fallback } else { value }
}

fn hostname(url: &Url) -> &str {
    url.host_str().unwrap_or_default()
}

fn utf16_prefix(text: &str, maximum: usize) -> &str {
    let mut length = 0;
    for (offset, c) in text.char_indices() {
        length += c.len_utf16();
        if length > maximum {
            return &text[..offset];
        }
    }
    text
}

pub(super) fn file_title(url: &Url, fallback: &str) -> Result<String, String> {
    let Some(segment) = url.path().rsplit('/').find(|segment| !segment.is_empty()) else {
        return Ok(fallback.to_owned());
    };
    if !segment.contains('%') {
        return Ok(segment.to_owned());
    }
    let invalid = || "URI malformed".to_owned();
    let mut decoded = Vec::with_capacity(segment.len());
    let mut bytes = segment.bytes();
    while let Some(byte) = bytes.next() {
        if byte == b'%' {
            let mut hex = || {
                bytes
                    .next()
                    .and_then(|b| char::from(b).to_digit(16))
                    .map(|d| d as u8)
                    .ok_or_else(invalid)
            };
            decoded.push(hex()? * 16 + hex()?);
        } else {
            decoded.push(byte);
        }
    }
    String::from_utf8(decoded).map_err(|_| invalid())
}

#[cfg(test)]
#[path = "../tests/extract/replay.rs"]
mod replay;
