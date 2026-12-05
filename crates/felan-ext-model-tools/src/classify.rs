use super::{blank, result};
use felan_agent::{AgentToolResult, CancellationToken};
use felan_extension::Result;
use felan_runtime::{
    AgentRuntime, ClassifierAnswer as A, ClassifierEvaluation, ClassifierQuestion as Q,
    ClassifierQuestions,
};
use serde_json::{Map, Value, json};
use std::time::Instant;

const INVALID: &str = "Invalid classifier request. Provide a JSON object and valid nonempty choice, bool or score questions within the classifier input budgets.";
const FAILED: &str = "Classification failed. Check the configured classifier and request.";
const CANCELLED: &str = "Classification was cancelled.";

fn validate(input: &Value) -> Option<ClassifierQuestions> {
    if input.as_object()?.len() != 2 || !input["state"].is_object() {
        return None;
    }
    let state_bytes = felan_json::to_string(&input["state"]).len();
    if state_bytes > 32_000 {
        return None;
    }
    let overhead = r#"{"model":"","state":{},"questions":{}}"#.len() - 2 + state_bytes;
    let entries = input["questions"].as_object()?;
    if entries.is_empty() {
        return None;
    }
    let mut questions = ClassifierQuestions::new();
    for (id, value) in entries {
        let instructions = value["instructions"].as_str()?;
        if value.as_object()?.len() != 3
            || blank(id)
            || id.encode_utf16().count() > 128
            || blank(instructions)
            || instructions.len() > 4096
        {
            return None;
        }
        let entry_bytes =
            felan_json::to_string(&json!(id)).len() + felan_json::to_string(value).len() + 3;
        if overhead + entry_bytes + 1 > 32_000 {
            return None;
        }
        let q = serde::Deserialize::deserialize(value).ok()?;
        let length = match &q {
            Q::Choice { criteria, .. } => criteria.len(),
            Q::Score { criteria, .. } => criteria.len(),
            Q::Bool { .. } => {
                if value["criteria"].as_object()?.len() != 2 {
                    return None;
                }
                2
            }
        };
        if !(2..=16).contains(&length) {
            return None;
        }
        questions.insert(id.clone(), q);
    }
    Some(questions)
}

fn details(
    questions: &ClassifierQuestions,
    evaluation: ClassifierEvaluation,
    elapsed: f64,
) -> Result<Value> {
    let mut answers = Map::new();
    let unit = |v: &f64| (0.0..=1.0).contains(v);
    for (id, q) in questions {
        let a = evaluation.answers.get(id).ok_or(FAILED)?;
        let ok = match (q, a) {
            (Q::Bool { .. }, A::Bool { probability }) => unit(probability),
            (
                Q::Choice { criteria, .. },
                A::Choice {
                    choice,
                    probabilities,
                    confidence,
                },
            ) => {
                criteria.contains_key(choice)
                    && probabilities.as_ref().is_none_or(|p| p.values().all(unit))
                    && confidence.as_ref().is_none_or(unit)
            }
            (Q::Score { .. }, A::Score { score, confidence }) => {
                score.is_finite() && confidence.as_ref().is_none_or(unit)
            }
            _ => false,
        };
        if !ok {
            return Err(FAILED.into());
        }
        answers.insert(id.clone(), json!(a));
    }
    let m = evaluation.metadata.unwrap_or_default();
    let mut meta = Map::new();
    if let Some(p) = m.provider {
        meta.insert("provider".into(), json!(p));
    }
    if let Some(p) = m.model {
        meta.insert("model".into(), json!(p));
    }
    let valid = |v: &f64| v.is_finite() && *v >= 0.;
    meta.insert(
        "elapsedMs".into(),
        json!(m.elapsed_ms.filter(valid).unwrap_or(elapsed)),
    );
    if let Some(mut usage) = m.usage {
        usage.cost_usd = usage.cost_usd.filter(valid);
        meta.insert("usage".into(), json!(usage));
    }
    Ok(json!({"answers":answers,"metadata":meta}))
}

pub(super) async fn execute(
    runtime: &dyn AgentRuntime,
    input: &Value,
    signal: &CancellationToken,
) -> Result<AgentToolResult> {
    let started = Instant::now();
    let questions = validate(input).ok_or(INVALID)?;
    if signal.is_cancelled() {
        return Err(CANCELLED.into());
    }
    let classifier = runtime.classifier().ok_or(FAILED)?;
    if !classifier.can_evaluate(&input["state"], &questions) {
        return Err(if signal.is_cancelled() {
            CANCELLED
        } else {
            FAILED
        }
        .into());
    }
    let response = classifier
        .classify(&input["state"], &questions, Some(signal))
        .await;
    if signal.is_cancelled() {
        return Err(CANCELLED.into());
    }
    Ok(result(details(
        &questions,
        response.map_err(|_| FAILED)?,
        started.elapsed().as_millis() as f64,
    )?))
}
