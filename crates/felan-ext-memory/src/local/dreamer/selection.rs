use std::sync::LazyLock;

use felan_extension::services::TextModelInfo;
use felan_models::ModelReference;
use regex::Regex;

pub(super) fn select_low_model(
    models: Vec<TextModelInfo>,
    preferred: Option<&ModelReference>,
    scoped: Option<&[ModelReference]>,
) -> Option<TextModelInfo> {
    let preferred_family = preferred.map(|model| family(&model.provider, &model.id, ""));
    let mut candidates = models
        .into_iter()
        .enumerate()
        .filter_map(|(index, model)| {
            if !model.input.iter().any(|input| input == "text")
                || scoped.is_some_and(|allowed| {
                    !allowed
                        .iter()
                        .any(|allowed| allowed.provider == model.provider && allowed.id == model.id)
                })
            {
                return None;
            }
            let id = model.id.to_lowercase();
            let id = id.strip_prefix('~').unwrap_or(&id);
            let family = family(&model.provider, id, &model.name);
            if !is_low(&family, id) {
                return None;
            }
            let rank = preferred.map_or(4, |preferred| {
                let provider = preferred.provider.to_lowercase() == model.provider.to_lowercase();
                let same_family = preferred_family.as_deref() == Some(family.as_str());
                match (provider, same_family) {
                    (true, _) if preferred.id.to_lowercase() == model.id.to_lowercase() => 0,
                    (true, true) => 1,
                    (true, false) => 2,
                    (false, true) => 3,
                    (false, false) => 4,
                }
            });
            Some((rank, priority(&family, id), index, model))
        })
        .collect::<Vec<_>>();
    candidates.sort_by(|left, right| {
        left.0
            .cmp(&right.0)
            .then_with(|| right.1.total_cmp(&left.1))
            .then_with(|| left.2.cmp(&right.2))
    });
    candidates.into_iter().next().map(|(_, _, _, model)| model)
}

fn token(id: &str, part: &str) -> bool {
    id.match_indices(part).any(|(start, _)| {
        (start == 0 || id.as_bytes()[start - 1] == b'-')
            && matches!(id.as_bytes().get(start + part.len()), None | Some(b'-'))
    })
}
fn any(id: &str, parts: &[&str]) -> bool {
    parts.iter().any(|part| token(id, part))
}

fn generic(id: &str) -> bool {
    if any(
        id,
        &[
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
        ],
    ) {
        return true;
    }
    if any(
        id,
        &[
            "astra", "fable", "opus", "sol", "ultra", "premier", "max", "pro", "large", "reasoner",
            "thinking",
        ],
    ) {
        return false;
    }
    low_parameter(id)
}

fn low_parameter(id: &str) -> bool {
    static SIZE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?-u)(?:^|-)(\d+(?:\.\d+)?)b(?:-|$)").unwrap());
    SIZE.captures_iter(id)
        .filter_map(|capture| capture.get(1)?.as_str().parse::<f64>().ok())
        .filter(|size| size.is_finite())
        .reduce(f64::max)
        .is_some_and(|size| size <= 32.0)
}

fn is_low(family: &str, id: &str) -> bool {
    match family {
        "openai" => {
            !token(id, "astra")
                && (any(id, &["luna", "nano", "mini", "spark"])
                    || (!any(id, &["sol", "pro", "o1", "o3"])
                        && !id.ends_with("gpt-5.5")
                        && !id.contains("gpt-5.5-")
                        && generic(id)))
        }
        "anthropic" => !any(id, &["fable", "opus"]) && token(id, "haiku"),
        "google" => {
            ["flash-lite", "flashlite", "flash_lite", "flash.lite"]
                .iter()
                .any(|part| id.contains(part))
                || (!any(id, &["pro", "max", "flash"])
                    && !id.contains("deep-research")
                    && generic(id))
        }
        "deepseek" => token(id, "flash"),
        "qwen" => any(id, &["flash", "mini"]) || (!token(id, "max") && low_parameter(id)),
        "kimi" => {
            !any(id, &["k3", "thinking"])
                && (id.ends_with("kimi-k2") || id.contains("kimi-k2-"))
                && !['5', '6', '7', '8', '9']
                    .iter()
                    .any(|minor| id.contains(&format!("kimi-k2.{minor}")))
        }
        "zai" => any(id, &["flash", "air"]),
        "mistral" => any(id, &["small", "ministral", "nemo"]),
        "xai" => any(id, &["fast", "non-reasoning"]),
        "minimax" => false,
        "xiaomi" => any(id, &["flash", "mini"]) || (!token(id, "pro") && generic(id)),
        "amazon" => any(id, &["lite", "micro"]) || (!token(id, "premier") && generic(id)),
        "nvidia" => token(id, "nano") || (!token(id, "ultra") && generic(id)),
        _ => generic(id),
    }
}

fn priority(family: &str, id: &str) -> f64 {
    static VERSION: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?-u)\d+(?:\.\d+)?").unwrap());
    let parts: &[&str] = match family {
        "openai" => &["luna", "nano", "mini", "spark"],
        "google" => &["flash-lite"],
        "qwen" => &["flash", "mini"],
        "mistral" => &["small", "ministral", "nemo"],
        _ => &[],
    };
    let role = parts
        .iter()
        .position(|part| token(id, part))
        .map_or(0, |index| parts.len() - index);
    let mut versions = VERSION
        .find_iter(id)
        .filter_map(|value| value.as_str().parse::<f64>().ok());
    let primary = versions.next().unwrap_or(0.0);
    let secondary = versions
        .next()
        .filter(|version| primary.fract() == 0.0 && *version < 100.0)
        .unwrap_or(0.0);
    role as f64 * 1_000_000.0 + primary * 1_000.0 + secondary
}

fn family(provider: &str, id: &str, name: &str) -> String {
    static REASONING: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?:^|[/_.-])o[134](?:[/_.-]|$)").unwrap());
    let provider = provider.to_lowercase();
    match provider.as_str() {
        "google-vertex" => return "google".into(),
        "kimi-coding" | "moonshotai" | "moonshotai-cn" => return "kimi".into(),
        "minimax-cn" => return "minimax".into(),
        "openai-codex" => return "openai".into(),
        "zai-coding-cn" => return "zai".into(),
        "anthropic" | "deepseek" | "google" | "minimax" | "mistral" | "openai" | "xai"
        | "xiaomi" | "zai" => return provider,
        _ => (),
    }
    let id = id.to_lowercase();
    let id = id.strip_prefix('~').unwrap_or(&id);
    let text = format!("{id} {}", name.to_lowercase());
    let families: &[(&str, &[&str])] = &[
        ("anthropic", &["claude", "anthropic"]),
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
    ];
    for (family, terms) in families {
        if terms.iter().any(|term| text.contains(term))
            || *family == "openai" && REASONING.is_match(&text)
        {
            return (*family).into();
        }
    }
    provider
}
