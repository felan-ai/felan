mod support;

use felan_ext_session_title::{
    SessionTitleExtension, SessionTitleExtensionOptions, create_session_title_extension,
    format_session_terminal_title,
};
use felan_extension::{
    Binding, Extension, ExtensionContext, LoadResult, Runner,
    hooks::{BeforeAgentStart, Hook, SessionShutdown, ShutdownReason, Trigger},
    services::MODELS_SERVICE,
};
use serde_json::{Value, json};
use std::{
    future::{Future, poll_fn},
    path::Path,
    pin::pin,
    process::Command,
    sync::Arc,
    task::Poll,
    time::Duration,
};
use support::{Harness, TestActions};
use tokio::task::JoinHandle;

fn parse(input: &str) -> Value {
    felan_json::parse(input).unwrap()
}

fn check(actual: &Value, expected: &Value, label: &str) {
    assert_eq!(
        felan_json::to_string(actual),
        felan_json::to_string(expected),
        "{label}"
    );
}

#[tokio::test(start_paused = true)]
async fn registration_and_behavior() {
    let registration = parse(include_str!("registration.json"));
    for row in include_str!("behavior.jsonl").lines().map(parse) {
        let label = row["label"].as_str().unwrap();
        let trace = Harness::new(row["fields"].clone(), registration["defaults"].clone());
        let kind = trace.fields["entry"].as_str().unwrap_or("models");
        let explicit = create_session_title_extension(
            trace.clone(),
            SessionTitleExtensionOptions {
                max_attempts: trace.fields["maxAttempts"].as_f64(),
            },
        );
        let extension: &dyn Extension = if kind == "explicit" {
            &explicit
        } else {
            &SessionTitleExtension
        };
        let saved = trace.clone();
        let mut runner = Runner::new(move |e| {
            saved.record(json!({"op":"hook-error", "event":e.event,"error":e.error}))
        });
        let binding = Binding::new(trace.runtime(), Arc::new(TestActions));
        if kind == "models" {
            binding
                .services
                .set(&MODELS_SERVICE, trace.clone())
                .unwrap();
        }
        assert!(matches!(
            runner.load(extension, &[], binding).await.unwrap(),
            LoadResult::Loaded
        ));
        let requirements = extension.service_requirements();
        assert_eq!(extension.name(), registration["name"]);
        let hooks: Vec<_> = [
            runner
                .has_handlers::<BeforeAgentStart>()
                .then_some(BeforeAgentStart::NAME),
            runner
                .has_handlers::<SessionShutdown>()
                .then_some(SessionShutdown::NAME),
        ]
        .into_iter()
        .flatten()
        .collect();
        check(
            &json!({"required":requirements.required.iter().map(ToString::to_string).collect::<Vec<_>>(),
                "optional":requirements.optional.iter().map(ToString::to_string).collect::<Vec<_>>(),
                "hooks":hooks,"tools":runner.tools().keys().collect::<Vec<_>>(),
                "commands":runner.commands().iter().map(|c| &c.name).collect::<Vec<_>>(),
                "shortcuts":runner.shortcuts(&Default::default()).keys.keys().collect::<Vec<_>>(),
                "capabilities":runner.capabilities().iter().map(|c| &c.id).collect::<Vec<_>>()
            }),
            &registration["entries"][kind],
            label,
        );
        assert!(extension.config_definition().is_none());
        assert!(runner.execution_contributions().next().is_none());

        let runner = Arc::new(runner);
        let ctx = trace.context();
        let mut shutdown: Option<JoinHandle<()>> = None;
        for (i, step) in row["steps"].as_array().unwrap().iter().enumerate() {
            let op = step.as_str().or_else(|| step["op"].as_str()).unwrap();
            match op {
                "user" | "custom" => {
                    let trigger = if op == "user" {
                        Trigger::User {
                            prompt: step["prompt"]
                                .as_str()
                                .unwrap_or_else(|| trace.prompt())
                                .into(),
                            images: None,
                        }
                    } else {
                        Trigger::Custom {
                            message: json!({"role":"custom","customType":"background","content":"Background update","display":false,"timestamp":0}),
                        }
                    };
                    let mut event = BeforeAgentStart::new(
                        trigger,
                        Default::default(),
                        Arc::new(|_| Ok(String::new())),
                    );
                    let mut before = pin!(runner.before_agent_start(&mut event, &ctx));
                    let replies = poll_fn(|cx| match before.as_mut().poll(cx) {
                        Poll::Ready(replies) => Poll::Ready(replies),
                        Poll::Pending => panic!("{label}: {op} hook waited for background work"),
                    })
                    .await;
                    assert!(replies.is_empty());
                }
                "name" => {
                    trace
                        .transcript
                        .lock()
                        .unwrap()
                        .append_session_info(step["name"].as_str().unwrap())
                        .unwrap();
                }
                "models" => *trace.available.lock().unwrap() = step["models"].clone(),
                "release" => trace
                    .release
                    .lock()
                    .unwrap()
                    .take()
                    .unwrap()
                    .send(())
                    .unwrap(),
                "before-timeout" => tokio::time::advance(Duration::from_millis(29_999)).await,
                "timeout" => tokio::time::advance(Duration::from_millis(1)).await,
                "shutdown-start" => {
                    let (runner, ctx) = (runner.clone(), ctx.clone());
                    shutdown = Some(tokio::spawn(async move { close(&runner, &ctx).await }));
                }
                "shutdown-join" => {
                    tokio::time::timeout(Duration::from_secs(5), shutdown.take().unwrap())
                        .await
                        .expect("shutdown did not drain released work")
                        .unwrap()
                }
                "shutdown" => close(&runner, &ctx).await,
                other => panic!("Unknown step {other}"),
            }
            tokio::spawn(async {}).await.unwrap();
            if matches!(op, "shutdown-start" | "before-timeout" | "timeout") {
                let mut signals = trace.signals();
                if op == "shutdown-start" {
                    signals["drained"] = shutdown.as_ref().unwrap().is_finished().into();
                }
                trace.record(signals);
            }
            let events = std::mem::take(&mut *trace.events.lock().unwrap());
            let name = trace
                .transcript
                .lock()
                .unwrap()
                .session_name()
                .map(str::to_owned);
            check(
                &json!({"events":events,"name":name}),
                &row["checkpoints"][i],
                &format!("{label}, step {}: {op}", i + 1),
            );
        }
        assert!(shutdown.is_none());
    }
}

async fn close(runner: &Runner, ctx: &ExtensionContext) {
    runner
        .notify(
            &mut SessionShutdown {
                reason: ShutdownReason::Quit,
                target_session_file: None,
            },
            ctx,
        )
        .await;
}

#[test]
fn terminal_titles() {
    for row in include_str!("terminal.jsonl").lines().map(parse) {
        assert_eq!(
            format_session_terminal_title(row["name"].as_str(), row["cwd"].as_str().unwrap()),
            row["title"],
            "{}",
            row["label"]
        );
    }
}

fn repository_bytes(path: &str) -> &'static [u8] {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join(path);
    Box::leak(std::fs::read(path).unwrap().into_boxed_slice())
}
fn repository_text(path: &str) -> &'static str {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join(path);
    Box::leak(std::fs::read_to_string(path).unwrap().into_boxed_str())
}
#[test]
#[cfg_attr(not(feature = "migration"), ignore = "needs the TypeScript original")]
fn package_license_and_attribution() {
    let manifest = parse(repository_text(
        "original/packages/ext-session-title/package.json",
    ));
    assert_eq!(manifest["license"], env!("CARGO_PKG_LICENSE"));
    assert_eq!(
        include_bytes!("../LICENSE"),
        repository_bytes("original/packages/ext-session-title/LICENSE")
    );
    assert_eq!(
        include_bytes!("../NOTICE"),
        repository_bytes("original/packages/ext-session-title/NOTICE")
    );
}

#[test]
#[cfg_attr(not(feature = "migration"), ignore = "needs the TypeScript original")]
fn live_original_matches_recording() {
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/generate.mjs");
    let output = match Command::new("node")
        .arg(script)
        .env("LC_ALL", "en_US.UTF-8")
        .env("LANG", "en_US.UTF-8")
        .output()
    {
        Ok(result) => result,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            eprintln!("Skipping live session-title oracle: Node is missing.");
            return;
        }
        Err(error) => panic!("{error}"),
    };
    eprint!("{}", String::from_utf8_lossy(&output.stderr));
    assert!(output.status.success());
    print!("{}", String::from_utf8_lossy(&output.stdout));
}
