mod voice {
    use super::*;

    async fn start(
        fixture: &crate::test_support::Fixture,
    ) -> (crate::lifecycle::DaemonService, Arc<SessionServer>) {
        let target = fixture.input();
        let host = fixture.0.join("host.json");
        let services = ["runtime", "session-runtime", "models", "sessions", "sessions.history", "host.workers", "runtime.lifetime"].map(|id| {
            let name = match id { "sessions.history" | "host.workers" | "runtime.lifetime" => "sessions", _ => id };
            json!({"id":format!("felan.{id}"),"major":1,"use":format!("@felan-ai/felan/providers/{name}")})
        });
        std::fs::write(
            &host,
            felan_json::to_string(&json!({"version":1,"services":services,"extensions":[]})),
        )
        .unwrap();
        let (manager, factories) = local_installation([], Default::default()).unwrap();
        let server = Arc::new(SessionServer::new(Arc::new(|_| None)));
        let daemon = start_service(
            LaunchArgs {
                target,
                foreground: true,
                host_config: Some(host),
                replacing: None,
                provider_digest: None,
                config_digest: None,
            },
            ServiceOptions::new(manager, factories, fixture.coord()),
            server.clone(),
        )
        .await
        .unwrap();
        (daemon, server)
    }

    #[tokio::test]
    async fn global_voice_configuration_matches_recorded_provider_cases() {
        let Some(fixture) = isolated(
            "server::local::tests::voice::global_voice_configuration_matches_recorded_provider_cases",
        ) else {
            return;
        };
        let (daemon, server) = start(&fixture).await;
        let port = &server.reg().host.get().unwrap().configuration;
        let cases = felan_json::parse(include_str!("config.json")).unwrap();
        for case in cases.as_array().unwrap() {
            let method = case["method"].as_str().unwrap();
            let response = port
                .call(
                    method,
                    json!({"scope":case["scope"],"values":case["values"]}),
                    Default::default(),
                )
                .await;
            let result = match response {
                Ok(value) if method == "get" => {
                    let mut result = json!({"writable":value["writable"]});
                    if let Some(voice) = value["values"].get("voice") {
                        result["voice"] = voice.clone();
                    }
                    result
                }
                Ok(_) => json!({}),
                Err(error) => json!({"error":error.message}),
            };
            assert_eq!(result, case["result"], "{case}");
            let path = server
                .reg()
                .input
                .owner
                .target()
                .agent_dir()
                .join("settings.json");
            let settings = crate::configuration::read_engine_settings(&path).unwrap();
            assert_eq!(settings, case["settings"], "{case}");
        }
        let rejected = server
            .reg()
            .session_overrides(&json!({"voice":{}}), vec![])
            .await
            .unwrap_err();
        assert_eq!(rejected.message, "Voice uses global configuration.");
        assert_eq!(daemon.request_stop().await.unwrap()["outcome"], "accepted");
        timeout(Duration::from_secs(10), daemon.lifecycle.stopped())
            .await
            .unwrap();
    }
    #[derive(Default)]
    struct VoicePort {
        mode: std::sync::atomic::AtomicUsize,
        calls: Mutex<Vec<felan_models::CancellationToken>>,
        entered: tokio::sync::Notify,
        release: CancellationToken,
    }
    impl VoicePort {
        async fn enter(&self, signal: &felan_models::CancellationToken) -> Result<()> {
            self.calls.lock().unwrap().push(signal.clone());
            self.entered.notify_one();
            match self.mode.load(Ordering::Acquire) {
                1 => Err(crate::Error::new(
                    "forbidden",
                    format!("Bearer synthetic-secret\n{}", "a".repeat(5000)),
                )),
                3 => {
                    signal.cancelled().await;
                    Err(reject("unavailable"))
                }
                4 => {
                    tokio::select! {
                        _ = signal.cancelled() => Err(reject("unavailable")),
                        _ = self.release.cancelled() => Ok(()),
                    }
                }
                _ => Ok(()),
            }
        }
    }
    #[async_trait]
    impl crate::host_voice::HostVoice for VoicePort {
        async fn models(
            &self,
            signal: &felan_models::CancellationToken,
        ) -> Result<felan_protocol::HostVoiceModelsResult> {
            self.enter(signal).await?;
            Ok(felan_protocol::HostVoiceModelsResult { models: vec![] })
        }
        async fn connect(
            &self,
            _: &felan_protocol::HostVoiceConnectParams,
            signal: &felan_models::CancellationToken,
        ) -> Result<felan_protocol::HostVoiceConnectResult> {
            self.enter(signal).await?;
            Ok(felan_protocol::HostVoiceConnectResult {
                answer: if self.mode.load(Ordering::Acquire) == 2 {
                    "v=0".repeat(65536)
                } else {
                    "v=0\r\n".into()
                },
            })
        }
        async fn route(
            &self,
            _: &felan_protocol::HostVoiceRouteParams,
            signal: &felan_models::CancellationToken,
        ) -> Result<felan_protocol::HostVoiceRouteResult> {
            self.enter(signal).await?;
            Ok(felan_protocol::HostVoiceRouteResult { output: vec![] })
        }
    }
    async fn mirror(
        source: &SessionServer,
        voice: Option<Arc<dyn crate::host_voice::HostVoice>>,
    ) -> Arc<SessionServer> {
        let server = Arc::new(SessionServer::new(Arc::new(|_| None)));
        let input = &source.reg().input;
        server
            .create_registry_and_broker(RegistryInputs {
                owner: input.owner.clone(),
                store: input.store.clone(),
                providers: input.providers.clone(),
                models: input.models.clone(),
                config: input.config.clone(),
                logs: input.logs.clone(),
            })
            .await
            .unwrap();
        let host = source.reg().host.get().unwrap();
        server
            .reg()
            .host
            .set(HostServices {
                request: host.request.clone(),
                configuration: host.configuration.clone(),
                setup: None,
                subscriptions: None,
                prepare_root: None,
                voice,
            })
            .ok()
            .unwrap();
        server
    }
    async fn connect(
        server: Arc<SessionServer>,
        daemon: &crate::lifecycle::DaemonService,
    ) -> (
        tokio::io::BufReader<tokio::net::UnixStream>,
        tokio::task::JoinHandle<()>,
    ) {
        let (client, socket) = tokio::net::UnixStream::pair().unwrap();
        let lifecycle = daemon.lifecycle.clone();
        let admission = daemon.admission.clone();
        let task = tokio::spawn(async move {
            server
                .connection(LocalConnection::for_test(socket), lifecycle, admission)
                .await;
        });
        (tokio::io::BufReader::new(client), task)
    }
    async fn request(
        client: &mut tokio::io::BufReader<tokio::net::UnixStream>,
        request: &Value,
    ) -> Value {
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt};
        client
            .write_all(&felan_protocol::encode_frame(request).unwrap())
            .await
            .unwrap();
        let mut line = String::new();
        timeout(Duration::from_secs(10), client.read_line(&mut line))
            .await
            .unwrap()
            .unwrap();
        felan_json::parse(&line).unwrap()
    }
    fn hello(server: &SessionServer) -> Value {
        json!({"v":1,"id":"hello","op":"hello","params":{"clientVersion":"1.0.0","protocol":1,"kind":"headless","target":server.reg().input.owner.target().protocol_target(),"interactionKinds":[]}})
    }
    fn voice_request(op: &str) -> Value {
        let params = match op {
            "host.voice.connect" => {
                json!({"provider":"fixture","model":"fixture","offer":"v=0","instructions":"test"})
            }
            "host.voice.route" => {
                json!({"provider":"fixture","instructions":"test","tools":[],"input":[{"type":"message","role":"user","text":"test"}]})
            }
            _ => json!({}),
        };
        json!({"v":1,"id":"019b0000-0000-7000-8000-000000000001","op":op,"params":params})
    }
    #[tokio::test]
    async fn flooded_voice_requests_reject_capacity_without_closing_connection() {
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt};
        let Some(fixture) = isolated(
            "server::local::tests::voice::flooded_voice_requests_reject_capacity_without_closing_connection",
        ) else { return; };
        let (daemon, original) = start(&fixture).await;
        let voice = Arc::new(VoicePort::default());
        voice.mode.store(4, Ordering::Release);
        let server = mirror(&original, Some(voice.clone())).await;
        let (mut client, task) = connect(server.clone(), &daemon).await;
        assert_eq!(request(&mut client, &hello(&server)).await["outcome"], "accepted");
        let count = limits::INFLIGHT_REQUESTS + 2;
        let mut frames = Vec::new();
        for id in 0..count {
            let mut input = voice_request("host.voice.connect");
            input["id"] = format!("019b0000-0000-7000-8000-{id:012}").into();
            frames.extend(felan_protocol::encode_frame(&input).unwrap());
        }
        client.write_all(&frames).await.unwrap();
        for id in limits::INFLIGHT_REQUESTS - 1..count {
            let mut line = String::new();
            timeout(Duration::from_secs(10), client.read_line(&mut line)).await.unwrap().unwrap();
            let response = felan_json::parse(&line).unwrap();
            assert_eq!(response["re"], format!("019b0000-0000-7000-8000-{id:012}"));
            assert_eq!(response, crate::admission::failure(
                &format!("019b0000-0000-7000-8000-{id:012}"), &reject("request_capacity"),
            ));
        }
        assert_eq!(voice.calls.lock().unwrap().len(), limits::INFLIGHT_REQUESTS - 1);
        voice.release.cancel();
        let mut answered = std::collections::HashSet::new();
        for _ in 0..limits::INFLIGHT_REQUESTS - 1 {
            let mut line = String::new();
            timeout(Duration::from_secs(10), client.read_line(&mut line)).await.unwrap().unwrap();
            let response = felan_json::parse(&line).unwrap();
            assert_eq!(response["outcome"], "accepted", "{response}");
            assert!(answered.insert(response["re"].as_str().unwrap().to_owned()));
        }
        assert_eq!(request(&mut client, &voice_request("host.voice.models")).await["outcome"], "accepted");
        drop(client);
        timeout(Duration::from_secs(10), task).await.unwrap().unwrap();
        assert_eq!(daemon.request_stop().await.unwrap()["outcome"], "accepted");
        timeout(Duration::from_secs(10), daemon.lifecycle.stopped()).await.unwrap();
    }
    #[tokio::test]
    async fn voice_dispatch_is_optional_fresh_validated_and_cancelled_on_disconnect() {
        let Some(fixture) = isolated(
            "server::local::tests::voice::voice_dispatch_is_optional_fresh_validated_and_cancelled_on_disconnect",
        ) else {
            return;
        };
        let (daemon, original) = start(&fixture).await;
        let absent = mirror(&original, None).await;
        let (mut client, task) = connect(absent.clone(), &daemon).await;
        let reply = request(&mut client, &voice_request("host.voice.models")).await;
        assert_eq!(reply["error"]["code"], "forbidden");
        let reply = request(&mut client, &hello(&absent)).await;
        assert_eq!(reply["outcome"], "accepted", "{reply}");
        assert!(
            !reply["result"]["operations"]
                .as_array()
                .unwrap()
                .iter()
                .any(|op| op.as_str().unwrap().starts_with("host.voice."))
        );
        assert_eq!(
            request(&mut client, &voice_request("host.voice.models")).await["error"]["code"],
            "unavailable"
        );
        drop(client);
        task.await.unwrap();
        let voice = Arc::new(VoicePort::default());
        let server = mirror(&original, Some(voice.clone())).await;
        let (mut client, task) = connect(server.clone(), &daemon).await;
        let reply = request(&mut client, &hello(&server)).await;
        assert_eq!(
            reply["result"]["operations"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|op| op.as_str().unwrap().starts_with("host.voice."))
                .count(),
            3
        );
        for op in ["host.voice.connect", "host.voice.route"] {
            let input = voice_request(op);
            for _ in 0..2 {
                assert_eq!(request(&mut client, &input).await["outcome"], "accepted");
            }
            assert!(
                server
                    .reg()
                    .input
                    .store
                    .lock()
                    .unwrap()
                    .request(input["id"].as_str().unwrap())
                    .unwrap()
                    .is_none()
            );
        }
        assert_eq!(voice.calls.lock().unwrap().len(), 4);
        voice.mode.store(1, Ordering::Release);
        let reply = request(&mut client, &voice_request("host.voice.models")).await;
        assert_eq!(reply["error"]["code"], "unavailable");
        assert_eq!(reply["error"]["retryable"], false);
        let message = reply["error"]["message"].as_str().unwrap();
        assert!(
            message.len() <= 4096
                && !message.contains("synthetic-secret")
                && !message.contains('\n')
        );
        voice.mode.store(2, Ordering::Release);
        assert_eq!(
            request(&mut client, &voice_request("host.voice.connect")).await["error"]["code"],
            "unavailable"
        );
        drop(client);
        task.await.unwrap();
        voice.mode.store(3, Ordering::Release);
        for op in [
            "host.voice.models",
            "host.voice.connect",
            "host.voice.route",
        ] {
            let (mut client, task) = connect(server.clone(), &daemon).await;
            request(&mut client, &hello(&server)).await;
            let count = voice.calls.lock().unwrap().len();
            use tokio::io::AsyncWriteExt;
            client
                .write_all(&felan_protocol::encode_frame(&voice_request(op)).unwrap())
                .await
                .unwrap();
            loop {
                let entered = voice.entered.notified();
                if voice.calls.lock().unwrap().len() > count {
                    break;
                }
                timeout(Duration::from_secs(10), entered).await.unwrap();
            }
            let signal = voice.calls.lock().unwrap().last().unwrap().clone();
            drop(client);
            timeout(Duration::from_secs(10), signal.cancelled())
                .await
                .unwrap();
            timeout(Duration::from_secs(10), task)
                .await
                .unwrap()
                .unwrap();
        }
        assert_eq!(daemon.request_stop().await.unwrap()["outcome"], "accepted");
        timeout(Duration::from_secs(10), daemon.lifecycle.stopped())
            .await
            .unwrap();
    }
}
