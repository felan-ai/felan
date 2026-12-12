use crate::ResponsesOptions;
use base64::{
    Engine as _,
    engine::general_purpose::{STANDARD, STANDARD_NO_PAD},
};
use felan_models::{ContentBlock, Context, InputContent, Message, Model};
use reqwest::{
    Url,
    header::{HeaderMap, HeaderName, HeaderValue},
};
use serde_json::Value;

pub(crate) const OPENAI: &str = "openai-responses";
pub(crate) const AZURE: &str = "azure-openai-responses";
pub(crate) const CODEX: &str = "openai-codex-responses";

pub(crate) fn credential<'a>(m: &Model, o: &'a ResponsesOptions) -> Result<&'a str, String> {
    if let Some(k) = o.api_key.as_deref().filter(|s| !s.is_empty()) {
        return Ok(k);
    }
    if m.api == OPENAI
        && o.headers.iter().any(|(k, v)| {
            matches!(
                k.to_ascii_lowercase().as_str(),
                "authorization" | "cf-aig-authorization"
            ) && v.as_deref().is_some_and(|s| !s.trim().is_empty())
        })
    {
        return Ok("unused");
    }
    Err(format!("No API key for provider: {}", m.provider))
}

pub(crate) fn account_id(token: &str) -> Result<String, String> {
    let decode = || {
        let mut parts = token.split('.');
        parts.next()?;
        let payload = parts.next()?;
        parts.next()?;
        if parts.next().is_some() {
            return None;
        }
        let bytes = STANDARD
            .decode(payload)
            .or_else(|_| STANDARD_NO_PAD.decode(payload))
            .ok()?;
        let claims = felan_json::parse(std::str::from_utf8(&bytes).ok()?).ok()?;
        Some(
            claims["https://api.openai.com/auth"]["chatgpt_account_id"]
                .as_str()?
                .to_owned(),
        )
    };
    decode()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "Failed to extract accountId from token".into())
}

fn env(o: &ResponsesOptions, k: &str) -> Option<String> {
    o.env
        .get(k)
        .filter(|s| !s.is_empty())
        .cloned()
        .or_else(|| std::env::var(k).ok().filter(|s| !s.is_empty()))
}
pub(crate) fn deployment(m: &Model, o: &ResponsesOptions) -> String {
    if m.api == AZURE {
        if let Some(name) = o.azure_deployment_name.as_ref().filter(|s| !s.is_empty()) {
            return name.clone();
        }
        if let Some(mapping) = env(o, "AZURE_OPENAI_DEPLOYMENT_NAME_MAP") {
            for entry in mapping.split(',').rev() {
                let mut fields = entry.trim().split('=');
                if fields.next().is_some_and(|v| v.trim() == m.id)
                    && let Some(v) = fields.next().map(str::trim).filter(|s| !s.is_empty())
                {
                    return v.to_owned();
                }
            }
        }
    }
    m.id.clone()
}

fn azure_url(m: &Model, o: &ResponsesOptions) -> Result<Url, String> {
    const MISSING: &str = "Azure OpenAI base URL is required. Set AZURE_OPENAI_BASE_URL or AZURE_OPENAI_RESOURCE_NAME, or pass azureBaseUrl, azureResourceName, or model.baseUrl.";
    let configured = o
        .azure_base_url
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .or_else(|| {
            env(o, "AZURE_OPENAI_BASE_URL")
                .map(|s| s.trim().to_owned())
                .filter(|s| !s.is_empty())
        });
    let raw = if let Some(base) = configured {
        base
    } else if let Some(name) = o
        .azure_resource_name
        .clone()
        .filter(|s| !s.is_empty())
        .or_else(|| env(o, "AZURE_OPENAI_RESOURCE_NAME"))
    {
        if !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') {
            return Err("Invalid Azure OpenAI resource name".into());
        }
        format!("https://{name}.openai.azure.com/openai/v1")
    } else if m.base_url.is_empty() {
        return Err(MISSING.into());
    } else {
        m.base_url.clone()
    };
    let mut url = Url::parse(raw.trim().trim_end_matches('/'))
        .map_err(|_| format!("Invalid Azure OpenAI base URL: {raw}"))?;
    if url.host_str().is_some_and(|h| {
        [
            ".openai.azure.com",
            ".cognitiveservices.azure.com",
            ".ai.azure.com",
        ]
        .iter()
        .any(|s| h.ends_with(s))
    }) && matches!(
        url.path().trim_end_matches('/'),
        "" | "/openai" | "/openai/v1/responses"
    ) {
        url.set_path("/openai/v1");
        url.set_query(None);
    }
    Ok(url)
}
pub(crate) fn url(m: &Model, o: &ResponsesOptions) -> Result<Url, String> {
    if m.api == CODEX {
        let base = if m.base_url.trim().is_empty() {
            "https://chatgpt.com/backend-api"
        } else {
            m.base_url.trim_end_matches('/')
        };
        let suffix = if base.ends_with("/codex/responses") {
            ""
        } else if base.ends_with("/codex") {
            "/responses"
        } else {
            "/codex/responses"
        };
        return Url::parse(&format!("{base}{suffix}")).map_err(|e| e.to_string());
    }
    let mut url = if m.api == AZURE {
        azure_url(m, o)?
    } else {
        Url::parse(&m.base_url).map_err(|e| e.to_string())?
    };
    url.path_segments_mut()
        .map_err(|_| "Invalid base URL")?
        .pop_if_empty()
        .push("responses");
    if m.api == AZURE {
        let version = o
            .azure_api_version
            .clone()
            .filter(|s| !s.is_empty())
            .or_else(|| env(o, "AZURE_OPENAI_API_VERSION"))
            .unwrap_or_else(|| "v1".into());
        let others: Vec<_> = url
            .query_pairs()
            .filter(|(k, _)| k != "api-version")
            .map(|(k, v)| (k.into_owned(), v.into_owned()))
            .collect();
        url.query_pairs_mut()
            .clear()
            .extend_pairs(others)
            .append_pair("api-version", &version);
    }
    Ok(url)
}

fn platform() -> (&'static str, &'static str, &'static str) {
    let (os, platform) = match std::env::consts::OS {
        "macos" => ("MacOS", "darwin"),
        "windows" => ("Windows", "win32"),
        "linux" => ("Linux", "linux"),
        s => (s, s),
    };
    (
        os,
        platform,
        match std::env::consts::ARCH {
            "aarch64" => "arm64",
            "x86_64" => "x64",
            "x86" => "x32",
            s => s,
        },
    )
}
fn set(h: &mut HeaderMap, name: &str, v: Option<&str>) -> Result<(), String> {
    let name =
        HeaderName::from_bytes(name.as_bytes()).map_err(|_| "Invalid request header name")?;
    if let Some(v) = v {
        let mut value = HeaderValue::from_str(v.trim())
            .map_err(|_| format!("Invalid value for header {}", name.as_str()))?;
        value.set_sensitive(matches!(
            name.as_str(),
            "authorization" | "api-key" | "chatgpt-account-id" | "cf-aig-authorization"
        ));
        h.insert(name, value);
    } else {
        h.remove(name);
    }
    Ok(())
}
fn attribution(h: &mut HeaderMap, m: &Model, o: &ResponsesOptions) -> Result<(), String> {
    let a = &o.identity["attribution"];
    let Some(name) = a["name"].as_str() else {
        return Ok(());
    };
    let url = Url::parse(&m.base_url).ok();
    let host = url.as_ref().and_then(Url::host_str);
    if m.provider == "openrouter" || m.base_url.contains("openrouter.ai") {
        set(h, "http-referer", a["url"].as_str())?;
        set(h, "x-openrouter-title", Some(name))?;
        if let Some(c) = a["categories"].as_array().filter(|c| !c.is_empty()) {
            set(
                h,
                "x-openrouter-categories",
                Some(
                    &c.iter()
                        .filter_map(Value::as_str)
                        .collect::<Vec<_>>()
                        .join(","),
                ),
            )?;
        }
    } else if m.provider == "nvidia" || host == Some("integrate.api.nvidia.com") {
        let mut chars = name.chars();
        let first = chars
            .next()
            .map(|c| c.to_uppercase().collect::<String>())
            .unwrap_or_default();
        set(
            h,
            "x-billing-invoke-origin",
            Some(&(first + chars.as_str())),
        )?;
    } else if matches!(m.provider.as_str(), "opencode" | "opencode-go")
        || host == Some("opencode.ai")
    {
        set(h, "x-opencode-client", Some(name))?;
    }
    Ok(())
}

pub(crate) fn session_id(o: &ResponsesOptions) -> Option<&str> {
    o.session_id
        .as_deref()
        .filter(|_| o.cache_retention.as_deref() != Some("none"))
}
pub(crate) fn headers(
    m: &Model,
    ctx: &Context,
    o: &ResponsesOptions,
    url: &Url,
    key: &str,
    codex_account: Option<&str>,
    ws: bool,
) -> Result<HeaderMap, String> {
    let mut h = HeaderMap::new();
    let (os, platform, arch) = platform();
    let vers = o.identity["version"]
        .as_str()
        .unwrap_or(felan_models::PI_AI_VERSION);
    let ua = &o.identity["userAgent"];
    let ua = if ua == "short" {
        "pi".into()
    } else if let Some(s) = ua["custom"].as_str() {
        s.to_owned()
    } else {
        format!("pi/{vers} ({platform}; node/v22.23.4; {arch})")
    };
    if !ws {
        for (k, v) in [
            ("connection", "keep-alive"),
            ("accept-language", "*"),
            ("sec-fetch-mode", "cors"),
            (
                "accept-encoding",
                if url.scheme() == "https" {
                    "br, gzip, deflate"
                } else {
                    "gzip, deflate"
                },
            ),
            ("accept", "application/json"),
            ("content-type", "application/json"),
        ] {
            set(&mut h, k, Some(v))?;
        }
    }
    set(&mut h, "user-agent", Some(&ua))?;
    attribution(&mut h, m, o)?;
    if m.api == CODEX {
        set(&mut h, "originator", Some("pi"))?;
    } else {
        for (k, v) in [
            ("x-stainless-retry-count", "0"),
            ("x-stainless-lang", "js"),
            ("x-stainless-package-version", "7.59.0"),
            ("x-stainless-os", os),
            ("x-stainless-arch", arch),
            ("x-stainless-runtime", "node"),
            ("x-stainless-runtime-version", "v22.23.4"),
        ] {
            set(&mut h, k, Some(v))?;
        }
        if let Some(ms) = o.timeout_ms.filter(|ms| *ms > 0) {
            set(
                &mut h,
                "x-stainless-timeout",
                Some(&(ms / 1000).to_string()),
            )?;
        }
        if m.api == AZURE {
            set(&mut h, "api-key", Some(key))?;
        } else {
            set(&mut h, "authorization", Some(&format!("Bearer {key}")))?;
        }
    }
    for (k, v) in m.headers.iter().flatten() {
        set(&mut h, k, Some(v))?;
    }
    if m.api == OPENAI {
        if m.provider == "github-copilot" {
            let mid = m
                .compat
                .as_ref()
                .and_then(|c| c.get("supportsMidConvoSystemMessages"))
                == Some(&Value::Bool(true));
            let last = ctx
                .messages
                .iter()
                .rev()
                .find(|msg| mid || !matches!(msg, Message::System(_)));
            let agent = last.is_some_and(|m| !matches!(m, Message::User(_)))
                || (last.is_none()
                    && (!ctx.messages.is_empty()
                        || ctx.system_prompt.as_deref().is_some_and(|s| !s.is_empty())
                        || ctx.tools.as_ref().is_some_and(|t| !t.is_empty())));
            set(
                &mut h,
                "x-initiator",
                Some(if agent { "agent" } else { "user" }),
            )?;
            set(&mut h, "openai-intent", Some("conversation-edits"))?;
            if ctx.messages.iter().any(|m| {
                let blocks = match m {
                    Message::User(m) => match &m.content {
                        InputContent::Blocks(bs) => bs,
                        _ => return false,
                    },
                    Message::ToolResult(m) => &m.content,
                    _ => return false,
                };
                blocks
                    .iter()
                    .any(|b| matches!(b, ContentBlock::Image { .. }))
            }) {
                set(&mut h, "copilot-vision-request", Some("true"))?;
            }
        }
        if let Some(sid) = session_id(o).filter(|s| !s.is_empty()) {
            let fmt = m
                .compat
                .as_ref()
                .and_then(|c| c.get("sessionAffinityFormat"))
                .and_then(Value::as_str)
                .unwrap_or(
                    if m.provider == "openrouter" || m.base_url.contains("openrouter.ai") {
                        "openrouter"
                    } else {
                        "openai"
                    },
                );
            if fmt == "openrouter" {
                set(&mut h, "x-session-id", Some(sid))?;
            } else {
                if fmt == "openai" {
                    set(&mut h, "session-id", Some(sid))?;
                }
                set(&mut h, "x-client-request-id", Some(sid))?;
            }
        }
    }
    for (k, v) in &o.headers {
        set(&mut h, k, v.as_deref())?;
    }
    if let Some(account) = codex_account {
        set(&mut h, "authorization", Some(&format!("Bearer {key}")))?;
        set(&mut h, "chatgpt-account-id", Some(account))?;
        let mut id = session_id(o)
            .filter(|s| !s.is_empty())
            .map(|s| s.chars().take(64).collect::<String>());
        if ws {
            h.remove("accept");
            h.remove("content-type");
            set(
                &mut h,
                "openai-beta",
                Some("responses_websockets=2026-02-06"),
            )?;
            id.get_or_insert_with(|| uuid::Uuid::now_v7().to_string());
        } else {
            set(&mut h, "openai-beta", Some("responses=experimental"))?;
            set(&mut h, "accept", Some("text/event-stream"))?;
            set(&mut h, "content-type", Some("application/json"))?;
        }
        if let Some(id) = id {
            set(&mut h, "session-id", Some(&id))?;
            set(&mut h, "x-client-request-id", Some(&id))?;
        }
    }
    Ok(h)
}
