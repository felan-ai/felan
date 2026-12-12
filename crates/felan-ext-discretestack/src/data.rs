use felan_models::{Model, ModelCost};
use serde_json::json;
use std::sync::LazyLock;

pub const DISCRETESTACK_PROVIDER_ID: &str = "discretestack";
pub const DISCRETESTACK_PROVIDER_NAME: &str = "DiscreteStack";
pub const DISCRETESTACK_API_KEY_ENV: &str = "DISCRETESTACK_API_KEY";
pub const DISCRETESTACK_KEY_TYPE_ENV: &str = "DISCRETESTACK_KEY_TYPE";
pub const DISCRETESTACK_USER_BASE_URL: &str = "https://api.discretestack.eu/v1";
pub const DISCRETESTACK_PROVIDER_BASE_URL: &str = "https://api.discretestack.eu/provider/v1";

const GATEWAY_CONTEXT_TOKENS: f64 = 1_048_576.;
const MAX_OUTPUT_TOKENS: f64 = 64_000.;

pub static DISCRETESTACK_MODELS: LazyLock<[Model; 2]> = LazyLock::new(|| {
    [
        model("discretestack-max", "DiscreteStack Max", 0.07, 0.18, 0.002),
        model(
            "discretestack-compact",
            "DiscreteStack Compact",
            0.05,
            0.2,
            0.015,
        ),
    ]
});

fn model(id: &str, name: &str, input: f64, output: f64, cache_read: f64) -> Model {
    Model {
        rank: None,
        label: None,
        id: id.into(),
        name: name.into(),
        api: "openai-completions".into(),
        provider: DISCRETESTACK_PROVIDER_ID.into(),
        base_url: DISCRETESTACK_USER_BASE_URL.into(),
        reasoning: true,
        thinking_level_map: Some(
            [
                ("off", Some("none")),
                ("minimal", Some("none")),
                ("low", Some("low")),
                ("medium", None),
                ("high", Some("high")),
                ("xhigh", None),
                ("max", Some("max")),
            ]
            .into_iter()
            .map(|(level, effort)| (level.into(), effort.map(str::to_owned)))
            .collect(),
        ),
        input: vec!["text".into(), "image".into()],
        input_limits: None,
        cost: ModelCost {
            input,
            output,
            cache_read,
            ..Default::default()
        },
        prompt_cache: None,
        context_window: GATEWAY_CONTEXT_TOKENS - MAX_OUTPUT_TOKENS,
        max_tokens: MAX_OUTPUT_TOKENS,
        sampling_params: None,
        sampling_params_by_thinking_level: None,
        headers: None,
        // The gateway uses x-session-id to partition its cache for keys shared by multiple users.
        compat: Some(
            json!({
                "supportsStore": false,
                "supportsDeveloperRole": false,
                "supportsReasoningEffort": true,
                "maxTokensField": "max_tokens",
                "sendSessionAffinityHeaders": true,
                "sessionAffinityFormat": "openrouter",
            })
            .as_object()
            .unwrap()
            .clone(),
        ),
        r#type: None,
    }
}
