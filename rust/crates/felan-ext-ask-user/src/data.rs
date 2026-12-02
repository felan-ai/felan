use felan_protocol::{Schema, limits, parse_schema, wire};
use serde::Serialize;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

pub use crate::normalize::{AskUserOption, AskUserQuestion, normalize_ask_user_option};
use crate::normalize::{MAX_ASK_USER_QUESTIONS, text};

#[derive(Clone, Copy, Serialize)]
pub struct FormHint {
    pub id: &'static str,
    pub version: &'static str,
}
pub const ASK_USER_FORM_HINT: FormHint = FormHint {
    id: "ask-user.wizard",
    version: "2",
};

fn closed(properties: Value, required: &[&str]) -> Value {
    json!({"type":"object","properties":properties,"required":required,"additionalProperties":false})
}
fn required_text() -> Value {
    json!({"type":"string","minLength":1})
}
fn id_schema() -> Value {
    felan_protocol::text(&json!(limits::ID_BYTES), Some(&json!(1)))
}
static QUESTIONS: LazyLock<Schema> = LazyLock::new(|| {
    let option = closed(
        json!({"title":required_text(),"description":required_text()}),
        &["title"],
    );
    let q = closed(
        json!({
            "id": id_schema(), "header": required_text(), "question": required_text(),
            "context": required_text(), "options": {"type":"array", "items":option},
            "allowMultiple": {"type":"boolean"}, "allowFreeform": {"type":"boolean"},
            "allowComment": {"type":"boolean"},
        }),
        &[
            "id",
            "header",
            "question",
            "options",
            "allowMultiple",
            "allowFreeform",
            "allowComment",
        ],
    );
    serde_json::from_value(closed(json!({"questions":{"type":"array","items":q,"minItems":1,"maxItems":MAX_ASK_USER_QUESTIONS}}), &["questions"])).expect("static questions schema")
});
static ANSWERS: LazyLock<Schema> = LazyLock::new(|| {
    let freeform = closed(
        json!({"kind":{"const":"freeform"},"text":required_text()}),
        &["kind", "text"],
    );
    let selection = closed(
        json!({"kind":{"const":"selection"},"selections":{"type":"array","items":required_text(),"minItems":1,"uniqueItems":true},"comment":{"type":"string"}}),
        &["kind", "selections"],
    );
    let item = closed(
        json!({"questionId":id_schema(),"response":{"anyOf":[{"type":"null"}, freeform, selection]}}),
        &["questionId", "response"],
    );
    serde_json::from_value(json!({"type":"array","items":item})).expect("static answers schema")
});

pub(crate) fn actions() -> Value {
    json!([
        {"id":"submit", "label":"Submit answers", "target":"element", "outcome":"submit"},
        {"id":"cancel", "label":"Cancel", "target":"element", "outcome":"cancel"},
    ])
}
fn has_mode(q: &AskUserQuestion, wizard: bool) -> bool {
    wizard || (!q.options.is_empty() && q.allow_freeform)
}
pub(crate) fn fields(questions: &[AskUserQuestion]) -> Vec<Value> {
    let mut fields = Vec::new();
    let wizard = questions.len() > 1;
    for (i, q) in questions.iter().enumerate() {
        let id = &q.id;
        let label = format!("Question {}", i + 1);
        let mode = has_mode(q, wizard);
        let choices = !q.options.is_empty();
        if mode {
            let mut options = Vec::new();
            if choices {
                options.push(json!({"id":"selection","label":"Choose listed options"}));
            }
            if q.allow_freeform {
                options.push(json!({"id":"freeform","label":"Write an answer"}));
            }
            if wizard {
                options.push(json!({"id":"skip","label":"Skip this question"}));
            }
            fields.push(json!({"id":format!("{id}.mode"),"kind":"enum","label":format!("{label}: Answer type"),"required":true,"options":options}));
        }
        if choices {
            let options: Vec<_> = q
                .options
                .iter()
                .enumerate()
                .map(|(i, o)| json!({"id":format!("option{}",i+1),"label":o.title}))
                .collect();
            let mut f = json!({"id":format!("{id}.selection"),"label":format!("{label}: Listed options"),"required":!mode,"options":options,"kind": if q.allow_multiple {"multi_select"} else {"enum"}});
            if q.allow_multiple {
                f["maxSelections"] = json!(options.len());
            }
            fields.push(f);
        }
        let string_field = |key: &str, suffix: &str, required| {
            json!({
                "id": format!("{id}.{key}"), "kind": "string", "label": format!("{label}: {suffix}"),
                "required": required, "multiline": true, "maxLength": 32768,
            })
        };
        if q.allow_freeform {
            fields.push(string_field("text", "Written answer", !mode && !choices));
        }
        if choices && q.allow_comment {
            fields.push(string_field(
                "comment",
                "Optional comment on listed options",
                false,
            ));
        }
    }
    fields
}

pub fn read_ask_user_form(form: &Value) -> Option<Value> {
    if form["hint"]["id"] != ASK_USER_FORM_HINT.id
        || form["hint"]["version"] != ASK_USER_FORM_HINT.version
    {
        return None;
    }
    let source = wire::parse_ui_form(form).ok()?;
    let mut data = parse_schema(&QUESTIONS, &source["hint"]["data"]).ok()?;
    let raw = data["questions"].take();
    let questions: Vec<AskUserQuestion> = serde_json::from_value(raw.clone()).ok()?;
    for q in &questions {
        let mut titles = HashSet::new();
        if (q.options.is_empty() && !q.allow_freeform)
            || !q.options.iter().all(|o| titles.insert(&o.title))
        {
            return None;
        }
    }
    if source["input"]["fields"] != Value::Array(fields(&questions)) {
        return None;
    }
    let found = source["actions"].as_array()?;
    for expected in actions().as_array()? {
        if !found.iter().any(|a| {
            ["id", "outcome", "target"]
                .iter()
                .all(|&k| a[k] == expected[k])
        }) {
            return None;
        }
    }
    Some(raw)
}

pub fn encode_ask_user_form_answer(form: &Value, answers: &Value) -> Result<Value, String> {
    let raw = read_ask_user_form(form).ok_or("Invalid or unsupported ask-user form.")?;
    let questions: Vec<AskUserQuestion> = serde_json::from_value(raw).map_err(|e| e.to_string())?;
    let validate = |action, values| {
        wire::validate_ui_form_answer(
            form,
            &json!({"kind":"form","actionId":action,"outcome":action,"values":values}),
        )
        .map_err(|e| e.to_string())
    };
    if answers.is_null() {
        return validate("cancel", json!({}));
    }
    let parsed = parse_schema(&ANSWERS, answers)
        .map_err(|_| "Invalid ask-user answers: use either a selection or a freeform response.")?;
    let parsed = parsed.as_array().expect("validated answer array");
    if parsed.iter().all(|a| a["response"].is_null()) {
        return Err("Answer at least one question.".into());
    }
    let mut by_id = HashMap::new();
    for a in parsed {
        let id = a["questionId"].as_str().expect("validated question ID");
        if !questions.iter().any(|q| q.id == id) {
            return Err(format!("Unknown ask-user question: {id}."));
        }
        if by_id.insert(id, &a["response"]).is_some() {
            return Err(format!("Duplicate ask-user answer: {id}."));
        }
    }
    let mut values = json!({});
    for q in &questions {
        let id = &q.id;
        let r = by_id.get(id.as_str()).copied().unwrap_or(&Value::Null);
        let kind = r["kind"].as_str().unwrap_or("skip");
        if has_mode(q, questions.len() > 1) {
            values[format!("{id}.mode")] = json!(kind);
        }
        if kind == "freeform" {
            values[format!("{id}.text")] = r["text"].clone();
        }
        if kind == "selection" {
            let mut selected = Vec::new();
            for title in r["selections"].as_array().expect("validated selections") {
                let index = q
                    .options
                    .iter()
                    .position(|o| *title == o.title)
                    .ok_or_else(|| {
                        format!(
                            "{id}: Unknown option: {}.",
                            title.as_str().unwrap_or_default()
                        )
                    })?;
                selected.push(json!(format!("option{}", index + 1)));
            }
            values[format!("{id}.selection")] = if q.allow_multiple {
                Value::Array(selected)
            } else if selected.len() == 1 {
                selected.remove(0)
            } else {
                return Err(format!("{id}: Select exactly one option."));
            };
            if let Some(c) = r.get("comment") {
                values[format!("{id}.comment")] = c.clone();
            }
        }
    }
    let answer = validate("submit", values)?;
    decode_answer(&questions, &answer)?;
    Ok(answer)
}

pub fn decode_ask_user_form_answer(questions: &Value, answer: &Value) -> Result<Value, String> {
    let questions: Vec<AskUserQuestion> =
        serde_json::from_value(questions.clone()).map_err(|e| e.to_string())?;
    decode_answer(&questions, answer)
}

pub(crate) fn decode_answer(
    questions: &[AskUserQuestion],
    answer: &Value,
) -> Result<Value, String> {
    let form = json!({"title":"Answer questions","fallback":"Answer the questions or cancel.","input":{"fields":fields(questions)},"actions":actions()});
    let checked = wire::validate_ui_form_answer(&form, answer).map_err(|e| e.to_string())?;
    if checked["outcome"] == "cancel" {
        return Ok(Value::Null);
    }
    let mut answers = Vec::new();
    for q in questions {
        let response = read_response(q, questions.len() > 1, &checked["values"])?;
        answers.push(json!({"questionId":q.id,"response":response}));
    }
    if answers.iter().all(|a| a["response"].is_null()) {
        return Err("Answer at least one question.".into());
    }
    Ok(Value::Array(answers))
}

fn read_response(q: &AskUserQuestion, wizard: bool, values: &Value) -> Result<Value, String> {
    let id = &q.id;
    let get = |key| &values[format!("{id}.{key}")];
    let choices = !q.options.is_empty();
    let mode = if has_mode(q, wizard) {
        get("mode").as_str().unwrap_or_default()
    } else if choices {
        "selection"
    } else {
        "freeform"
    };
    let selection = get("selection");
    let written = get("text");
    let comment = get("comment");
    let has_selection = !selection.is_null() && selection.as_array().is_none_or(|a| !a.is_empty());
    let has_text = text(written).is_some();
    let has_comment = text(comment).is_some();
    if mode == "skip" && wizard && !has_selection && !has_text && !has_comment {
        return Ok(Value::Null);
    }
    if mode == "freeform" && q.allow_freeform && has_text && !has_selection && !has_comment {
        return Ok(json!({"kind":"freeform","text":written}));
    }
    if mode != "selection" || !choices || !has_selection || has_text {
        return Err(format!(
            "{id}: Provide a non-empty answer of the selected type, without conflicting fields."
        ));
    }
    let ids = selection
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_else(|| std::slice::from_ref(selection));
    if ids.is_empty() || ids.len() > if q.allow_multiple { q.options.len() } else { 1 } {
        return Err(format!("{id}: Invalid selection count."));
    }
    let mut selections = Vec::new();
    for v in ids {
        let option = v
            .as_str()
            .and_then(|s| s.strip_prefix("option"))
            .and_then(|s| s.parse::<usize>().ok())
            .and_then(|n| n.checked_sub(1))
            .and_then(|i| q.options.get(i))
            .ok_or_else(|| format!("{id}: Unknown option identity."))?;
        selections.push(&option.title);
    }
    let mut response = json!({"kind":"selection","selections":selections});
    if has_comment {
        response["comment"] = comment.clone();
    }
    Ok(response)
}
