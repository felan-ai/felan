use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::collections::HashSet;

pub const MAX_ASK_USER_QUESTIONS: usize = 4;

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct AskUserOption {
    pub title: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AskUserQuestion {
    pub id: String,
    pub question: String,
    pub header: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub context: Option<String>,
    pub options: Vec<AskUserOption>,
    pub allow_multiple: bool,
    pub allow_freeform: bool,
    pub allow_comment: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct AskUserRequest {
    pub questions: Vec<AskUserQuestion>,
    #[serde(flatten)]
    pub hints: Map<String, Value>,
}

fn trim(s: &str) -> &str {
    s.trim_matches(|c| matches!(c,'\u{9}'..='\u{d}'|' '|'\u{a0}'|'\u{1680}'|'\u{2000}'..='\u{200a}'|'\u{2028}'|'\u{2029}'|'\u{202f}'|'\u{205f}'|'\u{3000}'|'\u{feff}'))
}
pub(crate) fn text(v: &Value) -> Option<&str> {
    v.as_str().map(trim).filter(|s| !s.is_empty())
}
fn optional_text(v: Option<&Value>) -> Result<Option<&str>, String> {
    v.map(|v| {
        if !v.is_string() {
            return Err("Optional text values must be strings".into());
        }
        text(v).ok_or_else(|| "Optional text values cannot be empty".into())
    })
    .transpose()
}
fn option_title(v: &Value) -> Option<String> {
    match v {
        Value::Number(_) | Value::Bool(_) => Some(felan_json::to_string(v)),
        _ => text(v).map(str::to_owned),
    }
}
pub fn normalize_ask_user_option(v: &Value) -> Option<AskUserOption> {
    let title = option_title(v).or_else(|| {
        ["title", "label", "text", "value", "name", "option"]
            .into_iter()
            .find_map(|k| option_title(&v[k]))
    })?;
    Some(AskUserOption {
        title,
        description: text(&v["description"]).map(str::to_owned),
    })
}

pub fn prepare_ask_user_arguments(mut v: Value) -> Value {
    fn prepare(v: &mut Value) {
        if let Some(options) = v.get_mut("options").and_then(Value::as_array_mut) {
            for option in options {
                if let Some(o) = normalize_ask_user_option(option) {
                    *option = json!(o);
                }
            }
        }
    }
    prepare(&mut v);
    if let Some(questions) = v.get_mut("questions").and_then(Value::as_array_mut) {
        questions.iter_mut().for_each(prepare);
    }
    v
}

pub fn normalize_ask_user_request(input: &Value) -> Result<AskUserRequest, String> {
    let raw = match input.get("questions") {
        Some(v) => v.as_array().ok_or("questions must be an array")?.as_slice(),
        None => std::slice::from_ref(input),
    };
    if raw.is_empty() {
        return Err("ask_user requires at least one question".into());
    }
    if raw.len() > MAX_ASK_USER_QUESTIONS {
        return Err(format!(
            "ask_user supports at most {MAX_ASK_USER_QUESTIONS} questions per call"
        ));
    }
    if input
        .get("timeout")
        .is_some_and(|v| !v.as_f64().is_some_and(|n| n.is_finite() && n > 0.))
    {
        return Err("timeout must be a positive number of milliseconds".into());
    }
    let mut questions = Vec::new();
    for (i, q) in raw.iter().enumerate() {
        let n = i + 1;
        let question = text(&q["question"])
            .ok_or_else(|| format!("Question {n} is missing question text"))?
            .to_owned();
        let header = text(&q["header"])
            .map(str::to_owned)
            .unwrap_or_else(|| format!("Q{n}"));
        let context = text(&q["context"])
            .or_else(|| text(&input["context"]))
            .map(str::to_owned);
        let inherited = |k: &str| q.get(k).filter(|v| !v.is_null()).unwrap_or(&input[k]);
        let mut options = Vec::new();
        if let Some(raw) = inherited("options").as_array() {
            for (i, option) in raw.iter().enumerate() {
                options.push(normalize_ask_user_option(option).ok_or_else(|| format!("Option {} is unusable: expected a string, number, boolean, or an object with a non-empty title, label, text, value, name, or option", i+1))?);
            }
        }
        let mut seen = HashSet::new();
        if !options.iter().all(|o| seen.insert(o.title.to_lowercase())) {
            return Err("Option titles must be unique within a question".into());
        }
        let allow_freeform =
            options.is_empty() || inherited("allowFreeform").as_bool().unwrap_or(true);
        questions.push(AskUserQuestion {
            id: format!("q{n}"),
            question,
            header,
            context,
            options,
            allow_multiple: inherited("allowMultiple").as_bool().unwrap_or(false),
            allow_freeform,
            allow_comment: inherited("allowComment").as_bool().unwrap_or(false),
        });
    }
    let mut seen = HashSet::new();
    if !questions
        .iter()
        .all(|q| seen.insert(q.question.to_lowercase()))
    {
        return Err("Question texts must be unique when using questions[]".into());
    }
    let hints = [
        "displayMode",
        "singleSelectLayout",
        "overlayToggleKey",
        "commentToggleKey",
        "timeout",
    ]
    .into_iter()
    .filter_map(|k| input.get(k).map(|v| (k.to_owned(), v.clone())))
    .collect();
    Ok(AskUserRequest { questions, hints })
}

fn validate_response(raw: Option<&Value>, q: &AskUserQuestion) -> Result<Value, String> {
    if raw == Some(&Value::Null) {
        return Ok(Value::Null);
    }
    let r = raw.filter(|v| v.is_object()).ok_or("response is invalid")?;
    if r["kind"] == "freeform" {
        if !q.allow_freeform {
            return Err("freeform answers are not allowed".into());
        }
        return Ok(
            json!({"kind":"freeform","text":text(&r["text"]).ok_or("answer cannot be empty")?}),
        );
    }
    let choices = r["selections"]
        .as_array()
        .filter(|_| r["kind"] == "selection")
        .ok_or("response kind is invalid")?;
    if q.options.is_empty() {
        return Err("this question expects a freeform answer".into());
    }
    let mut selected = Vec::new();
    for choice in choices {
        let s = text(choice);
        let canonical = s
            .and_then(|s| {
                let key = s.to_lowercase();
                q.options.iter().find(|o| o.title.to_lowercase() == key)
            })
            .ok_or_else(|| format!("unknown option: {}", s.unwrap_or("(empty)")))?;
        if !selected.contains(&&canonical.title) {
            selected.push(&canonical.title);
        }
    }
    if selected.is_empty() {
        return Err("select at least one option".into());
    }
    if !q.allow_multiple && selected.len() > 1 {
        return Err("select only one option".into());
    }
    let mut response = json!({"kind":"selection","selections":selected});
    if let Some(comment) = optional_text(r.get("comment"))? {
        if !q.allow_comment {
            return Err("comments are not enabled".into());
        }
        response["comment"] = json!(comment);
    }
    Ok(response)
}

pub(crate) fn validate_answers(
    raw: &[Value],
    req: &AskUserRequest,
    complete: bool,
) -> Result<Vec<Value>, String> {
    let mut seen = HashSet::new();
    let mut answers = Vec::new();
    for a in raw {
        let id = a["questionId"]
            .as_str()
            .ok_or("Ask-user host returned an invalid question answer")?;
        let q = req
            .questions
            .iter()
            .find(|q| q.id == id)
            .ok_or_else(|| format!("Ask-user host returned an unknown question id: {id}"))?;
        if !seen.insert(id) {
            return Err(format!("Ask-user host returned duplicate answer for {id}"));
        }
        let response =
            validate_response(a.get("response"), q).map_err(|e| format!("{}: {e}", q.header))?;
        answers.push(json!({"questionId":id,"response":response}));
    }
    if complete && seen.len() != req.questions.len() {
        return Err("Ask-user host omitted one or more question answers".into());
    }
    Ok(answers)
}

pub fn validate_ask_user_host_outcome(o: &Value, req: &AskUserRequest) -> Result<Value, String> {
    let status = o["status"]
        .as_str()
        .ok_or("Ask-user host returned an invalid outcome")?;
    let mut out = json!({"status":status});
    match status {
        "answered" if o["answers"].is_array() => {
            let answers = validate_answers(o["answers"].as_array().unwrap(), req, true)?;
            if answers.iter().all(|a| a["response"].is_null()) {
                return Err("Ask-user host returned answered without an answer".into());
            }
            out["answers"] = Value::Array(answers);
        }
        "deferred" | "cancelled" => {
            if status == "cancelled" {
                let mut reason = &o["reason"];
                while let Some([item]) = reason.as_array().map(Vec::as_slice) {
                    reason = item;
                }
                if !matches!(
                    reason.as_str(),
                    Some("user" | "timeout" | "abort" | "unavailable")
                ) {
                    return Err("Ask-user host returned an invalid cancellation reason".into());
                }
                out["reason"] = o["reason"].clone();
            }
            let message = optional_text(o.get("message"))?;
            if status == "deferred" {
                out["interactionId"] = json!(
                    text(&o["interactionId"])
                        .ok_or("Ask-user host returned deferred without an interaction id")?
                );
            }
            if let Some(message) = message {
                out["message"] = json!(message);
            }
        }
        _ => return Err("Ask-user host returned an invalid outcome status".into()),
    }
    Ok(out)
}
