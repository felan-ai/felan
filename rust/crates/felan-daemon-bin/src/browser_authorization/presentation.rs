use super::host::Consent;
use felan_extension::ui::{Audience, ContextUi, RequestOptions, UiForm, UiRequestResult};
use serde_json::json;
use std::sync::Arc;
use tokio_util::sync::CancellationToken;

const ACCESS_MESSAGE: &str = "Chrome grants browser-wide debugging authority, including authenticated browser data and advanced browser commands. Approve the single Chrome prompt when it appears.";
const READY_MESSAGE: &str = "Enable remote debugging if it is off. Leave an already-enabled setting unchanged. Continue when ready for one connection attempt.";

pub(super) async fn consent(
    ui: Option<&Arc<dyn ContextUi>>,
    origin: &str,
    reason: &str,
    signal: &CancellationToken,
) -> Result<Option<Consent>, ()> {
    let reason = if reason.is_empty() {
        String::new()
    } else {
        format!("{reason}\n\n")
    };
    let choice = approval_form(
        ui,
        "Authorize existing Chrome?",
        &format!("{origin}\n\n{reason}{ACCESS_MESSAGE}"),
        &[
            ("once", "Allow once", false),
            ("always", "Always allow", false),
            ("deny", "Deny", true),
        ],
        signal,
    )
    .await?;
    Ok(match choice.as_deref() {
        Some("once") => Some(Consent::Once),
        Some("always") => Some(Consent::Always),
        _ => None,
    })
}

pub(super) async fn open_setup(
    ui: Option<&Arc<dyn ContextUi>>,
    signal: &CancellationToken,
) -> Result<bool, ()> {
    Ok(approval_form(
        ui,
        "Enable Chrome remote debugging",
        READY_MESSAGE,
        &[
            ("open", "Open Chrome settings", false),
            ("cancel", "Cancel", true),
        ],
        signal,
    )
    .await?
    .as_deref()
        == Some("open"))
}

pub(super) async fn ready(
    ui: Option<&Arc<dyn ContextUi>>,
    signal: &CancellationToken,
) -> Result<bool, ()> {
    Ok(approval_form(
        ui,
        "Continue Chrome authorization?",
        READY_MESSAGE,
        &[("continue", "Continue", false), ("cancel", "Cancel", true)],
        signal,
    )
    .await?
    .as_deref()
        == Some("continue"))
}

async fn approval_form(
    ui: Option<&Arc<dyn ContextUi>>,
    title: &str,
    description: &str,
    actions: &[(&str, &str, bool)],
    signal: &CancellationToken,
) -> Result<Option<String>, ()> {
    let actions: Vec<_> = actions.iter().map(|(id, label, cancel)| json!({
        "id": id, "label": label, "target": "element", "outcome": if *cancel { "cancel" } else { "submit" }
    })).collect();
    let form = UiForm::from_wire(json!({
        "title": title, "description": description, "fallback": title, "input": { "fields": [] }, "actions": actions
    })).map_err(|_| ())?;
    let Some(ui) = ui.filter(|ui| ui.can_request_form(&form, Audience::Owner)) else {
        return Ok(None);
    };
    let signal = signal.child_token();
    let _release = Subscription(ui.subscribe_clients(Arc::new({
        let (ui, form, signal) = (ui.clone(), form.clone(), signal.clone());
        move || {
            if !ui.can_request_form(&form, Audience::Owner) {
                signal.cancel();
            }
        }
    })));
    let answer = ui
        .request_form(
            form,
            RequestOptions {
                signal: Some(signal),
                audience: Some(Audience::Owner),
                ..Default::default()
            },
        )
        .await
        .map_err(|_| ())?;
    match answer {
        UiRequestResult::Answered { answer } if answer.outcome.as_str() == "submit" => {
            Ok(Some(answer.action_id))
        }
        _ => Ok(None),
    }
}

struct Subscription(felan_extension::automation::Release);

impl Drop for Subscription {
    fn drop(&mut self) {
        self.0();
    }
}

#[cfg(test)]
mod tests;
