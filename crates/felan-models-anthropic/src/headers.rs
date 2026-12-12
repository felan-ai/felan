use felan_models::{ContentBlock, Context, InputContent, Message, Model, StreamOptions};
use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use serde_json::Value;

pub(crate) fn has_auth(o: &StreamOptions) -> bool {
    o.api_key.as_ref().is_some_and(|k| !k.is_empty())
        || o.headers.iter().any(|(name, value)| {
            matches!(
                name.to_ascii_lowercase().as_str(),
                "authorization" | "x-api-key" | "cf-aig-authorization"
            ) && value.as_ref().is_some_and(|v| !v.trim().is_empty())
        })
}

pub(crate) fn check_auth(m: &Model, o: &StreamOptions) -> Result<(), String> {
    if has_auth(o) {
        Ok(())
    } else {
        Err(format!("No API key for provider: {}", m.provider))
    }
}

fn set(headers: &mut HeaderMap, name: &str, value: Option<&str>) -> Result<(), String> {
    let name =
        HeaderName::from_bytes(name.as_bytes()).map_err(|_| "Invalid request header name")?;
    if let Some(value) = value {
        let mut v = HeaderValue::from_str(value.trim())
            .map_err(|_| format!("Invalid value for header {name}"))?;
        if matches!(
            name.as_str(),
            "authorization" | "x-api-key" | "cf-aig-authorization"
        ) {
            v.set_sensitive(true);
        }
        headers.insert(name, v);
    } else {
        headers.remove(name);
    }
    Ok(())
}
fn attribution(h: &mut HeaderMap, m: &Model, a: &Value) -> Result<(), String> {
    let Some(name) = a["name"].as_str() else {
        return Ok(());
    };
    let url = reqwest::Url::parse(&m.base_url).ok();
    let host = url.as_ref().and_then(reqwest::Url::host_str);
    if m.provider == "openrouter" || m.base_url.contains("openrouter.ai") {
        set(h, "http-referer", a["url"].as_str())?;
        set(h, "x-openrouter-title", Some(name))?;
        if let Some(cats) = a["categories"].as_array().filter(|v| !v.is_empty()) {
            set(
                h,
                "x-openrouter-categories",
                Some(
                    &cats
                        .iter()
                        .filter_map(Value::as_str)
                        .collect::<Vec<_>>()
                        .join(","),
                ),
            )?;
        }
    } else if m.provider == "nvidia" || host == Some("integrate.api.nvidia.com") {
        let mut chars = name.chars();
        let title = chars
            .next()
            .map(|c| c.to_uppercase().collect::<String>() + chars.as_str())
            .unwrap_or_default();
        set(h, "x-billing-invoke-origin", Some(&title))?;
    } else if matches!(m.provider.as_str(), "opencode" | "opencode-go")
        || host == Some("opencode.ai")
    {
        set(h, "x-opencode-client", Some(name))?;
    }
    Ok(())
}
fn copilot(h: &mut HeaderMap, m: &Model, ctx: &Context) -> Result<(), String> {
    let native_system = crate::flag(m, "supportsMidConvoSystemMessages", false);
    let last = ctx
        .messages
        .iter()
        .rev()
        .find(|msg| native_system || !matches!(msg, Message::System(_)));
    let has_system = !ctx.messages.is_empty()
        || ctx.system_prompt.as_ref().is_some_and(|s| !s.is_empty())
        || ctx.tools.as_ref().is_some_and(|v| !v.is_empty());
    let agent = last.map_or(has_system, |msg| !matches!(msg, Message::User(_)));
    set(h, "x-initiator", Some(if agent { "agent" } else { "user" }))?;
    set(h, "openai-intent", Some("conversation-edits"))?;
    if ctx.messages.iter().any(|m| {
        let blocks = match m {
            Message::User(u) => match &u.content {
                InputContent::Blocks(bs) => bs,
                _ => return false,
            },
            Message::ToolResult(r) => &r.content,
            _ => return false,
        };
        blocks
            .iter()
            .any(|b| matches!(b, ContentBlock::Image { .. }))
    }) {
        set(h, "copilot-vision-request", Some("true"))?;
    }
    Ok(())
}
pub(crate) fn headers(
    m: &Model,
    ctx: &Context,
    o: &StreamOptions,
    oauth: bool,
    federated: bool,
) -> Result<HeaderMap, String> {
    let (os, platform) = match std::env::consts::OS {
        "macos" => ("MacOS", "darwin"),
        "windows" => ("Windows", "win32"),
        "linux" => ("Linux", "linux"),
        s => (s, s),
    };
    let arch = match std::env::consts::ARCH {
        "aarch64" => "arm64",
        "x86_64" => "x64",
        "x86" => "x32",
        s => s,
    };
    let identity = &o.identity["userAgent"];
    let version = o.identity["version"].as_str().unwrap_or("1.10.0");
    let agent = if oauth {
        "claude-cli/2.1.322".into()
    } else if identity == "short" {
        "pi".into()
    } else if let Some(custom) = identity["custom"].as_str() {
        custom.to_owned()
    } else {
        format!("pi/{version} ({platform}; node/v22.23.4; {arch})")
    };
    let mut h = HeaderMap::new();
    for (name, value) in [
        ("connection", "keep-alive"),
        ("x-stainless-retry-count", "0"),
        ("x-stainless-lang", "js"),
        ("x-stainless-package-version", "0.129.0"),
        ("x-stainless-os", os),
        ("x-stainless-arch", arch),
        ("x-stainless-runtime", "node"),
        ("x-stainless-runtime-version", "v22.23.4"),
        ("anthropic-version", "2023-06-01"),
        ("user-agent", &agent),
        ("accept", "application/json"),
        ("anthropic-dangerous-direct-browser-access", "true"),
        ("accept-language", "*"),
        ("sec-fetch-mode", "cors"),
        (
            "accept-encoding",
            if m.base_url.starts_with("https:") {
                "br, gzip, deflate"
            } else {
                "gzip, deflate"
            },
        ),
    ] {
        set(&mut h, name, Some(value))?;
    }
    set(
        &mut h,
        "x-stainless-timeout",
        Some(&(o.timeout_ms.unwrap_or(600000) / 1000).to_string()),
    )?;
    if !federated && let Some(k) = &o.api_key {
        if oauth || m.provider == "github-copilot" {
            set(&mut h, "authorization", Some(&format!("Bearer {k}")))?;
        } else {
            set(&mut h, "x-api-key", Some(k))?;
        }
    }
    if oauth {
        set(&mut h, "x-app", Some("cli"))?;
    } else {
        attribution(&mut h, m, &o.identity["attribution"])?;
    }
    if !oauth && m.provider != "github-copilot" {
        let router = m.provider == "openrouter" || m.base_url.contains("openrouter.ai");
        if crate::flag(m, "sendSessionAffinityHeaders", router)
            && let Some(sid) = crate::cache_session(o).filter(|s| !s.is_empty())
        {
            let format = m
                .compat
                .as_ref()
                .and_then(|c| c.get("sessionAffinityFormat"))
                .and_then(Value::as_str);
            let name = if format.map_or(router, |s| s == "openrouter") {
                "x-session-id"
            } else {
                "x-session-affinity"
            };
            set(&mut h, name, Some(sid))?;
        }
    }
    for (k, v) in m.headers.iter().flatten() {
        set(&mut h, k, Some(v))?;
    }
    if m.provider == "github-copilot" {
        copilot(&mut h, m, ctx)?;
    }
    for (k, v) in &o.headers {
        set(&mut h, k, v.as_deref())?;
    }
    if !federated
        && !["x-api-key", "authorization"].iter().any(|k| {
            h.get(*k).is_some_and(|v| !v.is_empty())
                || o.headers
                    .iter()
                    .any(|(name, v)| name.eq_ignore_ascii_case(k) && v.is_none())
        })
    {
        return Err("Could not resolve authentication method. Expected one of apiKey, authToken, credentials, config, or profile to be set. Or for one of the \"X-Api-Key\" or \"Authorization\" headers to be explicitly omitted".into());
    }
    if !h.contains_key("accept") {
        set(&mut h, "accept", Some("*/*"))?;
    }
    set(&mut h, "content-type", Some("application/json"))?;
    Ok(h)
}
pub(crate) fn sdk_body(h: &mut HeaderMap, mut body: Value) -> Result<String, String> {
    let obj = body
        .as_object_mut()
        .ok_or("Expected an object for the Anthropic request body")?;
    if let Some(betas) = obj.shift_remove("betas").filter(|v| !v.is_null()) {
        let header = if let Some(values) = betas.as_array() {
            values
                .iter()
                .filter_map(Value::as_str)
                .collect::<Vec<_>>()
                .join(",")
        } else {
            betas.as_str().unwrap_or_default().into()
        };
        set(h, "anthropic-beta", Some(&header))?;
    }
    for (k, header) in [
        ("workspace_id", "anthropic-workspace-id"),
        ("user_profile_id", "anthropic-user-profile-id"),
    ] {
        if let Some(v) = obj.shift_remove(k)
            && let Some(s) = v.as_str()
        {
            set(h, header, Some(s))?;
        }
    }
    if obj.get("output_format").is_some_and(|v| !v.is_null()) {
        if obj
            .get("output_config")
            .is_some_and(|v| !v["format"].is_null())
        {
            return Err("Both output_format and output_config.format were provided. Please use only output_config.format (output_format is deprecated).".into());
        }
        if let Some(format) = obj.shift_remove("output_format") {
            let config = obj
                .entry("output_config")
                .or_insert_with(|| serde_json::json!({}));
            if !config.is_object() {
                return Err("Expected an object for output_config".into());
            }
            config["format"] = format;
        }
    }
    felan_json::order_keys(&mut body);
    Ok(felan_json::to_string(&body))
}
