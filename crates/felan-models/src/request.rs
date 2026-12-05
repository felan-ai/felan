use crate::{
    Context, Model, StreamOptions,
    compat::{detect, entries, s},
    history::{convert, estimate, normalized},
};
use serde_json::{Value, json};
const LEVELS: [&str; 7] = ["off", "minimal", "low", "medium", "high", "xhigh", "max"];
pub fn clamp_thinking_level<'a>(model: &Model, level: &'a str) -> &'a str {
    if !model.reasoning {
        return "off";
    }
    let i = LEVELS.iter().position(|l| *l == level).unwrap_or(0);
    let supported = |l: &str| match model.thinking_level_map.as_ref().and_then(|m| m.get(l)) {
        Some(v) => v.is_some(),
        None => !matches!(l, "max" | "xhigh"),
    };
    LEVELS[i..]
        .iter()
        .chain(LEVELS[..i].iter().rev())
        .copied()
        .find(|l| supported(l))
        .unwrap_or("off")
}
pub(crate) fn retention(o: &StreamOptions) -> String {
    o.cache_retention.clone().unwrap_or_else(|| {
        if o.env
            .get("PI_CACHE_RETENTION")
            .cloned()
            .or_else(|| std::env::var("PI_CACHE_RETENTION").ok())
            .as_deref()
            == Some("long")
        {
            "long"
        } else {
            "short"
        }
        .into()
    })
}
fn cache(m: &mut Value, control: &Value) -> bool {
    if let Some(t) = m["content"].as_str() {
        if t.is_empty() {
            return false;
        }
        m["content"] = json!([{"type":"text","text":t,"cache_control":control}]);
        return true;
    }
    if let Some(p) = m["content"]
        .as_array_mut()
        .and_then(|a| a.iter_mut().rfind(|p| p["type"] == "text"))
    {
        p["cache_control"] = control.clone();
        return true;
    }
    false
}
pub fn build_request(model: &Model, ctx: &Context, o: &StreamOptions) -> Result<Value, String> {
    build(model, ctx, o, true)
}
pub(crate) fn build(
    m: &Model,
    ctx: &Context,
    o: &StreamOptions,
    simple: bool,
) -> Result<Value, String> {
    build_normalized(m, normalized(ctx)?, o, simple)
}
pub(crate) fn build_normalized(
    m: &Model,
    msgs: Vec<Value>,
    o: &StreamOptions,
    simple: bool,
) -> Result<Value, String> {
    let c = detect(m);
    let mut max = o.max_tokens;
    if simple {
        let n = max.unwrap_or(m.max_tokens);
        let input = estimate(&msgs);
        let room = m.context_window - input - 4096_f64.max((input * 0.15).ceil());
        max = Some(if m.context_window <= 0. {
            n.max(1.)
        } else {
            n.min(1_f64.max(if room < 32768. {
                32768_f64.min(m.context_window - input - 4096.)
            } else {
                room
            }))
        });
    }
    let mut h = convert(msgs, m, &c)?;
    let ret = retention(o);
    let long = ret == "long" && c["supportsLongCacheRetention"] == true;
    if c["cacheControlFormat"] == "anthropic" && ret != "none" {
        let mut ctrl = json!({"type":"ephemeral"});
        if long {
            ctrl["ttl"] = json!("1h");
        }
        if let Some(m) = h
            .messages
            .iter_mut()
            .find(|m| matches!(s(&m["role"]), "system" | "developer"))
        {
            cache(m, &ctrl);
        }
        if let Some(t) = h.tools.last_mut() {
            t["cache_control"] = ctrl.clone();
        }
        for m in h.messages.iter_mut().rev() {
            if matches!(s(&m["role"]), "user" | "tool" | "assistant") && cache(m, &ctrl) {
                break;
            }
        }
    }
    let mut p = json!({"model":m.id,"messages":h.messages,"stream":true});
    let mode = c["promptCacheKeyMode"].as_str().unwrap_or("auto");
    if ret != "none"
        && (mode == "enabled" || mode == "auto" && (m.base_url.contains("api.openai.com") || long))
        && let Some(key) = &o.session_id
    {
        p["prompt_cache_key"] = key.chars().take(64).collect::<String>().into();
    }
    if long {
        p["prompt_cache_retention"] = json!("24h");
    }
    if c["supportsUsageInStreaming"] == true {
        p["stream_options"] = json!({"include_usage":true});
    }
    if c["supportsStore"] == true {
        p["store"] = false.into();
    }
    if let Some(n) = max.filter(|n| *n != 0.) {
        p[s(&c["maxTokensField"])] = n.into();
    }
    if let Some(t) = o.temperature {
        p["temperature"] = json!(t);
    }
    if !h.tools.is_empty() {
        p["tools"] = h.tools.into();
        if c["zaiToolStream"] == true {
            p["tool_stream"] = true.into();
        }
    } else if c["requiresToolsWithToolHistory"] == true && h.has_tools {
        p["tools"] = json!([]);
    }
    if let Some(choice) = &o.tool_choice {
        p["tool_choice"] = choice.clone();
    }
    if !c["vllmPriority"].is_null() {
        p["priority"] = c["vllmPriority"].clone();
    }
    let effort = if simple {
        o.reasoning
            .as_deref()
            .map(|r| clamp_thinking_level(m, r))
            .filter(|r| *r != "off")
    } else {
        o.reasoning_effort.as_deref()
    };
    let mapped = m
        .thinking_level_map
        .as_ref()
        .and_then(|map| map.get(effort.unwrap_or("off")));
    let mapped_str = mapped.and_then(|m| m.as_deref());
    let permitted = mapped.is_none_or(|m| m.is_some());
    let eff = mapped_str.or(effort);
    let on = effort.is_some();
    let supports = c["supportsReasoningEffort"] == true;
    let budget = effort.filter(|_| m.reasoning).and_then(|e| {
        let e = if matches!(e, "max" | "xhigh") {
            "high"
        } else {
            e
        };
        let n = o.thinking_budgets.get(e).copied().or_else(|| {
            Some(match e {
                "minimal" => 1024.,
                "low" => 2048.,
                "medium" => 8192.,
                "high" => 16384.,
                _ => return None,
            })
        })?;
        Some(n.min(max.filter(|n| *n != 0.).unwrap_or(m.max_tokens) - 1024.)).filter(|b| *b > 0.)
    });
    if m.reasoning {
        let fmt = s(&c["thinkingFormat"]);
        match fmt {
            "zai" => {
                p["thinking"] = if on {
                    json!({"type":"enabled","clear_thinking":false})
                } else {
                    json!({"type":"disabled"})
                };
                if on && supports && permitted {
                    p["reasoning_effort"] = json!(eff);
                }
            }
            "qwen" => {
                p["enable_thinking"] = on.into();
                if on && supports {
                    p["reasoning_effort"] = json!(eff);
                }
            }
            "qwen-chat-template" => {
                p["chat_template_kwargs"] = json!({"enable_thinking":on,"preserve_thinking":true})
            }
            "baseten" | "chat-template" => {
                let (k, wire) = if fmt == "baseten" {
                    ("chatTemplateArgs", "chat_template_args")
                } else {
                    ("chatTemplateKwargs", "chat_template_kwargs")
                };
                let mut obj = json!({});
                for (k, v) in entries(&c[k]) {
                    if !v.is_object() {
                        obj[k] = v.clone();
                    } else if on || v["omitWhenOff"] != true {
                        let value = match s(&v["$var"]) {
                            "thinking.enabled" => Some(json!(on)),
                            "thinking.budget" => budget.map(Value::from),
                            _ => eff.filter(|_| permitted).map(Value::from),
                        };
                        if let Some(val) = value {
                            obj[k] = val
                        }
                    }
                }
                if obj.as_object().is_some_and(|o| !o.is_empty()) {
                    p[wire] = obj;
                }
                if fmt == "baseten" && supports && permitted && eff.is_some() {
                    p["reasoning_effort"] = json!(eff);
                }
            }
            "deepseek" => {
                if on || permitted {
                    p["thinking"] = json!({"type":if on{"enabled"}else{"disabled"}});
                }
                if on && supports {
                    p["reasoning_effort"] = json!(eff);
                }
            }
            "openrouter" => {
                if on || permitted {
                    p["reasoning"] = json!({"effort":eff.unwrap_or("none")});
                }
            }
            "together" => {
                p["reasoning"] = json!({"enabled":on});
                if on && supports {
                    p["reasoning_effort"] = json!(eff);
                }
            }
            "string-thinking" => {
                if on || permitted {
                    p["thinking"] = json!(eff.unwrap_or("none"));
                }
            }
            _ => {
                if supports && eff.is_some() {
                    p["reasoning_effort"] = json!(eff);
                }
            }
        }
    }
    if let Some(b) = budget
        && let Some(k) = c["thinkingTokenBudgetField"].as_str().or_else(|| {
            (c["supportsThinkingTokenBudget"] == true).then_some("thinking_token_budget")
        })
    {
        p[k] = b.into();
    }
    if c["openRouterRouting"].is_object() {
        p["provider"] = c["openRouterRouting"].clone();
    }
    let r = &c["vercelGatewayRouting"];
    if !r["only"].is_null() || !r["order"].is_null() {
        let mut g = json!({});
        for k in ["only", "order"] {
            if !r[k].is_null() {
                g[k] = r[k].clone();
            }
        }
        p["providerOptions"] = json!({"gateway":g});
    }
    let level = clamp_thinking_level(m, effort.unwrap_or("off"));
    for map in [
        m.sampling_params.as_ref(),
        m.sampling_params_by_thinking_level
            .as_ref()
            .and_then(|s| s.get(level)),
        o.sampling_params.as_ref(),
    ]
    .into_iter()
    .flatten()
    {
        for (k, v) in map {
            p[k] = v.clone();
        }
    }
    felan_json::order_keys(&mut p);
    Ok(p)
}
