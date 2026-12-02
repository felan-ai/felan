use crate::{SessionTitlePreparation, models::is_candidate, text};
use felan_extension::services::TextModelInfo;
use icu_collator::{Collator, CollatorBorrowed};
use regex::Regex;
use std::{cmp::Ordering, sync::LazyLock};

macro_rules! re {
    ($pattern:literal) => {{
        static RE: LazyLock<Regex> =
            LazyLock::new(|| Regex::new($pattern).expect("fixed model pattern"));
        &*RE
    }};
}

fn family(model: &TextModelInfo, id: &str) -> String {
    let provider = model.provider.to_lowercase();
    match provider.as_str() {
        "google-vertex" => return "google".into(),
        "openai-codex" => return "openai".into(),
        "kimi-coding" | "moonshotai" | "moonshotai-cn" => return "kimi".into(),
        "minimax-cn" => return "minimax".into(),
        "zai-coding-cn" => return "zai".into(),
        "anthropic" | "deepseek" | "google" | "minimax" | "mistral" | "openai" | "xai"
        | "xiaomi" | "zai" => return provider,
        _ => {}
    }
    let text = format!("{id} {}", model.name.to_lowercase());
    for (family, terms) in [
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
        if terms.iter().any(|term| text.contains(term))
            || family == "openai" && re!(r"(?:^|[/_.-])o[134](?:[/_.-]|$)").is_match(&text)
        {
            return family.into();
        }
    }
    provider
}

fn normalized_id(id: &str) -> String {
    id.strip_prefix('~').unwrap_or(id).to_lowercase()
}

fn token(id: &str, term: &str) -> bool {
    id.match_indices(term).any(|(i, _)| {
        (i == 0 || id.as_bytes()[i - 1] == b'-')
            && (i + term.len() == id.len() || id.as_bytes()[i + term.len()] == b'-')
    })
}

fn low_parameter_count(id: &str) -> bool {
    re!(r"(?:^|-)([0-9]+(?:\.[0-9]+)?)b(?:-|$)")
        .captures_iter(id)
        .filter_map(|m| m[1].parse::<f64>().ok().filter(|n| n.is_finite()))
        .reduce(f64::max)
        .is_some_and(|size| size <= 32.)
}

fn low_tier(family: &str, id: &str) -> bool {
    let any = |terms: &[&str]| terms.iter().any(|term| token(id, term));
    let generic = || {
        any(&[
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
        ]) || (!any(&[
            "astra", "fable", "opus", "sol", "ultra", "premier", "max", "pro", "large", "reasoner",
            "thinking",
        ]) && low_parameter_count(id))
    };
    match family {
        "openai" => {
            !token(id, "astra")
                && (any(&["luna", "nano", "mini", "spark"])
                    || (!any(&["sol", "pro", "o1", "o3"])
                        && !re!(r"gpt-5\.5(?:-|$)").is_match(id)
                        && generic()))
        }
        "anthropic" => token(id, "haiku") && !any(&["fable", "opus"]),
        "google" => {
            re!(r"flash[-_.]?lite").is_match(id)
                || (!any(&["pro", "max", "flash"]) && !id.contains("deep-research") && generic())
        }
        "deepseek" => token(id, "flash"),
        "qwen" => any(&["flash", "mini"]) || (!token(id, "max") && low_parameter_count(id)),
        "kimi" => {
            !any(&["k3", "thinking"])
                && re!(r"kimi-k2(?:-|$)").is_match(id)
                && !re!(r"kimi-k2\.[5-9]").is_match(id)
        }
        "zai" => any(&["flash", "air"]),
        "mistral" => any(&["small", "ministral", "nemo"]),
        "xai" => any(&["fast", "non-reasoning"]),
        "minimax" => false,
        "xiaomi" => any(&["flash", "mini"]) || (!token(id, "pro") && generic()),
        "amazon" => any(&["lite", "micro"]) || (!token(id, "premier") && generic()),
        "nvidia" => token(id, "nano") || (!token(id, "ultra") && generic()),
        _ => generic(),
    }
}

fn priority(family: &str, id: &str) -> f64 {
    let roles: &[&str] = match family {
        "openai" => &["luna", "nano", "mini", "spark"],
        "google" => &["flash-lite"],
        "qwen" => &["flash", "mini"],
        "mistral" => &["small", "ministral", "nemo"],
        _ => &[],
    };
    let role = roles
        .iter()
        .position(|term| token(id, term))
        .map_or(0, |i| roles.len() - i);
    let mut numbers = re!(r"[0-9]+(?:\.[0-9]+)?")
        .find_iter(id)
        .filter_map(|m| m.as_str().parse::<f64>().ok());
    let primary = numbers.next().unwrap_or(0.);
    let secondary = numbers
        .next()
        .filter(|n| primary.fract() == 0. && *n < 100.)
        .unwrap_or(0.);
    role as f64 * 1_000_000. + primary * 1_000. + secondary
}

fn collate(left: &str, right: &str) -> Ordering {
    static COLLATOR: LazyLock<CollatorBorrowed<'static>> = LazyLock::new(|| {
        Collator::try_new(Default::default(), Default::default())
            .expect("built-in ICU collation data")
    });
    COLLATOR.compare(left, right)
}

pub(crate) fn select<'a>(
    preparation: &'a SessionTitlePreparation,
    current: &TextModelInfo,
) -> Option<&'a TextModelInfo> {
    let preferred = preparation.preferred_model.as_ref().unwrap_or(current);
    let preferred_family = family(preferred, &normalized_id(&preferred.id));
    let preferred_provider = preferred.provider.to_lowercase();
    let preferred_reference = format!("{preferred_provider}/{}", preferred.id.to_lowercase());
    let candidates = preparation
        .models
        .iter()
        .filter(|m| is_candidate(&preparation.provider, m));
    let low = candidates
        .clone()
        .filter_map(|m| {
            let id = normalized_id(&m.id);
            let family = family(m, &id);
            if !low_tier(&family, &id) {
                return None;
            }
            let provider = m.provider.to_lowercase();
            let rank = if format!("{provider}/{}", m.id.to_lowercase()) == preferred_reference {
                0
            } else {
                match (provider == preferred_provider, family == preferred_family) {
                    (true, true) => 1,
                    (true, false) => 2,
                    (false, true) => 3,
                    (false, false) => 4,
                }
            };
            Some((m, rank, priority(&family, &id)))
        })
        .min_by(|(_, ra, pa), (_, rb, pb)| {
            ra.cmp(rb)
                .then_with(|| pb.partial_cmp(pa).unwrap_or(Ordering::Equal))
        });
    if let Some((model, _, _)) = low {
        return Some(model);
    }
    let units = text::trim(&preparation.prompt)
        .encode_utf16()
        .take(text::PROMPT_LIMIT)
        .count();
    let tokens = (text::SYSTEM_PROMPT.len() + units).div_ceil(4).max(1) as f64;
    let cost =
        |m: &TextModelInfo| tokens * m.cost.input + f64::from(text::MAX_TOKENS) * m.cost.output;
    candidates.reduce(|cheapest, candidate| {
        let difference = cost(candidate) - cost(cheapest);
        if difference < 0. || (difference == 0. && collate(&candidate.id, &cheapest.id).is_lt()) {
            candidate
        } else {
            cheapest
        }
    })
}
