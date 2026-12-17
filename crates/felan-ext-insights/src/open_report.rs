#[cfg(test)]
use felan_extension::ui::{Audience, ExtensionUi, RequestOptions};
use felan_extension::{
    Result,
    ui::{UiForm, UiRequestAnswer, UiRequestResult},
};
use felan_runtime::AgentRuntime;
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

pub(crate) async fn request(
    answer: UiRequestAnswer,
    runtime: &dyn AgentRuntime,
    path: &str,
    signal: CancellationToken,
) -> Result<Value> {
    let platform = if cfg!(target_os = "macos") {
        "darwin"
    } else if cfg!(windows) {
        "win32"
    } else {
        "posix"
    };
    finish_on_platform(answer.await?, runtime, path, signal, platform).await
}

#[cfg(test)]
pub(crate) async fn request_on_platform(
    ui: &dyn ExtensionUi,
    runtime: &dyn AgentRuntime,
    path: &str,
    signal: CancellationToken,
    platform: &str,
) -> Result<Value> {
    let form = confirmation(path)?;
    if !ui.can_request(&form, Some(Audience::Host)) {
        return Ok(unavailable_notice(path));
    }
    let result = ui
        .request(
            form,
            RequestOptions {
                signal: Some(signal.clone()),
                audience: Some(Audience::Host),
                ..Default::default()
            },
        )
        .await?;
    finish_on_platform(result, runtime, path, signal, platform).await
}

async fn finish_on_platform(
    result: UiRequestResult,
    runtime: &dyn AgentRuntime,
    path: &str,
    signal: CancellationToken,
    platform: &str,
) -> Result<Value> {
    if !matches!(result, UiRequestResult::Answered { answer } if answer.action_id == "open") {
        return Ok(
            json!({"level":"info","text":"Browser open was not confirmed. The HTML report is still saved."}),
        );
    }
    super::ensure_active(&signal)?;
    let command = match platform {
        "darwin" => "open",
        "win32" => "explorer.exe",
        _ => "xdg-open",
    };
    let output = runtime
        .exec(command, &[path.into()], &Default::default())
        .await
        .map_err(|error| error.to_string())?;
    if success(
        platform == "win32",
        output.code,
        output.killed,
        &output.stderr,
    ) {
        Ok(json!({"level":"info","text":"Opened the HTML report on this host."}))
    } else {
        Ok(json!({"level":"warning","text":"The HTML report could not be opened in the browser."}))
    }
}

pub(crate) fn confirmation(path: &str) -> Result<UiForm> {
    UiForm::from_wire(json!({
        "title":"Open insights report",
        "fallback":format!("Open {path} with the default application on this host?"),
        "input":{"fields":[]},
        "actions":[
            {"id":"open","label":"Open report","target":"element","outcome":"submit"},
            {"id":"cancel","label":"Cancel","target":"element","outcome":"cancel"}
        ]
    }))
    .map_err(|error| error.to_string())
}

pub(crate) fn unavailable_notice(path: &str) -> Value {
    json!({"level":"warning","text":format!("Opening {path} needs a local console on this host.")})
}

fn success(windows: bool, code: i32, killed: bool, stderr: &str) -> bool {
    code == 0 || windows && code == 1 && !killed && stderr.is_empty()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opener_exit_codes() {
        assert!(success(false, 0, false, ""));
        assert!(!success(false, 1, false, ""));
        assert!(!success(false, 17, false, ""));
        assert!(success(true, 1, false, ""));
        assert!(!success(true, 1, false, "spawn ENOENT"));
        assert!(!success(true, 1, true, ""));
    }
}
