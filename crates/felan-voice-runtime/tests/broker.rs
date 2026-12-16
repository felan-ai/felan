use async_trait::async_trait;
use felan_protocol::JsonValue as Value;
use felan_voice_protocol::{Cancellation, VoiceBroker, VoiceConnectRequest, VoiceRouteRequest};
use felan_voice_runtime::broker::{DaemonVoiceBroker, create_voice_broker};
use felan_voice_sessions::{Attachment, SessionIo, ToolError};
use serde_json::json;
use std::sync::{Arc, Mutex};
use tokio::sync::Notify;

fn recorded_cases() -> Vec<Value> {
    felan_json::parse(include_str!("cases.json")).unwrap()["cases"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|case| case["kind"] == "broker")
        .cloned()
        .collect()
}

async fn recorded_call(broker: &DaemonVoiceBroker, input: &Value, cancel: Cancellation) -> Value {
    let result = if input["method"] == "connect" {
        broker
            .connect(
                serde_json::from_value(input["params"].clone()).unwrap(),
                cancel,
            )
            .await
            .map(|result| serde_json::to_value(result).unwrap())
    } else {
        broker
            .route(
                serde_json::from_value(input["params"].clone()).unwrap(),
                cancel,
            )
            .await
            .map(|result| serde_json::to_value(result).unwrap())
    };
    match result {
        Ok(value) => json!({"value":value}),
        Err(error) => json!({"error":error.0}),
    }
}

#[cfg(unix)]
async fn replay_with_client(input: Value) -> Value {
    use felan_client::{DaemonTarget, SessionClient, SessionClientOptions, transport::Connection};
    use felan_protocol::ClientKind;
    use felan_voice_sessions::ClientIo;
    use std::{collections::HashSet, fs::Permissions, os::unix::fs::PermissionsExt};
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

    let directory = tempfile::Builder::new()
        .prefix("voice-broker-replay-")
        .permissions(Permissions::from_mode(0o700))
        .tempdir_in("/tmp")
        .unwrap();
    let target = DaemonTarget::isolated(directory.path(), "voice-broker-replay");
    let (client_socket, server_socket) = tokio::io::duplex(64 * 1024);
    let socket = Arc::new(Mutex::new(Some(client_socket)));
    let mut options =
        SessionClientOptions::new(target, "voice-broker-replay", ClientKind::Headless);
    options.retries = 0;
    options.reconnect_attempts = Some(0);
    options.connector = Some(Arc::new(move |_| {
        let socket = socket.lock().unwrap().take().unwrap();
        Box::pin(async move { Ok(Box::new(socket) as Box<dyn Connection>) })
    }));
    let client = SessionClient::new(options).unwrap();
    let target = client.target();
    let mut hello = felan_json::parse(include_str!("../../felan-client/recordings/frames.json"))
        .unwrap()["replies"][0][0]
        .clone();
    hello["result"]["identity"]["namespaceId"] = json!(target.namespace_id());
    hello["result"]["identity"]["agentDir"] = json!(target.agent_dir());
    hello["result"]["identity"]["rootSet"] = json!(target.root_set());
    let effects = Arc::new(Mutex::new(Vec::new()));
    let count = input["repeat"].as_u64().unwrap_or(1);
    let server = tokio::spawn({
        let input = input.clone();
        let effects = effects.clone();
        async move {
            let (read, mut write) = tokio::io::split(server_socket);
            let mut reader = BufReader::new(read);
            let mut line = String::new();
            assert_ne!(reader.read_line(&mut line).await.unwrap(), 0);
            let request = felan_json::parse(line.trim()).unwrap();
            hello["re"] = request["id"].clone();
            write
                .write_all(&felan_protocol::encode_frame(&hello).unwrap())
                .await
                .unwrap();
            let invalid = input["name"].as_str().unwrap().starts_with("invalid-");
            if invalid {
                let mut byte = [0];
                use tokio::io::AsyncReadExt;
                assert_eq!(reader.read(&mut byte).await.unwrap(), 0);
                return;
            }
            let mut ids = HashSet::new();
            for _ in 0..count {
                line.clear();
                assert_ne!(reader.read_line(&mut line).await.unwrap(), 0);
                let request = felan_json::parse(line.trim()).unwrap();
                let mut effect = json!(["request", request["op"], request["params"]]);
                if request["op"] == "host.voice.connect" {
                    let id = request["id"].as_str().unwrap();
                    effect.as_array_mut().unwrap().push(json!({
                        "idIsUuidV7":felan_protocol::request_timestamp(id).is_ok(),
                        "idIsNew":ids.insert(id.to_owned()),
                    }));
                }
                effects.lock().unwrap().push(effect);
                let mut reply = input["reply"].clone();
                reply["v"] = json!(1);
                reply["re"] = request["id"].clone();
                write
                    .write_all(&felan_protocol::encode_frame(&reply).unwrap())
                    .await
                    .unwrap();
            }
            line.clear();
            assert_eq!(reader.read_line(&mut line).await.unwrap(), 0);
        }
    });
    client.connect().await.unwrap();
    let broker = DaemonVoiceBroker::new(Arc::new(ClientIo(client.clone())));
    for _ in 0..count {
        let result = recorded_call(&broker, &input, Cancellation::new()).await;
        effects.lock().unwrap().push(json!(["result", result]));
    }
    client.close().await;
    server.await.unwrap();
    json!({"effects":*effects.lock().unwrap()})
}

#[cfg(unix)]
#[tokio::test]
async fn recorded_broker_requests_results_ids_and_validation() {
    let cases: Vec<_> = recorded_cases()
        .into_iter()
        .filter(|case| case["input"].get("abort").is_none())
        .collect();
    assert_eq!(cases.len(), 6);
    for case in cases {
        let actual = tokio::time::timeout(
            std::time::Duration::from_secs(30),
            replay_with_client(case["input"].clone()),
        )
        .await
        .unwrap();
        assert_eq!(actual, case["expected"], "{}", case["name"]);
    }
}

#[tokio::test]
async fn recorded_cancellation_effects_with_unrepresentable_custom_abort_reason() {
    let cases: Vec<_> = recorded_cases()
        .into_iter()
        .filter(|case| case["input"].get("abort").is_some())
        .collect();
    assert_eq!(cases.len(), 4);
    for case in cases {
        let input = &case["input"];
        let pending = input["abort"] == "pending";
        let io = ScriptIo::reply(
            Ok(Arc::new(json!({"outcome":"accepted","result":{}}))),
            pending,
        );
        let cancel = Cancellation::new();
        if !pending {
            cancel.cancel();
        }
        let waiting = tokio::spawn({
            let broker = DaemonVoiceBroker::new(io.clone());
            let input = input.clone();
            let cancel = cancel.clone();
            async move { recorded_call(&broker, &input, cancel).await }
        });
        if pending {
            io.started.notified().await;
            cancel.cancel();
        }
        let result = waiting.await.unwrap();
        let expected = case["expected"]["effects"].as_array().unwrap();
        let calls = io.calls.lock().unwrap().clone();
        assert_eq!(calls.len(), expected.len() - 1, "{}", case["name"]);
        for (call, expected) in calls.iter().zip(expected) {
            assert_eq!(
                json!(["request", call.0, call.1]),
                json!([expected[0], expected[1], expected[2]])
            );
            assert_eq!(call.2, None);
        }
        assert_eq!(result, json!({"error":"This operation was aborted"}));
        let recorded_result = &expected.last().unwrap()[1];
        assert_ne!(
            result, *recorded_result,
            "Cancellation has no custom-reason field"
        );
        if pending {
            io.release.notify_one();
            io.completed.notified().await;
        }
    }
}

type Call = (String, Value, Option<String>);

struct ScriptIo {
    calls: Mutex<Vec<Call>>,
    reply: Result<Arc<Value>, ToolError>,
    pending: bool,
    started: Notify,
    release: Notify,
    completed: Notify,
}

impl ScriptIo {
    fn new(result: Value) -> Arc<Self> {
        Self::reply(
            Ok(Arc::new(json!({"outcome":"accepted","result":result}))),
            false,
        )
    }
    fn reply(reply: Result<Arc<Value>, ToolError>, pending: bool) -> Arc<Self> {
        Arc::new(Self {
            calls: Mutex::new(vec![]),
            reply,
            pending,
            started: Notify::new(),
            release: Notify::new(),
            completed: Notify::new(),
        })
    }
}

#[async_trait]
impl SessionIo for ScriptIo {
    async fn request(
        &self,
        op: &str,
        params: Value,
        session: Option<&str>,
    ) -> Result<Arc<Value>, ToolError> {
        self.calls
            .lock()
            .unwrap()
            .push((op.into(), params, session.map(str::to_owned)));
        self.started.notify_one();
        if self.pending {
            self.release.notified().await;
        }
        self.completed.notify_one();
        self.reply.clone()
    }
    async fn attach(&self, _: &str) -> Result<Arc<Value>, ToolError> {
        panic!("unexpected attach")
    }
    async fn detach(&self, _: &str) -> Result<Arc<Value>, ToolError> {
        panic!("unexpected detach")
    }
    fn snapshot(&self, _: &str) -> Option<Attachment> {
        panic!("unexpected snapshot")
    }
}

fn connect_request() -> VoiceConnectRequest {
    serde_json::from_value(json!({"provider":"openai-codex","model":"gpt-live","offer":"offer","instructions":"instructions","voice":"cove","initialItems":[{"role":"user","text":"hello"}]})).unwrap()
}

fn route_request() -> VoiceRouteRequest {
    serde_json::from_value(json!({"provider":"openai-codex","instructions":"route","tools":[{"type":"function","name":"list_sessions","description":"List sessions","parameters":{"type":"object","properties":{}}}],"input":[{"type":"message","role":"user","text":"check sessions"},{"type":"function_call","callId":"call-1","name":"list_sessions","arguments":"{}"},{"type":"function_call_output","callId":"call-1","output":"[]"}]})).unwrap()
}

#[tokio::test]
async fn connect_converts_local_request_and_result() {
    let response = json!({"answer":"answer"});
    let io = ScriptIo::new(response.clone());
    let request = connect_request();
    let params = serde_json::to_value(&request).unwrap();
    let result = create_voice_broker(io.clone())
        .connect(request, Cancellation::new())
        .await
        .unwrap();
    assert_eq!(serde_json::to_value(result).unwrap(), response);
    assert_eq!(
        *io.calls.lock().unwrap(),
        vec![("host.voice.connect".into(), params, None)]
    );
}

#[tokio::test]
async fn route_converts_all_item_variants() {
    let response = json!({"output":[{"type":"message","text":"Found sessions"},{"type":"function_call","callId":"call-2","name":"get_session","arguments":"{}"}]});
    let io = ScriptIo::new(response.clone());
    let request = route_request();
    let params = serde_json::to_value(&request).unwrap();
    let result = DaemonVoiceBroker::new(io.clone())
        .route(request, Cancellation::new())
        .await
        .unwrap();
    assert_eq!(serde_json::to_value(result).unwrap(), response);
    assert_eq!(
        *io.calls.lock().unwrap(),
        vec![("host.voice.route".into(), params, None)]
    );
}

#[tokio::test]
async fn connect_rejects_empty_and_over_limit_values_before_requesting() {
    for (field, value) in [
        ("provider", "".into()),
        ("offer", "".into()),
        ("offer", "x".repeat(262145)),
    ] {
        let io = ScriptIo::new(json!({"answer":"answer"}));
        let mut request = serde_json::to_value(connect_request()).unwrap();
        request[field] = json!(value);
        let request = serde_json::from_value(request).unwrap();
        let error = DaemonVoiceBroker::new(io.clone())
            .connect(request, Cancellation::new())
            .await
            .unwrap_err();
        assert_eq!(error.0, "Schema validation failed");
        assert!(io.calls.lock().unwrap().is_empty());
    }
}

#[tokio::test]
async fn route_rejects_invalid_tool_shape_and_empty_input() {
    for invalid in ["parameters", "input"] {
        let io = ScriptIo::new(json!({"output":[]}));
        let mut request = serde_json::to_value(route_request()).unwrap();
        if invalid == "parameters" {
            request["tools"][0]["parameters"] = json!([]);
        } else {
            request["input"] = json!([]);
        }
        let error = DaemonVoiceBroker::new(io.clone())
            .route(
                serde_json::from_value(request).unwrap(),
                Cancellation::new(),
            )
            .await
            .unwrap_err();
        assert_eq!(error.0, "Schema validation failed");
        assert!(io.calls.lock().unwrap().is_empty());
    }
}

#[tokio::test]
async fn cancelled_before_start_never_requests() {
    let io = ScriptIo::new(json!({"answer":"answer"}));
    let cancel = Cancellation::new();
    cancel.cancel();
    let error = DaemonVoiceBroker::new(io.clone())
        .connect(connect_request(), cancel)
        .await
        .unwrap_err();
    assert_eq!(error.0, "This operation was aborted");
    assert!(io.calls.lock().unwrap().is_empty());
}

#[tokio::test]
async fn cancellation_stops_waiting_but_pending_daemon_request_completes() {
    let io = ScriptIo::reply(
        Ok(Arc::new(
            json!({"outcome":"accepted","result":{"answer":"answer"}}),
        )),
        true,
    );
    let cancel = Cancellation::new();
    let broker = DaemonVoiceBroker::new(io.clone());
    let waiting = tokio::spawn({
        let cancel = cancel.clone();
        async move { broker.connect(connect_request(), cancel).await }
    });
    io.started.notified().await;
    cancel.cancel();
    assert_eq!(
        waiting.await.unwrap().unwrap_err().0,
        "This operation was aborted"
    );
    assert_eq!(io.calls.lock().unwrap().len(), 1);
    io.release.notify_one();
    io.completed.notified().await;
}

#[tokio::test]
async fn rejected_and_indeterminate_replies_preserve_full_error_message() {
    let message = "denied ".repeat(80);
    for outcome in ["rejected", "indeterminate"] {
        let io = ScriptIo::reply(
            Ok(Arc::new(
                json!({"outcome":outcome,"error":{"code":"unavailable","message":message,"retryable":false}}),
            )),
            false,
        );
        assert_eq!(
            DaemonVoiceBroker::new(io)
                .connect(connect_request(), Cancellation::new())
                .await
                .unwrap_err()
                .0,
            message
        );
    }
}

#[tokio::test]
async fn transport_errors_propagate() {
    let io = ScriptIo::reply(Err(ToolError::new("connection lost")), false);
    assert_eq!(
        DaemonVoiceBroker::new(io)
            .route(route_request(), Cancellation::new())
            .await
            .unwrap_err()
            .0,
        "connection lost"
    );
}

#[tokio::test]
async fn responses_are_validated_against_session_wire_schema() {
    for response in [
        json!({"answer":""}),
        json!({"answer":"answer","unexpected":true}),
    ] {
        let io = ScriptIo::new(response);
        assert!(
            DaemonVoiceBroker::new(io)
                .connect(connect_request(), Cancellation::new())
                .await
                .is_err()
        );
    }
    let io =
        ScriptIo::new(json!({"output":[{"type":"message","text":"answer","role":"assistant"}]}));
    assert!(
        DaemonVoiceBroker::new(io)
            .route(route_request(), Cancellation::new())
            .await
            .is_err()
    );
}
