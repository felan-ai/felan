use felan_extension::automation::{
    ComparisonKind, SavingsCategory, SavingsMeasurement, SavingsOutcome, TokenUsage,
};
use felan_models::{Model, ModelReference};
use serde_json::Value;

const BASELINE_OUTPUT_TOKENS: f64 = 4_187.0;
const CONCISE_OUTPUT_TOKENS: f64 = 3_500.0;

pub(crate) fn measure(model: &Model, message: &Value) -> Option<SavingsMeasurement> {
    if message["role"] != "assistant"
        || matches!(message["stopReason"].as_str(), Some("aborted" | "error"))
    {
        return None;
    }
    let bytes: usize = message["content"]
        .as_array()?
        .iter()
        .filter(|block| block["type"] == "text")
        .filter_map(|block| block["text"].as_str())
        .map(str::len)
        .sum();
    if bytes == 0 {
        return None;
    }
    let actual = bytes.div_ceil(4) as f64;
    let baseline = (actual * BASELINE_OUTPUT_TOKENS / CONCISE_OUTPUT_TOKENS).ceil();
    let outcome = |output| SavingsOutcome {
        cost_usd: None,
        model: Some(ModelReference {
            provider: model.provider.clone(),
            id: model.id.clone(),
        }),
        tokens: Some(TokenUsage {
            input: 0.0,
            output,
            cache_read: None,
            cache_write: None,
            cache_write_1h: None,
        }),
    };
    Some(SavingsMeasurement {
        category: SavingsCategory::OutputOptimization,
        operation: Some("concise-response".into()),
        baseline: outcome(baseline),
        actual: outcome(actual),
        kind: ComparisonKind::EstimatedBaseline,
        method: "concise-output-token-ratio-202609-v1".into(),
        calls: None,
        tool: None,
        techniques: Some(vec!["concise".into()]),
    })
}
