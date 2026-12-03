use crate::{Model, StreamOptions};
use reqwest::header::{HeaderMap, HeaderName, HeaderValue};

pub fn set_request_header(
    headers: &mut HeaderMap,
    name: &str,
    value: Option<&str>,
) -> Result<(), String> {
    let name =
        HeaderName::from_bytes(name.as_bytes()).map_err(|_| "Invalid request header name")?;
    if let Some(value) = value {
        let mut value = HeaderValue::from_str(value.trim())
            .map_err(|_| format!("Invalid value for header {name}"))?;
        value.set_sensitive(matches!(
            name.as_str(),
            "authorization"
                | "api-key"
                | "x-api-key"
                | "chatgpt-account-id"
                | "cf-aig-authorization"
        ));
        headers.insert(name, value);
    } else {
        headers.remove(name);
    }
    Ok(())
}

pub async fn apply_request_headers(
    model: &Model,
    options: &StreamOptions,
    headers: HeaderMap,
) -> Result<HeaderMap, String> {
    let Some(hook) = &options.on_headers else {
        return Ok(headers);
    };
    let input = headers
        .iter()
        .map(|(name, value)| {
            (
                name.to_string(),
                Some(String::from_utf8_lossy(value.as_bytes()).into_owned()),
            )
        })
        .collect();
    let mut headers = HeaderMap::with_capacity(headers.len());
    for (name, value) in hook(input, model.clone()).await? {
        set_request_header(&mut headers, &name, value.as_deref())?;
    }
    Ok(headers)
}
