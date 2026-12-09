use std::{future::Future, sync::Mutex};

use felan_client::{
    DaemonBuildMismatch, DaemonRecovery, Result,
    diagnostics::{self, BlockedReason},
    format_daemon_build_mismatch, format_host_blocked, message_display,
    reducer::RecoveryCause,
    ui::{self, Choice, GenericUiDriver},
};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

struct Driver<'a> {
    options: &'a Value,
    calls: Mutex<Vec<Value>>,
}

impl GenericUiDriver for Driver<'_> {
    async fn choose(
        &self,
        message: &str,
        options: &[Choice],
        _: &CancellationToken,
    ) -> Result<Option<String>> {
        let options: Vec<_> = options
            .iter()
            .map(|o| json!({"id": o.id, "label": o.label}))
            .collect();
        self.calls
            .lock()
            .unwrap()
            .push(json!(["choose", message, options]));
        Ok(self.options["selection"].as_str().map(str::to_owned))
    }

    fn decide(
        &self,
        title: &str,
        message: &str,
        options: &[Choice],
        _: &CancellationToken,
    ) -> Option<impl Future<Output = Result<Option<String>>> + Send> {
        (self.options["decide"] == true).then_some(async move {
            let options: Vec<_> = options
                .iter()
                .map(|o| json!({"id": o.id, "label": o.label}))
                .collect();
            self.calls
                .lock()
                .unwrap()
                .push(json!(["decide", title, message, options]));
            Ok(self.options["selection"].as_str().map(str::to_owned))
        })
    }

    async fn fields(
        &self,
        message: &str,
        input: &Value,
        _: &CancellationToken,
    ) -> Result<Option<Value>> {
        self.calls
            .lock()
            .unwrap()
            .push(json!(["fields", message, input]));
        let values = &self.options["fields"];
        Ok((!values.is_null()).then(|| values.clone()))
    }

    async fn display(&self, message: &str, _: &CancellationToken) -> Result<()> {
        self.calls.lock().unwrap().push(json!(["display", message]));
        Ok(())
    }
}

#[tokio::test]
async fn helpers_match_the_typescript_reference() {
    let records = felan_json::parse(include_str!("../recordings/helpers.json")).unwrap();
    let records = records.as_array().unwrap();
    for (i, record) in records.iter().enumerate() {
        let value = &record["value"];
        let args = &record["args"];
        let name = record["name"].as_str().unwrap();
        let example = record["example"].as_str().unwrap_or(name);
        let expected = &record["expected"];
        let output = match name {
            "form" | "element" => {
                let signal = CancellationToken::new();
                if args["aborted"] == true {
                    signal.cancel();
                }
                let driver = Driver {
                    options: args,
                    calls: Mutex::default(),
                };
                let result = if name == "form" {
                    ui::present_ui_form(value, &driver, &signal).await
                } else {
                    ui::present_ui_element(
                        value,
                        &driver,
                        &signal,
                        args["interactive"] == true,
                        None,
                    )
                    .await
                };
                assert_eq!(
                    json!(driver.calls.into_inner().unwrap()),
                    record["calls"],
                    "{i} {example} driver calls"
                );
                result.map(|result| json!(result))
            }
            "uiText" => Ok(json!(ui::ui_text(value.as_str().unwrap()))),
            "decodeUiMarkdown" => Ok(json!(ui::decode_ui_markdown(
                value.as_str().unwrap(),
                args == true
            ))),
            "presentationText" => ui::presentation_text(value).map(|result| json!(result)),
            "nativeMessage" => {
                message_display::projected_native_message(value).map(|result| json!(result))
            }
            "streamingContent" => Ok(json!(message_display::projected_streaming_content(value))),
            "diagnosticText" => Ok(json!(diagnostics::diagnostic_text(value.as_str().unwrap()))),
            "describeBlocked" => {
                let reason = if value["kind"] == "recovery_limit" {
                    BlockedReason::RecoveryLimit {
                        cause: Some(RecoveryCause::StreamGap),
                    }
                } else {
                    BlockedReason::AttachFailed {
                        outcome: value["outcome"].as_str().unwrap().into(),
                        code: value["code"].as_str().map(str::to_owned),
                        message: value["message"].as_str().map(str::to_owned),
                    }
                };
                Ok(json!(diagnostics::describe_blocked(&reason)))
            }
            "formatHostBlocked" => Ok(json!(format_host_blocked(
                Some(&serde_json::from_value(value.clone()).unwrap()),
                DaemonRecovery {
                    daemon_runtime: Some("/tmp/a b's"),
                    ..DaemonRecovery::default()
                },
            ))),
            "formatBuildMismatch" => Ok(json!(format_daemon_build_mismatch(
                &DaemonBuildMismatch {
                    daemon_version: value["daemonVersion"].as_str().unwrap().into(),
                    expected_daemon_version: value["expectedDaemonVersion"]
                        .as_str()
                        .map(str::to_owned),
                    composition: None,
                    expected_composition: None,
                    active_work: None,
                },
                "Restart when idle."
            ))),
            _ => panic!("Unknown helper {name}"),
        };
        if let Some(error) = record["error"].as_str() {
            assert_eq!(output.unwrap_err().message, error, "{i} {example}");
        } else {
            assert_eq!(
                felan_json::to_string(&output.unwrap()),
                felan_json::to_string(expected),
                "{i} {example}"
            );
        }
    }
    eprintln!("{} helper cases match.", records.len());
}

#[tokio::test]
async fn diagnostics_writes_jsonl_and_rotates_once() {
    use felan_client::diagnostics::{ClientDiagnostic, ClientDiagnosticsLog};
    let fixture = tempfile::Builder::new()
        .prefix("c1-test-")
        .tempdir_in("/tmp")
        .unwrap();
    let log = ClientDiagnosticsLog::new(fixture.path(), Some(120));
    log.write(ClientDiagnostic::ConnectionFailed {
        error: "first\nline".into(),
    })
    .await;
    log.write(ClientDiagnostic::ConnectionFailed {
        error: "second\nline".into(),
    })
    .await;
    log.flush().await;
    for (name, value) in [
        ("client.previous.jsonl", "first line"),
        ("client.jsonl", "second line"),
    ] {
        let text = std::fs::read_to_string(fixture.path().join(name)).unwrap();
        assert_eq!(text.lines().count(), 1);
        let row = felan_json::parse(&text).unwrap();
        assert_eq!(row["event"], "connection.failed");
        assert_eq!(row["error"], value);
        assert_eq!(row["pid"], std::process::id());
        assert_eq!(row["time"].as_str().unwrap().len(), 24);
    }
}
