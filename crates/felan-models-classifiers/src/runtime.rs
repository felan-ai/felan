use crate::{
    ClassificationStopReason, ClassifierContext, ModelsClient, ProviderModel, RequestOptions,
    http::{cancelled, is_cancelled},
    js_trim, ordered_entries,
};
use async_trait::async_trait;
use felan_runtime::{
    CancellationToken, Classifier, ClassifierAnswer, ClassifierEvaluation,
    ClassifierEvaluationMetadata, ClassifierQuestion, ClassifierQuestions, ClassifierUsage, Error,
    Result,
};
use serde_json::{Value, json};
use std::{sync::Arc, time::Instant};

#[async_trait]
pub trait ClassifierRequestResolver: Send + Sync {
    async fn resolve(
        &self,
        model: &ProviderModel,
        signal: Option<&CancellationToken>,
    ) -> std::result::Result<RequestOptions, String>;
}

pub struct RuntimeClassifier {
    client: ModelsClient,
    model: ProviderModel,
    resolver: Arc<dyn ClassifierRequestResolver>,
}

impl RuntimeClassifier {
    pub fn new(
        client: ModelsClient,
        model: ProviderModel,
        resolver: Arc<dyn ClassifierRequestResolver>,
    ) -> Self {
        Self {
            client,
            model,
            resolver,
        }
    }
}

const ABORTED: &str = "Classifier request was aborted";
const REQUEST_FAILED: &str = "Classifier request failed";

#[async_trait]
impl Classifier for RuntimeClassifier {
    fn can_evaluate(&self, state: &Value, questions: &ClassifierQuestions) -> bool {
        prepare_batches(&self.model.id, state, questions).is_ok()
    }

    async fn classify(
        &self,
        state: &Value,
        questions: &ClassifierQuestions,
        signal: Option<&CancellationToken>,
    ) -> Result<ClassifierEvaluation> {
        let started = Instant::now();
        let mut evaluation = ClassifierEvaluation::default();
        let mut usage = ClassifierUsage {
            requests: 0,
            input_tokens: None,
            output_tokens: None,
            cost_usd: None,
        };
        let (mut input, mut output) = (None, None);
        for batch in prepare_batches(&self.model.id, state, questions)? {
            let mut options = tokio::select! {
                biased;
                _ = cancelled(signal) => return Err(Error::message(ABORTED)),
                options = self.resolver.resolve(&self.model, signal) => options.map_err(|_| {
                    Error::message(if is_cancelled(signal) { ABORTED } else { REQUEST_FAILED })
                })?,
            };
            options.timeout_ms = Some(20_000);
            options.max_retries = Some(0);
            let batch = batch
                .into_iter()
                .map(|(id, question)| (id.clone(), question.clone()))
                .collect();
            let result = self
                .client
                .classify(
                    &self.model,
                    ClassifierContext {
                        state,
                        questions: &batch,
                        images: &[],
                    },
                    &options,
                    signal,
                )
                .await;
            if is_cancelled(signal) || result.stop_reason == ClassificationStopReason::Aborted {
                return Err(Error::message(ABORTED));
            }
            if result.stop_reason != ClassificationStopReason::Stop {
                return Err(Error::message(REQUEST_FAILED));
            }
            if !valid_answers(&batch, &result.answers) {
                return Err(Error::message("Classifier returned an invalid answer"));
            }
            evaluation.answers.extend(result.answers);
            usage.requests += 1;
            if let Some(bill) = result.usage {
                add_usage(&mut input, bill.input);
                add_usage(&mut output, bill.output);
                if self.model.cost.input > 0. || self.model.cost.output > 0. {
                    add_usage(&mut usage.cost_usd, bill.cost.total);
                }
            }
        }
        usage.input_tokens = input.and_then(whole_tokens);
        usage.output_tokens = output.and_then(whole_tokens);
        evaluation.metadata = Some(ClassifierEvaluationMetadata {
            provider: Some(self.model.provider.clone()),
            model: Some(self.model.id.clone()),
            usage: Some(usage),
            elapsed_ms: Some(started.elapsed().as_millis() as f64),
        });
        Ok(evaluation)
    }
}

type Batch<'a> = Vec<(&'a String, &'a ClassifierQuestion)>;

fn prepare_batches<'a>(
    model: &str,
    state: &Value,
    questions: &'a ClassifierQuestions,
) -> Result<Vec<Batch<'a>>> {
    const MAX_ITEM_BYTES: usize = 32_000;
    const MAX_BATCH_BYTES: usize = 64_000;
    const MAX_INSTRUCTIONS_BYTES: usize = 4096;
    if felan_json::to_string(state).len() > MAX_ITEM_BYTES {
        return Err(Error::message("Classifier state exceeds the size budget"));
    }
    if !state.is_object() {
        return Err(Error::message("Classifier state must be a JSON object"));
    }
    if questions.is_empty() {
        return Err(Error::message("Classifier questions are required"));
    }
    let overhead =
        felan_json::to_string(&json!({"model":model,"state":state,"questions":{}})).len();
    let mut batches = Vec::new();
    let mut batch = Vec::new();
    let mut bytes = overhead;
    for (id, question) in ordered_entries(questions) {
        let instructions = match question {
            ClassifierQuestion::Choice { instructions, .. }
            | ClassifierQuestion::Bool { instructions, .. }
            | ClassifierQuestion::Score { instructions, .. } => instructions,
        };
        if js_trim(id).is_empty()
            || id.encode_utf16().count() > 128
            || js_trim(instructions).is_empty()
            || instructions.len() > MAX_INSTRUCTIONS_BYTES
        {
            return Err(Error::message("Classifier question is invalid"));
        }
        match question {
            ClassifierQuestion::Choice { criteria, .. } if !(2..=16).contains(&criteria.len()) => {
                return Err(Error::message("Classifier choice criteria are invalid"));
            }
            ClassifierQuestion::Score { criteria, .. } if !(2..=16).contains(&criteria.len()) => {
                return Err(Error::message("Classifier score criteria are invalid"));
            }
            _ => {}
        }
        let added = felan_json::to_string(&json!({id:question})).len() + 1;
        if overhead + added > MAX_ITEM_BYTES {
            return Err(Error::message(
                "Classifier question exceeds the size budget",
            ));
        }
        if !batch.is_empty() && bytes + added > MAX_BATCH_BYTES {
            batches.push(std::mem::take(&mut batch));
            bytes = overhead;
        }
        batch.push((id, question));
        bytes += added;
    }
    batches.push(batch);
    Ok(batches)
}

fn valid_answers(
    questions: &ClassifierQuestions,
    answers: &indexmap::IndexMap<String, ClassifierAnswer>,
) -> bool {
    let unit = |n: f64| (0. ..=1.).contains(&n);
    questions
        .iter()
        .all(|(id, question)| match (question, answers.get(id)) {
            (ClassifierQuestion::Bool { .. }, Some(ClassifierAnswer::Bool { probability })) => {
                unit(*probability)
            }
            (
                ClassifierQuestion::Choice { criteria, .. },
                Some(ClassifierAnswer::Choice {
                    choice,
                    probabilities,
                    confidence,
                }),
            ) => {
                criteria.contains_key(choice)
                    && confidence.is_none_or(unit)
                    && probabilities
                        .as_ref()
                        .is_none_or(|p| p.values().copied().all(unit))
            }
            (
                ClassifierQuestion::Score { .. },
                Some(ClassifierAnswer::Score { score, confidence }),
            ) => score.is_finite() && confidence.is_none_or(unit),
            _ => false,
        })
}

fn add_usage(total: &mut Option<f64>, value: f64) {
    if value.is_finite() && value >= 0. {
        *total = Some(total.unwrap_or_default() + value);
    }
}

fn whole_tokens(value: f64) -> Option<u64> {
    (value.fract() == 0. && value >= 0. && value < u64::MAX as f64).then_some(value as u64)
}
