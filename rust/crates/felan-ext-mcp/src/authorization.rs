use crate::{McpOAuthCallbackService, trim_utf16};
use felan_agent::CancellationToken;
use felan_extension::{
    Result,
    ui::{Audience, CancelReason, ExtensionUi, RequestOptions, UiForm, UiRequestResult},
};
use serde_json::json;

pub(crate) fn can_authorize(ui: &dyn ExtensionUi) -> bool {
    let form = UiForm::from_wire(json!({
        "title": "Authorize MCP server",
        "fallback": "Authorize on this machine",
        "input": { "fields": [] },
        "actions": [{ "id": "cancel", "label": "Cancel", "target": "element", "outcome": "cancel" }]
    }))
    .expect("static MCP authorization availability form");
    ui.can_request(&form, Some(Audience::Host))
}

pub(crate) async fn present_authorization(
    ui: &dyn ExtensionUi,
    callback: &dyn McpOAuthCallbackService,
    server: &str,
    url: &str,
    signal: &CancellationToken,
) -> Result<()> {
    let opened = callback.open_authorization_url(url, signal).await.is_ok();
    request_authorization(ui, server, url, opened, signal).await
}

pub(crate) async fn request_authorization(
    ui: &dyn ExtensionUi,
    server: &str,
    url: &str,
    opened: bool,
    signal: &CancellationToken,
) -> Result<()> {
    let server = server.replace(char::is_control, " ");
    let name = trim_utf16(&server, 120);
    let instructions = if opened {
        format!("Your browser was opened to authorize the {name} MCP server.")
    } else {
        format!(
            "Open the authorization page in a browser on this machine to authorize the {name} MCP server."
        )
    };
    let markdown = authorization_link(url);
    let url_line = if markdown.is_none() {
        format!("\n\n{url}")
    } else {
        String::new()
    };
    let description = format!(
        "{instructions}{url_line}\n\nThis dialog closes automatically when authorization finishes."
    );
    let mut form = json!({"title": format!("Authorize {name}"), "description": description});
    if let Some(markdown) = markdown {
        form["markdown"] = json!(markdown);
    }
    form["fallback"] = json!("Complete MCP authorization on the host machine.");
    form["input"] = json!({ "fields": [] });
    form["actions"] = json!([{ "id": "cancel", "label": "Cancel authorization", "target": "element", "outcome": "cancel" }]);
    let result = ui
        .request(
            UiForm::from_wire(form).map_err(|e| e.to_string())?,
            RequestOptions {
                audience: Some(Audience::Host),
                signal: Some(signal.clone()),
                deferrable: Some(false),
                transient: Some(true),
                ..Default::default()
            },
        )
        .await?;
    if matches!(
        result,
        UiRequestResult::Cancelled {
            reason: CancelReason::Unsupported
        }
    ) {
        return Err("MCP authorization requires an eligible local console.".into());
    }
    Ok(())
}

fn authorization_link(url: &str) -> Option<String> {
    if url.contains(['[', ']']) {
        return None;
    }
    let mut link = String::from("[Open the authorization page](");
    for c in url.chars() {
        if matches!(c, '\\' | '(' | ')') {
            link.push('\\');
        }
        link.push(c);
    }
    link.push(')');
    Some(link)
}
