use felan_extension::ExtensionContext;
use felan_models::{Model, ModelReference};
use felan_runtime::{
    AgentRuntime, CancellationToken, ClassifierAnswer, ClassifierQuestion, ClassifierQuestions,
    Logger, LoggerFields,
};
use regex::Regex;
use serde_json::{Value, json};
use std::sync::LazyLock;

const INVALID_SELECTOR: &str =
    "model must be inherit, xhigh, high, medium, low, or an exact provider/model reference";
const QUESTION: &str = "model_tier";
static QUESTIONS: LazyLock<ClassifierQuestions> = LazyLock::new(|| {
    [(QUESTION.into(), ClassifierQuestion::Choice {
        instructions: "Given `subagent_type`, `agent_description`, `prompt`, and `description`, choose the model tier that matches the difficulty of the task the child agent must perform.".into(),
        criteria: [
            ("low", "Mechanical lookup, file reading or summarising, or simple edits."),
            ("medium", "Ordinary implementation or investigation."),
            ("high", "Difficult debugging, cross-cutting or risky changes, or code review."),
            ("xhigh", "Unusually complex architecture, design, planning, or high-stakes review."),
        ].map(|(key, value)| (key.into(), value.into())).into_iter().collect(),
    })].into_iter().collect()
});

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Tier {
    Low,
    Medium,
    High,
    Xhigh,
}
use Tier::{High, Low, Medium, Xhigh};

impl Tier {
    fn parse(value: &str) -> Option<Self> {
        match value {
            "low" => Some(Low),
            "medium" => Some(Medium),
            "high" => Some(High),
            "xhigh" => Some(Xhigh),
            _ => None,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Low => "low",
            Medium => "medium",
            High => "high",
            Xhigh => "xhigh",
        }
    }
}

pub(crate) async fn select(
    runtime: &dyn AgentRuntime,
    ctx: &ExtensionContext,
    descriptor: &Value,
    input: &Value,
    signal: &CancellationToken,
) -> Result<Option<ModelReference>, String> {
    let defined = descriptor.get("model");
    let requested = input.get("model");
    let parent = ctx.model.as_ref();
    if let Some(value) = defined
        .filter(|v| !v.is_null())
        .or(requested.filter(|v| !v.is_null()))
    {
        let selector = value.as_str().ok_or(INVALID_SELECTOR)?;
        let selected = js_trim(selector);
        return match selected {
            "" if selector.is_empty() => Ok(parent.and_then(reference)),
            "inherit" => parent
                .map(reference)
                .ok_or_else(|| "parent has no model to inherit".into()),
            _ => match Tier::parse(selected) {
                Some(tier) => resolve_tier(ctx, tier).await,
                None => parse_reference(selected)
                    .map(Some)
                    .ok_or_else(|| INVALID_SELECTOR.into()),
            },
        };
    }

    let kind = input["subagent_type"]
        .as_str()
        .or_else(|| descriptor["id"].as_str())
        .unwrap_or_default();
    if defined.is_none()
        && requested.is_none()
        && let Some(tier) = classify(runtime, descriptor, input, kind, signal).await
    {
        if let Ok(model) = resolve_tier(ctx, tier).await {
            return Ok(model);
        }
        let mut fields = decision(kind, "unavailable_tier");
        fields.insert("tier".into(), tier.name().into());
        logger(runtime).warn(
            fields,
            Some("subagent classifier tier unavailable; using the parent model"),
        );
    }
    Ok(parent.and_then(reference))
}

fn logger(runtime: &dyn AgentRuntime) -> std::sync::Arc<dyn Logger> {
    runtime.logger().child(
        [("component".into(), "subagent-model".into())]
            .into_iter()
            .collect(),
    )
}

fn decision(kind: &str, outcome: &str) -> LoggerFields {
    [
        ("event".into(), "decision".into()),
        ("outcome".into(), outcome.into()),
        ("type".into(), kind.into()),
    ]
    .into_iter()
    .collect()
}

async fn classify(
    runtime: &dyn AgentRuntime,
    descriptor: &Value,
    input: &Value,
    kind: &str,
    signal: &CancellationToken,
) -> Option<Tier> {
    let classifier = runtime.classifier()?;
    let log = logger(runtime);
    if signal.is_cancelled() {
        return None;
    }
    let state = json!({
        "prompt": input["prompt"],
        "description": input["description"],
        "subagent_type": kind,
        "agent_description": descriptor["description"],
    });
    let result = classifier.classify(&state, &QUESTIONS, Some(signal)).await;
    if signal.is_cancelled() {
        return None;
    }
    match result {
        Ok(result) => {
            let choice = match result.answers.get(QUESTION) {
                Some(ClassifierAnswer::Choice { choice, .. }) => Some(choice.as_str()),
                _ => None,
            };
            if let Some(tier) = choice.and_then(Tier::parse) {
                let mut fields = decision(kind, "classified");
                fields.insert("tier".into(), tier.name().into());
                if let Some(metadata) = result.metadata {
                    fields.insert("classifier".into(), json!(metadata));
                }
                log.debug(fields, Some("subagent model tier decision"));
                Some(tier)
            } else {
                let mut fields = decision(kind, "invalid_choice");
                if let Some(choice) = choice {
                    fields.insert("choice".into(), choice.into());
                }
                log.warn(
                    fields,
                    Some("subagent model tier classification returned an invalid choice"),
                );
                None
            }
        }
        Err(error) => {
            let mut fields = decision(kind, "failed");
            let mut detail = json!({"name": "Error", "message": error.to_string()});
            if let Some(code) = error.code() {
                detail["code"] = code.into();
            }
            fields.insert("error".into(), detail);
            log.warn(fields, Some("subagent model tier classification failed"));
            None
        }
    }
}

fn js_trim(text: &str) -> &str {
    text.trim_matches(|c| matches!(c, '\u{9}'..='\u{d}' | ' ' | '\u{a0}' | '\u{1680}' | '\u{2000}'..='\u{200a}' | '\u{2028}' | '\u{2029}' | '\u{202f}' | '\u{205f}' | '\u{3000}' | '\u{feff}'))
}

fn parse_reference(text: &str) -> Option<ModelReference> {
    let (provider, id) = text.split_once('/')?;
    let (provider, id) = (js_trim(provider), js_trim(id));
    (!provider.is_empty() && !id.is_empty()).then(|| ModelReference {
        provider: provider.into(),
        id: id.into(),
    })
}

fn reference(model: &Model) -> Option<ModelReference> {
    parse_reference(&format!("{}/{}", model.provider, model.id))
}

async fn resolve_tier(
    ctx: &ExtensionContext,
    tier: Tier,
) -> Result<Option<ModelReference>, String> {
    let scoped = ctx
        .session_access
        .as_ref()
        .map(|session| session.scoped_models())
        .transpose()?
        .unwrap_or_default();
    let preferred = ctx.model.as_ref();
    let selected = if !scoped.is_empty() {
        select_for_tier(tier, scoped.iter().map(|item| &item.model), preferred).map(reference)
    } else if let Some(registry) = &ctx.model_registry {
        let available = registry.get_available().await?;
        select_for_tier(tier, available.iter(), preferred).map(reference)
    } else {
        None
    };
    selected.ok_or_else(|| {
        format!(
            "no authenticated model is available for the {} tier",
            tier.name()
        )
    })
}

fn select_for_tier<'a>(
    tier: Tier,
    models: impl Iterator<Item = &'a Model>,
    preferred: Option<&Model>,
) -> Option<&'a Model> {
    let preferred = preferred.map(|m| {
        let provider = m.provider.to_lowercase();
        let id = m.id.to_lowercase();
        let family = model_family(&provider, normalized_id(&id), &m.name).to_owned();
        let reference = format!("{provider}/{id}");
        (provider, reference, family)
    });
    let mut best = None;
    for model in models {
        let provider = model.provider.to_lowercase();
        let id = model.id.to_lowercase();
        let normalized = normalized_id(&id);
        let family = model_family(&provider, normalized, &model.name);
        if strength(family, normalized) != tier {
            continue;
        }
        let rank = preferred.as_ref().map_or(4, |(p, reference, f)| {
            if reference
                .strip_prefix(provider.as_str())
                .and_then(|s| s.strip_prefix('/'))
                == Some(id.as_str())
            {
                return 0;
            }
            match (provider == *p, family == f) {
                (true, true) => 1,
                (true, false) => 2,
                (false, true) => 3,
                (false, false) => 4,
            }
        });
        let priority = priority(family, normalized, tier);
        if best.is_none_or(|(r, p, _)| rank < r || (rank == r && priority > p)) {
            best = Some((rank, priority, model));
        }
    }
    best.map(|(_, _, model)| model)
}

fn normalized_id(lowercase: &str) -> &str {
    lowercase.strip_prefix('~').unwrap_or(lowercase)
}

fn model_family<'a>(provider: &'a str, id: &str, name: &str) -> &'a str {
    match provider {
        "anthropic" | "deepseek" | "google" | "minimax" | "mistral" | "openai" | "xai"
        | "xiaomi" | "zai" => return provider,
        "google-vertex" => return "google",
        "kimi-coding" | "moonshotai" | "moonshotai-cn" => return "kimi",
        "minimax-cn" => return "minimax",
        "openai-codex" => return "openai",
        "zai-coding-cn" => return "zai",
        _ => {}
    }
    static OPENAI_ID: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?:^|[/_.-])o[134](?:[/_.-]|$)").unwrap());
    let text = format!("{id} {}", name.to_lowercase());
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
            || (family == "openai" && OPENAI_ID.is_match(&text))
        {
            return family;
        }
    }
    provider
}

fn token(id: &str, term: &str) -> bool {
    id.match_indices(term).any(|(start, _)| {
        let end = start + term.len();
        (start == 0 || id.as_bytes()[start - 1] == b'-')
            && (end == id.len() || id.as_bytes()[end] == b'-')
    })
}

fn strength(family: &str, id: &str) -> Tier {
    static GLM: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"glm-5(?:\.[0-9]+)?(?:-|$)").unwrap());
    static KIMI_NEW: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"kimi-k2\.[5-9]").unwrap());
    let has = |terms: &[&str]| terms.iter().any(|term| token(id, term));
    let role = |low: &[&str], high: &[&str]| {
        if has(low) {
            Some(Low)
        } else if has(high) {
            Some(High)
        } else {
            None
        }
    };
    let contains_through_end = |prefix| {
        id.ends_with(prefix)
            || id
                .match_indices(prefix)
                .any(|(i, m)| id.as_bytes().get(i + m.len()) == Some(&b'-'))
    };
    match family {
        "openai" if has(&["astra"]) => Xhigh,
        "openai" if has(&["luna", "nano", "mini", "spark"]) => Low,
        "openai" if has(&["sol", "pro", "o1", "o3"]) || contains_through_end("gpt-5.5") => High,
        "anthropic" if has(&["fable"]) => Xhigh,
        "anthropic" if has(&["opus"]) => High,
        "anthropic" if has(&["haiku"]) => Low,
        "anthropic" => Medium,
        "google"
            if ["flash-lite", "flash_lite", "flash.lite", "flashlite"]
                .iter()
                .any(|term| id.contains(term)) =>
        {
            Low
        }
        "google" if has(&["pro", "max"]) || id.contains("deep-research") => High,
        "google" if has(&["flash"]) => Medium,
        "deepseek" => role(&["flash"], &["pro", "r1", "reasoner"]).unwrap_or(Medium),
        "qwen" => role(&["flash", "mini"], &["max"]).unwrap_or_else(|| parameter_tier(id)),
        "kimi" if has(&["k3", "thinking"]) => High,
        "kimi" if contains_through_end("kimi-k2") && !KIMI_NEW.is_match(id) => Low,
        "kimi" => Medium,
        "zai" if has(&["flash", "air"]) => Low,
        "zai" if GLM.is_match(id) && !has(&["turbo"]) => High,
        "zai" => Medium,
        "mistral" => role(&["small", "ministral", "nemo"], &["large"]).unwrap_or(Medium),
        "xai" if has(&["fast", "non-reasoning"]) => Low,
        "xai" if has(&["grok"]) && !id.contains("build") => High,
        "xai" => Medium,
        "minimax" if has(&["m3"]) => High,
        "minimax" => Medium,
        _ => {
            let family_role = match family {
                "xiaomi" => role(&["flash", "mini"], &["pro"]),
                "amazon" => role(&["lite", "micro"], &["premier"]),
                "nvidia" => role(&["nano"], &["ultra"]),
                _ => None,
            };
            if let Some(tier) = family_role {
                tier
            } else if has(&[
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
            } else if has(&["astra", "fable"]) {
                Xhigh
            } else if has(&[
                "opus", "sol", "ultra", "premier", "max", "pro", "large", "reasoner", "thinking",
            ]) {
                High
            } else {
                parameter_tier(id)
            }
        }
    }
}

fn parameter_tier(id: &str) -> Tier {
    static SIZE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?:^|-)([0-9]+(?:\.[0-9]+)?)b(?:-|$)").unwrap());
    let largest = SIZE
        .captures_iter(id)
        .filter_map(|m| m[1].parse::<f64>().ok())
        .filter(|v| v.is_finite())
        .reduce(f64::max);
    match largest {
        Some(v) if v >= 100. => High,
        Some(v) if v <= 32. => Low,
        _ => Medium,
    }
}

fn priority(family: &str, id: &str, tier: Tier) -> f64 {
    let roles: &[&str] = match (family, tier) {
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
    let role = roles
        .iter()
        .position(|term| token(id, term))
        .map_or(0, |i| roles.len() - i);
    static VERSION: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[0-9]+(?:\.[0-9]+)?").unwrap());
    let mut versions = VERSION
        .find_iter(id)
        .filter_map(|m| m.as_str().parse::<f64>().ok());
    let primary = versions.next().unwrap_or(0.);
    let secondary = versions
        .next()
        .filter(|v| primary.fract() == 0. && *v < 100.)
        .unwrap_or(0.);
    role as f64 * 1_000_000. + (primary * 1_000. + secondary)
}

#[cfg(test)]
mod tests;
