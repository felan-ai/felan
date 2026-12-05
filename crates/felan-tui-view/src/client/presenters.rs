use felan_client::ui::ui_text;
use felan_protocol::wire::{parse_interaction, validate_interaction_answer};
use serde_json::{Value, json};

use crate::transcript::{items, string};

pub const INTERACTION_KINDS: [&str; 7] = [
    "select",
    "confirm",
    "input",
    "editor",
    "form",
    "tool_approval",
    "dependency",
];

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Cancellation {
    User,
    Abort,
    Timeout,
}

#[derive(Debug, PartialEq)]
pub enum InteractionPresentation {
    Answered(Value),
    Cancelled(Cancellation),
    Unsupported(&'static str),
}

#[derive(Debug, PartialEq)]
pub enum Dialog {
    Select {
        title: String,
        choices: Vec<Choice>,
        multiple: bool,
    },
    Confirm {
        title: String,
        message: String,
    },
    Input {
        title: String,
        placeholder: Option<String>,
        initial: Option<String>,
    },
    Editor {
        title: String,
        initial: String,
    },
    Form(Value),
}

#[derive(Debug, PartialEq)]
pub struct Choice {
    pub id: String,
    pub label: String,
    pub description: Option<String>,
}

pub struct InteractionDialog {
    interaction: Value,
    pub dialog: Dialog,
    pub timeout_ms: Option<f64>,
}

pub fn prepare_interaction(
    source: &Value,
    aborted: bool,
    now: f64,
) -> Result<Result<InteractionDialog, InteractionPresentation>, String> {
    let item = parse_interaction(source).map_err(|error| error.to_string())?;
    if let Some(result) = cancellation(&item, aborted, now) {
        return Ok(Err(result));
    }
    let request = &item["request"];
    let kind = string(&request["kind"]);
    if !matches!(item["state"].as_str(), Some("waiting" | "deferred"))
        || !INTERACTION_KINDS.contains(&kind)
    {
        return Ok(Err(InteractionPresentation::Unsupported(
            "Interaction is no longer available to this client.",
        )));
    }
    let text = |key| ui_text(string(&request[key]));
    let dialog = match kind {
        "select" | "tool_approval" => {
            let multiple = kind == "select" && request["multiple"] == true;
            let title = if kind == "select" {
                text("title")
            } else {
                format!("{}\n\n{}", text("toolName"), text("summary"))
            };
            let choices = items(
                &request[if kind == "select" {
                    "choices"
                } else {
                    "options"
                }],
            )
            .enumerate()
            .map(|(index, choice)| {
                let mut label = format!("{}. {}", index + 1, ui_text(string(&choice["title"])));
                let mut description = choice["description"].as_str().map(ui_text);
                if !multiple && let Some(description) = description.take() {
                    label.push_str(&format!(" — {description}"));
                }
                Choice {
                    id: string(&choice["id"]).into(),
                    label,
                    description,
                }
            })
            .collect();
            Dialog::Select {
                title,
                choices,
                multiple,
            }
        }
        "confirm" | "dependency" => Dialog::Confirm {
            title: text(if kind == "confirm" {
                "title"
            } else {
                "dependency"
            }),
            message: text("message"),
        },
        "input" => Dialog::Input {
            title: text("title"),
            placeholder: request["placeholder"].as_str().map(ui_text),
            initial: request["initialValue"].as_str().map(str::to_owned),
        },
        "editor" => Dialog::Editor {
            title: text("title"),
            initial: string(&request["initialValue"]).into(),
        },
        "form" => Dialog::Form(request["form"].clone()),
        _ => {
            return Ok(Err(InteractionPresentation::Unsupported(
                "No presenter is registered for this interaction.",
            )));
        }
    };
    let timeout_ms = item["expiresAt"]
        .as_f64()
        .map(|expires| (expires - now).max(1.));
    Ok(Ok(InteractionDialog {
        interaction: item,
        dialog,
        timeout_ms,
    }))
}

fn cancellation(item: &Value, aborted: bool, now: f64) -> Option<InteractionPresentation> {
    let reason = if aborted {
        Cancellation::Abort
    } else if item["expiresAt"]
        .as_f64()
        .is_some_and(|expires| expires <= now)
    {
        Cancellation::Timeout
    } else {
        return None;
    };
    Some(InteractionPresentation::Cancelled(reason))
}

pub enum DialogAnswer {
    Selected(Vec<String>),
    Confirmed(bool),
    Text(String),
    Form(Value),
    Cancelled(Cancellation),
}

impl InteractionDialog {
    pub fn finish(
        self,
        answer: DialogAnswer,
        aborted: bool,
        now: f64,
    ) -> Result<InteractionPresentation, String> {
        if let Some(result) = cancellation(&self.interaction, aborted, now) {
            return Ok(result);
        }
        let kind = string(&self.interaction["request"]["kind"]);
        let value = match (answer, &self.dialog) {
            (DialogAnswer::Cancelled(reason), _) => {
                return Ok(InteractionPresentation::Cancelled(reason));
            }
            (DialogAnswer::Selected(labels), Dialog::Select { choices, .. }) => {
                let selected = labels
                    .iter()
                    .map(|label| {
                        choices
                            .iter()
                            .find(|choice| choice.label == *label)
                            .map(|choice| &choice.id)
                            .ok_or("Presenter returned an unknown selection.")
                    })
                    .collect::<Result<Vec<_>, _>>()?;
                if kind == "select" {
                    json!({"kind":kind,"choices":selected})
                } else {
                    json!({"kind":kind,"optionId":selected.first()})
                }
            }
            (DialogAnswer::Confirmed(confirmed), _) if kind == "confirm" => {
                json!({"kind":kind,"confirmed":confirmed})
            }
            (DialogAnswer::Confirmed(approved), _) if kind == "dependency" => {
                json!({"kind":kind,"approved":approved})
            }
            (DialogAnswer::Text(text), _) if matches!(kind, "editor" | "input") => {
                json!({"kind":kind,"text":text})
            }
            (DialogAnswer::Form(form), _) if kind == "form" => form,
            _ => return Err("Presenter returned an invalid answer.".into()),
        };
        Ok(InteractionPresentation::Answered(
            validate_interaction_answer(&self.interaction, &value)
                .map_err(|error| error.to_string())?,
        ))
    }
}
