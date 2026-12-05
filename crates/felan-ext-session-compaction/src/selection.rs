use felan_extension::{ExtensionContext, Result};
use felan_models::Model;
use regex::Regex;
use std::sync::LazyLock;
fn family(m: &Model) -> String {
    let p = m.provider.to_lowercase();
    match p.as_str() {
        "anthropic" | "deepseek" | "google" | "minimax" | "mistral" | "openai" | "xai"
        | "xiaomi" | "zai" => return p,
        "google-vertex" => return "google".into(),
        "kimi-coding" | "moonshotai" | "moonshotai-cn" => return "kimi".into(),
        "minimax-cn" => return "minimax".into(),
        "openai-codex" => return "openai".into(),
        "zai-coding-cn" => return "zai".into(),
        _ => {}
    }
    let text = format!("{} {}", m.id.strip_prefix('~').unwrap_or(&m.id), m.name).to_lowercase();
    static O: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?:^|[/_.-])o[134](?:[/_.-]|$)").unwrap());
    for (f, names) in [
        ("anthropic", &["claude", "anthropic"][..]),
        ("openai", &["gpt"]),
        ("google", &["gemini", "gemma"]),
        ("deepseek", &["deepseek"]),
        ("qwen", &["qwen"]),
        ("kimi", &["kimi", "moonshot"]),
        ("zai", &["glm", "z-ai"]),
        (
            "mistral",
            &[
                "mistral",
                "mixtral",
                "codestral",
                "devstral",
                "magistral",
                "ministral",
            ],
        ),
        ("xai", &["grok", "x-ai"]),
        ("minimax", &["minimax"]),
        ("xiaomi", &["mimo", "xiaomi"]),
        ("meta", &["llama", "meta-llama"]),
        ("amazon", &["nova", "amazon"]),
        ("nvidia", &["nemotron", "nvidia"]),
        ("cohere", &["command-r", "cohere"]),
    ] {
        if names.iter().any(|s| text.contains(s)) || (f == "openai" && O.is_match(&text)) {
            return f.into();
        }
    }
    p
}
fn token(id: &str, s: &str) -> bool {
    id.match_indices(s).any(|(i, _)| {
        (i == 0 || id.as_bytes()[i - 1] == b'-')
            && (i + s.len() == id.len() || id.as_bytes()[i + s.len()] == b'-')
    })
}
fn strength(m: &Model) -> &'static str {
    let lower = m.id.to_lowercase();
    let id = lower.strip_prefix('~').unwrap_or(&lower);
    let t = |names: &[&str]| names.iter().any(|s| token(id, s));
    static PARAM: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?:^|-)([0-9]+(?:\.[0-9]+)?)b(?:-|$)").unwrap());
    let size = || {
        let n = PARAM
            .captures_iter(id)
            .filter_map(|c| c[1].parse::<f64>().ok())
            .filter(|n| n.is_finite())
            .reduce(f64::max);
        match n {
            Some(v) if v >= 100. => "high",
            Some(v) if v <= 32. => "low",
            _ => "medium",
        }
    };
    let generic = || {
        if t(&[
            "flash-lite",
            "nano",
            "mini",
            "small",
            "lite",
            "micro",
            "air",
            "scout",
            "edge",
            "spark",
        ]) {
            "low"
        } else if t(&["astra", "fable"]) {
            "xhigh"
        } else if t(&[
            "opus", "sol", "ultra", "premier", "max", "pro", "large", "reasoner", "thinking",
        ]) {
            "high"
        } else {
            size()
        }
    };
    let role = |high: &[&str], low: &[&str], otherwise: &'static str| {
        if t(low) {
            "low"
        } else if t(high) {
            "high"
        } else {
            otherwise
        }
    };
    match family(m).as_str() {
        "openai" => {
            if t(&["astra"]) {
                "xhigh"
            } else if t(&["luna", "nano", "mini", "spark"]) {
                "low"
            } else if t(&["sol", "pro", "o1", "o3"])
                || id.ends_with("gpt-5.5")
                || id.contains("gpt-5.5-")
            {
                "high"
            } else {
                generic()
            }
        }
        "anthropic" => {
            if t(&["fable"]) {
                "xhigh"
            } else {
                if t(&["opus"]) {
                    "high"
                } else {
                    role(&[], &["haiku"], "medium")
                }
            }
        }
        "google" => {
            if ["flash-lite", "flash.lite", "flash_lite", "flashlite"]
                .iter()
                .any(|s| id.contains(s))
            {
                "low"
            } else if t(&["pro", "max"]) || id.contains("deep-research") {
                "high"
            } else if t(&["flash"]) {
                "medium"
            } else {
                generic()
            }
        }
        "deepseek" => role(&["pro", "r1", "reasoner"], &["flash"], "medium"),
        "qwen" => role(&["max"], &["mini", "flash"], size()),
        "kimi" => {
            if t(&["k3", "thinking"]) {
                "high"
            } else if (id.contains("kimi-k2-") || id.ends_with("kimi-k2"))
                && !(5..10).any(|n| id.contains(&format!("kimi-k2.{n}")))
            {
                "low"
            } else {
                "medium"
            }
        }
        "zai" => {
            static GLM: LazyLock<Regex> =
                LazyLock::new(|| Regex::new(r"glm-5(?:\.[0-9]+)?(?:-|$)").unwrap());
            if t(&["flash", "air"]) {
                "low"
            } else if GLM.is_match(id) && !t(&["turbo"]) {
                "high"
            } else {
                "medium"
            }
        }
        "mistral" => role(&["large"], &["small", "ministral", "nemo"], "medium"),
        "xai" => role(
            if id.contains("build") { &[] } else { &["grok"] },
            &["fast", "non-reasoning"],
            "medium",
        ),
        "minimax" => role(&["m3"], &[], "medium"),
        "xiaomi" => role(&["pro"], &["flash", "mini"], generic()),
        "amazon" => role(&["premier"], &["lite", "micro"], generic()),
        "nvidia" => role(&["ultra"], &["nano"], generic()),
        _ => generic(),
    }
}
fn priority(m: &Model, tier: &str) -> f64 {
    let id = m.id.to_lowercase();
    let id = id.strip_prefix('~').unwrap_or(&id);
    let tokens: &[&str] = match (family(m).as_str(), tier) {
        ("openai", "xhigh") => &["astra"],
        ("openai", "high") => &["sol", "pro"],
        ("openai", "medium") => &["terra"],
        ("openai", "low") => &["luna", "nano", "mini", "spark"],
        ("anthropic", "xhigh") => &["fable"],
        ("anthropic", "high") => &["opus"],
        ("google", "high") => &["pro"],
        ("google", "medium") => &["flash"],
        ("google", "low") => &["flash-lite"],
        ("deepseek", "high") => &["pro", "r1", "reasoner"],
        ("qwen", "high") => &["max"],
        ("qwen", "low") => &["flash", "mini"],
        ("kimi", "high") => &["k3", "thinking"],
        ("mistral", "high") => &["large"],
        ("mistral", "low") => &["small", "ministral", "nemo"],
        _ => &[],
    };
    let role = tokens
        .iter()
        .position(|t| token(id, t))
        .map_or(0, |i| tokens.len() - i);
    static NUM: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[0-9]+(?:\.[0-9]+)?").unwrap());
    let mut nums = NUM
        .find_iter(id)
        .filter_map(|m| m.as_str().parse::<f64>().ok());
    let first = nums.next().unwrap_or(0.);
    role as f64 * 1e6
        + first * 1000.
        + nums
            .next()
            .filter(|&x| first.fract() == 0. && x < 100.)
            .unwrap_or(0.)
}
pub(crate) async fn resolve(ctx: &ExtensionContext, tier: &str) -> Result<Option<(Model, bool)>> {
    let Some(active) = ctx.model.as_ref() else {
        return Ok(None);
    };
    if tier == "inherit" {
        return Ok(Some((active.clone(), false)));
    }
    let mut models = ctx
        .session_access
        .as_ref()
        .map(|s| s.scoped_models())
        .transpose()?
        .unwrap_or_default()
        .into_iter()
        .map(|s| s.model)
        .collect::<Vec<_>>();
    if models.is_empty()
        && let Some(reg) = &ctx.model_registry
    {
        models = reg.get_available().await?;
    }
    let preferred = family(active);
    let selected = models
        .into_iter()
        .filter(|m| m.input.iter().any(|i| i == "text") && strength(m) == tier)
        .map(|m| {
            let same_provider = m.provider.eq_ignore_ascii_case(&active.provider);
            let rank = if same_provider && m.id.eq_ignore_ascii_case(&active.id) {
                0
            } else {
                match (same_provider, family(&m) == preferred) {
                    (true, true) => 1,
                    (true, false) => 2,
                    (false, true) => 3,
                    (false, false) => 4,
                }
            };
            let score = priority(&m, tier);
            (rank, score, m)
        })
        .min_by(|a, b| a.0.cmp(&b.0).then_with(|| b.1.total_cmp(&a.1)));
    Ok(Some(
        selected
            .map(|(_, _, m)| (m, false))
            .unwrap_or_else(|| (active.clone(), true)),
    ))
}
