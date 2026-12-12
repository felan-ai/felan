mod support;
use async_trait::async_trait;
use felan_ext_markitdown::MarkitdownExtension;
use felan_extension::{automation::*, hooks::*, named_events::*, services::*, ui::*, *};
use felan_models::Model;
use felan_runtime::{AgentRuntime, CancellationToken};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    path::Path,
    sync::{Arc, Mutex, atomic::Ordering},
};
#[derive(Default)]
struct Host {
    case: String,
    entered: tokio::sync::Notify,
    release: tokio::sync::Notify,
    notices: Mutex<Vec<Value>>,
    reports: Mutex<Vec<Value>>,
    installs: Mutex<Vec<Value>>,
    original: Mutex<Value>,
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
    async fn status(&self, _: UiStatus) -> Result<()> {
        unreachable!()
    }
    async fn remove_status(&self, _: &str) -> Result<()> {
        unreachable!()
    }
    async fn notify(&self, level: UiStatusSeverity, text: &str) -> Result<()> {
        self.notices
            .lock()
            .unwrap()
            .push(json!({"text":text,"level":level}));
        Ok(())
    }
}
#[async_trait]
impl SavingsReporter for Host {
    async fn report(&self, m: SavingsMeasurement) -> Result<()> {
        assert!(matches!(m.kind, ComparisonKind::EstimatedBaseline));
        assert!(matches!(m.category, SavingsCategory::OutputOptimization));
        let outcome = |s: SavingsOutcome| {
            let t = s.tokens.unwrap();
            json!({"model":s.model,"tokens":{"input":t.input,"output":t.output}})
        };
        self.reports.lock().unwrap().push(json!({"category":"output-optimization","operation":m.operation,"baseline":outcome(m.baseline),"actual":outcome(m.actual),"basis":{"kind":"estimated-baseline","method":m.method},"dimensions":{"tool":m.tool}}));
        Ok(())
    }
}
#[async_trait]
impl RuntimeDependenciesService for Host {
    async fn install(&self, id: &str, signal: Option<&CancellationToken>) -> Result<InstallResult> {
        self.installs
            .lock()
            .unwrap()
            .push(json!([id, signal.is_some()]));
        match self.case.as_str() {
            "provider-join" | "provider-reject" => {
                self.entered.notify_one();
                self.release.notified().await;
                assert!(signal.unwrap().is_cancelled());
                if self.case == "provider-reject" {
                    Err("AbortError".into())
                } else {
                    Ok(InstallResult::Cancelled("Cancelled by host.".into()))
                }
            }
            "provider-failure" if self.installs.lock().unwrap().len() > 1 => {
                Ok(InstallResult::Cancelled("Host denied setup.".into()))
            }
            "provider-ok" | "provider-read-success" => Ok(InstallResult::Installed),
            "provider-read-abort-event" if self.installs.lock().unwrap().len() == 1 => {
                self.entered.notify_one();
                signal.unwrap().cancelled().await;
                Ok(InstallResult::Cancelled("Caller cancelled.".into()))
            }
            "provider-read-denied" | "provider-read-office" | "provider-read-abort-event" => Ok(
                InstallResult::Unavailable(" No\x1b[34m setup\u{7}\t permitted. ".into()),
            ),
            "provider-read-cancelled" => Ok(InstallResult::Cancelled(
                " No\x1b[34m setup\u{7}\t permitted. ".into(),
            )),
            "provider-cancelled" => Ok(InstallResult::Cancelled("Host denied setup.".into())),
            "provider-unavailable" => Ok(InstallResult::Unavailable("Host denied setup.".into())),
            _ => Err("Provider failed".into()),
        }
    }
}
struct Observer(Arc<Host>);
#[async_trait]
impl Extension for Observer {
    fn name(&self) -> &str {
        "test:observer"
    }
    async fn register(&self, init: &mut Init<'_>) -> Result<()> {
        let h = self.0.clone();
        init.api.registration.on::<ToolResult>(move |e, _| {
            *h.original.lock().unwrap() = e.input["path"].clone();
            Box::pin(async { Ok(None) })
        })?;
        Ok(())
    }
}
fn same(a: Value, b: &Value) {
    assert_eq!(felan_json::to_string(&a), felan_json::to_string(b));
}
#[tokio::test]
async fn replays_recorded_extension() {
    for line in include_str!("recorded.jsonl").lines() {
        let row = felan_json::parse(line).unwrap();
        let name = row["name"].as_str().unwrap();
        let host = Arc::new(Host {
            case: name.into(),
            ..Default::default()
        });
        let fake = support::Runtime::new(&row);
        let runtime: Arc<dyn AgentRuntime> = fake.clone();
        let mut b = Binding::new(runtime.clone(), host.clone());
        b.ui = host.clone();
        b.automation.savings = Some(host.clone());
        if name.starts_with("provider-") {
            b.services
                .set(&RUNTIME_DEPENDENCIES_SERVICE, host.clone())
                .unwrap();
        }
        let mut r = Runner::new(|e| panic!("{}", e.error));
        let ext = MarkitdownExtension::default();
        r.load(&ext, &[], b).await.unwrap();
        r.load(
            &Observer(host.clone()),
            &[],
            Binding::new(runtime.clone(), host.clone()),
        )
        .await
        .unwrap();
        if name == "disabled" {
            ext.set_active(&runtime, false)
        }
        assert!(fake.calls.lock().unwrap().is_empty());
        let reg = &row["registration"];
        same(
            json!(
                r.capabilities()
                    .iter()
                    .map(|c| json!({"id":c.id,"instructions":c.instructions}))
                    .collect::<Vec<_>>()
            ),
            &reg["cap"],
        );
        assert!(r.tools().is_empty());
        let commands = r.commands();
        same(
            json!(
                commands
                    .iter()
                    .map(|c| json!([c.name, c.command.description]))
                    .collect::<Vec<_>>()
            ),
            &reg["commands"],
        );
        assert!(commands[0].get_argument_completions.is_none());
        assert!(
            r.has_handlers::<ToolResult>()
                && r.has_handlers::<ToolCall>()
                && r.has_handlers::<SessionShutdown>()
        );
        same(
            json!(
                ext.service_requirements()
                    .optional
                    .iter()
                    .map(|k| (k.id(), k.major()))
                    .collect::<Vec<_>>()
            ),
            &reg["optional"],
        );
        let ctx=ExtensionContext{model:Some(serde_json::from_value(json!({"id":"document-model","provider":"test","name":"test","api":"test","baseUrl":"","reasoning":false,"input":["text"],"cost":{"input":0,"output":0,"cacheRead":0,"cacheWrite":0},"contextWindow":8192,"maxTokens":4096})).unwrap()),..Default::default()};
        let request = |bytes: &[u8], token: CancellationToken| {
            let mut req = PdfRequest::new(Arc::from(bytes), Some(token));
            for _ in 0..2 {
                r.emit_event(reg["events"][0].as_str().unwrap(), &mut req);
            }
            let reply = req.into_response().unwrap();
            async move {
                match reply.await {
                    Ok(v) => {
                        json!({"value":{"markdown":v.markdown,"converter":"MarkItDown","version":v.version,"cacheHit":v.cache_hit}})
                    }
                    Err(e) => json!({"error":e}),
                }
            }
        };
        if name.starts_with("parallel-read") {
            let read = |id: &'static str, signal| {
                let row = &row;
                let r = &r;
                let ctx = &ctx;
                async move {
                    let mut call = ToolCall {
                        tool: ToolId {
                            tool_name: "read".into(),
                            tool_call_id: id.into(),
                            parent_tool_call_id: None,
                        },
                        input: json!({"path": row["path"]}).as_object().unwrap().clone(),
                    };
                    let ctx = ExtensionContext {
                        signal,
                        ..ctx.clone()
                    };
                    match r.tool_call(&mut call, &ctx).await {
                        Ok(result) => json!({"result":result,"path":call.input["path"]}),
                        Err(error) => json!({"error":error,"path":call.input["path"]}),
                    }
                }
            };
            let race = async {
                let (first, second) = tokio::join!(read("overlap-1", None), async {
                    fake.started.notified().await;
                    if name == "parallel-read-event" {
                        let second = request(b"%PDF-1.7\nreport", CancellationToken::new());
                        fake.release.notify_one();
                        return second.await;
                    }
                    let caller = CancellationToken::new();
                    let second = read("overlap-2", Some(caller.clone()));
                    tokio::pin!(second);
                    assert!(futures::poll!(&mut second).is_pending());
                    if name == "parallel-read-cancel" {
                        caller.cancel();
                        let result = second.await;
                        fake.release.notify_one();
                        result
                    } else {
                        if name == "parallel-read-shutdown" {
                            r.notify(
                                &mut SessionShutdown {
                                    reason: ShutdownReason::Quit,
                                    target_session_file: None,
                                },
                                &ctx,
                            )
                            .await;
                        }
                        fake.release.notify_one();
                        second.await
                    }
                });
                json!([first, second])
            };
            same(
                tokio::time::timeout(std::time::Duration::from_secs(10), race)
                    .await
                    .unwrap(),
                &row["overlap"],
            );
        }
        for (i, reply) in row["replies"].as_array().unwrap().iter().enumerate() {
            let mut call = ToolCall {
                tool: ToolId {
                    tool_call_id: format!("call-{i}"),
                    parent_tool_call_id: None,
                    tool_name: if name == "not-read" { "write" } else { "read" }.into(),
                },
                input: json!({"path":row["path"],"offset":4,"limit":8})
                    .as_object()
                    .unwrap()
                    .clone(),
            };
            let result = r.tool_call(&mut call, &ctx).await.unwrap();
            same(json!(result), &reply["result"]);
            same(json!(call.input), &reply["after"]);
            let content = if name == "no-text" {
                json!([{"type":"image","data":"AA","mimeType":"image/png"}])
            } else {
                json!([{"type":"text","text":"intro"},{"type":"text","text":"result"}])
            };
            let result = r
                .tool_result(
                    ToolResult {
                        tool: call.tool,
                        input: call.input,
                        content: serde_json::from_value(content).unwrap(),
                        is_error: name == "read-error",
                        details: None,
                        usage: None,
                        structured_content: None,
                    },
                    &ctx,
                )
                .await;
            same(
                json!(result.map(|r| json!({"content":r.content}))),
                &reply["end"],
            );
            assert_eq!(*host.original.lock().unwrap(), reply["original"]);
        }
        let oversized;
        let bytes: &[u8] = match name {
            "oversize-event" => {
                oversized = vec![0; (20 << 20) + 1];
                &oversized
            }
            "invalid" => b"bad",
            "malformed-event" => b"%PDF-invalid",
            _ => b"%PDF-1.7\nreport",
        };
        let first = CancellationToken::new();
        let work = request(bytes, first.clone());
        if name == "provider-read-abort-event" {
            host.entered.notified().await;
            first.cancel();
        }
        let mut extra = Value::Null;
        if name.starts_with("cancel-") {
            tokio::time::timeout(std::time::Duration::from_secs(10), fake.started.notified())
                .await
                .unwrap();
            let second = CancellationToken::new();
            let queued = request(b"%PDF-1.7\nreport queued", second.clone());
            second.cancel();
            extra = queued.await;
            if name == "cancel-shutdown" {
                r.notify(
                    &mut SessionShutdown {
                        reason: ShutdownReason::Reload,
                        target_session_file: None,
                    },
                    &ctx,
                )
                .await;
            } else {
                first.cancel()
            }
        } else if name == "parallel" {
            extra = request(bytes, CancellationToken::new()).await;
        }
        assert_eq!(
            felan_json::to_string(&extra),
            felan_json::to_string(&row["extra"]),
            "{name}: concurrent PDF event result"
        );
        let result = work.await;
        assert_eq!(
            felan_json::to_string(&result),
            felan_json::to_string(&row["eventReply"]),
            "{name}: PDF event result"
        );
        let mut errors = vec![];
        if matches!(name, "provider-join" | "provider-reject") {
            let handler = commands[0].command.handler.clone();
            let command_ctx = ctx.clone();
            let token = CancellationToken::new();
            let external = token.clone();
            let installing = tokio::spawn(async move {
                handler(
                    "install",
                    &ExtensionContext {
                        signal: Some(external),
                        ..command_ctx
                    },
                )
                .await
            });
            host.entered.notified().await;
            (commands[0].command.handler)("install", &ctx)
                .await
                .unwrap();
            token.cancel();
            let mut shutdown = SessionShutdown {
                reason: ShutdownReason::Quit,
                target_session_file: None,
            };
            let stopping = r.notify(&mut shutdown, &ctx);
            tokio::pin!(stopping);
            assert!(futures::poll!(&mut stopping).is_pending());
            host.release.notify_one();
            installing.await.unwrap().unwrap();
            stopping.await;
        }
        let args = if name == "provider-failure" {
            &["unknown", " INSTALL ", "install", ""][..]
        } else {
            &["unknown", " INSTALL ", ""][..]
        };
        for args in args {
            errors.push((commands[0].command.handler)(args, &ctx).await.err())
        }
        same(json!(errors), &row["commandErrors"]);
        r.notify(
            &mut SessionShutdown {
                reason: ShutdownReason::Quit,
                target_session_file: None,
            },
            &ctx,
        )
        .await;
        same(json!(*host.notices.lock().unwrap()), &row["notices"]);
        same(json!(*host.reports.lock().unwrap()), &row["reports"]);
        same(json!(*host.installs.lock().unwrap()), &row["installs"]);
        assert_eq!(
            fake.count.load(Ordering::SeqCst),
            row["commands"].as_array().unwrap().len()
        );
        let cache: Vec<(String, String)> = serde_json::from_value(row["cache"].clone()).unwrap();
        assert_eq!(
            fake.session_files(),
            cache.into_iter().collect::<BTreeMap<_, _>>()
        );
    }
}
#[test]
#[cfg_attr(not(feature = "migration"), ignore = "needs the TypeScript original")]
fn live_node_oracles() {
    for file in ["tests/generate.mjs", "tests/installer/generate.mjs"] {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join(file);
        match std::process::Command::new("node").arg(path).status() {
            Ok(s) => assert!(s.success()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                eprintln!("Skipping live MarkItDown oracle: node is missing.")
            }
            Err(e) => panic!("{e}"),
        }
    }
}
