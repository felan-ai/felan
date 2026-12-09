use std::{
    future::{Future, Ready},
    sync::LazyLock,
};

use felan_protocol::{UiCapability, wire};
use regex::Regex;
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use crate::{
    Error, Result,
    reducer::{items, string},
};

pub const GENERIC_UI_CAPABILITIES: &[UiCapability] = &[
    UiCapability::UiDocument,
    UiCapability::UiView,
    UiCapability::UiProgress,
    UiCapability::UiStatus,
    UiCapability::UiAction,
];

pub fn ui_capability(kind: &str) -> Option<UiCapability> {
    match kind {
        "document" => Some(UiCapability::UiDocument),
        "view" => Some(UiCapability::UiView),
        "progress" => Some(UiCapability::UiProgress),
        "status" => Some(UiCapability::UiStatus),
        _ => None,
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Choice {
    pub id: String,
    pub label: String,
}

pub trait GenericUiDriver {
    fn choose(
        &self,
        message: &str,
        options: &[Choice],
        cancellation: &CancellationToken,
    ) -> impl Future<Output = Result<Option<String>>> + Send;
    fn decide(
        &self,
        _title: &str,
        _message: &str,
        _options: &[Choice],
        _cancellation: &CancellationToken,
    ) -> Option<impl Future<Output = Result<Option<String>>> + Send> {
        None::<Ready<Result<Option<String>>>>
    }
    fn fields(
        &self,
        message: &str,
        input: &Value,
        cancellation: &CancellationToken,
    ) -> impl Future<Output = Result<Option<Value>>> + Send;
    fn display(
        &self,
        message: &str,
        cancellation: &CancellationToken,
    ) -> impl Future<Output = Result<()>> + Send;
}

pub fn ui_text(value: &str) -> String {
    // Node's stripVTControlCharacters uses the ansi-regex pattern by Sindre Sorhus, MIT.
    static ANSI: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
            r"[\x1b\u{009b}][\[\]()#;?]*(?:(?:(?:(?:;[-a-zA-Z0-9/#&.:=?%@~_]+)*",
            r"|[a-zA-Z0-9]+(?:;[-a-zA-Z0-9/#&.:=?%@~_]*)*)?(?:\x07|\x1b\x5c|\u{009c}))",
            r"|(?:(?:[0-9]{1,4}(?:;[0-9]{0,4})*)?[0-9A-PR-TZcf-nq-uy=><~]))",
        ))
        .expect("The static pattern is valid.")
    });
    ANSI.replace_all(value, "")
        .chars()
        .filter(|c| !c.is_control() || matches!(c, '\t' | '\n'))
        .collect()
}

pub fn decode_ui_markdown(value: &str, plain_text: bool) -> String {
    static ESCAPES: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"\\([\\`*_{}\[\]()#+.!|~\-])").expect("The static pattern is valid.")
    });
    static HTML: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i-u:&(?:amp|lt|gt|quot|apos|#(?:x[0-9a-f]+|[0-9]+));)")
            .expect("The static pattern is valid.")
    });
    let input = if plain_text {
        ESCAPES.replace_all(value, "$1")
    } else {
        value.into()
    };
    HTML.replace_all(&input, |matches: &regex::Captures<'_>| {
        let entity = &matches[0];
        let bytes = entity.as_bytes();
        if bytes[1] == b'#' {
            let hex = matches!(bytes[2], b'x' | b'X');
            let digits = &entity[if hex { 3 } else { 2 }..entity.len() - 1];
            u32::from_str_radix(digits.trim_start_matches('0'), if hex { 16 } else { 10 })
                .ok()
                .or_else(|| digits.bytes().all(|b| b == b'0').then_some(0))
                .and_then(char::from_u32)
                .map_or_else(|| entity.into(), String::from)
        } else {
            match entity.to_ascii_lowercase().as_str() {
                "&amp;" => "&",
                "&lt;" => "<",
                "&gt;" => ">",
                "&quot;" => "\"",
                _ => "'",
            }
            .into()
        }
    })
    .into_owned()
}

fn literal(value: &str) -> String {
    let text = ui_text(value);
    let mut output = String::new();
    for c in text.chars() {
        match c {
            '&' => output.push_str("&amp;"),
            '<' => output.push_str("&lt;"),
            '>' => output.push_str("&gt;"),
            '\\' | '`' | '*' | '_' | '{' | '}' | '[' | ']' | '(' | ')' | '#' | '+' | '.' | '!'
            | '|' | '~' | '-' => {
                output.push('\\');
                output.push(c);
            }
            _ => output.push(c),
        }
    }
    output
}

pub fn status_text(status: &Value) -> String {
    let value = &status["value"];
    let text = match string(&value["kind"]) {
        "text" => return ui_text(string(&value["text"])),
        "money" => format!(
            "{} {}",
            felan_json::to_string(&value["value"]),
            string(&value["currency"])
        ),
        "duration" => format!("{} ms", felan_json::to_string(&value["milliseconds"])),
        "percent" => format!("{}%", felan_json::to_string(&value["value"])),
        _ => format!("{} tokens", felan_json::to_string(&value["value"])),
    };
    ui_text(&format!("{}: {text}", string(&status["key"])))
}

pub fn presentation_text(value: &Value) -> Result<String> {
    let source = wire::parse_ui_presentation(value)?;
    Ok(format_presentation(&source))
}

fn format_presentation(source: &Value) -> String {
    match string(&source["kind"]) {
        "document" => format!(
            "{}\n\n{}",
            literal(string(&source["title"])),
            ui_text(string(&source["markdown"]))
        ),
        "view" => {
            let fields = items(&source["fields"]);
            let mut message = literal(string(&source["title"]));
            for item in items(&source["items"]) {
                message.push_str("\n\n### ");
                message.push_str(&literal(string(&item["id"])));
                for field in fields {
                    let value = &item["values"][string(&field["id"])];
                    let value = match value {
                        Value::Null => String::new(),
                        Value::String(s) => s.clone(),
                        value => felan_json::to_string(value),
                    };
                    message.push_str(&format!(
                        "\n{}: {}",
                        literal(string(&field["label"])),
                        literal(&value)
                    ));
                }
            }
            message
        }
        "progress" => {
            let label = literal(string(&source["label"]));
            let state = string(&source["state"]);
            if let Some(fraction) = source["fraction"].as_f64() {
                format!("{label}: {state} ({}%)", (fraction * 100.).round() as u32)
            } else {
                format!("{label}: {state}")
            }
        }
        _ => literal(&status_text(source)),
    }
}

async fn cancel<T>(
    signal: &CancellationToken,
    future: impl Future<Output = Result<T>>,
) -> Result<Option<T>> {
    tokio::select! { biased; () = signal.cancelled() => Ok(None), result = future => result.map(Some) }
}

fn dialog_text(form: &Value) -> Option<(String, String)> {
    const MAX_DIALOG_TEXT: usize = 1_000;
    const MAX_DIALOG_LINES: usize = 16;

    fn trim(text: &str) -> &str {
        text.trim_matches(|c: char| c == '\u{feff}' || (c != '\u{0085}' && c.is_whitespace()))
    }

    if !items(&form["input"]["fields"]).is_empty() || form.get("markdown").is_some() {
        return None;
    }
    let title = ui_text(string(&form["title"]));
    let title = trim(&title);
    let description = ui_text(string(&form["description"]));
    let description = trim(&description);
    let fallback = ui_text(string(&form["fallback"]));
    let fallback = trim(&fallback);
    let message = [description, fallback]
        .into_iter()
        .enumerate()
        .filter_map(|(i, part)| {
            (!part.is_empty() && part != title && (i == 0 || part != description)).then_some(part)
        })
        .collect::<Vec<_>>()
        .join("\n\n");
    let units = title.encode_utf16().count() + 2 + message.encode_utf16().count();
    let lines = title.split('\n').count() + 1 + message.split('\n').count();
    (units <= MAX_DIALOG_TEXT && lines <= MAX_DIALOG_LINES).then(|| (title.into(), message))
}

pub async fn present_ui_form(
    value: &Value,
    driver: &impl GenericUiDriver,
    signal: &CancellationToken,
) -> Result<Option<Value>> {
    let form = wire::parse_ui_form(value)?;
    if signal.is_cancelled() {
        return Ok(None);
    }
    let actions = items(&form["actions"]);
    let choices = actions
        .iter()
        .map(|action| Choice {
            id: string(&action["id"]).into(),
            label: ui_text(string(&action["label"])),
        })
        .collect::<Vec<_>>();
    let dialog = dialog_text(&form);
    let decision = dialog
        .as_ref()
        .and_then(|(title, message)| driver.decide(title, message, &choices, signal));
    let selected = if let Some(decision) = decision {
        cancel(signal, decision).await?
    } else {
        let presentation = [
            literal(string(&form["title"])),
            literal(string(&form["description"])),
            ui_text(string(&form["markdown"])),
            literal(string(&form["fallback"])),
        ]
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("\n\n");
        cancel(signal, driver.choose(&presentation, &choices, signal)).await?
    };
    let Some(id) = selected.flatten().filter(|_| !signal.is_cancelled()) else {
        return Ok(None);
    };
    let action = actions
        .iter()
        .find(|action| action["id"] == id)
        .ok_or_else(|| Error::new("invalid_request", "Unknown form action."))?;
    let values = if action["outcome"] == "cancel" {
        json!({})
    } else {
        let title = ui_text(string(&form["title"]));
        let Some(values) = cancel(signal, driver.fields(&title, &form["input"], signal))
            .await?
            .flatten()
        else {
            return Ok(None);
        };
        values
    };
    if signal.is_cancelled() {
        return Ok(None);
    }
    Ok(Some(wire::validate_ui_form_answer(
        &form,
        &json!({"kind": "form", "actionId": id, "outcome": action["outcome"], "values": values}),
    )?))
}

pub async fn present_ui_element(
    value: &Value,
    driver: &impl GenericUiDriver,
    signal: &CancellationToken,
    interactive: bool,
    selected: Option<(&str, Option<&str>)>,
) -> Result<Option<Value>> {
    let source = wire::parse_ui_presentation(value)?;
    let mut message = format_presentation(&source);
    let actions = items(&source["actions"]);
    if source["kind"] == "status" || !interactive || actions.is_empty() {
        if !interactive && !actions.is_empty() {
            message.push_str("\n\nControls unavailable: generic UI actions were not negotiated.");
        }
        cancel(signal, driver.display(&message, signal)).await?;
        return Ok(None);
    }
    let mut choices = Vec::new();
    for action in actions {
        let label = ui_text(string(&action["label"]));
        if action["target"] == "item" && source["kind"] == "view" {
            for item in items(&source["items"]) {
                let id = string(&item["id"]);
                choices.push((
                    action,
                    Some(id),
                    format!("{label} \u{2014} {}", ui_text(id)),
                ));
            }
        } else if action["target"] == "element" {
            choices.push((action, None, label));
        }
    }
    if choices.is_empty() {
        cancel(signal, driver.display(&message, signal)).await?;
        return Ok(None);
    }
    if signal.is_cancelled() {
        return Ok(None);
    }
    let choice = if let Some((action_id, item_id)) = selected {
        choices
            .iter()
            .find(|(action, id, _)| action["id"] == action_id && *id == item_id)
    } else {
        let labels = choices
            .iter()
            .enumerate()
            .map(|(i, (_, _, label))| Choice {
                id: i.to_string(),
                label: label.clone(),
            })
            .collect::<Vec<_>>();
        let Some(id) = cancel(signal, driver.choose(&message, &labels, signal))
            .await?
            .flatten()
        else {
            return Ok(None);
        };
        labels
            .iter()
            .position(|choice| choice.id == id)
            .and_then(|i| choices.get(i))
    };
    let (action, item, label) =
        choice.ok_or_else(|| Error::new("invalid_request", "Unknown presentation action."))?;
    let values = if action["outcome"] == "cancel" {
        json!({})
    } else {
        let mut input = action
            .get("input")
            .cloned()
            .unwrap_or_else(|| json!({"fields": []}));
        if source["kind"] == "view"
            && source["query"]["actionId"] == action["id"]
            && let Some(values) = source["query"]["values"].as_object()
        {
            for (key, value) in values {
                input["defaults"][key] = value.clone();
            }
        }
        let Some(values) = cancel(signal, driver.fields(label, &input, signal))
            .await?
            .flatten()
        else {
            return Ok(None);
        };
        values
    };
    let mut answer = json!({"elementId": source["id"], "revision": source["revision"], "actionId": action["id"], "outcome": action["outcome"], "values": values});
    if let Some(id) = item {
        answer["itemId"] = json!(id);
    }
    if signal.is_cancelled() {
        return Ok(None);
    }
    Ok(Some(wire::validate_ui_action(&source, &answer)?))
}
