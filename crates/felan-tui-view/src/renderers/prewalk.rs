use felan_client::ui::{decode_ui_markdown, ui_text};
use serde_json::{Value, json};

use crate::transcript::{items, string};

#[derive(Debug, PartialEq)]
pub enum PrewalkForm {
    Entry {
        title: String,
        choices: [String; 2],
    },
    Review {
        markdown: String,
        max_feedback_bytes: usize,
    },
}

pub fn prepare_prewalk(form: &Value) -> Result<PrewalkForm, &'static str> {
    if items(&form["input"]["fields"]).count() == 0 && form.get("markdown").is_none() {
        let action = |id, outcome| {
            items(&form["actions"])
                .find(|action| action["id"] == id && action["outcome"] == outcome)
        };
        if items(&form["actions"]).count() != 2 {
            return Err("Invalid Prewalk entry form.");
        }
        let enter = action("enter", "submit").ok_or("Invalid Prewalk entry form.")?;
        let cancel = action("cancel", "cancel").ok_or("Invalid Prewalk entry form.")?;
        let title = ["title", "description"]
            .into_iter()
            .map(|key| string(&form[key]))
            .filter(|value| !value.is_empty())
            .map(ui_text)
            .collect::<Vec<_>>()
            .join("\n\n");
        return Ok(PrewalkForm::Entry {
            title,
            choices: [
                ui_text(string(&enter["label"])),
                ui_text(string(&cancel["label"])),
            ],
        });
    }
    let field = items(&form["input"]["fields"])
        .find(|field| field["id"] == "feedback" && field["kind"] == "string");
    let markdown = form["markdown"]
        .as_str()
        .filter(|markdown| !markdown.is_empty());
    let actions = ["Approve plan", "Provide feedback", "Cancel Prewalk"];
    if field.is_none()
        || markdown.is_none()
        || !actions
            .into_iter()
            .all(|label| items(&form["actions"]).any(|action| action["label"] == label))
    {
        return Err("Invalid Prewalk review form.");
    }
    Ok(PrewalkForm::Review {
        markdown: decode_ui_markdown(markdown.unwrap_or_default(), false),
        max_feedback_bytes: field
            .and_then(|field| field["maxLength"].as_u64())
            .unwrap_or_default() as usize,
    })
}

pub fn prewalk_answer(
    form: &Value,
    prepared: &PrewalkForm,
    selected: &str,
    feedback: Option<&str>,
) -> Result<Value, &'static str> {
    let (action, values) = match prepared {
        PrewalkForm::Entry { choices, .. } => {
            let index = choices
                .iter()
                .position(|choice| choice == selected)
                .ok_or("Unknown Prewalk entry action.")?;
            let id = ["enter", "cancel"][index];
            (
                items(&form["actions"])
                    .find(|action| action["id"] == id)
                    .ok_or("Unknown Prewalk entry action.")?,
                json!({}),
            )
        }
        PrewalkForm::Review {
            max_feedback_bytes, ..
        } => {
            let action = items(&form["actions"])
                .find(|action| action["label"] == selected)
                .ok_or("Prewalk form is missing its response action.")?;
            let values = if selected == "Provide feedback" {
                let feedback = feedback.unwrap_or_default();
                validate_feedback(feedback, *max_feedback_bytes)?;
                json!({"feedback": feedback})
            } else {
                json!({})
            };
            (action, values)
        }
    };
    Ok(
        json!({"kind": "form", "actionId": action["id"], "outcome": action["outcome"], "values": values}),
    )
}

pub fn validate_feedback(feedback: &str, max_bytes: usize) -> Result<(), &'static str> {
    if feedback.len() > max_bytes {
        return Err("This response is too large. Shorten the feedback and try again.");
    }
    Ok(())
}
