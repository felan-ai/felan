use felan_models::{Model, ModelReference};
use indexmap::IndexMap;
use serde_json::Value;

pub const FELAN_DEFAULT_MODEL_PER_PROVIDER: &[(&str, &str)] = &[
    ("amazon-bedrock", "us.anthropic.claude-opus-5"),
    ("ant-ling", "Ling-3.1-flash"),
    ("anthropic", "claude-opus-5"),
    ("openai", "gpt-5.6-sol"),
    ("azure", "gpt-5.6-sol"),
    ("openai-codex", "gpt-5.6-sol"),
    ("radius", "deepseek-v4.1-flash"),
    ("nvidia", "nvidia/nemotron-3.5-super-vl-120b-a12b"),
    ("deepseek", "deepseek-v4-pro"),
    ("discretestack", "discretestack-max"),
    ("google", "gemini-3.8-flash"),
    ("google-vertex", "gemini-3.8-flash"),
    ("github-copilot", "gpt-5.6-sol"),
    ("openrouter", "moonshotai/kimi-k3"),
    ("vercel-ai-gateway", "zai/glm-5.3"),
    ("xai", "grok-4.6"),
    ("groq", "openai/gpt-oss-120b"),
    ("cerebras", "gpt-oss-120b"),
    ("zai", "glm-5.3"),
    ("zai-coding-cn", "glm-5.3"),
    ("mistral", "mistral-medium-latest"),
    ("minimax", "MiniMax-M3"),
    ("minimax-cn", "MiniMax-M3"),
    ("meta", "muse-spark-1.3"),
    ("moonshotai", "kimi-k3"),
    ("moonshotai-cn", "kimi-k3"),
    ("huggingface", "moonshotai/Kimi-K3"),
    ("fireworks", "accounts/fireworks/models/kimi-k3"),
    ("together", "moonshotai/Kimi-K3"),
    ("baseten", "zai-org/GLM-5.3"),
    ("opencode", "kimi-k3"),
    ("opencode-go", "kimi-k3"),
    ("kimi-coding", "k3"),
    ("cloudflare-workers-ai", "@cf/zai-org/glm-5.3"),
    ("cloudflare-ai-gateway", "workers-ai/@cf/zai-org/glm-5.3"),
    ("qwen-token-plan", "qwen3.8-max"),
    ("qwen-token-plan-cn", "qwen3.8-max"),
    ("qwen-token-plan-individual", "qwen3.8-max"),
    ("qwen-token-plan-individual-cn", "qwen3.8-max"),
    ("xiaomi", "mimo-v2.6-pro"),
    ("xiaomi-token-plan-cn", "mimo-v2.6-pro"),
    ("xiaomi-token-plan-ams", "mimo-v2.6-pro"),
    ("xiaomi-token-plan-sgp", "mimo-v2.6-pro"),
];

const DEFAULT_THINKING_LEVEL: &str = "medium";

pub fn felan_default_model(provider: &str) -> Option<&'static str> {
    FELAN_DEFAULT_MODEL_PER_PROVIDER
        .iter()
        .find_map(|&(id, model)| (provider == id).then_some(model))
}

pub struct ScopedModel<'a> {
    pub model: &'a Model,
    pub thinking_level: Option<&'a str>,
}

#[derive(Default)]
pub struct InitialModelOptions<'a> {
    pub scoped_models: &'a [ScopedModel<'a>],
    pub is_continuing: bool,
    pub default_model: Option<&'a ModelReference>,
    pub default_thinking_level: Option<&'a str>,
    pub model_thinking_levels: Option<&'a IndexMap<String, String>>,
    pub available_models: &'a [&'a Model],
}

pub struct InitialModel<'a> {
    pub model: Option<&'a Model>,
    pub thinking_level: &'a str,
}

pub fn select_initial_model<'a>(
    options: InitialModelOptions<'a>,
    find_model: impl FnOnce(&ModelReference) -> Option<&'a Model>,
    has_configured_auth: impl FnOnce(&str) -> bool,
) -> InitialModel<'a> {
    let per_model = |provider: &str, id: &str| {
        options
            .model_thinking_levels?
            .get(&format!("{provider}/{id}"))
            .map(String::as_str)
    };
    if !options.is_continuing
        && let Some(scoped) = options.scoped_models.first()
    {
        return InitialModel {
            model: Some(scoped.model),
            thinking_level: scoped
                .thinking_level
                .or_else(|| per_model(&scoped.model.provider, &scoped.model.id))
                .or(options.default_thinking_level)
                .unwrap_or(DEFAULT_THINKING_LEVEL),
        };
    }
    if let Some(reference) = options.default_model
        && !reference.provider.is_empty()
        && !reference.id.is_empty()
        && let Some(model) = find_model(reference)
        && has_configured_auth(&model.provider)
    {
        return InitialModel {
            model: Some(model),
            thinking_level: per_model(&reference.provider, &reference.id)
                .filter(|level| !level.is_empty())
                .or(options
                    .default_thinking_level
                    .filter(|level| !level.is_empty()))
                .unwrap_or(DEFAULT_THINKING_LEVEL),
        };
    }
    let model = FELAN_DEFAULT_MODEL_PER_PROVIDER
        .iter()
        .find_map(|&(provider, id)| {
            options
                .available_models
                .iter()
                .copied()
                .find(|model| model.provider == provider && model.id == id)
        })
        .or_else(|| options.available_models.first().copied());
    InitialModel {
        model,
        thinking_level: DEFAULT_THINKING_LEVEL,
    }
}

pub struct ClassifierSelection<'a> {
    pub model: Option<&'a Value>,
    pub warnings: &'static [&'static str],
}

pub fn select_local_classifier_model<'a>(
    available: impl IntoIterator<Item = &'a Value>,
    configured: &str,
) -> ClassifierSelection<'a> {
    let mut best = None;
    let mut priority = u8::MAX;
    for model in available {
        let Some((provider, id)) = model["provider"].as_str().zip(model["id"].as_str()) else {
            continue;
        };
        if configured != "auto"
            && configured
                .strip_prefix(provider)
                .and_then(|rest| rest.strip_prefix('/'))
                == Some(id)
        {
            return ClassifierSelection {
                model: Some(model),
                warnings: &[],
            };
        }
        let rank = classifier_preference(provider, id);
        if rank < priority {
            priority = rank;
            best = Some(model);
        }
    }
    ClassifierSelection {
        model: best,
        warnings: if configured == "auto" {
            &[]
        } else {
            &["Configured classifier model is unavailable; using Auto."]
        },
    }
}

fn classifier_preference(provider: &str, id: &str) -> u8 {
    match (provider, id) {
        ("typesafe", "jev-latest") => 0,
        ("openrouter", "typesafe/jev-1.13") => 1,
        _ if id.split_inclusive('/').any(|part| {
            part.get(..3)
                .is_some_and(|head| head.eq_ignore_ascii_case("jev"))
                && matches!(part.as_bytes().get(3), None | Some(b'-' | b'.'))
        }) =>
        {
            2
        }
        _ => 3,
    }
}
