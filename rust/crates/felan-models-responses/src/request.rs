use crate::{
    ResponsesOptions,
    endpoint::{AZURE, CODEX, OPENAI},
    history::{estimate, normalized, prompt},
};
use felan_models::{Context, Model, clamp_thinking_level};
use serde_json::{Value, json};
use std::collections::HashMap;
fn signin(m: &Model, o: &ResponsesOptions) -> bool {
    m.provider == "openai"
        && m.base_url == "https://api.openai.com/v1"
        && o.api_key.as_deref().is_some_and(|k| !k.starts_with("sk-"))
}
fn effort<'a>(m: &Model, o: &'a ResponsesOptions, simple: bool) -> Option<&'a str> {
    if !simple {
        return o.reasoning_effort.as_deref();
    }
    let level = clamp_thinking_level(m, o.reasoning.as_deref().unwrap_or("off"));
    if level != "off" && o.reasoning.is_some() {
        Some(level)
    } else if m.api == CODEX && m.reasoning {
        Some("none")
    } else {
        None
    }
}
fn mapped<'a>(m: &'a Model, level: &'a str) -> Option<&'a str> {
    let off = m.api == CODEX && level == "none";
    let v = m
        .thinking_level_map
        .as_ref()
        .and_then(|map| map.get(if off { "off" } else { level }));
    if off && v == Some(&None) {
        None
    } else {
        Some(v.and_then(|v| v.as_deref()).unwrap_or(level))
    }
}
pub(crate) fn configuration_effort(
    m: &Model,
    o: &ResponsesOptions,
    simple: bool,
) -> Option<String> {
    if m.api == AZURE
        || m.compat
            .as_ref()
            .and_then(|c| c.get("supportsMidConvoEffort"))
            != Some(&Value::Bool(true))
        || (m.api == OPENAI && signin(m, o))
    {
        return None;
    }
    mapped(m, effort(m, o, simple)?).map(str::to_owned)
}
pub(crate) struct Request {
    pub body: Value,
    pub grammar: HashMap<String, String>,
}
pub(crate) fn build_request(
    m: &Model,
    ctx: &Context,
    o: &ResponsesOptions,
    simple: bool,
    deployment: &str,
) -> Result<Request, String> {
    let mut c = json!(m.compat.as_ref().cloned().unwrap_or_default());
    if c["supportsStrictMode"].is_null() {
        c["supportsStrictMode"] = (m.api != OPENAI).into();
    }
    let codex = m.api == CODEX;
    let azure = m.api == AZURE;
    let omit = m.api == OPENAI && signin(m, o);
    let msgs = normalized(ctx)?;
    let max = if simple {
        let n = o.max_tokens.unwrap_or(m.max_tokens);
        let input = estimate(&msgs);
        let room = m.context_window - input - 4096_f64.max((input * 0.15).ceil());
        Some(if m.context_window <= 0. {
            n.max(1.)
        } else {
            n.min(1_f64.max(if room < 32768. {
                32768_f64.min(m.context_window - input - 4096.)
            } else {
                room
            }))
        })
    } else {
        o.max_tokens
    };
    let config = configuration_effort(m, o, simple);
    let p = prompt(msgs, m, &c, config.as_deref())?;
    let ret = o
        .cache_retention
        .as_deref()
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .or_else(|| {
            o.env
                .get("PI_CACHE_RETENTION")
                .cloned()
                .or_else(|| std::env::var("PI_CACHE_RETENTION").ok())
                .filter(|s| s == "long")
        })
        .unwrap_or("short".into());
    let cache = o
        .session_id
        .as_ref()
        .map(|s| s.chars().take(64).collect::<String>());
    let mut body = if codex {
        let verbosity = o
            .text_verbosity
            .as_deref()
            .filter(|s| !simple && !s.is_empty())
            .unwrap_or("low");
        let mut b = json!({"model":m.id,"store":false,"stream":true,"input":p.input,"text":{"verbosity":verbosity},"include":["reasoning.encrypted_content"]});
        if o.cache_retention.as_deref() != Some("none")
            && let Some(key) = cache
        {
            b["prompt_cache_key"] = key.into();
        }
        b["tool_choice"] = o.tool_choice.clone().unwrap_or(json!("auto"));
        b["parallel_tool_calls"] = true.into();
        b
    } else {
        let mut b = json!({"model":if azure{deployment}else{&m.id},"input":p.input,"stream":true});
        if (azure || ret != "none")
            && c["promptCacheKeyMode"] != "disabled"
            && let Some(key) = cache
        {
            b["prompt_cache_key"] = key.into();
        }
        if !azure && !omit {
            let long = ret == "long" && c["supportsLongCacheRetention"] != false;
            if c["supportsExplicitPromptCacheMode"] == true {
                if ret == "none" {
                    b["prompt_cache_options"] = json!({"mode":"explicit"});
                } else if long {
                    b["prompt_cache_options"] = json!({"ttl":"30m"});
                }
            } else if long {
                b["prompt_cache_retention"] = "24h".into();
            }
        }
        b["store"] = false.into();
        b
    };
    if !omit
        && (azure || c["supportsMaxOutputTokens"] != false)
        && let Some(max) = max.filter(|n| *n != 0.)
    {
        body["max_output_tokens"] = json!(max.max(16.));
    }
    if !omit && let Some(t) = o.temperature {
        body["temperature"] = t.into();
    }
    if !azure
        && !simple
        && let Some(s) = &o.service_tier
    {
        body["service_tier"] = s.clone().into();
    }
    if !p.tools.is_empty() {
        body["tools"] = json!(p.tools);
    }
    if !codex && let Some(v) = &o.tool_choice {
        body["tool_choice"] = v.clone();
    }
    let requested = effort(m, o, simple);
    let summary = o.reasoning_summary.as_deref().filter(|_| !simple);
    let level = requested
        .or_else(|| (!codex && summary.is_some_and(|s| !s.is_empty())).then_some("medium"));
    if codex || m.reasoning {
        if let Some(level) = level {
            let e = if codex {
                p.baseline.as_deref().or_else(|| mapped(m, level))
            } else if config.is_some() {
                Some("medium")
            } else {
                mapped(m, level)
            };
            if let Some(e) = e {
                body["reasoning"] = json!({"effort":e,"summary":summary.filter(|s|codex||!s.is_empty()).unwrap_or("auto")});
                if !codex {
                    body["include"] = json!(["reasoning.encrypted_content"]);
                }
            }
        } else if m.reasoning
            && (azure || codex || m.provider != "github-copilot")
            && m.thinking_level_map.as_ref().and_then(|v| v.get("off")) != Some(&None)
        {
            let effort = m
                .thinking_level_map
                .as_ref()
                .and_then(|v| v.get("off"))
                .and_then(|v| v.as_deref())
                .unwrap_or("none");
            body["reasoning"] = json!({"effort":effort});
        }
        if m.api == OPENAI && m.provider == "xai" {
            body["include"] = json!(["reasoning.encrypted_content"]);
        }
    }
    if !codex {
        let b = body.as_object_mut().expect("object body");
        let by = m.sampling_params_by_thinking_level.as_ref();
        let model_params = |key: &str| by.and_then(|v| v.get(clamp_thinking_level(m, key)));
        for params in [
            m.sampling_params.as_ref(),
            model_params(level.unwrap_or("off")),
            if simple {
                m.sampling_params.as_ref()
            } else {
                None
            },
            if simple {
                model_params(o.reasoning.as_deref().unwrap_or("off"))
            } else {
                None
            },
            o.sampling_params.as_ref(),
        ]
        .into_iter()
        .flatten()
        {
            b.extend(params.clone());
        }
    }
    Ok(Request {
        body,
        grammar: p.grammar,
    })
}
