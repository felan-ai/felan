use std::collections::HashSet;

use super::{
    DEVICE_GRANT, Device, Error, Flow, Poll, Response, Result, Url, Value, form, json, json_number,
    poll_device, text_suffix, timed_request, trusted_http_url,
};

const CLIENT_ID: &str = "Iv1.b507a08c87ecfe98";
const USER_AGENT: &str = "GitHubCopilotChat/0.35.0";
const EDITOR_HEADERS: [(&str, &str); 4] = [
    ("User-Agent", USER_AGENT),
    ("Editor-Version", "vscode/1.107.0"),
    ("Editor-Plugin-Version", "copilot-chat/0.35.0"),
    ("Copilot-Integration-Id", "vscode-chat"),
];
const FORM_HEADERS: &[(&str, &str)] = &[
    ("Accept", "application/json"),
    ("Content-Type", "application/x-www-form-urlencoded"),
    ("User-Agent", USER_AGENT),
];
const INDIVIDUAL_BASE_URL: &str = "https://api.individual.githubcopilot.com";
const RETRY_BUDGET_MS: i64 = 5000;

fn normalize_domain(input: &str) -> Option<String> {
    let input = input.trim();
    let url = if input.contains("://") {
        Url::parse(input)
    } else {
        Url::parse(&format!("https://{input}"))
    }
    .ok()?;
    url.host_str().map(str::to_owned)
}

pub(crate) fn copilot_base_url(access: &str, enterprise_domain: Option<&str>) -> String {
    let proxy_host = access
        .match_indices("proxy-ep=")
        .map(|(index, prefix)| &access[index + prefix.len()..])
        .map(|suffix| suffix.split(';').next().unwrap_or_default())
        .find(|host| !host.is_empty());
    if let Some(host) = proxy_host {
        return match host.strip_prefix("proxy.") {
            Some(suffix) => format!("https://api.{suffix}"),
            None => format!("https://{host}"),
        };
    }
    match enterprise_domain.and_then(normalize_domain) {
        Some(domain) => format!("https://copilot-api.{domain}"),
        None => INDIVIDUAL_BASE_URL.to_owned(),
    }
}

fn http_error(response: &Response) -> Error {
    let reason = reqwest::StatusCode::from_u16(response.status)
        .ok()
        .and_then(|status| status.canonical_reason())
        .unwrap_or_default();
    Error::msg(format!("{} {reason}: {}", response.status, response.body))
}

fn checked_json(response: &Response) -> Result<Value> {
    if !response.ok() {
        return Err(http_error(response));
    }
    response.json()
}

fn device_authorization(value: &Value) -> Result<Device<'_>> {
    if !value.is_object() && !value.is_array() {
        return Err(Error::msg("Invalid device code response"));
    }
    let invalid_fields = || Error::msg("Invalid device code response fields");
    let code = value["device_code"].as_str().ok_or_else(invalid_fields)?;
    let user_code = value["user_code"].as_str().ok_or_else(invalid_fields)?;
    if !value["verification_uri"].is_string() {
        return Err(invalid_fields());
    }
    let interval = value
        .get("interval")
        .map(|interval| interval.as_f64().ok_or_else(invalid_fields))
        .transpose()?;
    let expires_in = value["expires_in"].as_f64().ok_or_else(invalid_fields)?;
    let verification_uri = trusted_http_url(&value["verification_uri"])
        .ok_or_else(|| Error::msg("Untrusted verification_uri in device code response"))?;
    Ok(Device {
        code,
        user_code,
        verification_uri,
        interval,
        expires_in: Some(expires_in),
    })
}

struct Token {
    access: String,
    expires: f64,
}

fn authorized_headers<'a>(
    authorization: &'a str,
    accept: (&'a str, &'a str),
) -> [(&'a str, &'a str); 6] {
    [
        accept,
        ("Authorization", authorization),
        EDITOR_HEADERS[0],
        EDITOR_HEADERS[1],
        EDITOR_HEADERS[2],
        EDITOR_HEADERS[3],
    ]
}

async fn exchange(f: &Flow<'_>, refresh: &str, enterprise_domain: Option<&str>) -> Result<Token> {
    let domain = enterprise_domain.unwrap_or("github.com");
    let token_url = format!("https://api.{domain}/copilot_internal/v2/token");
    let authorization = format!("Bearer {refresh}");
    let headers = authorized_headers(&authorization, ("Accept", "application/json"));
    let response = f.request("GET", &token_url, &headers, None).await?;
    let value = checked_json(&response)?;
    if !value.is_object() && !value.is_array() {
        return Err(Error::msg("Invalid Copilot token response"));
    }
    let invalid_fields = || Error::msg("Invalid Copilot token response fields");
    let access = value["token"].as_str().ok_or_else(invalid_fields)?;
    let expires = value["expires_at"].as_f64().ok_or_else(invalid_fields)? * 1000.0 - 300_000.0;
    Ok(Token {
        access: access.to_owned(),
        expires,
    })
}

struct Models {
    available: Vec<String>,
    classifiers: Vec<String>,
    policies: Vec<String>,
}

fn parse_models(value: &Value, allow_policy_fallback: bool) -> Result<Models> {
    let data = value["data"]
        .as_array()
        .ok_or_else(|| Error::msg("Invalid Copilot models response"))?;
    let mut available = Vec::new();
    let mut classifiers = Vec::new();
    let mut enabled = Vec::new();
    let mut policies = Vec::new();
    for model in data {
        let Some(id) = model["id"].as_str() else {
            continue;
        };
        let capabilities = &model["capabilities"];
        if capabilities["supports"]["tool_calls"].as_bool() == Some(false) {
            continue;
        }
        let policy = model["policy"]["state"].as_str();
        let picker_enabled = model["model_picker_enabled"].as_bool() == Some(true);
        if policy != Some("disabled") {
            if capabilities["type"] == "decisions" {
                classifiers.push(id.to_owned());
            }
            if picker_enabled {
                available.push(id.to_owned());
            }
        }
        if allow_policy_fallback && policy == Some("enabled") {
            enabled.push(id);
        }
        if policy == Some("unconfigured") && known_chat_model(id) {
            policies.push((id, picker_enabled));
        }
    }
    let policy_fallback = allow_policy_fallback && available.is_empty();
    if policy_fallback {
        available.extend(enabled.into_iter().map(str::to_owned));
    }
    Ok(Models {
        available,
        classifiers,
        policies: policies
            .into_iter()
            .filter(|(_, picker_enabled)| policy_fallback || *picker_enabled)
            .map(|(id, _)| id.to_owned())
            .collect(),
    })
}

fn known_chat_model(id: &str) -> bool {
    matches!(
        id,
        "claude-fable-5"
            | "claude-fable-5.1"
            | "claude-fable-5.2"
            | "claude-haiku-4.5"
            | "claude-haiku-5.5"
            | "claude-opus-4.8"
            | "claude-opus-5.5"
            | "claude-sonnet-4.6"
            | "claude-sonnet-5"
            | "claude-sonnet-5.5"
            | "gemini-3.8-flash"
            | "gemini-4-argon"
            | "gemini-4-carbon"
            | "gemini-4-hydrogen"
            | "gemini-4-neon"
            | "kimi-k3"
            | "gpt-5.3-codex"
            | "gpt-5.4-nano"
            | "gpt-5.6-luna"
            | "gpt-5.6-sol"
            | "gpt-6-astra"
            | "gpt-6-luna"
            | "gpt-6-sol"
            | "gpt-6.1-sol"
            | "gpt-6.1-terra"
            | "gpt-6.2-astra"
            | "gpt-6.2-sol"
            | "grok-4.5"
            | "grok-4.6"
            | "grok-4.7"
            | "mai-code-1.1-flash"
            | "mai-code-2"
            | "mai-code-2-flash"
    )
}

async fn fetch_retry(
    f: &Flow<'_>,
    method: &str,
    url: &str,
    headers: &[(&str, &str)],
    body: Option<&str>,
    retry: bool,
) -> Result<Response> {
    let deadline = f.now() + RETRY_BUDGET_MS;
    let max_retries = if retry { 2 } else { 0 };
    let mut attempt = 0;
    loop {
        let time_left = if retry {
            deadline - f.now()
        } else {
            RETRY_BUDGET_MS
        };
        if time_left <= 0 {
            return Err(Error::msg("The operation was aborted due to timeout"));
        }
        let response = timed_request(
            f,
            time_left as u64,
            method,
            url,
            headers,
            body.map(str::to_owned),
        )
        .await?;
        if response.status != 429 || attempt == max_retries {
            return Ok(response);
        }
        let now = f.now();
        let delay = match response
            .header("retry-after")
            .filter(|header| !header.is_empty())
        {
            Some(header) => retry_after_ms(header, now),
            None => Some((500 << attempt) as f64),
        };
        let Some(delay) = delay.filter(|delay| *delay < (deadline - now) as f64) else {
            return Ok(response);
        };
        f.sleep(delay as u64).await;
        attempt += 1;
    }
}

fn retry_after_ms(header: &str, now: i64) -> Option<f64> {
    let delay = match parse_float_prefix(header) {
        Some(seconds) => seconds * 1000.0,
        None => (crate::http_date_ms(header)? as i128 - i128::from(now)) as f64,
    };
    delay.is_finite().then_some(delay.max(0.0))
}

fn parse_float_prefix(input: &str) -> Option<f64> {
    let input = input.trim_start();
    let unsigned = input.strip_prefix(['+', '-']).unwrap_or(input);
    let sign_len = input.len() - unsigned.len();
    let digits = |s: &str| s.bytes().take_while(u8::is_ascii_digit).count();
    let int_len = digits(unsigned);
    let fraction = unsigned[int_len..].strip_prefix('.');
    let frac_len = fraction.map_or(0, digits);
    if int_len + frac_len == 0 {
        return None;
    }
    let mantissa_len = int_len + usize::from(fraction.is_some()) + frac_len;
    let exponent = unsigned[mantissa_len..].strip_prefix(['e', 'E']);
    let exponent_len = exponent.map_or(0, |exp| {
        let unsigned_exp = exp.strip_prefix(['+', '-']).unwrap_or(exp);
        let exp_digits = digits(unsigned_exp);
        if exp_digits == 0 {
            0
        } else {
            1 + exp.len() - unsigned_exp.len() + exp_digits
        }
    });
    input[..sign_len + mantissa_len + exponent_len].parse().ok()
}

async fn fetch_models(f: &Flow<'_>, access: &str, base_url: &str, retry: bool) -> Result<Models> {
    let authorization = format!("Bearer {access}");
    let mut headers = authorized_headers(&authorization, ("Accept", "application/json")).to_vec();
    headers.push(("X-GitHub-Api-Version", "2026-06-01"));
    let url = format!("{base_url}/models");
    let response = fetch_retry(f, "GET", &url, &headers, None, retry).await?;
    parse_models(&checked_json(&response)?, base_url == INDIVIDUAL_BASE_URL)
}

async fn enable_models(
    f: &Flow<'_>,
    access: &str,
    base_url: &str,
    models: Vec<String>,
) -> Vec<String> {
    let authorization = format!("Bearer {access}");
    let mut headers =
        authorized_headers(&authorization, ("Content-Type", "application/json")).to_vec();
    headers.extend([
        ("openai-intent", "chat-policy"),
        ("x-interaction-type", "chat-policy"),
    ]);
    let mut enabled = Vec::new();
    for model in models {
        let url = format!("{base_url}/models/{model}/policy");
        let result = fetch_retry(
            f,
            "POST",
            &url,
            &headers,
            Some(r#"{"state":"enabled"}"#),
            true,
        )
        .await;
        match result {
            Ok(response) if response.status == 429 => break,
            Ok(response) if response.ok() => enabled.push(model),
            _ => {}
        }
    }
    enabled
}

fn credentials(
    token: Token,
    refresh: &str,
    enterprise_domain: Option<&str>,
    models: Models,
) -> Value {
    let mut credential = json!({
        "type": "oauth",
        "refresh": refresh,
        "access": token.access,
        "expires": json_number(token.expires),
    });
    if let Some(domain) = enterprise_domain {
        credential["enterpriseUrl"] = json!(domain);
    }
    credential["availableModelIds"] = json!(models.available);
    credential["availableClassifierModelIds"] = json!(models.classifiers);
    credential
}

pub(super) async fn login(f: &Flow<'_>) -> Result<Value> {
    let input = f
        .prompt(json!({
            "type": "text",
            "message": "GitHub Enterprise URL/domain (blank for github.com)",
            "placeholder": "company.ghe.com",
        }))
        .await?;
    let enterprise_domain = normalize_domain(&input);
    if !input.trim().is_empty() && enterprise_domain.is_none() {
        return Err(Error::msg("Invalid GitHub Enterprise URL/domain"));
    }
    let enterprise_domain = enterprise_domain.as_deref();
    let domain = enterprise_domain.unwrap_or("github.com");
    let response = f
        .request(
            "POST",
            &format!("https://{domain}/login/device/code"),
            FORM_HEADERS,
            Some(form(&[("client_id", CLIENT_ID), ("scope", "read:user")])),
        )
        .await?;
    let value = checked_json(&response)?;
    let device = device_authorization(&value)?;
    device.notify(f).await?;

    let oauth_url = format!("https://{domain}/login/oauth/access_token");
    let refresh_token = poll_device(f, &device, || async {
        let response = f
            .request(
                "POST",
                &oauth_url,
                FORM_HEADERS,
                Some(form(&[
                    ("client_id", CLIENT_ID),
                    ("device_code", device.code),
                    ("grant_type", DEVICE_GRANT),
                ])),
            )
            .await?;
        let value = checked_json(&response)?;
        if let Some(access) = value["access_token"].as_str() {
            return Ok(Poll::Complete(access.to_owned()));
        }
        match value["error"].as_str() {
            Some("authorization_pending") => Ok(Poll::Pending),
            Some("slow_down") => Ok(Poll::SlowDown(value["interval"].as_f64())),
            Some(error) => Err(Error::msg(format!(
                "Device flow failed: {error}{}",
                text_suffix(value["error_description"].as_str().unwrap_or_default())
            ))),
            None => Err(Error::msg("Invalid device token response")),
        }
    })
    .await?;

    let token = exchange(f, &refresh_token, enterprise_domain).await?;
    let base_url = copilot_base_url(&token.access, enterprise_domain);
    let mut models = fetch_models(f, &token.access, &base_url, true).await?;
    if !models.policies.is_empty() {
        f.notify(json!({"type": "progress", "message": "Enabling models..."}))
            .await?;
        let policies = std::mem::take(&mut models.policies);
        models
            .available
            .extend(enable_models(f, &token.access, &base_url, policies).await);
    }
    let mut seen = HashSet::new();
    models.available.retain(|id| seen.insert(id.clone()));
    Ok(credentials(
        token,
        &refresh_token,
        enterprise_domain,
        models,
    ))
}

pub(super) async fn refresh(
    f: &Flow<'_>,
    refresh_token: &str,
    credential: &Value,
) -> Result<Value> {
    let enterprise_domain = credential["enterpriseUrl"]
        .as_str()
        .and_then(normalize_domain);
    let enterprise_domain = enterprise_domain.as_deref();
    let token = exchange(f, refresh_token, enterprise_domain).await?;
    let base_url = copilot_base_url(&token.access, enterprise_domain);
    let models = fetch_models(f, &token.access, &base_url, false).await?;
    Ok(credentials(token, refresh_token, enterprise_domain, models))
}
