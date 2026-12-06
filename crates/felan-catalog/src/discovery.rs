//! Network catalog requests. The caller resolves auth, owns the refresh lifecycle and publishes results.

use std::{
    borrow::Cow,
    sync::LazyLock,
    time::{Duration, UNIX_EPOCH},
};

use indexmap::IndexMap;
use regex::Regex;
use reqwest::{Client, Response, Url, header};
use serde_json::{Value, json};

use crate::restored::{needs_openrouter_image_migration, relabel_openrouter_image};

pub(crate) mod radius;

pub const DEFAULT_CATALOG_URL: &str = "https://pi.dev";

pub enum Source<'a> {
    Remote {
        catalog_url: &'a str,
        user_agent: &'a str,
    },
    OpenRouter {
        catalog_url: &'a str,
        user_agent: &'a str,
        base_url: Option<&'a str>,
        key: Option<&'a str>,
    },
    Radius {
        gateway: &'a str,
        key: Option<&'a str>,
    },
}

pub struct RefreshInput<'a> {
    pub provider: &'a str,
    pub baseline: &'a [Value],
    pub stored: Option<&'a Value>,
    pub local_generated_at: Option<u64>,
    pub force: bool,
    pub now_ms: fn() -> u64,
}

pub struct Refresh {
    pub models: Vec<Value>,
    pub persist: Option<Value>,
    pub error: Option<String>,
}

/// Returns the live list and any cache update. Some failures still update the cache's checked time.
/// Drop the future to cancel its requests. The caller must not publish a superseded result.
pub async fn refresh(client: &Client, source: Source<'_>, mut input: RefreshInput<'_>) -> Refresh {
    input.stored = input.stored.filter(|v| v.is_object());
    let mut restored: Vec<_> = crate::restored_models(
        input.provider,
        input.baseline,
        input.stored,
        input.local_generated_at,
    )
    .into_iter()
    .map(Cow::into_owned)
    .collect();
    if matches!(source, Source::Radius { .. })
        && let Some(entry) = input.stored
    {
        restored = entry["models"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|m| m["provider"] == input.provider && known_type(m))
            .cloned()
            .collect();
    }
    let mut result = Refresh {
        models: restored,
        persist: None,
        error: None,
    };
    let outcome = match source {
        Source::Remote {
            catalog_url,
            user_agent,
        } => refresh_remote(client, catalog_url, user_agent, &input, &mut result).await,
        Source::OpenRouter {
            catalog_url,
            user_agent,
            base_url,
            key,
        } => {
            async {
                let response =
                    request_catalog(client, catalog_url, user_agent, input.provider, None).await?;
                let entry = read_personal_catalog(response, &input).await?;
                let mut models = merge(input.baseline, &entry);
                if let Some(key) = key.filter(|k| !k.is_empty()) {
                    models = personalize_openrouter(client, base_url, key, models).await?;
                }
                result.persist = Some(json!({ "models": models, "checkedAt": (input.now_ms)() }));
                result.models = if models.is_empty() {
                    input.baseline.to_vec()
                } else {
                    models
                };
                Ok(())
            }
            .await
        }
        Source::Radius { gateway, key } => {
            async {
                let gateway = radius::normalize_gateway(gateway);
                let url = Url::parse(&gateway)
                    .and_then(|u| u.join("/v1/config"))
                    .map_err(|_| "Invalid URL")?;
                let request = client.get(url).header(header::ACCEPT, "application/json");
                let response = if let Some(key) = key.filter(|k| !k.is_empty()) {
                    request.bearer_auth(key)
                } else {
                    request
                }
                .send()
                .await
                .map_err(|_| "fetch failed")?;
                if !response.status().is_success() {
                    let code = response.status().as_u16();
                    let bytes = response.bytes().await.map_err(|_| "fetch failed")?;
                    let body = String::from_utf8_lossy(&bytes);
                    return Err(format!(
                        "Could not load Radius config from {gateway}: {code}: {}",
                        truncate(body.trim())
                    ));
                }
                let config = response_json(response).await?;
                let models = radius::models(input.provider, &config, true)
                    .ok_or_else(|| format!("Invalid Radius config from {gateway}"))?;
                result.persist = Some(json!({ "models": models, "checkedAt": (input.now_ms)() }));
                result.models = models;
                Ok(())
            }
            .await
        }
    };
    result.error = outcome.err();
    result
}

async fn refresh_remote(
    client: &Client,
    url: &str,
    agent: &str,
    input: &RefreshInput<'_>,
    result: &mut Refresh,
) -> Result<(), String> {
    let stored = input.stored;
    if !input.force
        && let Some(stored) = stored
        && stored.get("lastModified").is_some()
        && stored["checkedAt"]
            .as_u64()
            .is_some_and(|checked| (input.now_ms)().saturating_sub(checked) < 14_400_000)
    {
        return Ok(());
    }
    let etag = stored
        .filter(|s| s["models"].as_array().is_some_and(|m| !m.is_empty()))
        .and_then(|s| s["etag"].as_str());
    let response = request_catalog(client, url, agent, input.provider, etag).await?;
    let now = (input.now_ms)();
    let code = response.status().as_u16();
    if !response.status().is_success() {
        let mut entry = stored.cloned().unwrap_or_else(|| json!({"models": []}));
        entry["checkedAt"] = now.into();
        if matches!(code, 404 | 501) {
            entry["lastModified"] = 0.into();
            if let Some(fields) = entry.as_object_mut() {
                fields.shift_remove("etag");
            }
        }
        result.persist = Some(entry);
        return if matches!(code, 404 | 501) || code == 304 && stored.is_some() {
            Ok(())
        } else {
            Err(format!(
                "Model catalog request failed for {}: {code}",
                input.provider
            ))
        };
    }
    let (models, modified, etag) = read_catalog(input.provider, response).await?;
    if is_newer(modified, input.local_generated_at) {
        result.models = merge(input.baseline, &models);
    } else {
        result.models = input.baseline.to_vec();
    }
    let mut entry = json!({ "models": models, "lastModified": modified });
    if let Some(etag) = etag {
        entry["etag"] = etag.into();
    }
    entry["checkedAt"] = now.into();
    result.persist = Some(entry);
    Ok(())
}

async fn request_catalog(
    client: &Client,
    base: &str,
    agent: &str,
    provider: &str,
    etag: Option<&str>,
) -> Result<Response, String> {
    let mut url = Url::parse(base)
        .and_then(|u| u.join("/api/models/providers/"))
        .map_err(|_| "Invalid URL")?;
    url.path_segments_mut()
        .map_err(|_| "Invalid URL")?
        .pop_if_empty()
        .push(provider);
    url.query_pairs_mut()
        .append_pair("types", "chat,image,classifier");
    for attempt in 0.. {
        let request = client
            .get(url.clone())
            .header(header::ACCEPT, "application/json")
            .header(header::USER_AGENT, agent)
            .timeout(Duration::from_secs(4));
        let request = if let Some(etag) = etag.filter(|s| !s.is_empty()) {
            request.header(header::IF_NONE_MATCH, etag)
        } else {
            request
        };
        match request.send().await {
            Ok(res)
                if attempt == 2
                    || !matches!(
                        res.status().as_u16(),
                        408 | 425 | 429 | 500 | 502 | 503 | 504
                    ) =>
            {
                return Ok(res);
            }
            Err(_) if attempt == 2 => return Err("fetch failed".into()),
            _ => {}
        }
    }
    unreachable!()
}

async fn response_json(response: Response) -> Result<Value, String> {
    let bytes = response.bytes().await.map_err(|_| "fetch failed")?;
    felan_json::parse(String::from_utf8_lossy(&bytes).trim_start_matches('\u{feff}'))
        .map_err(|e| e.to_string())
}

fn parse_catalog_date(value: &str) -> Option<std::time::SystemTime> {
    if let Ok(date) = httpdate::parse_http_date(value) {
        return Some(date);
    }
    let (weekday, rest) = value.split_once(',')?;
    const DAYS: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];
    if !DAYS.contains(&weekday) || value.len() != 29 {
        return None;
    }
    // JavaScript accepts a date even when the weekday disagrees with it.
    DAYS.into_iter()
        .find_map(|day| httpdate::parse_http_date(&format!("{day},{rest}")).ok())
}

async fn read_catalog(
    provider: &str,
    response: Response,
) -> Result<(Vec<Value>, u64, Option<String>), String> {
    let modified = response
        .headers()
        .get(header::LAST_MODIFIED)
        .and_then(|h| parse_catalog_date(h.to_str().ok()?))
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_millis() as u64);
    let etag = response
        .headers()
        .get(header::ETAG)
        .and_then(|h| h.to_str().ok())
        .map(str::to_owned);
    let body = response_json(response).await?;
    let entries: Vec<Value> = match body {
        Value::Array(entries) => entries,
        Value::Object(mut object) => match object.get_mut("models") {
            Some(Value::Array(entries)) => std::mem::take(entries),
            _ => object.into_iter().map(|(_, v)| v).collect(),
        },
        _ => return Err(format!("Invalid model catalog for provider \"{provider}\"")),
    };
    let models = entries
        .into_iter()
        .filter(|entry| entry.get("id").is_some() && known_type(entry))
        .map(|mut model| {
            model["provider"] = provider.into();
            model
        })
        .collect();
    Ok((models, modified, etag))
}

async fn read_personal_catalog(
    response: Response,
    input: &RefreshInput<'_>,
) -> Result<Vec<Value>, String> {
    let code = response.status().as_u16();
    if matches!(code, 404 | 501) {
        return Ok(vec![]);
    }
    if !response.status().is_success() {
        return Err(format!(
            "Model catalog request failed for {}: {code}",
            input.provider
        ));
    }
    let (mut models, modified, _) = read_catalog(input.provider, response).await?;
    Ok(if is_newer(modified, input.local_generated_at) {
        if needs_openrouter_image_migration(&models) {
            models.iter_mut().for_each(relabel_openrouter_image);
        }
        models
    } else {
        vec![]
    })
}

fn known_type(model: &Value) -> bool {
    model
        .get("type")
        .is_none_or(|v| matches!(v.as_str(), Some("chat" | "image" | "classifier")))
}

fn kind(model: &Value) -> &str {
    model["type"].as_str().unwrap_or("chat")
}

fn merge(baseline: &[Value], models: &[Value]) -> Vec<Value> {
    let mut merged = IndexMap::new();
    for model in baseline.iter().chain(models) {
        let id = model["id"]
            .as_str()
            .map_or_else(|| felan_json::to_string(&model["id"]), str::to_owned);
        merged.insert((kind(model), id), model);
    }
    merged.into_values().cloned().collect()
}

fn is_newer(modified: u64, local: Option<u64>) -> bool {
    local.is_none_or(|l| modified > l)
}

fn truncate(text: &str) -> String {
    let mut remaining = 512usize;
    for (i, c) in text.char_indices() {
        let Some(next) = remaining.checked_sub(c.len_utf16()) else {
            return format!("{}…", &text[..i]);
        };
        remaining = next;
    }
    text.to_owned()
}

async fn personalize_openrouter(
    client: &Client,
    base_url: Option<&str>,
    key: &str,
    models: Vec<Value>,
) -> Result<Vec<Value>, String> {
    let base = base_url
        .unwrap_or("https://openrouter.ai/api/v1")
        .trim_end_matches('/');
    let response = client
        .get(format!("{base}/models/user"))
        .header(header::ACCEPT, "application/json")
        .bearer_auth(key)
        .timeout(Duration::from_secs(15))
        .send()
        .await
        .map_err(|_| "fetch failed")?;
    let code = response.status().as_u16();
    if matches!(code, 401 | 403 | 404) {
        return Ok(models);
    }
    if !response.status().is_success() {
        return Err(format!("OpenRouter model list request failed: {code}"));
    }
    let body = response_json(response).await?;
    let data = body["data"]
        .as_array()
        .ok_or("Invalid OpenRouter model list response")?;
    let entries: IndexMap<_, _> = data
        .iter()
        .filter_map(|entry| Some((entry["id"].as_str()?, entry)))
        .collect();
    Ok(models
        .into_iter()
        .filter_map(|mut model| {
            if kind(&model) == "chat" {
                let entry = entries.get(model["id"].as_str()?)?;
                let top = &entry["top_provider"];
                if let Some(context) = [&top["context_length"], &entry["context_length"]]
                    .into_iter()
                    .find(|v| truthy(v))
                {
                    model["contextWindow"] = context.clone();
                }
                if truthy(&top["max_completion_tokens"]) {
                    model["maxTokens"] = top["max_completion_tokens"].clone();
                }
                if truthy(&entry["pricing"]) {
                    model["cost"] = openrouter_cost(&entry["pricing"]);
                }
            }
            Some(model)
        })
        .collect())
}

fn truthy(value: &Value) -> bool {
    match value {
        Value::Bool(v) => *v,
        Value::Number(v) => v.as_f64() != Some(0.0),
        Value::String(v) => !v.is_empty(),
        Value::Null => false,
        _ => true,
    }
}

fn openrouter_cost(pricing: &Value) -> Value {
    const FIELDS: [(&str, &str); 4] = [
        ("input", "prompt"),
        ("output", "completion"),
        ("cacheRead", "input_cache_read"),
        ("cacheWrite", "input_cache_write"),
    ];
    let mut base = json!({});
    for (key, price) in FIELDS {
        base[key] = per_million(&pricing[price], &json!(0));
    }
    let tiers: Vec<_> = pricing["overrides"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|tier| {
            let above = tier.get("min_prompt_tokens")?;
            if ["utc_start", "utc_end", "utc_days"]
                .iter()
                .any(|k| tier.get(k).is_some())
            {
                return None;
            }
            let mut cost = json!({"inputTokensAbove": above});
            for (key, price) in FIELDS {
                cost[key] = per_million(&tier[price], &base[key]);
            }
            Some(cost)
        })
        .collect();
    if !tiers.is_empty() {
        base["tiers"] = tiers.into();
    }
    base
}

fn per_million(price: &Value, fallback: &Value) -> Value {
    static PREFIX: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"\A[+-]?(?:Infinity|(?:[0-9]+\.?[0-9]*|\.[0-9]+)(?:[eE][+-]?[0-9]+)?)")
            .expect("valid numeric regex")
    });
    let v = price.as_f64().or_else(|| {
        PREFIX
            .find(price.as_str()?.trim_start())?
            .as_str()
            .parse::<f64>()
            .ok()
    });
    match v {
        Some(v) if v >= 0.0 => format!("{:.6}", v * 1_000_000.0)
            .parse::<f64>()
            .ok()
            .and_then(serde_json::Number::from_f64)
            .map_or(Value::Null, Value::Number),
        _ => fallback.clone(),
    }
}
