use crate::{
    ModelsClient, ProviderModel, RequestOptions, SystemOneImageInput, apply_reported_cost,
    discovery::{DECISIONS, LLAMA, PI_DECISION, SYSTEM_ONE, WORKERS_AI},
    http::{Post, Transport, endpoint, is_cancelled},
    js_string, ordered_entries, pi, timestamp,
};
use felan_models::{CancellationToken, Usage, pricing::price_usage};
use felan_runtime::{ClassifierAnswer, ClassifierQuestion, ClassifierQuestions};
use indexmap::IndexMap;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::borrow::Cow;

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClassifierImage {
    pub mime_type: String,
    pub data: String,
}

pub struct ClassifierContext<'a> {
    pub state: &'a Value,
    pub questions: &'a ClassifierQuestions,
    pub images: &'a [ClassifierImage],
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum ClassificationStopReason {
    Stop,
    Error,
    Aborted,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Classification {
    pub api: String,
    pub provider: String,
    pub model: String,
    pub answers: IndexMap<String, ClassifierAnswer>,
    pub stop_reason: ClassificationStopReason,
    pub timestamp: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub response_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub usage: Option<Usage>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error_message: Option<String>,
}

impl ModelsClient {
    pub async fn classify(
        &self,
        model: &ProviderModel,
        context: ClassifierContext<'_>,
        options: &RequestOptions,
        signal: Option<&CancellationToken>,
    ) -> Classification {
        let mut output = Classification {
            api: model.api.clone(),
            provider: model.provider.clone(),
            model: model.id.clone(),
            answers: IndexMap::new(),
            stop_reason: ClassificationStopReason::Stop,
            timestamp: timestamp(),
            response_id: None,
            usage: None,
            error_message: None,
        };
        let model = classifier_model(model, options);
        if let Err(message) = self
            .run_classifier(&model, context, options, signal, &mut output)
            .await
        {
            output.stop_reason = if is_cancelled(signal) {
                ClassificationStopReason::Aborted
            } else {
                ClassificationStopReason::Error
            };
            output.error_message = Some(message);
        }
        output
    }

    async fn run_classifier(
        &self,
        model: &ProviderModel,
        context: ClassifierContext<'_>,
        options: &RequestOptions,
        signal: Option<&CancellationToken>,
        output: &mut Classification,
    ) -> Result<(), String> {
        if model.api == LLAMA {
            output.answers = crate::llama::classify(self, model, context, options, signal).await?;
            return Ok(());
        }
        let protocol = Protocol::for_api(&model.api)?;
        let label = protocol.label();
        let (url, body, image_opt_in) = if protocol == Protocol::Decisions {
            let url = endpoint(&model.base_url, "decisions")?;
            (url, decisions_request(model, &context)?, false)
        } else if protocol == Protocol::PiDecision {
            let body = pi::decision_request(model, &context, options)?;
            (endpoint(&model.base_url, "decision")?, body, false)
        } else {
            let (body, opt_in) = system_request(protocol, model, &context)?;
            let url = endpoint(
                &model.base_url,
                if protocol == Protocol::Workers {
                    "run"
                } else {
                    "systemone"
                },
            )?;
            (url, body, opt_in)
        };
        let body = Post {
            model,
            options,
            signal,
            transport: Transport::Json(label),
            image_opt_in,
            no_retry: if protocol == Protocol::Decisions {
                &[504]
            } else {
                &[]
            },
        }
        .send(self, url, body)
        .await?;
        let result = protocol.unwrap_result(&body)?;
        if protocol == Protocol::PiDecision {
            return pi::parse_decision(result, model, context.questions, output);
        }
        if protocol != Protocol::Decisions {
            output.response_id = result["id"]
                .as_str()
                .filter(|s| !s.is_empty())
                .map(str::to_owned);
        }
        output.usage = classifier_usage(&result["usage"], model);
        if protocol != Protocol::Decisions
            && model.is_openrouter()
            && let Some(usage) = &mut output.usage
        {
            apply_reported_cost(usage, &result["usage"]);
        }
        output.answers = parse_answers(protocol, &result["answers"], context.questions)?;
        Ok(())
    }
}

fn classifier_model<'a>(
    model: &'a ProviderModel,
    options: &RequestOptions,
) -> Cow<'a, ProviderModel> {
    let mut resolved = options
        .base_url
        .as_deref()
        .map_or_else(|| Cow::Borrowed(model.base_url.as_str()), Cow::Borrowed);
    if model.provider == "github-copilot" {
        resolved = Cow::Owned(format!("{}/v1", resolved.trim_end_matches('/')));
    } else if model.provider == "cloudflare-workers-ai" {
        for (name, token) in [
            ("CLOUDFLARE_ACCOUNT_ID", "{CLOUDFLARE_ACCOUNT_ID}"),
            ("CLOUDFLARE_GATEWAY_ID", "{CLOUDFLARE_GATEWAY_ID}"),
        ] {
            if let Some(value) = options.env.get(name)
                && resolved.contains(token)
            {
                resolved = Cow::Owned(resolved.replace(token, value));
            }
        }
    }
    if resolved == model.base_url {
        Cow::Borrowed(model)
    } else {
        Cow::Owned(ProviderModel {
            base_url: resolved.into_owned(),
            ..model.clone()
        })
    }
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum Protocol {
    SystemOne,
    Workers,
    Decisions,
    PiDecision,
}

impl Protocol {
    fn for_api(api: &str) -> Result<Self, String> {
        match api {
            SYSTEM_ONE => Ok(Self::SystemOne),
            WORKERS_AI => Ok(Self::Workers),
            DECISIONS => Ok(Self::Decisions),
            PI_DECISION => Ok(Self::PiDecision),
            _ => Err(format!("Unsupported classifier API: {api}")),
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::SystemOne => "System One API",
            Self::Workers => "Cloudflare Workers AI",
            Self::Decisions => "OpenAI Decisions",
            Self::PiDecision => pi::DECISION_LABEL,
        }
    }

    fn unwrap_result(self, value: &Value) -> Result<&Value, String> {
        let label = self.label();
        let invalid = || format!("{label} returned an unexpected response");
        if !value.is_object() {
            return Err(invalid());
        }
        if self != Self::Workers {
            return Ok(value);
        }
        if value["success"] == false {
            let messages: Vec<_> = value["errors"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|e| e["message"].as_str())
                .collect();
            return Err(if messages.is_empty() {
                format!("{label} request failed")
            } else {
                format!("{label} error: {}", messages.join("; "))
            });
        }
        let result = &value["result"];
        if !result.is_object() {
            return Err(invalid());
        }
        if result.get("answers").is_some() {
            return Ok(result);
        }
        if result["state"] != "Completed" {
            return Err(format!(
                "{label} run did not complete (state: {})",
                js_string(result.get("state"))
            ));
        }
        let result = &result["result"];
        if !result.is_object() {
            return Err(invalid());
        }
        Ok(result)
    }
}

fn system_request(
    protocol: Protocol,
    model: &ProviderModel,
    context: &ClassifierContext<'_>,
) -> Result<(Value, bool), String> {
    let questions: Map<_, _> = context
        .questions
        .iter()
        .map(|(id, q)| {
            let mut value = json!(q);
            if matches!(q, ClassifierQuestion::Bool { .. }) {
                value["type"] = json!("noul");
            }
            (id.clone(), value)
        })
        .collect();
    let mut request = Map::new();
    if protocol != Protocol::Workers {
        request.insert("model".into(), json!(model.id));
    }
    request.insert("state".into(), context.state.clone());
    request.insert("questions".into(), Value::Object(questions));
    let opt_in = if context.images.is_empty() {
        false
    } else {
        let label = protocol.label();
        if !model.input.iter().any(|kind| kind == "image") {
            return Err(format!(
                "{label} does not support image input for {}",
                model.id
            ));
        }
        use SystemOneImageInput::{Assets, Images, StateImageUrls};
        let (detected, opt_in) = match protocol {
            Protocol::Workers if model.id.starts_with("@cf/cloudflare/clef") => (Images, false),
            Protocol::Workers => (Assets, false),
            _ if model.is_openrouter() => (StateImageUrls, false),
            _ => (Assets, true),
        };
        let input = model
            .compat
            .as_ref()
            .and_then(|c| c.image_input)
            .unwrap_or(detected);
        system_images(model, label, input, context.images, &mut request)?;
        model
            .compat
            .as_ref()
            .and_then(|c| c.send_image_opt_in_header)
            .unwrap_or(opt_in)
    };
    Ok((
        if protocol == Protocol::Workers {
            json!({"model":model.id,"input":request})
        } else {
            Value::Object(request)
        },
        opt_in,
    ))
}

fn system_images(
    model: &ProviderModel,
    label: &str,
    input: SystemOneImageInput,
    images: &[ClassifierImage],
    request: &mut Map<String, Value>,
) -> Result<(), String> {
    match input {
        SystemOneImageInput::Images => {
            if images.len() > 4 {
                return Err(format!(
                    "{label} accepts at most 4 images for {}, got {}",
                    model.id,
                    images.len()
                ));
            }
            let urls: Vec<_> = images
                .iter()
                .map(|image| {
                    if matches!(
                        image.mime_type.as_str(),
                        "image/png" | "image/jpeg" | "image/webp"
                    ) {
                        Ok(json!(data_url(&image.mime_type, &image.data)))
                    } else {
                        Err(format!(
                            "{label} accepts PNG, JPEG, and WebP images for {}, got {}",
                            model.id, image.mime_type
                        ))
                    }
                })
                .collect::<Result<_, _>>()?;
            request.insert("images".into(), Value::Array(urls));
        }
        SystemOneImageInput::StateImageUrls => {
            let mut state: Vec<_> = images
                .iter()
                .map(|i| {
                    json!({
                        "type":"image_url","image_url":{"url":data_url(&i.mime_type, &i.data)},
                    })
                })
                .collect();
            if let Some(previous) = request.get_mut("state") {
                state.push(previous.take());
                *previous = Value::Array(state);
            }
        }
        SystemOneImageInput::Assets => {
            let mut assets = Map::new();
            let mut state = Vec::with_capacity(images.len() + 1);
            for (index, image) in images.iter().enumerate() {
                let format = match image.mime_type.as_str() {
                    "image/png" => "png",
                    "image/jpeg" => "jpeg",
                    _ => {
                        return Err(format!(
                            "{label} accepts PNG and JPEG images for {}, got {}",
                            model.id, image.mime_type
                        ));
                    }
                };
                let name = format!("<image-{}>", index + 1);
                state.push(json!(name));
                assets.insert(
                    name,
                    json!({"type":"image","format":format,"data_base64":image.data}),
                );
            }
            request.insert("assets".into(), Value::Object(assets));
            if let Some(previous) = request.get_mut("state") {
                state.push(previous.take());
                *previous = Value::Array(state);
            }
        }
    }
    Ok(())
}

pub(crate) fn data_url(mime_type: &str, data: &str) -> String {
    format!("data:{mime_type};base64,{data}")
}

fn decisions_request(
    model: &ProviderModel,
    context: &ClassifierContext<'_>,
) -> Result<Value, String> {
    if context.images.len() > 128 {
        return Err(format!(
            "OpenAI Decisions accepts at most 128 images, got {}",
            context.images.len()
        ));
    }
    let mut state = context.state.clone();
    felan_json::order_keys(&mut state);
    let text = felan_json::to_string(&state);
    let input = if context.images.is_empty() {
        Value::String(text)
    } else {
        let mut content = vec![json!({"type":"input_text","text":text})];
        content.extend(context.images.iter().map(|i| {
            json!({
                "type":"input_image","image_url":data_url(&i.mime_type,&i.data),
            })
        }));
        json!([{"role":"user","content":content}])
    };
    let questions: Vec<_> = ordered_entries(context.questions)
        .into_iter()
        .map(|(name, q)| match q {
            ClassifierQuestion::Choice {
                instructions,
                criteria,
            } => {
                let choices: Vec<_> = ordered_entries(criteria)
                    .into_iter()
                    .map(|(value, description)| {
                        if description.is_empty() {
                            json!({"value":value})
                        } else {
                            json!({"value":value,"description":description})
                        }
                    })
                    .collect();
                json!({"type":"choice","name":name,"instructions":instructions,"choices":choices})
            }
            ClassifierQuestion::Score {
                instructions,
                criteria,
            } => {
                let levels: Vec<_> = criteria
                    .iter()
                    .map(|label| json!({"label":label}))
                    .collect();
                json!({"type":"score","name":name,"instructions":instructions,"levels":levels})
            }
            ClassifierQuestion::Bool {
                instructions,
                criteria,
            } => {
                let mut instructions = instructions.clone();
                let meanings = [
                    ("True", &criteria.when_true),
                    ("False", &criteria.when_false),
                ];
                let mut separator = "\n\n";
                for (value, meaning) in meanings.into_iter().filter(|(_, s)| !s.is_empty()) {
                    instructions.push_str(separator);
                    instructions.push_str(&format!("{value} means: {meaning}"));
                    separator = "\n";
                }
                json!({"type":"predicate","name":name,"instructions":instructions})
            }
        })
        .collect();
    Ok(json!({"model":model.id,"input":input,"questions":questions}))
}

fn parse_answers(
    protocol: Protocol,
    answers: &Value,
    questions: &ClassifierQuestions,
) -> Result<IndexMap<String, ClassifierAnswer>, String> {
    let label = protocol.label();
    let decisions = protocol == Protocol::Decisions;
    let invalid = || format!("{label} returned an unexpected response");
    let lookup = if decisions {
        Some(
            answers
                .as_array()
                .ok_or_else(invalid)?
                .iter()
                .filter_map(|answer| answer["name"].as_str().map(|name| (name, answer)))
                .collect::<IndexMap<_, _>>(),
        )
    } else {
        answers.as_object().ok_or_else(invalid)?;
        None
    };
    ordered_entries(questions)
        .into_iter()
        .map(|(id, question)| {
            let answer = match &lookup {
                Some(lookup) => lookup.get(id.as_str()).copied(),
                None => answers.get(id),
            }
            .filter(|v| v.is_object())
            .ok_or_else(|| format!("{label} did not return an answer for {id}"))?;
            let kind = answer["type"].as_str().unwrap_or_default();
            if decisions && kind == "refusal" {
                return Err(format!("{label} refused to answer {id}"));
            }
            let required = |field: &str, value: &Value| {
                value
                    .as_f64()
                    .filter(|v| v.is_finite())
                    .ok_or_else(|| format!("{label} returned an invalid {field} for {id}"))
            };
            let wrong = |kind| format!("{label} did not return a {kind} answer for {id}");
            let result = match question {
                ClassifierQuestion::Choice { .. } => {
                    let choice = answer["choice"]
                        .as_str()
                        .filter(|_| kind == "choice")
                        .ok_or_else(|| wrong("choice"))?;
                    let probabilities =
                        parse_probabilities(decisions, label, id, &answer["probabilities"])?;
                    ClassifierAnswer::Choice {
                        choice: choice.into(),
                        probabilities: Some(probabilities),
                        confidence: Some(required("confidence", &answer["confidence"])?),
                    }
                }
                ClassifierQuestion::Score { .. } => {
                    if kind != "score" {
                        return Err(wrong("score"));
                    }
                    ClassifierAnswer::Score {
                        score: required("score", &answer["score"])?,
                        confidence: Some(required("confidence", &answer["confidence"])?),
                    }
                }
                ClassifierQuestion::Bool { .. } => {
                    let (expected, field, key) = if decisions {
                        ("predicate", "predicate", "probability")
                    } else {
                        ("noul", "bool", "noul")
                    };
                    if kind != expected {
                        return Err(wrong(field));
                    }
                    ClassifierAnswer::Bool {
                        probability: required("probability", &answer[key])?,
                    }
                }
            };
            Ok((id.clone(), result))
        })
        .collect()
}

fn parse_probabilities(
    decisions: bool,
    label: &str,
    id: &str,
    value: &Value,
) -> Result<IndexMap<String, f64>, String> {
    let invalid = || format!("{label} returned invalid probabilities for {id}");
    let pair = |key: &str, value: &Value| {
        value
            .as_f64()
            .filter(|v| v.is_finite())
            .map(|n| (key.to_owned(), n))
            .ok_or_else(|| format!("{label} returned an invalid probability for {id}.{key}"))
    };
    let probabilities: IndexMap<_, _> = if decisions {
        value
            .as_array()
            .ok_or_else(invalid)?
            .iter()
            .map(|entry| {
                let key = entry["value"].as_str().ok_or_else(invalid)?;
                pair(key, &entry["probability"])
            })
            .collect::<Result<_, _>>()?
    } else {
        value
            .as_object()
            .ok_or_else(invalid)?
            .iter()
            .map(|(key, value)| pair(key, value))
            .collect::<Result<_, _>>()?
    };
    Ok(ordered_entries(&probabilities)
        .into_iter()
        .map(|(key, n)| (key.clone(), *n))
        .collect())
}

fn classifier_usage(raw: &Value, model: &ProviderModel) -> Option<Usage> {
    if raw.get("input_tokens").is_none() && raw.get("output_tokens").is_none() {
        return None;
    }
    let count = |v: &Value| {
        v.as_f64()
            .filter(|n| n.is_finite() && *n > 0.)
            .unwrap_or(0.)
    };
    let total_input = count(&raw["input_tokens"]);
    let output = count(&raw["output_tokens"]);
    let details = &raw["input_tokens_details"];
    let cache_read = count(&details["cached_tokens"]).min(total_input);
    let cache_write = count(&details["cache_write_tokens"]).min(total_input - cache_read);
    let mut usage = Usage {
        input: total_input - cache_read - cache_write,
        output,
        cache_read,
        cache_write,
        total_tokens: total_input + output,
        ..Usage::default()
    };
    price_usage(&mut usage, &model.cost, None);
    Some(usage)
}
