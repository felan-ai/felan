use std::path::Path;

use felan_agent::CancellationToken;
use felan_extension::{
    Result,
    ui::{Audience, CancelReason, ExtensionUi, RequestOptions, UiForm, UiRequestResult},
};
use serde_json::json;

pub async fn open_directory(
    ui: &dyn ExtensionUi,
    directory: &Path,
    signal: Option<CancellationToken>,
) -> Result<()> {
    let form = UiForm::from_wire(json!({
        "title":"Open memory directory",
        "fallback":format!("Open {} on this host?", directory.display()),
        "input":{"fields":[]},
        "actions":[
            {"id":"open","label":"Open directory","target":"element","outcome":"submit"},
            {"id":"close","label":"Close","target":"element","outcome":"cancel"}
        ]
    }))
    .map_err(|error| error.to_string())?;
    if !ui.can_request(&form, Some(Audience::Host)) {
        return Err("Opening the memory directory requires host console forms, which this host does not support.".into());
    }
    let result = ui
        .request(
            form,
            RequestOptions {
                signal,
                audience: Some(Audience::Host),
                ..Default::default()
            },
        )
        .await?;
    match result {
        UiRequestResult::Cancelled { reason: CancelReason::Unsupported } | UiRequestResult::Answered { .. } =>
            Err("Opening the memory directory requires host console forms, which this host does not support.".into()),
        _ => Ok(()),
    }
}
