use crate::{
    Model, StreamOptions, Usage, UsageCost,
    transport::{client, delay, headers, notify, retryable},
};
use reqwest::header::HeaderMap;
use serde_json::Value;
use std::{fmt, time::Duration};

pub struct JsonRequestError {
    pub message: String,
    pub status: Option<u16>,
    pub headers: HeaderMap,
    pub body: String,
}
impl JsonRequestError {
    fn message(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            status: None,
            headers: HeaderMap::new(),
            body: String::new(),
        }
    }
}
impl fmt::Display for JsonRequestError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}
impl fmt::Debug for JsonRequestError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("JsonRequestError")
            .field("status", &self.status)
            .field("message", &self.message)
            .finish_non_exhaustive()
    }
}
impl std::error::Error for JsonRequestError {}

pub async fn post_json_request(
    label: &str,
    url: &str,
    m: &Model,
    body: Value,
    o: &StreamOptions,
    no_retry_statuses: &[u16],
) -> Result<Value, JsonRequestError> {
    if o.api_key.as_deref().is_none_or(str::is_empty) {
        return Err(JsonRequestError::message(format!(
            "No API key for provider: {}",
            m.provider
        )));
    }
    let headers = headers(m, o, None).map_err(JsonRequestError::message)?;
    let mut body = body;
    if let Some(hook) = &o.on_payload
        && let Some(v) = hook(body.clone(), m.clone())
            .await
            .map_err(JsonRequestError::message)?
    {
        body = v;
    }
    felan_json::order_keys(&mut body);
    let body = felan_json::to_string(&body);
    let client = client(o).map_err(JsonRequestError::message)?;
    let mut attempt = 0;
    loop {
        let request = async {
            let mut req = client.post(url).headers(headers.clone()).body(body.clone());
            if let Some(ms) = o.timeout_ms {
                req = req.timeout(Duration::from_millis(ms));
            }
            let network_error = |e: reqwest::Error| {
                if e.is_timeout() {
                    (
                        JsonRequestError::message(format!(
                            "Request timed out after {}ms",
                            o.timeout_ms.unwrap_or_default()
                        )),
                        true,
                    )
                } else {
                    (JsonRequestError::message("fetch failed"), false)
                }
            };
            let r = req.send().await.map_err(network_error)?;
            let status = r.status();
            notify(o, m, &r)
                .await
                .map_err(|e| (JsonRequestError::message(e), false))?;
            let headers = r.headers().clone();
            let body = r.text().await.map_err(network_error)?;
            if !status.is_success() {
                return Err((
                    JsonRequestError {
                        message: format!("{label} returned {}", status.as_u16()),
                        status: Some(status.as_u16()),
                        body,
                        headers,
                    },
                    true,
                ));
            }
            felan_json::parse(&body).map_err(|e| (JsonRequestError::message(e.to_string()), false))
        };
        let (err, can_retry) = tokio::select! {biased;_=o.signal.cancelled()=>return Err(JsonRequestError::message("Request aborted")),res=request=>match res{Ok(v)=>return Ok(v),Err(e)=>e}};
        if !can_retry
            || attempt >= o.max_retries.unwrap_or(2)
            || !retryable(&err.headers, err.status)
            || err.status.is_some_and(|s| no_retry_statuses.contains(&s))
        {
            return Err(err);
        }
        let wait = delay(
            &err.headers,
            attempt,
            o.max_retry_delay_ms.unwrap_or(60000),
            &err.message,
        )
        .map_err(JsonRequestError::message)?;
        tokio::select! {_=o.signal.cancelled()=>return Err(JsonRequestError::message("Request aborted")),_=tokio::time::sleep(wait)=>{}}
        attempt += 1;
    }
}

pub fn parse_pi_usage(raw: &Value, m: &Model) -> Option<Usage> {
    let reported = raw["cost"]["total"].as_f64().filter(|n| n.is_finite());
    if reported.is_none() && !raw["input"].is_number() && !raw["output"].is_number() {
        return None;
    }
    let count = |v: &Value| v.as_f64().filter(|n| *n >= 0.0 && n.is_finite());
    let input = count(&raw["input"]).unwrap_or(0.);
    let output = count(&raw["output"]).unwrap_or(0.);
    let read = count(&raw["cacheRead"]).unwrap_or(0.);
    let write = count(&raw["cacheWrite"]).unwrap_or(0.);
    let mut u = Usage {
        input,
        output,
        cache_read: read,
        cache_write: write,
        cache_write1h: None,
        reasoning: count(&raw["reasoning"]),
        image_output: count(&raw["imageOutput"]),
        total_tokens: count(&raw["totalTokens"]).unwrap_or(input + output + read + write),
        cost: UsageCost::default(),
    };
    if let Some(total) = reported {
        let c = &raw["cost"];
        u.cost = UsageCost {
            input: count(&c["input"]).unwrap_or(0.),
            output: count(&c["output"]).unwrap_or(0.),
            cache_read: count(&c["cacheRead"]).unwrap_or(0.),
            cache_write: count(&c["cacheWrite"]).unwrap_or(0.),
            total,
            total_from_provider: c["totalFromProvider"].as_bool(),
        };
    } else {
        crate::pricing::price_usage(&mut u, &m.cost, None);
    }
    Some(u)
}
