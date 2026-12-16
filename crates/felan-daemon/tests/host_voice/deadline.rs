use super::*;
use felan_models::AssistantMessageEvent;
use std::sync::Mutex;
#[path = "models.rs"]
mod models;
use models::Models;
#[tokio::test]
async fn route_deadline_matches_original_under_controlled_clock() {
    let cases = felan_json::parse(include_str!("route-deadline.json")).unwrap();
    for case in cases["cases"].as_array().unwrap() {
        let name = case["name"].as_str().unwrap();
        let mut model = felan_catalog::builtin_catalog()
            .find("anthropic", "claude-opus-5")
            .unwrap()
            .clone();
        model.provider = "openai-codex".into();
        model.id = "gpt-6.1-sol".into();
        model.api = "openai-codex-responses".into();
        let signal = CancellationToken::new();
        let models = Arc::new(Models {
            case: json!({"holdCatalog":name == "catalog", "holdCompletion":true, "reply":case["reply"]}),
            models: vec![model],
            token: String::new(),
            base_url: String::new(),
            observed: Arc::new(Mutex::new(json!({}))),
            caller: signal.clone(),
            pending: Mutex::new(None),
            completion_signal: Mutex::new(None),
        });
        let host = LocalHostVoice::new(models.clone(), models.clone());
        let params = serde_json::from_value(case["params"].clone()).unwrap();
        let clock = std::sync::atomic::AtomicU64::new(0);
        let wake = tokio::sync::Notify::new();
        let deadline = |duration: std::time::Duration| {
            assert_eq!(
                duration.as_millis(),
                case["deadlineMs"].as_u64().unwrap() as u128
            );
            let clock = &clock;
            let wake = &wake;
            async move {
                loop {
                    let changed = wake.notified();
                    if clock.load(std::sync::atomic::Ordering::Acquire)
                        >= duration.as_millis() as u64
                    {
                        break;
                    }
                    changed.await;
                }
            }
        };
        let route = host.route_with_deadline(&params, &signal, deadline);
        tokio::pin!(route);
        assert!(futures::poll!(&mut route).is_pending(), "{name}");
        clock.store(
            case["before"]["atMs"].as_u64().unwrap(),
            std::sync::atomic::Ordering::Release,
        );
        wake.notify_one();
        assert!(futures::poll!(&mut route).is_pending(), "{name}");
        if let Some(completion) = models.completion_signal.lock().unwrap().as_ref() {
            assert_eq!(completion.is_cancelled(), case["before"]["aborted"]);
        }
        if name == "completion-before-deadline" {
            let answer: AssistantMessage = serde_json::from_value(case["reply"].clone()).unwrap();
            models
                .pending
                .lock()
                .unwrap()
                .as_ref()
                .unwrap()
                .push(AssistantMessageEvent::Done {
                    reason: answer.stop_reason,
                    message: answer,
                });
        } else {
            clock.store(
                case["atMs"].as_u64().unwrap(),
                std::sync::atomic::Ordering::Release,
            );
            wake.notify_one();
        }
        let actual = match route.await {
            Ok(result) => json!({"result":result}),
            Err(error) => json!({"error":error.message}),
        };
        assert_eq!(actual, case["expected"], "{name}");
        assert!(
            !signal.is_cancelled(),
            "deadline must not cancel the caller"
        );
        if name == "completion" {
            assert_eq!(
                models
                    .completion_signal
                    .lock()
                    .unwrap()
                    .as_ref()
                    .unwrap()
                    .is_cancelled(),
                case["operationAborted"]
            );
        }
        assert_eq!(
            case["atMs"],
            if name == "completion-before-deadline" {
                case["before"]["atMs"].clone()
            } else {
                case["deadlineMs"].clone()
            }
        );
    }
}
