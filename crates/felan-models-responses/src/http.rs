use crate::{
    ResponsesOptions,
    endpoint::{AZURE, CODEX},
    response::Response,
};
use eventsource_stream::Eventsource;
use felan_models::{Model, arguments::format_syntax_error};
use futures::StreamExt;
use reqwest::{Client, Url, header::HeaderMap};
use serde_json::Value;
use std::{
    error::Error as _,
    io::{self, ErrorKind},
    net::IpAddr,
    sync::LazyLock,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

fn client(o: &ResponsesOptions, azure: bool) -> Result<Client, String> {
    if let Some(client) = &o.http_client {
        return Ok(client.clone());
    }
    fn build(azure: bool) -> Result<Client, String> {
        let policy = if azure {
            reqwest::redirect::Policy::none()
        } else {
            reqwest::redirect::Policy::custom(|a| {
                if a.previous().len() < 10
                    && a.previous()
                        .first()
                        .is_some_and(|u| u.origin() == a.url().origin())
                {
                    a.follow()
                } else {
                    a.stop()
                }
            })
        };
        felan_tls::http_client_builder()
            .redirect(policy)
            .build()
            .map_err(|e| e.to_string())
    }
    static STANDARD: felan_tls::PerRuntime<Result<Client, String>> = felan_tls::PerRuntime::new();
    static AZURE_CLIENT: felan_tls::PerRuntime<Result<Client, String>> =
        felan_tls::PerRuntime::new();
    (if azure { &AZURE_CLIENT } else { &STANDARD }).get_or_init(|| build(azure))
}

fn sdk_message(e: &Value) -> String {
    if let Some(msg) = e.get("message").filter(|v| !v.is_null() && *v != "") {
        return msg
            .as_str()
            .map(str::to_owned)
            .unwrap_or_else(|| felan_json::to_string(msg));
    }
    felan_json::to_string(e)
}
fn sdk_error(m: &Model, status: u16, text: &str) -> (String, String) {
    let json = felan_json::parse(text).ok();
    let error = json
        .as_ref()
        .and_then(|v| v.get("error"))
        .filter(|v| !v.is_null());
    let msg = error.map(sdk_message).unwrap_or_else(|| {
        if json.is_some() {
            String::new()
        } else {
            text.to_owned()
        }
    });
    let sdk = if msg.is_empty() {
        format!("{status} status code (no body)")
    } else {
        format!("{status} {msg}")
    };
    let body = error
        .filter(|v| v.as_object().is_some_and(|o| !o.is_empty()))
        .map(|v| {
            let text = felan_json::to_string(v);
            let len = text.encode_utf16().count();
            if len > 4000 {
                format!(
                    "{}... [truncated {} chars]",
                    String::from_utf16_lossy(&text.encode_utf16().take(4000).collect::<Vec<_>>()),
                    len - 4000
                )
            } else {
                text
            }
        });
    let prefix = match m.api.as_str() {
        AZURE => "Azure OpenAI",
        _ if m.provider == "openai" => "OpenAI",
        _ => m.provider.as_str(),
    };
    let display = body.as_deref().filter(|s| !sdk.contains(s)).unwrap_or(&sdk);
    (
        sdk.clone(),
        format!("{prefix} API error ({status}): {display}"),
    )
}
fn codex_error(status: u16, text: &str) -> String {
    let json = felan_json::parse(text).unwrap_or_default();
    let e = &json["error"];
    if !e.is_null() {
        let code = e["code"]
            .as_str()
            .or(e["type"].as_str())
            .unwrap_or_default()
            .to_ascii_lowercase();
        if status == 429
            || [
                "usage_limit_reached",
                "usage_not_included",
                "rate_limit_exceeded",
            ]
            .iter()
            .any(|s| code.contains(s))
        {
            let plan = e["plan_type"]
                .as_str()
                .filter(|s| !s.is_empty())
                .map(|s| format!(" ({} plan)", s.to_lowercase()))
                .unwrap_or_default();
            let wait = e["resets_at"]
                .as_f64()
                .filter(|n| *n != 0.)
                .map(|reset| {
                    let now = SystemTime::now()
                        .duration_since(UNIX_EPOCH)
                        .unwrap_or_default()
                        .as_secs_f64();
                    format!(
                        " Try again in ~{} min.",
                        ((reset - now) / 60.).round().max(0.)
                    )
                })
                .unwrap_or_default();
            return format!("You have hit your ChatGPT usage limit{plan}.{wait}");
        }
        if let Some(msg) = e["message"].as_str().filter(|s| !s.is_empty()) {
            return msg.to_owned();
        }
    }
    if text.is_empty() {
        reqwest::StatusCode::from_u16(status)
            .ok()
            .and_then(|s| s.canonical_reason())
            .unwrap_or("Request failed")
            .into()
    } else {
        text.into()
    }
}
fn codex_retry(status: u16, text: &str) -> bool {
    let t = text.to_ascii_lowercase();
    static TRANSIENT: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(
            "rate.?limit|overloaded|service.?unavailable|upstream.?connect|connection.?refused",
        )
        .expect("literal regex")
    });
    if status == 429
        && [
            "gousagelimiterror",
            "freeusagelimiterror",
            "monthly usage limit reached",
            "available balance",
            "insufficient_quota",
            "out of budget",
            "quota exceeded",
            "billing",
        ]
        .iter()
        .any(|s| t.contains(s))
    {
        return false;
    }
    matches!(status, 429 | 500 | 502 | 503 | 504) || TRANSIENT.is_match(&t)
}
fn header<'a>(h: &'a HeaderMap, k: &str) -> Option<&'a str> {
    h.get(k).and_then(|v| v.to_str().ok())
}
fn retryable(h: &HeaderMap, status: u16) -> bool {
    match header(h, "x-should-retry") {
        Some("true") => true,
        Some("false") => false,
        _ => matches!(status, 408 | 409 | 429) || status >= 500,
    }
}
fn delay(
    h: &HeaderMap,
    attempt: u32,
    limit: u64,
    msg: &str,
    codex: bool,
) -> Result<Duration, String> {
    fn number(text: &str, codex: bool) -> Option<f64> {
        let text = text.trim_start();
        if codex {
            if text.is_empty() {
                return Some(0.);
            }
            return text
                .trim_end()
                .parse::<f64>()
                .ok()
                .filter(|v| v.is_finite());
        }
        static FLOAT: LazyLock<regex::Regex> = LazyLock::new(|| {
            regex::Regex::new(r"^[+-]?(?:[0-9]+\.?[0-9]*|\.[0-9]+)(?:[eE][+-]?[0-9]+)?")
                .expect("literal regex")
        });
        FLOAT
            .find(text)?
            .as_str()
            .parse::<f64>()
            .ok()
            .filter(|v| v.is_finite())
    }
    let server = header(h, "retry-after-ms")
        .and_then(|v| number(v, codex))
        .or_else(|| {
            header(h, "retry-after").and_then(|s| {
                number(s, codex).map(|n| n * 1000.).or_else(|| {
                    httpdate::parse_http_date(s).ok().map(|d| {
                        d.duration_since(SystemTime::now())
                            .unwrap_or_default()
                            .as_secs_f64()
                            * 1000.
                    })
                })
            })
        });
    if let Some(ms) = server
        && limit > 0
        && ms > limit as f64
    {
        let tail = if codex {
            String::new()
        } else {
            format!(". {msg}")
        };
        return Err(format!(
            "Server requested {}s retry delay (max: {}s){tail}",
            (ms / 1000.).ceil(),
            limit.div_ceil(1000)
        ));
    }
    let ms = server.unwrap_or_else(|| {
        if codex {
            1000. * 2f64.powi(attempt.min(30) as i32)
        } else {
            500. * 2f64.powi(attempt.min(4) as i32) * (1. - rand::random::<f64>() * 0.25)
        }
    });
    Ok(Duration::from_millis(ms.clamp(0., i32::MAX as f64) as u64))
}

fn connection_error(error: reqwest::Error, codex: bool) -> String {
    let prefix = if codex {
        "fetch failed"
    } else {
        "Connection error."
    };
    let kind = std::iter::successors(error.source(), |&cause| cause.source())
        .filter_map(|cause| cause.downcast_ref::<io::Error>())
        .map(io::Error::kind)
        .last();
    match kind {
        Some(ErrorKind::ConnectionRefused)
            if let Some(url) = error.url()
                && let Some(host) = url.host_str()
                && let Ok(ip) = host.trim_matches(['[', ']']).parse::<IpAddr>()
                && let Some(port) = url.port_or_known_default() =>
        {
            format!("{prefix}: connect ECONNREFUSED {ip}:{port}")
        }
        Some(ErrorKind::ConnectionReset) if !error.is_connect() => {
            format!("{prefix}: read ECONNRESET")
        }
        _ => {
            let detail = felan_models::dns_error_detail(&error)
                .unwrap_or_else(|| error.without_url().to_string());
            format!("{prefix}: {detail}")
        }
    }
}

async fn send(
    m: &Model,
    o: &ResponsesOptions,
    url: Url,
    headers: HeaderMap,
    body: Vec<u8>,
) -> Result<reqwest::Response, String> {
    let codex = m.api == CODEX;
    let aborted = if codex {
        "Request was aborted"
    } else {
        "Request aborted"
    };
    let req = client(o, m.api == AZURE)?
        .post(url)
        .headers(headers)
        .body(body);
    let retries = o.max_retries.unwrap_or(0);
    for attempt in 0..=retries {
        let send = req
            .try_clone()
            .ok_or("Request body cannot be replayed")?
            .send();
        let timeout = o
            .timeout_ms
            .or(if codex { None } else { Some(600000) })
            .filter(|ms| *ms > 0);
        let wait_headers = async {
            match timeout {
                Some(ms) => tokio::time::timeout(Duration::from_millis(ms), send)
                    .await
                    .map_err(|_| {
                        if codex {
                            format!("Codex SSE response headers timed out after {ms}ms")
                        } else {
                            "Request timed out.: This operation was aborted (20)".into()
                        }
                    })?,
                None => send.await,
            }
            .map_err(|e| connection_error(e, codex))
        };
        let resp = tokio::select! {biased;_=o.signal.cancelled()=>return Err(aborted.into()),r=wait_headers=>r};
        let (headers, raw) = match resp {
            Ok(r) => {
                let status = r.status().as_u16();
                if let Some(hook) = &o.on_response {
                    hook(
                        status,
                        r.headers()
                            .iter()
                            .filter_map(|(k, v)| {
                                v.to_str().ok().map(|s| (k.to_string(), s.to_owned()))
                            })
                            .collect(),
                        m.clone(),
                    )
                    .await?;
                }
                if r.status().is_success() {
                    return Ok(r);
                }
                let h = r.headers().clone();
                let body = tokio::select! {_=o.signal.cancelled()=>return Err(aborted.into()),s=r.text()=>s.map_err(|e|e.to_string())?};
                if codex {
                    let msg = codex_error(status, &body);
                    let first_retry = codex_retry(status, &body);
                    if attempt == retries || (!first_retry && msg.contains("usage limit")) {
                        return Err(msg);
                    }
                    (if first_retry { h } else { HeaderMap::new() }, msg)
                } else {
                    let (raw, err) = sdk_error(m, status, &body);
                    if attempt == retries || !retryable(&h, status) {
                        return Err(err);
                    }
                    (h, raw)
                }
            }
            Err(e) => {
                if attempt == retries {
                    return Err(e);
                }
                (HeaderMap::new(), e)
            }
        };
        let wait = delay(
            &headers,
            attempt,
            o.max_retry_delay_ms.unwrap_or(60000),
            &raw,
            codex,
        )?;
        tokio::select! {_=o.signal.cancelled()=>return Err(aborted.into()),_=tokio::time::sleep(wait)=>{}}
    }
    Err("Failed after retries".into())
}

pub(crate) async fn stream(
    m: &Model,
    o: &ResponsesOptions,
    url: Url,
    mut headers: HeaderMap,
    body: &Value,
    out: &mut Response<'_>,
) -> Result<(), String> {
    let codex = m.api == CODEX;
    let json = felan_json::to_string(body);
    let bytes = if codex {
        let bytes = zstd::bulk::compress(json.as_bytes(), 3).map_err(|e| e.to_string())?;
        headers.insert("content-encoding", "zstd".parse().expect("literal header"));
        bytes
    } else {
        json.into_bytes()
    };
    let r = send(m, o, url, headers, bytes).await?;
    out.start();
    let mut stream = r
        .bytes_stream()
        .chain(futures::stream::iter([Ok("\n\n".into())]))
        .eventsource();
    loop {
        let next = tokio::select! {biased;_=o.signal.cancelled()=>{if codex{return Err("Request was aborted".into());}break},v=stream.next()=>v};
        let Some(ev) = next else { break };
        let ev = ev.map_err(|e| e.to_string())?;
        if codex && (ev.data.trim().is_empty() || ev.data.trim() == "[DONE]") {
            continue;
        }
        if ev.data == "[DONE]" {
            break;
        }
        let mut data = felan_json::parse(&ev.data).map_err(|e| {
            if codex {
                format!(
                    "Invalid Codex SSE JSON: {}",
                    format_syntax_error(&ev.data, &e)
                )
            } else {
                "Error reading response: malformed server-sent event JSON.".into()
            }
        })?;
        if !codex {
            if ev.event.starts_with("thread.") {
                data = serde_json::json!({"event":ev.event,"data":data});
            } else if ev.event == "error" || !data["error"].is_null() {
                return Err(sdk_message(data.get("error").unwrap_or(&data)));
            }
        }
        if let Some(hook) = &o.on_provider_stream_event {
            hook(data.clone(), m.clone()).await?;
        }
        out.chunk(&data)?;
        if codex
            && matches!(
                data["type"].as_str(),
                Some("response.done" | "response.completed" | "response.incomplete")
            )
        {
            break;
        }
    }
    Ok(())
}
