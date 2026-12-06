use crate::Model;
use serde_json::{Value, json};
pub(crate) fn detect(m: &Model) -> Value {
    let p = m.provider.as_str();
    let u = m.base_url.as_str();
    let zai = matches!(p, "zai" | "zai-coding-cn")
        || u.contains("api.z.ai")
        || u.contains("open.bigmodel.cn");
    let together =
        p == "together" || u.contains("api.together.ai") || u.contains("api.together.xyz");
    let moon = matches!(p, "moonshotai" | "moonshotai-cn") || u.contains("api.moonshot.");
    let router = p == "openrouter" || u.contains("openrouter.ai");
    let cloud = p == "cloudflare-workers-ai" || u.contains("api.cloudflare.com");
    let gateway = p == "cloudflare-ai-gateway" || u.contains("gateway.ai.cloudflare.com");
    let nvidia = p == "nvidia" || u.contains("integrate.api.nvidia.com");
    let ant = p == "ant-ling" || u.contains("api.ant-ling.com");
    let deep = p == "deepseek" || u.to_ascii_lowercase().contains("deepseek.com");
    let grok = p == "xai" || u.contains("api.x.ai");
    let short =
        u.contains("chutes.ai") || deep || moon || gateway || together || nvidia || ant || zai;
    let standard_store = !(short
        || p == "cerebras"
        || u.contains("cerebras.ai")
        || grok
        || p == "opencode"
        || u.contains("opencode.ai")
        || cloud);
    let format = if deep || ant {
        "deepseek"
    } else if zai {
        "zai"
    } else if together {
        "together"
    } else if router {
        "openrouter"
    } else {
        "openai"
    };
    let mut c = json!({
        "supportsStore":standard_store,
        "supportsDeveloperRole":p=="openai" || u.contains("api.openai.com"),
        "supportsReasoningEffort":!(grok || zai || moon || together || gateway || nvidia || ant),
        "supportsUsageInStreaming":true,
        "supportsFinishReason":true,
        "maxTokensField":if short {"max_tokens"} else {"max_completion_tokens"},
        "requiresReasoningContentOnAssistantMessages":deep,
        "thinkingFormat":format,
        "sendSessionAffinityHeaders":router,
        "sessionAffinityFormat":if router {"openrouter"} else {"openai"},
        "supportsLongCacheRetention":!(together || cloud || gateway || nvidia || ant)
    });
    if p == "openrouter" && m.id.starts_with("anthropic/") {
        c["cacheControlFormat"] = json!("anthropic");
    }
    if let Some(opts) = &m.compat {
        for (k, v) in opts {
            if !v.is_null() {
                c[k] = v.clone()
            }
        }
    }
    if c["thinkingFormat"] == "ant-ling" {
        c["thinkingFormat"] = json!("deepseek");
    }
    c
}
pub(crate) fn arr(v: &Value) -> &[Value] {
    v.as_array().map(Vec::as_slice).unwrap_or_default()
}
pub(crate) fn s(v: &Value) -> &str {
    v.as_str().unwrap_or_default()
}
pub(crate) fn entries(v: &Value) -> impl Iterator<Item = (&String, &Value)> {
    v.as_object().into_iter().flatten()
}
fn valid_detail_fields(d: &Value) -> bool {
    d.is_object()
        && (d["id"].is_null() || d["id"].is_string())
        && d.get("format").is_none_or(Value::is_string)
        && d.get("index").is_none_or(Value::is_number)
}

pub(crate) fn valid_detail(d: &Value) -> bool {
    valid_detail_fields(d)
        && match s(&d["type"]) {
            "reasoning.summary" => d["summary"].is_string(),
            "reasoning.encrypted" => d["data"].is_string(),
            "reasoning.text" => {
                d["text"].is_string() && (d["signature"].is_null() || d["signature"].is_string())
            }
            _ => false,
        }
}

pub(crate) struct StreamedDetail<'a> {
    pub raw: &'a Value,
    pub signature_only: bool,
}

pub(crate) fn parse_streamed_detail(d: &Value) -> Option<StreamedDetail<'_>> {
    if valid_detail(d) {
        return Some(StreamedDetail {
            raw: d,
            signature_only: false,
        });
    }
    if valid_detail_fields(d)
        && d["type"] == "reasoning.text"
        && d["text"].is_null()
        && d["signature"].as_str().is_some_and(|s| !s.is_empty())
    {
        return Some(StreamedDetail {
            raw: d,
            signature_only: true,
        });
    }
    None
}
