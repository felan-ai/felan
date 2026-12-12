#[path = "support/services.rs"]
mod services;
mod support;
use async_trait::async_trait;
use felan_ext_powerline::PowerlineExtension;
use felan_extension::services::{MODELS_SERVICE, SESSIONS_SERVICE, USAGE_SERVICE};
use felan_extension::{config::ConfigOverride, hooks::*, ui::*, *};
use felan_models::Model;
use serde_json::{Value, json};
use std::{
    sync::{Arc, Mutex, atomic::Ordering},
    time::Duration,
};
#[derive(Default, Clone)]
struct Host {
    views: Arc<Mutex<Vec<Value>>>,
    statuses: Arc<Mutex<Vec<Value>>>,
    remove: Arc<Mutex<Vec<String>>>,
    close: Arc<Mutex<Vec<bool>>>,
    changed: Arc<tokio::sync::Notify>,
    block_present: bool,
    block_first_status_block: bool,
    fail_status: bool,
    fail_close: bool,
    present_signal: Arc<Mutex<Option<felan_runtime::CancellationToken>>>,
    release: Arc<tokio::sync::Notify>,
}
#[async_trait]
impl HostActions for Host {
    fn context(&self) -> ExtensionContext {
        ExtensionContext::default()
    }
    fn refresh_tools(&self) -> Result<()> {
        Ok(())
    }
    fn send_message(&self, _: CustomMessage, _: MessageOptions) -> Result<()> {
        unreachable!()
    }
    fn get_active_tools(&self) -> Result<Vec<String>> {
        unreachable!()
    }
    fn set_active_tools(&self, _: Vec<String>) -> Result<()> {
        unreachable!()
    }
    async fn set_model(&self, _: Model, _: bool) -> Result<bool> {
        unreachable!()
    }
    fn set_thinking_level(&self, _: &str, _: bool) -> Result<()> {
        unreachable!()
    }
}
#[async_trait]
impl ElementHandle for Host {
    async fn update(&self, _: UiActionSource) -> Result<()> {
        unreachable!()
    }
    async fn update_wire(&self, v: Value) -> Result<()> {
        self.views.lock().unwrap().push(v);
        Ok(())
    }
    async fn close(&self) -> Result<()> {
        self.close.lock().unwrap().push(true);
        self.changed.notify_one();
        if self.fail_close {
            return Err("private cleanup details".into());
        }
        Ok(())
    }
}
#[async_trait]
impl ExtensionUi for Host {
    fn can_request(&self, _: &UiForm, _: Option<Audience>) -> bool {
        false
    }
    async fn request(&self, _: UiForm, _: RequestOptions) -> Result<UiRequestResult> {
        unreachable!()
    }
    async fn present(
        &self,
        _: UiActionSource,
        _: PresentOptions,
    ) -> Result<Arc<dyn ElementHandle>> {
        unreachable!()
    }
    async fn present_wire(&self, el: Value, o: PresentOptions) -> Result<Arc<dyn ElementHandle>> {
        assert!(o.signal.is_some());
        *self.present_signal.lock().unwrap() = o.signal;
        if self.block_present {
            self.changed.notify_one();
            self.release.notified().await;
        }
        self.views.lock().unwrap().push(el);
        Ok(Arc::new(self.clone()))
    }
    async fn status(&self, s: UiStatus) -> Result<()> {
        if self.fail_status {
            return Err("private provider credential".into());
        }
        let count = {
            let mut statuses = self.statuses.lock().unwrap();
            statuses.push(felan_json::parse(&felan_json::serialize(&s).unwrap()).unwrap());
            statuses.len()
        };
        self.changed.notify_one();
        if self.block_first_status_block && count == 5 {
            self.release.notified().await;
        }
        Ok(())
    }
    async fn remove_status(&self, id: &str) -> Result<()> {
        self.remove.lock().unwrap().push(id.into());
        Ok(())
    }
    async fn notify(&self, _: UiStatusSeverity, _: &str) -> Result<()> {
        unreachable!()
    }
}
#[tokio::test]
async fn subscription_completion_during_publication_skips_the_intermediate_state() {
    replay_subscription_publication("during-publication", true).await;
}

#[tokio::test]
async fn subscription_completion_while_idle_publishes_both_states() {
    replay_subscription_publication("after-publication", false).await;
}

async fn replay_subscription_publication(name: &str, busy: bool) {
    let data = felan_json::parse(include_str!("recorded.json")).unwrap();
    let git = &data["cases"][if busy { 0 } else { 2 }];
    let expected = felan_json::parse(include_str!("publication.json")).unwrap();
    let expected = expected[name].as_array().unwrap();
    let host = Arc::new(Host {
        block_first_status_block: busy,
        ..Default::default()
    });
    let runtime = Arc::new(support::Runtime::new(
        git["commands"].as_array().unwrap().clone(),
        host.changed.clone(),
    ));
    let services = Arc::new(services::ServicesMock::failing_subscription());
    let mut binding = Binding::new(runtime.clone(), host.clone());
    binding.ui = host.clone();
    binding
        .services
        .set(&MODELS_SERVICE, services.clone())
        .unwrap();
    if busy {
        binding
            .services
            .set(&USAGE_SERVICE, services.clone())
            .unwrap();
    }
    let mut runner = Runner::new(|e| panic!("{}", e.error));
    runner
        .load(&PowerlineExtension, &[], binding)
        .await
        .unwrap();
    let ctx = ExtensionContext {
        cwd: git["cwd"].as_str().unwrap().into(),
        model: Some(serde_json::from_value(json!({"id":"gpt-5.6-sol","provider":"openai-codex","name":"test","api":"test","baseUrl":"","reasoning":true,
            "input":["text"],"cost":{"input":0,"output":0,"cacheRead":0,"cacheWrite":0},"contextWindow":8192,"maxTokens":4096})).unwrap()),
        ..Default::default()
    };
    runner
        .notify(
            &mut SessionStart {
                reason: StartReason::Startup,
                previous_session_file: None,
            },
            &ctx,
        )
        .await;
    tokio::time::timeout(Duration::from_secs(10), async {
        while host.statuses.lock().unwrap().len() < 5 {
            host.changed.notified().await;
        }
        services.model.notify_one();
        if busy {
            services.savings.notify_one();
            services.model_finished.notified().await;
            services.savings_finished.notified().await;
            runtime.all_calls_finished.notified().await;
            host.release.notify_one();
        }
        let segment = |view: &Value, id: &str| {
            view["items"]
                .as_array()
                .unwrap()
                .iter()
                .find(|item| item["id"] == id)
                .map(|item| felan_json::parse(item["values"]["data"].as_str().unwrap()).unwrap())
        };
        loop {
            if host
                .views
                .lock()
                .unwrap()
                .last()
                .and_then(|view| segment(view, "subscription"))
                == expected.last().cloned()
            {
                break;
            }
            host.changed.notified().await;
        }
        runner
            .notify(
                &mut SessionShutdown {
                    reason: ShutdownReason::Quit,
                    target_session_file: None,
                },
                &ctx,
            )
            .await;
        let views = host.views.lock().unwrap();
        assert_eq!(
            views
                .iter()
                .map(|view| segment(view, "subscription").unwrap())
                .collect::<Vec<_>>(),
            *expected
        );
        if busy {
            let original_git = &git["views"][1]["items"];
            let original_git = original_git
                .as_array()
                .unwrap()
                .iter()
                .find(|item| item["id"] == "git")
                .unwrap();
            assert_eq!(
                segment(&views[1], "git").unwrap(),
                felan_json::parse(original_git["values"]["data"].as_str().unwrap()).unwrap()
            );
            let savings = data["cases"].as_array().unwrap().last().unwrap()["views"]
                .as_array()
                .unwrap()
                .last()
                .unwrap();
            assert_eq!(
                segment(&views[1], "savings").unwrap()["result"],
                segment(savings, "savings").unwrap()["result"]
            );
            assert_eq!(
                segment(&views[1], "savings").unwrap()["loading"],
                segment(savings, "savings").unwrap()["loading"]
            );
        }
    })
    .await
    .unwrap_or_else(|_| {
        panic!(
            "{name}: {} views, {} statuses, {} Git calls, services {}",
            host.views.lock().unwrap().len(),
            host.statuses.lock().unwrap().len(),
            runtime.count.load(Ordering::SeqCst),
            services.trace()
        )
    });
}
#[tokio::test]
async fn replays_every_published_view_status_and_git_call() {
    let data = felan_json::parse(include_str!("recorded.json")).unwrap();
    for case in data["cases"].as_array().unwrap() {
        let ext = PowerlineExtension;
        let req = ext.service_requirements();
        assert_eq!(
            json!(
                req.optional
                    .iter()
                    .map(|k| (k.id(), k.major()))
                    .collect::<Vec<_>>()
            ),
            case["optional"]
        );
        let host = Arc::new(Host::default());
        let calls = case["commands"].as_array().unwrap();
        let runtime = Arc::new(support::Runtime::new(calls.clone(), host.changed.clone()));
        let mut b = Binding::new(runtime.clone(), host.clone());
        b.ui = host.clone();
        let services = Arc::new(services::ServicesMock::default());
        let model=case["model"].as_object().map(|m|{let mut raw=json!({"id":"","provider":"","name":"test","api":"test","baseUrl":"","reasoning":false,"input":["text"],"cost":{"input":0,"output":0,"cacheRead":0,"cacheWrite":0},"contextWindow":8192,"maxTokens":4096});raw.as_object_mut().unwrap().extend(m.clone());serde_json::from_value::<Model>(raw).unwrap()});
        if case["variant"] == "claude-host" {
            b.services.set(&MODELS_SERVICE, services.clone()).unwrap();
        }
        if case["config"]["periodDays"].is_number() {
            b.services.set(&MODELS_SERVICE, services.clone()).unwrap();
            b.services.set(&SESSIONS_SERVICE, services.clone()).unwrap();
            b.services.set(&USAGE_SERVICE, services.clone()).unwrap();
        }
        let mut r = Runner::new(|e| panic!("{}", e.error));
        let config = ConfigOverride {
            extension_id: "powerline".into(),
            source: "test".into(),
            values: case["config"].as_object().unwrap().clone(),
        };
        r.load(&ext, &[config], b).await.unwrap();
        assert!(r.capabilities().is_empty() && r.tools().is_empty() && r.commands().is_empty());
        macro_rules! check {($($h:ty),*)=>{{let mut names=vec![];$(assert!(r.has_handlers::<$h>());names.push(<$h>::NAME);)*assert_eq!(json!(names),case["hooks"]);}}}
        check!(
            SessionStart,
            AgentStart,
            AgentEnd,
            TurnEnd,
            ToolExecutionEnd,
            SessionCompact,
            SessionTree,
            ThinkingLevelSelect,
            ModelSelect,
            AfterProviderResponse,
            SessionShutdown
        );
        let ctx = ExtensionContext {
            thinking_level: model.as_ref().map(|_| "off".into()),
            model,
            cwd: case["cwd"].as_str().unwrap().into(),
            mode: match case["mode"].as_str() {
                Some("rpc") => Mode::Rpc,
                Some("tui") => Mode::Tui,
                _ => Mode::Print,
            },
            ..Default::default()
        };
        r.notify(
            &mut SessionStart {
                reason: StartReason::Startup,
                previous_session_file: None,
            },
            &ctx,
        )
        .await;
        tokio::time::timeout(Duration::from_secs(10), async {
            if case["config"]["periodDays"].is_number() {
                for (n, gate) in [
                    (1, &services.model),
                    (3, &services.savings),
                    (4, &services.sessions),
                ] {
                    while host.statuses.lock().unwrap().len() < 5 * n {
                        host.changed.notified().await;
                    }
                    gate.notify_one();
                }
            }
            for e in case["events"].as_array().into_iter().flatten() {
                while host.statuses.lock().unwrap().len()
                    < e["priorStatuses"].as_u64().unwrap() as usize
                {
                    host.changed.notified().await;
                }
                match e["hook"].as_str().unwrap() {
                    "after_provider_response" => {
                        r.notify(
                            &mut AfterProviderResponse {
                                status: 200,
                                headers: serde_json::from_value(e["payload"]["headers"].clone())
                                    .unwrap(),
                            },
                            &ctx,
                        )
                        .await;
                    }
                    "agent_start" => {
                        r.notify(&mut AgentStart {}, &ctx).await;
                    }
                    h => panic!("unexpected hook {h}"),
                }
            }
            loop {
                if runtime.count.load(Ordering::SeqCst) >= calls.len()
                    && host.statuses.lock().unwrap().len()
                        >= case["statuses"].as_array().unwrap().len()
                {
                    break;
                }
                host.changed.notified().await;
            }
        })
        .await
        .unwrap_or_else(|_| {
            panic!(
                "mode {}, got {} git calls, {} views and {} statuses",
                case["mode"],
                runtime.count.load(Ordering::SeqCst),
                host.views.lock().unwrap().len(),
                host.statuses.lock().unwrap().len()
            )
        });
        r.notify(
            &mut SessionShutdown {
                reason: ShutdownReason::Quit,
                target_session_file: None,
            },
            &ctx,
        )
        .await;
        assert_eq!(
            felan_json::to_string(&json!(*host.views.lock().unwrap())),
            felan_json::to_string(&case["views"])
        );
        assert_eq!(json!(*host.statuses.lock().unwrap()), case["statuses"]);
        assert_eq!(json!(*host.remove.lock().unwrap()), case["remove"]);
        assert_eq!(json!(*host.close.lock().unwrap()), case["close"]);
        assert_eq!(services.trace(), case["serviceCalls"]);
    }
}

#[tokio::test]
async fn shutdown_aborts_and_joins_probes_and_closes_late_views() {
    let data = felan_json::parse(include_str!("recorded.json")).unwrap();
    let case = data["cases"].as_array().unwrap().last().unwrap();
    for block_present in [true, false] {
        let host = Arc::new(Host {
            block_present,
            ..Default::default()
        });
        let mut fake = support::Runtime::new(
            case["commands"].as_array().unwrap().clone(),
            host.changed.clone(),
        );
        fake.hold = true;
        let fake = Arc::new(fake);
        let services = Arc::new(services::ServicesMock::default());
        let mut b = Binding::new(fake.clone(), host.clone());
        b.ui = host.clone();
        b.services.set(&SESSIONS_SERVICE, services.clone()).unwrap();
        b.services.set(&USAGE_SERVICE, services.clone()).unwrap();
        let mut r = Runner::new(|e| panic!("{}", e.error));
        r.load(&PowerlineExtension, &[], b).await.unwrap();
        let ctx = ExtensionContext {
            cwd: case["cwd"].as_str().unwrap().into(),
            ..Default::default()
        };
        r.notify(
            &mut SessionStart {
                reason: StartReason::Startup,
                previous_session_file: None,
            },
            &ctx,
        )
        .await;
        tokio::time::timeout(Duration::from_secs(10), async {
            while services.signals.lock().unwrap().len() < 2 {
                services.entered.notified().await;
            }
            while fake.count.load(Ordering::SeqCst) == 0
                || host.present_signal.lock().unwrap().is_none()
            {
                host.changed.notified().await;
            }
        })
        .await
        .unwrap();
        r.notify(&mut AgentStart {}, &ctx).await;
        let mut shutdown = SessionShutdown {
            reason: ShutdownReason::Quit,
            target_session_file: None,
        };
        let stop = r.notify(&mut shutdown, &ctx);
        tokio::pin!(stop);
        assert!(
            tokio::time::timeout(Duration::ZERO, &mut stop)
                .await
                .is_err()
        );
        assert!(
            services
                .signals
                .lock()
                .unwrap()
                .iter()
                .all(|s| s.is_cancelled())
        );
        assert!(fake.signal.lock().unwrap().as_ref().unwrap().is_cancelled());
        assert!(
            host.present_signal
                .lock()
                .unwrap()
                .as_ref()
                .unwrap()
                .is_cancelled()
        );
        services.sessions.notify_one();
        services.savings.notify_one();
        host.release.notify_one();
        fake.release.notify_one();
        stop.await;
        assert_eq!(host.close.lock().unwrap().len(), 1);
        assert_eq!(fake.count.load(Ordering::SeqCst), 1);
    }
}
#[tokio::test]
async fn shutdown_reports_sanitized_publication_and_cleanup_errors() {
    let data = felan_json::parse(include_str!("recorded.json")).unwrap();
    let row = &data["cases"][2];
    for fail_close in [false, true] {
        let host = Arc::new(Host {
            fail_status: true,
            fail_close,
            ..Default::default()
        });
        let fake = Arc::new(support::Runtime::new(
            row["commands"].as_array().unwrap().clone(),
            host.changed.clone(),
        ));
        let mut b = Binding::new(fake, host.clone());
        b.ui = host.clone();
        let errors = Arc::new(Mutex::new(Vec::new()));
        let sink = errors.clone();
        let mut r = Runner::new(move |e| sink.lock().unwrap().push(e.error));
        r.load(&PowerlineExtension, &[], b).await.unwrap();
        let ctx = ExtensionContext {
            cwd: row["cwd"].as_str().unwrap().into(),
            ..Default::default()
        };
        r.notify(
            &mut SessionStart {
                reason: StartReason::Startup,
                previous_session_file: None,
            },
            &ctx,
        )
        .await;
        tokio::time::timeout(Duration::from_secs(10), async {
            while host.close.lock().unwrap().is_empty() {
                host.changed.notified().await
            }
        })
        .await
        .unwrap();
        r.notify(
            &mut SessionShutdown {
                reason: ShutdownReason::Quit,
                target_session_file: None,
            },
            &ctx,
        )
        .await;
        assert_eq!(
            errors.lock().unwrap().as_slice(),
            [if fail_close {
                "Powerline data cleanup failed."
            } else {
                "Powerline data publication failed."
            }]
        );
        assert_eq!(
            host.remove.lock().unwrap().as_slice(),
            ["powerline-session-input"]
        );
    }
}

#[tokio::test]
async fn only_roots_call_shared_sources_and_children_keep_session_usage() {
    let data = felan_json::parse(include_str!("recorded.json")).unwrap();
    let case = &data["cases"][0];
    let commands = case["commands"].as_array().unwrap();
    for child in [false, true] {
        let host = Arc::new(Host::default());
        let runtime = Arc::new(support::Runtime::new(
            commands.clone(),
            host.changed.clone(),
        ));
        let session = child.then(|| felan_extension::services::SessionRef {
            id: "child".into(),
            root: "root".into(),
            parent: Some("root".into()),
        });
        let services = Arc::new(services::ServicesMock::for_session(session));
        let mut binding = Binding::new(runtime.clone(), host.clone());
        binding.ui = host.clone();
        binding
            .services
            .set(&MODELS_SERVICE, services.clone())
            .unwrap();
        binding
            .services
            .set(&USAGE_SERVICE, services.clone())
            .unwrap();
        binding
            .services
            .set(&SESSIONS_SERVICE, services.clone())
            .unwrap();
        let mut runner = Runner::new(|e| panic!("{}", e.error));
        runner
            .load(&PowerlineExtension, &[], binding)
            .await
            .unwrap();
        assert_eq!(runner.has_handlers::<AfterProviderResponse>(), !child);
        let ctx = ExtensionContext {
            cwd: case["cwd"].as_str().unwrap().into(),
            model: Some(serde_json::from_value(json!({"id":"claude-fixture","provider":"anthropic","name":"test","api":"test","baseUrl":"","reasoning":false,
                "input":["text"],"cost":{"input":0,"output":0,"cacheRead":0,"cacheWrite":0},"contextWindow":8192,"maxTokens":4096})).unwrap()),
            ..Default::default()
        };
        services.sessions.notify_one();
        services.savings.notify_one();
        services.model.notify_one();
        runner
            .notify(
                &mut SessionStart {
                    reason: StartReason::Startup,
                    previous_session_file: None,
                },
                &ctx,
            )
            .await;
        let items = tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                if let Some(items) = host
                    .views
                    .lock()
                    .unwrap()
                    .last()
                    .and_then(|view| view["items"].as_array())
                {
                    let segment = |name| {
                        items.iter().find(|item| item["id"] == name).map(|item| {
                            felan_json::parse(item["values"]["data"].as_str().unwrap()).unwrap()
                        })
                    };
                    if segment("session")
                        .is_some_and(|session| session["input"].as_f64() == Some(30.0))
                        && (child
                            || segment("git").is_some()
                                && segment("subscription")
                                    .is_some_and(|sub| sub["loading"] == false)
                                && segment("savings").is_some_and(|sav| sav["loading"] == false))
                    {
                        break items
                            .iter()
                            .filter_map(|item| item["id"].as_str().map(str::to_owned))
                            .collect::<Vec<_>>();
                    }
                }
                host.changed.notified().await;
            }
        })
        .await
        .unwrap();
        runner
            .notify(
                &mut SessionShutdown {
                    reason: ShutdownReason::Quit,
                    target_session_file: None,
                },
                &ctx,
            )
            .await;
        for name in ["git", "subscription", "savings"] {
            assert_eq!(items.iter().any(|id| id == name), !child, "{name}");
        }
        assert_eq!(
            runtime.count.load(Ordering::SeqCst),
            if child { 0 } else { commands.len() }
        );
        let trace = services.trace();
        for name in ["subscription", "savings"] {
            assert_eq!(
                trace[name].as_array().unwrap().len(),
                usize::from(!child),
                "{name}"
            );
        }
        assert_eq!(trace["sessions"].as_array().unwrap().len(), 2);
    }
}
