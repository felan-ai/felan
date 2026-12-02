use serde_json::{Value, json};
use url::Url;

use crate::{Error, Flow, Response, Result, form};

mod anthropic;
mod chatgpt;
mod codex;

const JSON_HEADERS: &[(&str, &str)] = &[("Content-Type", "application/json")];
const FORM_HEADERS: &[(&str, &str)] = &[("Content-Type", "application/x-www-form-urlencoded")];

pub(crate) async fn login(id: &str, f: &Flow<'_>) -> Result<Value> {
    match id {
        "anthropic" => anthropic::login(f).await,
        "openai-codex" => codex::login(f).await,
        "openai" => chatgpt::login(f).await,
        _ => Err(Error::msg(format!("Unknown OAuth provider: {id}"))),
    }
}

pub(crate) async fn refresh(id: &str, f: &Flow<'_>, credential: &Value) -> Result<Value> {
    match id {
        "anthropic" => anthropic::refresh(f, refresh_token(credential)?).await,
        "openai-codex" => codex::refresh(f, refresh_token(credential)?).await,
        "openai" => chatgpt::refresh(f, credential).await,
        _ => Err(Error::msg(format!("Unknown OAuth provider: {id}"))),
    }
}

fn refresh_token(credential: &Value) -> Result<&str> {
    nonempty_string(&credential["refresh"]).ok_or_else(|| Error::msg("Missing OAuth refresh token"))
}

fn nonempty_string(value: &Value) -> Option<&str> {
    value.as_str().filter(|value| !value.is_empty())
}

fn js_whitespace(ch: char) -> bool {
    matches!(ch, '\u{9}'..='\u{d}' | ' ' | '\u{a0}' | '\u{1680}' | '\u{2000}'..='\u{200a}' | '\u{2028}' | '\u{2029}' | '\u{202f}' | '\u{205f}' | '\u{3000}' | '\u{feff}')
}

fn js_trim(value: &str) -> &str {
    value.trim_matches(js_whitespace)
}

fn numeric_string(value: &str) -> Option<f64> {
    let value = js_trim(value);
    if value.is_empty() {
        return Some(0.0);
    }
    let (radix, digits) = if let Some(digits) = value
        .strip_prefix("0x")
        .or_else(|| value.strip_prefix("0X"))
    {
        (16, digits)
    } else if let Some(digits) = value
        .strip_prefix("0o")
        .or_else(|| value.strip_prefix("0O"))
    {
        (8, digits)
    } else if let Some(digits) = value
        .strip_prefix("0b")
        .or_else(|| value.strip_prefix("0B"))
    {
        (2, digits)
    } else {
        return value.parse().ok();
    };
    if digits.is_empty() {
        return None;
    }
    digits.chars().try_fold(0.0, |number, digit| {
        Some(number * f64::from(radix) + f64::from(digit.to_digit(radix)?))
    })
}

fn json_number(number: f64) -> Value {
    if number.fract() == 0.0 && number >= i64::MIN as f64 && number < i64::MAX as f64 {
        json!(number as i64)
    } else {
        json!(number)
    }
}

fn query_param(url: &Url, name: &str) -> Option<String> {
    url.query_pairs()
        .find_map(|(key, value)| (key == name).then(|| value.into_owned()))
}

fn authorization_input(input: &str) -> (Option<String>, Option<String>) {
    let input = js_trim(input);
    if input.is_empty() {
        return (None, None);
    }
    if let Ok(url) = Url::parse(input) {
        return (query_param(&url, "code"), query_param(&url, "state"));
    }
    if input.contains('#') {
        let mut fields = input.split('#');
        return (
            fields.next().map(str::to_owned),
            fields.next().map(str::to_owned),
        );
    }
    if input.contains("code=") {
        let fields = input.strip_prefix('?').unwrap_or(input);
        let param = |name| {
            url::form_urlencoded::parse(fields.as_bytes())
                .find_map(|(key, value)| (key == name).then(|| value.into_owned()))
        };
        return (param("code"), param("state"));
    }
    (Some(input.into()), None)
}

async fn select_method(f: &Flow<'_>, provider: &str, id: &str, label: &str) -> Result<String> {
    f.prompt(json!({
        "type": "select",
        "message": format!("Select {provider} login method:"),
        "options": [
            { "id": "browser", "label": "Browser login (default)" },
            { "id": id, "label": label },
        ],
    }))
    .await
}

async fn prepare_optional(f: &Flow<'_>, uri: &str) -> Result<Option<String>> {
    match f.prepare_callback(uri).await {
        Ok(bound) => Ok(Some(bound)),
        Err(error) if error.to_string() == "Login cancelled" => Err(error),
        Err(_) => Ok(None),
    }
}

async fn manual_or_callback(
    f: &Flow<'_>,
    redirect_uri: &str,
    state: &str,
    listening: bool,
) -> Result<String> {
    let prompt = json!({
        "type": "manual_code",
        "message": "Complete login in your browser, or paste the authorization code / redirect URL here:",
        "placeholder": redirect_uri,
    });
    if listening {
        f.callback(redirect_uri, state, prompt).await
    } else {
        f.prompt(prompt).await
    }
}

async fn exchanging_code(f: &Flow<'_>) -> Result<()> {
    f.notify(
        json!({ "type": "progress", "message": "Exchanging authorization code for tokens..." }),
    )
    .await
}

async fn post_json(
    f: &Flow<'_>,
    url: &str,
    headers: &[(&str, &str)],
    body: Value,
) -> Result<Response> {
    f.request("POST", url, headers, Some(felan_json::to_string(&body)))
        .await
}

async fn post_form(
    f: &Flow<'_>,
    url: &str,
    headers: &[(&str, &str)],
    fields: &[(&str, &str)],
) -> Result<Response> {
    f.request("POST", url, headers, Some(form(fields))).await
}

fn status_text(status: u16) -> &'static str {
    reqwest::StatusCode::from_u16(status)
        .ok()
        .and_then(|code| code.canonical_reason())
        .unwrap_or("")
}
