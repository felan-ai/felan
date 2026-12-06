use crate::{
    Classification, ClassifierContext, ProviderModel, RequestOptions, finite_nonnegative,
    images::{image_block, nonempty_str},
    js_string, ordered_entries,
};
use felan_extension::services::{AssistantImages, ImagesContext};
use felan_models::{ContentBlock, Usage, UsageCost, pricing::price_usage};
use felan_runtime::{ClassifierAnswer, ClassifierQuestion, ClassifierQuestions};
use serde_json::{Map, Value, json};

pub(crate) const DECISION_LABEL: &str = "Pi Decision";
pub(crate) const IMAGE_LABEL: &str = "Pi Image";

fn validate_image_input(
    label: &str,
    model: &ProviderModel,
    has_images: bool,
) -> Result<(), String> {
    if has_images && !model.input.iter().any(|kind| kind == "image") {
        return Err(format!(
            "{label} model {} does not support image input",
            model.id
        ));
    }
    Ok(())
}

pub(crate) fn decision_request(
    model: &ProviderModel,
    context: &ClassifierContext<'_>,
    options: &RequestOptions,
) -> Result<Value, String> {
    let has_images = !context.images.is_empty();
    validate_image_input(DECISION_LABEL, model, has_images)?;
    let mut payload = json!({"model":model.id,"context":{"state":context.state}});
    let wire = &mut payload["context"];
    if has_images {
        wire["images"] = Value::Array(
            context
                .images
                .iter()
                .map(|image| json!({"type":"image","data":image.data,"mimeType":image.mime_type}))
                .collect(),
        );
    }
    wire["questions"] = json!(context.questions);
    if let Some(session_id) = &options.session_id {
        payload["options"] = json!({"sessionId":session_id});
    }
    Ok(payload)
}

pub(crate) fn parse_decision(
    body: &Value,
    model: &ProviderModel,
    questions: &ClassifierQuestions,
    output: &mut Classification,
) -> Result<(), String> {
    output.response_id = nonempty_str(&body["responseId"]).map(str::to_owned);
    output.usage = parse_usage(&body["usage"], model);
    let answers = body["answers"]
        .as_object()
        .ok_or("Pi Decision returned an unexpected response")?;
    output.answers = ordered_entries(questions)
        .into_iter()
        .map(|(id, question)| {
            let answer = answers
                .get(id)
                .ok_or_else(|| format!("Pi Decision did not return an answer for {id}"))?;
            Ok((id.clone(), parse_answer(id, question, answer)?))
        })
        .collect::<Result<_, String>>()?;
    Ok(())
}

fn parse_answer(
    id: &str,
    question: &ClassifierQuestion,
    answer: &Value,
) -> Result<ClassifierAnswer, String> {
    if !answer.is_object() {
        return Err(format!("Pi Decision returned an invalid answer for {id}"));
    }
    let kind = answer["type"].as_str().unwrap_or_default();
    let wrong = |kind| format!("Pi Decision did not return a {kind} answer for {id}");
    let confidence = || ranged_number(&answer["confidence"], &format!("confidence for {id}"), 1.);
    Ok(match question {
        ClassifierQuestion::Choice { criteria, .. } => {
            let choice = answer["choice"]
                .as_str()
                .filter(|_| kind == "choice")
                .ok_or_else(|| wrong("choice"))?;
            if !criteria.contains_key(choice) {
                return Err(format!(
                    "Pi Decision returned unknown choice \"{choice}\" for {id}"
                ));
            }
            let probabilities = answer["probabilities"].as_object()
                .ok_or_else(|| format!("Pi Decision returned invalid probabilities for {id}"))?
                .iter()
                .map(|(choice, value)| {
                    if !criteria.contains_key(choice) {
                        return Err(format!("Pi Decision returned unknown choice \"{choice}\" in probabilities for {id}"));
                    }
                    let probability = ranged_number(value, &format!("probability for {id}.{choice}"), 1.)?;
                    Ok((choice.clone(), probability))
                })
                .collect::<Result<_, String>>()?;
            ClassifierAnswer::Choice {
                choice: choice.into(),
                probabilities: Some(probabilities),
                confidence: Some(confidence()?),
            }
        }
        ClassifierQuestion::Score { criteria, .. } => {
            if kind != "score" {
                return Err(wrong("score"));
            }
            ClassifierAnswer::Score {
                score: ranged_number(
                    &answer["score"],
                    &format!("score for {id}"),
                    criteria.len().saturating_sub(1) as f64,
                )?,
                confidence: Some(confidence()?),
            }
        }
        ClassifierQuestion::Bool { .. } => {
            if kind != "bool" {
                return Err(wrong("bool"));
            }
            ClassifierAnswer::Bool {
                probability: ranged_number(
                    &answer["probability"],
                    &format!("probability for {id}"),
                    1.,
                )?,
            }
        }
    })
}

fn ranged_number(value: &Value, field: &str, maximum: f64) -> Result<f64, String> {
    let number = value
        .as_f64()
        .filter(|v| v.is_finite())
        .ok_or_else(|| format!("Pi Decision returned an invalid {field}"))?;
    if !(0. ..=maximum).contains(&number) {
        return Err(format!(
            "Pi Decision returned out-of-range {field}: {}",
            js_string(Some(value))
        ));
    }
    Ok(number)
}

pub(crate) fn image_request(
    model: &ProviderModel,
    context: &ImagesContext,
    options: &RequestOptions,
) -> Result<Value, String> {
    validate_image_input(
        IMAGE_LABEL,
        model,
        context
            .input
            .iter()
            .any(|block| matches!(block, ContentBlock::Image { .. })),
    )?;
    if context.input.iter().any(|block| {
        !matches!(
            block,
            ContentBlock::Text { .. } | ContentBlock::Image { .. }
        )
    }) {
        return Err("Image input must contain only text and images".into());
    }
    let mut payload = json!({"model":model.id,"context":{"input":context.input}});
    let mut wire = Map::new();
    for (name, value) in [
        ("aspectRatio", &options.aspect_ratio),
        ("size", &options.size),
        ("sessionId", &options.session_id),
    ] {
        if let Some(value) = value {
            wire.insert(name.into(), json!(value));
        }
    }
    if let Some(metadata) = &options.metadata {
        wire.insert("metadata".into(), json!(metadata));
    }
    if !wire.is_empty() {
        payload["options"] = Value::Object(wire);
    }
    Ok(payload)
}

pub(crate) fn parse_image(
    body: &Value,
    model: &ProviderModel,
    output: &mut AssistantImages,
) -> Result<(), String> {
    if !body.is_object() {
        return Err("Pi Image returned an unexpected response".into());
    }
    output.response_id = nonempty_str(&body["responseId"]).map(str::to_owned);
    output.usage = parse_usage(&body["usage"], model);
    output.output = body["output"]
        .as_array()
        .ok_or("Pi Image returned an unexpected response")?
        .iter()
        .enumerate()
        .map(|(index, block)| {
            let invalid = |kind| format!("Pi Image returned an invalid {kind} at index {index}");
            if !block.is_object() {
                return Err(invalid("output block"));
            }
            match block["type"].as_str() {
                Some("text") => {
                    let text = block["text"]
                        .as_str()
                        .ok_or_else(|| invalid("text block"))?;
                    Ok(ContentBlock::Text {
                        text: text.into(),
                        text_signature: None,
                    })
                }
                Some("image") => {
                    let (data, mime) = nonempty_str(&block["data"])
                        .zip(nonempty_str(&block["mimeType"]))
                        .ok_or_else(|| invalid("image block"))?;
                    Ok(image_block(mime, data))
                }
                _ => Err(format!(
                    "Pi Image returned an unknown output block type at index {index}"
                )),
            }
        })
        .collect::<Result<_, _>>()?;
    Ok(())
}

fn parse_usage(raw: &Value, model: &ProviderModel) -> Option<Usage> {
    let cost = &raw["cost"];
    let total = cost["total"].as_f64().filter(|n| n.is_finite());
    if !raw["input"].is_number() && !raw["output"].is_number() && total.is_none() {
        return None;
    }
    let count = |value| finite_nonnegative(value).unwrap_or_default();
    let input = count(&raw["input"]);
    let output = count(&raw["output"]);
    let cache_read = count(&raw["cacheRead"]);
    let cache_write = count(&raw["cacheWrite"]);
    let mut usage = Usage {
        input,
        output,
        cache_read,
        cache_write,
        reasoning: finite_nonnegative(&raw["reasoning"]),
        image_output: finite_nonnegative(&raw["imageOutput"]),
        total_tokens: finite_nonnegative(&raw["totalTokens"])
            .unwrap_or(input + output + cache_read + cache_write),
        ..Usage::default()
    };
    if let Some(total) = total {
        usage.cost = UsageCost {
            input: count(&cost["input"]),
            output: count(&cost["output"]),
            cache_read: count(&cost["cacheRead"]),
            cache_write: count(&cost["cacheWrite"]),
            total: total.max(0.),
            total_from_provider: cost["totalFromProvider"].as_bool(),
        };
    } else {
        price_usage(&mut usage, &model.cost, None);
    }
    Some(usage)
}
