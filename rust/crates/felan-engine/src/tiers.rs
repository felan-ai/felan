use felan_models::ModelReference;
use regex::Regex;
use std::sync::LazyLock;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Tier {
    Xhigh,
    High,
    Medium,
    Low,
}
use Tier::*;
impl Tier {
    pub fn as_str(self) -> &'static str {
        match self {
            Xhigh => "xhigh",
            High => "high",
            Medium => "medium",
            Low => "low",
        }
    }
    pub fn parse(s: &str) -> Option<Self> {
        [Xhigh, High, Medium, Low]
            .into_iter()
            .find(|t| t.as_str() == s)
    }
}
#[derive(Clone, Copy)]
pub struct Candidate<'a> {
    pub provider: &'a str,
    pub id: &'a str,
    pub name: Option<&'a str>,
}
impl<'a> From<&'a felan_models::Model> for Candidate<'a> {
    fn from(m: &'a felan_models::Model) -> Self {
        Self {
            provider: &m.provider,
            id: &m.id,
            name: Some(&m.name),
        }
    }
}
pub fn parse_reference(s: &str) -> Option<ModelReference> {
    let (p, id) = s.split_once('/')?;
    let (p, id) = (crate::prompt::trim(p), crate::prompt::trim(id));
    if p.is_empty() || id.is_empty() {
        return None;
    }
    Some(ModelReference {
        provider: p.into(),
        id: id.into(),
    })
}
pub fn format_reference(m: Candidate<'_>) -> String {
    format!("{}/{}", m.provider, m.id)
}
macro_rules! re {
    ($p:literal) => {{
        static RE: LazyLock<Regex> = LazyLock::new(|| Regex::new($p).expect("fixed model pattern"));
        &*RE
    }};
}
fn normalized(m: Candidate<'_>) -> String {
    m.id.strip_prefix('~').unwrap_or(m.id).to_lowercase()
}
pub fn family(m: Candidate<'_>) -> String {
    let provider = m.provider.to_lowercase();
    match provider.as_str() {
        "google-vertex" => return "google".into(),
        "openai-codex" => return "openai".into(),
        "kimi-coding" | "moonshotai" | "moonshotai-cn" => return "kimi".into(),
        "minimax-cn" => return "minimax".into(),
        "zai-coding-cn" => return "zai".into(),
        "anthropic" | "deepseek" | "google" | "minimax" | "mistral" | "openai" | "xai"
        | "xiaomi" | "zai" => return provider,
        _ => (),
    };
    let text = format!("{} {}", normalized(m), m.name.unwrap_or("").to_lowercase());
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
        if names.iter().any(|s| text.contains(s))
            || f == "openai" && re!(r"(?:^|[/_.-])o[134](?:[/_.-]|$)").is_match(&text)
        {
            return f.into();
        }
    }
    provider
}
fn token(id: &str, t: &str) -> bool {
    id.match_indices(t).any(|(i, _)| {
        (i == 0 || id.as_bytes()[i - 1] == b'-')
            && (i + t.len() == id.len() || id.as_bytes()[i + t.len()] == b'-')
    })
}
pub fn strength(m: Candidate<'_>) -> Tier {
    let id = normalized(m);
    let any = |tokens: &[&str]| tokens.iter().any(|s| token(&id, s));
    let role = |high: &[&str], low: &[&str], fallback: Tier| {
        if any(low) {
            Low
        } else if any(high) {
            High
        } else {
            fallback
        }
    };
    let size = re!(r"(?:^|-)([0-9]+(?:\.[0-9]+)?)b(?:-|$)")
        .captures_iter(&id)
        .filter_map(|s| s[1].parse::<f64>().ok().filter(|n| n.is_finite()))
        .reduce(f64::max);
    let param = match size {
        Some(n) if n >= 100. => High,
        Some(n) if n <= 32. => Low,
        _ => Medium,
    };
    let generic = if any(&[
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
        Low
    } else if any(&["astra", "fable"]) {
        Xhigh
    } else if any(&[
        "opus", "sol", "ultra", "premier", "max", "pro", "large", "reasoner", "thinking",
    ]) {
        High
    } else {
        param
    };
    match family(m).as_str() {
        "openai" => {
            if any(&["astra"]) {
                Xhigh
            } else {
                role(
                    &["sol", "pro", "o1", "o3"],
                    &["luna", "nano", "mini", "spark"],
                    if re!(r"gpt-5\.5(?:-|$)").is_match(&id) {
                        High
                    } else {
                        generic
                    },
                )
            }
        }
        "anthropic" => {
            if any(&["fable"]) {
                Xhigh
            } else if any(&["opus"]) {
                High
            } else if any(&["haiku"]) {
                Low
            } else {
                Medium
            }
        }
        "google" => {
            if re!(r"flash[-_.]?lite").is_match(&id) {
                Low
            } else if any(&["pro", "max"]) || id.contains("deep-research") {
                High
            } else if any(&["flash"]) {
                Medium
            } else {
                generic
            }
        }
        "deepseek" => role(&["pro", "r1", "reasoner"], &["flash"], Medium),
        "qwen" => role(&["max"], &["flash", "mini"], param),
        "kimi" => {
            if any(&["k3", "thinking"]) {
                High
            } else if re!(r"kimi-k2(?:-|$)").is_match(&id) && !re!(r"kimi-k2\.[5-9]").is_match(&id)
            {
                Low
            } else {
                Medium
            }
        }
        "zai" => {
            if any(&["flash", "air"]) {
                Low
            } else if re!(r"glm-5(?:\.[0-9]+)?(?:-|$)").is_match(&id) && !any(&["turbo"]) {
                High
            } else {
                Medium
            }
        }
        "mistral" => role(&["large"], &["small", "ministral", "nemo"], Medium),
        "xai" => {
            if any(&["fast", "non-reasoning"]) {
                Low
            } else if any(&["grok"]) && !id.contains("build") {
                High
            } else {
                Medium
            }
        }
        "minimax" => role(&["m3"], &[], Medium),
        "xiaomi" => role(&["pro"], &["flash", "mini"], generic),
        "amazon" => role(&["premier"], &["lite", "micro"], generic),
        "nvidia" => role(&["ultra"], &["nano"], generic),
        _ => generic,
    }
}
fn priority(m: Candidate<'_>, tier: Tier) -> f64 {
    let id = normalized(m);
    let tokens: &[&str] = match (family(m).as_str(), tier) {
        ("openai", Xhigh) => &["astra"],
        ("openai", High) => &["sol", "pro"],
        ("openai", Medium) => &["terra"],
        ("openai", Low) => &["luna", "nano", "mini", "spark"],
        ("anthropic", Xhigh) => &["fable"],
        ("anthropic", High) => &["opus"],
        ("google", High) => &["pro"],
        ("google", Medium) => &["flash"],
        ("google", Low) => &["flash-lite"],
        ("deepseek", High) => &["pro", "r1", "reasoner"],
        ("qwen", High) => &["max"],
        ("qwen", Low) => &["flash", "mini"],
        ("kimi", High) => &["k3", "thinking"],
        ("mistral", High) => &["large"],
        ("mistral", Low) => &["small", "ministral", "nemo"],
        _ => &[],
    };
    let role = tokens
        .iter()
        .rev()
        .rposition(|t| token(&id, t))
        .map_or(0, |i| i + 1);
    let mut numbers = re!(r"[0-9]+(?:\.[0-9]+)?")
        .find_iter(&id)
        .filter_map(|s| s.as_str().parse::<f64>().ok());
    let primary = numbers.next().unwrap_or(0.);
    let secondary = numbers
        .next()
        .filter(|n| primary.fract() == 0. && *n < 100.)
        .unwrap_or(0.);
    role as f64 * 1e6 + primary * 1000. + secondary
}
pub fn select<'a>(
    tier: Tier,
    candidates: &[Candidate<'a>],
    preferred: Option<Candidate<'_>>,
    classify: impl Fn(Candidate<'a>) -> Option<Tier>,
) -> Option<Candidate<'a>> {
    let rank = |m: Candidate<'_>| {
        let Some(p) = preferred else {
            return 4;
        };
        let same = m.provider.to_lowercase() == p.provider.to_lowercase();
        if format_reference(m).to_lowercase() == format_reference(p).to_lowercase() {
            0
        } else {
            match (same, family(m) == family(p)) {
                (true, true) => 1,
                (true, false) => 2,
                (false, true) => 3,
                _ => 4,
            }
        }
    };
    candidates
        .iter()
        .copied()
        .filter(|c| classify(*c) == Some(tier))
        .min_by(|a, b| {
            rank(*a)
                .cmp(&rank(*b))
                .then_with(|| priority(*b, tier).total_cmp(&priority(*a, tier)))
        })
}
