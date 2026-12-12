use crate::{
    AnthropicOptions, RequestMode, flag,
    history::{self, arr, s},
    tools::ToolBuilder,
};
use felan_models::{Context, Model, StreamOptions};
pub(crate) use history::reply;
use serde_json::{Value, json};

pub(crate) struct Built {
    pub params: Value,
    pub has_preferred_strict_tools: bool,
    pub provider_thinking_level: Option<String>,
}
fn simple(m: &Model, o: &StreamOptions, msgs: &[Value]) -> (AnthropicOptions, f64) {
    let input = history::estimate(msgs);
    let clamp = |n: f64| {
        if m.context_window <= 0. {
            n.max(1.)
        } else {
            let room = m.context_window - input - 4096_f64.max((input * 0.15).ceil());
            n.min(1_f64.max(if room < 32768. {
                32768_f64.min(m.context_window - input - 4096.)
            } else {
                room
            }))
        }
    };
    let mut max = clamp(o.max_tokens.unwrap_or(m.max_tokens));
    let requested = o.reasoning.as_deref().filter(|s| !s.is_empty());
    let mut full = AnthropicOptions {
        thinking_enabled: Some(requested.is_some()),
        ..Default::default()
    };
    if let Some(level) = requested {
        if flag(m, "forceAdaptiveThinking", false) {
            full.effort = Some(
                m.thinking_level_map
                    .as_ref()
                    .and_then(|levels| levels.get(level))
                    .and_then(Option::as_deref)
                    .unwrap_or(match level {
                        "minimal" | "low" => "low",
                        "medium" => "medium",
                        _ => "high",
                    })
                    .into(),
            );
        } else {
            let level = match level {
                "xhigh" | "max" => "high",
                s => s,
            };
            let budget = o
                .thinking_budgets
                .get(level)
                .copied()
                .unwrap_or(match level {
                    "minimal" => 1024.,
                    "low" => 2048.,
                    "medium" => 8192.,
                    "high" => 16384.,
                    _ => f64::NAN,
                });
            max = if budget.is_nan() {
                f64::NAN
            } else {
                clamp((max + budget).min(m.max_tokens))
            };
            full.thinking_budget_tokens = Some(budget.min((max - 1024.).max(0.)));
        }
    }
    (full, max)
}
fn configured_betas(m: &Model, o: &StreamOptions) -> Option<Vec<String>> {
    let mut configured = None;
    for (k, v) in m.headers.iter().flatten() {
        if k.eq_ignore_ascii_case("anthropic-beta") {
            configured = Some(Some(v.as_str()));
        }
    }
    for (k, v) in &o.headers {
        if k.eq_ignore_ascii_case("anthropic-beta") {
            configured = Some(v.as_deref());
        }
    }
    configured.map(|list| {
        list.unwrap_or_default()
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .collect::<indexmap::IndexSet<_>>()
            .into_iter()
            .map(str::to_owned)
            .collect()
    })
}
fn cache(m: &Model, o: &StreamOptions) -> Option<Value> {
    let retention = o.cache_retention.as_deref().filter(|s| !s.is_empty());
    if retention == Some("none") {
        return None;
    }
    let mut cache = json!({"type":"ephemeral"});
    let long = retention.map_or_else(
        || {
            o.env
                .get("PI_CACHE_RETENTION")
                .filter(|s| !s.is_empty())
                .cloned()
                .or_else(|| std::env::var("PI_CACHE_RETENTION").ok())
                .as_deref()
                == Some("long")
        },
        |s| s == "long",
    );
    if long && flag(m, "supportsLongCacheRetention", true) {
        cache["ttl"] = "1h".into();
    }
    Some(cache)
}
pub(crate) fn build(
    m: &Model,
    ctx: &Context,
    o: &StreamOptions,
    full: Option<&AnthropicOptions>,
    mode: RequestMode,
    disable_strict: bool,
) -> Result<Built, String> {
    let normalized = history::normalized(ctx)?;
    let derived;
    let (a, max) = if let Some(a) = full {
        (a, o.max_tokens.unwrap_or(m.max_tokens))
    } else {
        let (a, max) = simple(m, o, &normalized);
        derived = a;
        (&derived, max)
    };
    let mid = flag(m, "supportsMidConvoSystemMessages", false);
    let msgs = if mid {
        normalized
    } else {
        history::collapse(&normalized)
    };
    let all_tools = history::tools_at(msgs.iter().filter(|m| m["role"] == "system"));
    let head = msgs.first().filter(|m| m["role"] == "system");
    let text = head
        .map(|m| history::system_text(m, false))
        .unwrap_or_default();
    let initial = head
        .map(|m| arr(&m["toolsAdded"]).to_vec())
        .unwrap_or_default();
    let native = mid && flag(m, "supportsMidConvoToolChanges", false) && !initial.is_empty();
    let skip = usize::from(head.is_some());
    let msgs = history::transform(msgs, m);
    let cache = cache(m, o);
    let disabled = m.reasoning
        && a.thinking_enabled == Some(false)
        && !m
            .thinking_level_map
            .as_ref()
            .and_then(|l| l.get("off"))
            .is_some_and(Option::is_none);
    let managed = flag(m, "supportsMidConvoEffort", false);
    let effort = (managed && !disabled).then(|| a.effort.as_deref().unwrap_or("high"));
    let adaptive = flag(m, "forceAdaptiveThinking", false);
    let mut tools = ToolBuilder {
        claude_code_tool_names: mode.claude_code_tool_names,
        eager: flag(m, "supportsEagerToolInputStreaming", true),
        strict: flag(m, "supportsStrictTools", false),
        disable_preferred: disable_strict,
        preferred: false,
    };
    let messages = history::convert(&msgs[skip..], m, &mut tools, native, effort, cache.as_ref())?;
    let mut p = json!({"model":m.id,"messages":messages,"max_tokens":max,"stream":true});
    let fallbacks = m
        .compat
        .as_ref()
        .and_then(|c| c.get("allowedFallbackModels"))
        .and_then(Value::as_array)
        .filter(|a| !a.is_empty());
    let betas = configured_betas(m, o).unwrap_or_else(|| {
        let mut b = vec![];
        if mode.oauth {
            b.extend(["claude-code-20250219", "oauth-2025-04-20"]);
        }
        if !all_tools.is_empty() && !tools.eager {
            b.push("fine-grained-tool-streaming-2025-05-14");
        }
        if m.reasoning
            && a.thinking_enabled == Some(true)
            && a.interleaved_thinking != Some(false)
            && !adaptive
        {
            b.push("interleaved-thinking-2025-05-14");
        }
        if fallbacks.is_some() {
            b.push("server-side-fallback-2026-07-01");
        }
        if managed {
            b.extend([
                "mid-conversation-output-config-2026-07-01",
                "thinking-binding-controls-2026-08-01",
            ]);
        }
        if native {
            b.push("inline-tools-2026-09-15");
        }
        if crate::cache_session(o).is_some()
            && flag(
                m,
                "supportsMessageThreads",
                m.base_url.contains("api.anthropic.com"),
            )
        {
            b.push("message-threads-2026-08-12");
        }
        b.into_iter().map(str::to_owned).collect()
    });
    if !betas.is_empty() {
        p["betas"] = json!(betas);
    }
    let system = mode
        .oauth
        .then_some("You are Claude Code, Anthropic's official CLI for Claude.")
        .into_iter()
        .chain((!text.is_empty()).then_some(text.as_str()))
        .map(|t| {
            let mut b = json!({"type":"text","text":t});
            if let Some(cache) = &cache {
                b["cache_control"] = cache.clone();
            }
            b
        })
        .collect::<Vec<_>>();
    if !system.is_empty() {
        p["system"] = json!(system);
    }
    if let Some(t) = o.temperature
        && a.thinking_enabled != Some(true)
        && !managed
        && flag(m, "supportsTemperature", true)
    {
        p["temperature"] = json!(t);
    }
    if !all_tools.is_empty() || native {
        let mut defs = tools.convert(
            if native { &initial } else { &all_tools },
            cache
                .as_ref()
                .filter(|_| flag(m, "supportsCacheControlOnTools", true)),
        )?;
        if native {
            defs.push(json!({"name":"__pi_deferred_placeholder__","description":"Reserved placeholder. Never available. Never call this.","input_schema":{"type":"object","properties":{},"required":[]},"defer_loading":true}));
        }
        p["tools"] = json!(defs);
    }
    let display = a.thinking_display.as_deref().unwrap_or("summarized");
    if disabled {
        p["thinking"] = json!({"type":"disabled"});
    } else if effort.is_some() {
        p["thinking"] = json!({"type":"adaptive","display":display,"block_binding":{"prefix_mismatch_behavior":"drop_block"}});
        p["output_config"] = json!({"effort":"low"});
    } else if m.reasoning && a.thinking_enabled == Some(true) {
        if adaptive {
            p["thinking"] = json!({"type":"adaptive","display":display});
            if let Some(e) = &a.effort {
                p["output_config"] = json!({"effort":e});
            }
        } else {
            p["thinking"] = json!({"type":"enabled","budget_tokens":a.thinking_budget_tokens.filter(|n|*n!=0. && !n.is_nan()).unwrap_or(1024.),"display":display});
        }
    }
    if let Some(user) = a
        .metadata
        .as_ref()
        .or(o.metadata.as_ref())
        .and_then(|v| v["user_id"].as_str())
    {
        p["metadata"] = json!({"user_id":user});
    }
    if let Some(choice) = &o.tool_choice {
        p["tool_choice"] = if choice.is_string() {
            json!({"type":choice})
        } else {
            choice.clone()
        };
    }
    if let Some(fallbacks) = fallbacks {
        p["fallbacks"] = json!(
            fallbacks
                .iter()
                .map(|f| json!({"model":s(&f["model"])}))
                .collect::<Vec<_>>()
        );
    }
    Ok(Built {
        params: p,
        has_preferred_strict_tools: tools.preferred,
        provider_thinking_level: effort.map(str::to_owned),
    })
}
