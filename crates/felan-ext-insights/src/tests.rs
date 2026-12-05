mod host;
mod pure;

use super::*;
use felan_extension::{Binding, ExtensionContext, HostActions, LoadResult, Runner};
use felan_models::Model;
use host::{FakeHistory, FakeRuntime, FakeUi, Gate, Trace};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::process::Command as Process;

fn fixture() -> Value {
    felan_json::parse(include_str!("../tests/fixtures/extension.json")).unwrap()
}

fn text(value: &Value) -> &str {
    value.as_str().unwrap()
}

fn same(actual: &Value, expected: &Value, context: &str) {
    // Ordered objects written through the JSON writer compare byte for byte.
    let actual = felan_json::to_string(actual);
    let expected = felan_json::to_string(expected);
    if actual != expected {
        let at = actual
            .bytes()
            .zip(expected.bytes())
            .position(|(a, b)| a != b)
            .unwrap_or(actual.len().min(expected.len()));
        let around = |s: &str| {
            String::from_utf8_lossy(&s.as_bytes()[at.saturating_sub(95)..s.len().min(at + 240)])
                .to_string()
        };
        panic!(
            "{context}, byte {at}\nRust: {}\n  TS: {}",
            around(&actual),
            around(&expected)
        );
    }
}

#[test]
fn a_range_without_sessions_prints_zero_totals() {
    let view = crate::dashboard::View {
        range: "30d".into(),
        query: String::new(),
        page: 0,
        notice: None,
    };
    let dashboard = crate::dashboard::build_dashboard(
        &[],
        "/tmp/felan-insights.html",
        "2026-12-03T00:00:00.000Z",
        &view,
    );
    let markdown = crate::markdown::generate_dashboard_markdown(&dashboard);
    assert!(
        markdown.contains("- Messages: 0\n- Tokens: 0\n"),
        "{markdown}"
    );
    let totals = felan_json::to_string(&dashboard["totals"]);
    assert!(!totals.contains('-'), "{totals}");
}

#[test]
fn recorded_cli() {
    let f = fixture();
    let now = date::millis("2025-03-15T12:00:00Z").unwrap();
    for row in f["cli"].as_array().unwrap() {
        let args = text(&row["input"]);
        let (actual, cutoff) = match cli::parse(args) {
            Ok(options) => {
                let mut value = json!({"openReport":options.open_report,"refresh":options.refresh,"markdown":options.markdown});
                if let Some(days) = options.since_days {
                    value["sinceDays"] = json!(days);
                }
                (
                    json!({"ok":true,"options":value}),
                    cli::since_cutoff(&options, now).and_then(date::iso),
                )
            }
            Err(error) => (json!({"ok":false,"error":error}), None),
        };
        same(&actual, &row["parsed"], args);
        assert_eq!(json!(cutoff), row["cutoff"]);
    }
    for row in f["completions"].as_array().unwrap() {
        same(
            &json!(cli::completions(text(&row["input"]))),
            &row["result"],
            "CLI completions",
        );
    }
}

#[test]
fn embedded_report_bytes() {
    for row in fixture()["reports"].as_array().unwrap() {
        let document = report::render_report(&row["input"]);
        assert_eq!(
            hex::encode(Sha256::digest(document.as_bytes())),
            text(&row["sha256"])
        );
    }
}

struct Host;
#[async_trait]
impl HostActions for Host {
    fn context(&self) -> ExtensionContext {
        ExtensionContext::default()
    }
    fn send_message(
        &self,
        _: felan_extension::hooks::CustomMessage,
        _: felan_extension::MessageOptions,
    ) -> Result<()> {
        unreachable!()
    }
    fn get_active_tools(&self) -> Result<Vec<String>> {
        unreachable!()
    }
    fn set_active_tools(&self, _: Vec<String>) -> Result<()> {
        unreachable!()
    }
    fn refresh_tools(&self) -> Result<()> {
        Ok(())
    }
    async fn set_model(&self, _: Model, _: bool) -> Result<bool> {
        unreachable!()
    }
    fn set_thinking_level(&self, _: &str, _: bool) -> Result<()> {
        unreachable!()
    }
}

fn build(input: &Value) -> (Arc<Trace>, FakeHistory, FakeRuntime, FakeUi) {
    let trace = Arc::new(Trace::default());
    (
        trace.clone(),
        FakeHistory::new(input, trace.clone()),
        FakeRuntime::new(input, trace.clone()),
        FakeUi::new(trace),
    )
}

fn input_by_name<'a>(f: &'a Value, name: &str) -> &'a Value {
    &f["cases"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["input"]["name"] == name)
        .unwrap()["input"]
}

#[tokio::test]
async fn registration_requires_only_history() {
    let f = fixture();
    let empty = input_by_name(&f, "no-sessions");
    let (trace, history, runtime, ui) = build(empty);
    let runtime = Arc::new(runtime);
    let mut runner = Runner::new(|e| panic!("{}", e.error));
    let missing = runner
        .load(
            &InsightsExtension,
            &[],
            Binding::new(runtime.clone(), Arc::new(Host)),
        )
        .await
        .unwrap();
    assert!(
        matches!(missing, LoadResult::MissingService(key) if key == SESSIONS_HISTORY_SERVICE.key())
    );
    assert!(runner.commands().is_empty());
    let mut runner = Runner::new(|e| panic!("{}", e.error));
    let mut binding = Binding::new(runtime, Arc::new(Host));
    binding
        .services
        .set(&SESSIONS_HISTORY_SERVICE, Arc::new(history))
        .unwrap();
    binding.ui = Arc::new(ui);
    assert!(matches!(
        runner.load(&InsightsExtension, &[], binding).await.unwrap(),
        LoadResult::Loaded
    ));
    assert!(runner.has_handlers::<SessionShutdown>());
    let commands = runner.commands();
    let registered = commands
        .iter()
        .map(|command| json!({"name":command.name,"description":command.command.description}))
        .collect::<Vec<_>>();
    let expected = &f["cases"][0]["registrations"];
    same(
        &json!(registered),
        &expected["commands"],
        "Registered commands",
    );
    assert_eq!(
        runner.tools().len(),
        expected["tools"].as_array().unwrap().len()
    );
    assert_eq!(
        runner.capabilities().len(),
        expected["capabilities"].as_array().unwrap().len()
    );
    let command = &commands[0];
    for row in f["completions"].as_array().unwrap() {
        let result = command.get_argument_completions.as_ref().unwrap()(text(&row["input"]))
            .await
            .unwrap();
        same(
            &json!(result),
            &row["result"],
            "Registered completion callback",
        );
    }
    (command.command.handler)("", &Host.context())
        .await
        .unwrap();
    runner
        .notify(
            &mut SessionShutdown {
                reason: felan_extension::hooks::ShutdownReason::Quit,
                target_session_file: None,
            },
            &Host.context(),
        )
        .await;
    assert_eq!(
        expected["hooks"],
        json!(["session_shutdown", "session_shutdown"])
    );
    assert_eq!(trace.values("notices").len(), 2);
    assert!(
        (command.command.handler)("", &Host.context())
            .await
            .is_err()
    );
}

#[tokio::test]
async fn recorded_extension_scan_and_actions() {
    let _utc = date::TestUtc::set();
    let f = fixture();
    assert_eq!(f["now"], "2026-01-08T12:00:00.000Z");
    for row in f["cases"].as_array().unwrap() {
        let input = &row["input"];
        let name = text(&input["name"]);
        let (trace, history, runtime, mut ui) = build(input);
        ui.fail_warning = input["failWarning"].as_bool().unwrap_or_default();
        let ui = Arc::new(ui);
        let mut app = App::new(Arc::new(history), Arc::new(runtime), ui.clone());
        app.clock = || Ok("2026-01-08T12:00:00.000Z".into());
        for args in input["args"].as_array().unwrap() {
            app.run(text(args), None)
                .await
                .unwrap_or_else(|e| panic!("{name}: {e}"));
        }
        for action in input["actions"].as_array().into_iter().flatten() {
            let outcome = tokio::time::timeout(std::time::Duration::from_secs(10), ui.act(action))
                .await
                .expect("recording UI did not receive the expected second document");
            if let Err(error) = outcome {
                trace.push("actionErrors", json!(error));
            }
        }
        app.presentation.dispose().await.unwrap();
        let expected = &row["trace"];
        for field in [
            "notices",
            "statuses",
            "calls",
            "reports",
            "documents",
            "forms",
            "actionErrors",
            "deleted",
        ] {
            let actual = json!(trace.values(field));
            if field == "statuses" {
                // UiStatus is typed; its declaration order differs from the original status object.
                assert_eq!(actual, expected[field], "{name} / {field}");
            } else {
                same(&actual, &expected[field], &format!("{name} / {field}"));
            }
        }
        let mut writes = trace.values("cacheWrites");
        writes.sort_by(|a, b| text(&a["path"]).cmp(text(&b["path"])));
        let mut expected_writes = parser::array(&expected["cacheWrites"]).to_vec();
        expected_writes.sort_by(|a, b| text(&a["path"]).cmp(text(&b["path"])));
        same(
            &json!(writes),
            &json!(expected_writes),
            &format!("{name} / cache write bytes"),
        );
        assert_eq!(
            json!(trace.values("closed").len()),
            expected["closed"],
            "{name} / closed"
        );
    }
}

#[tokio::test]
async fn recorded_open_requires_literal_host_confirmation() {
    for row in fixture()["open"].as_array().unwrap() {
        let input = &row["input"];
        let (trace, _, mut runtime, mut ui) = build(input);
        runtime.code = input["code"].as_i64().unwrap_or_default() as i32;
        ui.available = input["can"].as_bool().unwrap_or(true);
        ui.answer = input["actionId"].as_str().unwrap_or_default().into();
        let notice = open_report::request_on_platform(
            &ui,
            &runtime,
            text(&row["path"]),
            CancellationToken::new(),
            "darwin",
        )
        .await
        .unwrap();
        let outcome = match text(&notice["text"]) {
            "Opened the HTML report on this host." => "opened",
            "Browser open was not confirmed. The HTML report is still saved." => "declined",
            "The HTML report could not be opened in the browser." => "failed",
            other if other.starts_with("Opening ") => "unavailable",
            other => panic!("Unexpected notice {other}"),
        };
        assert_eq!(outcome, row["outcome"]);
        same(&json!(trace.values("forms")), &row["forms"], "Open form");
        same(
            &json!(trace.values("commands")),
            &row["commands"],
            "Open literal argv",
        );
    }
}

#[tokio::test]
async fn closing_joins_provider_and_keeps_cache() {
    let f = fixture();
    let input = input_by_name(&f, "dashboard-actions");
    let (trace, mut history, runtime, ui) = build(input);
    let gate = Arc::new(Gate::default());
    history.read_gate = Some(gate.clone());
    let mut runner = Runner::new(|e| panic!("{}", e.error));
    let mut binding = Binding::new(Arc::new(runtime), Arc::new(Host));
    binding
        .services
        .set(&SESSIONS_HISTORY_SERVICE, Arc::new(history))
        .unwrap();
    binding.ui = Arc::new(ui);
    runner.load(&InsightsExtension, &[], binding).await.unwrap();
    let handler = runner.commands().remove(0).command.handler;
    let task = tokio::spawn(async move { handler("", &Host.context()).await });
    tokio::time::timeout(std::time::Duration::from_secs(10), gate.entered.notified())
        .await
        .expect("fixture did not reach the pending provider call");
    let closing = tokio::spawn(async move {
        runner
            .notify(
                &mut SessionShutdown {
                    reason: felan_extension::hooks::ShutdownReason::Quit,
                    target_session_file: None,
                },
                &Host.context(),
            )
            .await
    });
    let signal = gate.signal.lock().unwrap().as_ref().unwrap().clone();
    signal.cancelled().await;
    assert!(!closing.is_finished());
    gate.release.notify_one();
    assert_eq!(
        task.await.unwrap().unwrap_err(),
        "Insights request cancelled."
    );
    closing.await.unwrap();
    assert_eq!(trace.values("statuses").last().unwrap(), "insights");
    assert!(trace.values("deleted").is_empty());
    assert!(trace.values("reports").is_empty());
}

#[tokio::test]
async fn closing_joins_late_presentation_and_returns_close_error() {
    let f = fixture();
    let (trace, history, runtime, mut ui) = build(input_by_name(&f, "dashboard-actions"));
    let gate = Arc::new(Gate::default());
    ui.present_gate = Some(gate.clone());
    ui.close_error = true;
    let mut app = App::new(Arc::new(history), Arc::new(runtime), Arc::new(ui));
    app.clock = || Ok("2026-01-08T12:00:00.000Z".into());
    let app = Arc::new(app);
    let running = app.clone();
    let command = tokio::spawn(async move { running.run("", None).await });
    tokio::time::timeout(std::time::Duration::from_secs(10), gate.entered.notified())
        .await
        .expect("fixture did not reach the pending provider call");
    let closing = tokio::spawn(async move { app.presentation.dispose().await });
    let signal = gate.signal.lock().unwrap().as_ref().unwrap().clone();
    signal.cancelled().await;
    assert!(!closing.is_finished());
    gate.release.notify_one();
    assert_eq!(
        command.await.unwrap().unwrap_err(),
        "Insights request cancelled."
    );
    assert_eq!(closing.await.unwrap().unwrap_err(), "close failed");
    assert_eq!(trace.values("closed").len(), 1);
}

#[test]
fn report_paths_confined() {
    for name in [
        "../escape.html",
        "bad/name.html",
        "evil..html",
        ".hidden",
        "",
        "é.html",
        "bad\\name.html",
        &"a".repeat(129),
    ] {
        assert!(!valid_report_name(name), "{name}");
    }
    assert!(valid_report_name("felan-insights.html"));
    assert!(valid_report_name("felan-insights.md"));
}

#[test]
#[cfg_attr(not(feature = "migration"), ignore = "needs the TypeScript original")]
fn live_original_extension_fixtures() {
    live_oracle("tests/generate.mjs");
}

fn live_oracle(relative: &str) {
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join(relative);
    match Process::new("node").arg(script).output() {
        Ok(result) => {
            let stderr = String::from_utf8_lossy(&result.stderr);
            assert!(result.status.success(), "{stderr}");
            if !stderr.is_empty() {
                eprint!("{stderr}");
            }
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            eprintln!("Skipping live Insights oracle: Node is missing.")
        }
        Err(error) => panic!("Node failed: {error}"),
    }
}
