use async_trait::async_trait;
use felan_auth::host::subscription::{Auth, ModelRuntime as AuthRuntime};
use felan_daemon::host_voice::{HostVoice, LocalHostVoice};
use felan_extension::providers::ModelRuntime;
use felan_models::{
    AssistantMessage, AssistantMessageEvent, AssistantMessageEventStream, CancellationToken,
    Context, Model, RequestAuth, StreamFn, StreamOptions,
};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
};

fn reference() -> Value {
    felan_json::parse(include_str!("host_voice/reference.json")).unwrap()
}

struct Models {
    case: Value,
    models: Vec<Model>,
    token: String,
    base_url: String,
    observed: Arc<Mutex<Value>>,
    caller: CancellationToken,
}
impl StreamFn for Models {
    fn stream(
        &self,
        model: &Model,
        context: &Context,
        options: StreamOptions,
    ) -> felan_extension::Result<AssistantMessageEventStream> {
        let mut context = serde_json::to_value(context).unwrap();
        for message in context["messages"].as_array_mut().unwrap() {
            message["timestamp"] = json!(0);
        }
        self.observed.lock().unwrap()["completion"] = json!({
            "model":{"id":model.id,"provider":model.provider,"api":model.api},
            "context":context,
            "options":{"reasoning":options.reasoning,"maxTokens":options.max_tokens}
        });
        if self.case["cancelDuringCompletion"] == true {
            self.caller.cancel();
            return Err("synthetic secret".into());
        }
        if self.case["completionError"] == true {
            return Err("synthetic secret".into());
        }
        let answer: AssistantMessage = serde_json::from_value(self.case["reply"].clone()).unwrap();
        let (sender, stream) = AssistantMessageEventStream::channel();
        sender.push(AssistantMessageEvent::Done {
            reason: answer.stop_reason,
            message: answer,
        });
        Ok(stream)
    }
}
#[async_trait]
impl ModelRuntime for Models {
    fn models(&self) -> Box<dyn Iterator<Item = &Model> + '_> {
        Box::new(self.models.iter())
    }
    fn find(&self, provider: &str, id: &str) -> Option<&Model> {
        self.models
            .iter()
            .find(|m| m.provider == provider && m.id == id)
    }
    async fn available_models(&self, _: Option<&str>) -> felan_extension::Result<Vec<&Model>> {
        if self.case["catalogError"] == true {
            return Err("synthetic secret".into());
        }
        Ok(self.models.iter().collect())
    }
    async fn resolve_auth(
        &self,
        _: &Model,
        _: &StreamOptions,
    ) -> felan_extension::Result<RequestAuth> {
        Err("Voice must use provider authentication".into())
    }
}
#[async_trait]
impl AuthRuntime for Models {
    fn is_using_subscription(&self, _: &str) -> bool {
        self.case["subscription"] != false
    }
    fn model_base_url(&self, _: &str, _: &str) -> Option<String> {
        None
    }
    async fn auth(&self, _: &str, _: Option<&str>) -> felan_auth::Result<Option<Auth>> {
        if self.case["authTimeout"] == true {
            return std::future::pending().await;
        }
        let token = match self.case["auth"].as_str() {
            Some("error") => return Err(felan_auth::Error::msg("synthetic secret")),
            Some("missing") => return Ok(None),
            Some("invalid") => "header.invalid.signature".into(),
            Some("blank-account") => {
                use base64::Engine;
                format!(
                    "header.{}.sig",
                    base64::engine::general_purpose::URL_SAFE_NO_PAD
                        .encode(br#"{"https://api.openai.com/auth":{"chatgpt_account_id":" "}}"#)
                )
            }
            Some("extra-parts") => format!("{}.extra", self.token),
            _ => self.token.clone(),
        };
        let headers = self.case["headers"]
            .as_object()
            .map(|o| {
                o.iter()
                    .map(|(k, v)| (k.clone(), v.as_str().unwrap().into()))
                    .collect()
            })
            .unwrap_or_default();
        Ok(Some(Auth {
            source: "OAuth".into(),
            api_key: Some(token),
            headers,
            base_url: Some(self.base_url.clone()),
        }))
    }
}

fn response_body(case: &Value, token: &str) -> Vec<u8> {
    match case["body"].as_str() {
        Some("bad") => b"not SDP".to_vec(),
        Some("token") => format!("v=0\n{token}").into_bytes(),
        Some("invalid-utf8") => vec![118, 61, 48, 10, 255],
        Some("bom") => "\u{feff}v=0\n".as_bytes().to_vec(),
        Some("exact") => format!("v=0\n{}", "é".repeat((65536 - 4) / 2)).into_bytes(),
        Some("oversized") => format!("v=0\n{}", "a".repeat(65533)).into_bytes(),
        _ => b"v=0\r\ns=answer\r\n".to_vec(),
    }
}

async fn serve(
    listener: TcpListener,
    case: Value,
    token: String,
    observed: Arc<Mutex<Value>>,
    caller: CancellationToken,
) {
    let (mut socket, _) = listener.accept().await.unwrap();
    let mut buffer = Vec::new();
    let header_end = loop {
        let mut chunk = [0; 4096];
        let count = socket.read(&mut chunk).await.unwrap();
        assert_ne!(count, 0, "request ended before headers");
        buffer.extend_from_slice(&chunk[..count]);
        if let Some(end) = buffer.windows(4).position(|w| w == b"\r\n\r\n") {
            break end + 4;
        }
        assert!(buffer.len() < 262144, "request headers exceed test cap");
    };
    let head = String::from_utf8(buffer[..header_end].to_vec()).unwrap();
    let mut lines = head.split("\r\n");
    let mut first = lines.next().unwrap().split_whitespace();
    let method = first.next().unwrap();
    let path = first.next().unwrap();
    let mut headers = serde_json::Map::new();
    let mut length = 0;
    for line in lines.filter(|s| !s.is_empty()) {
        let (name, value) = line.split_once(':').unwrap();
        let name = name.to_ascii_lowercase();
        if name == "content-length" {
            length = value.trim().parse::<usize>().unwrap();
        }
        if matches!(
            name.as_str(),
            "authorization"
                | "chatgpt-account-id"
                | "originator"
                | "openai-alpha"
                | "content-type"
                | "x-provider"
        ) {
            headers.insert(name, json!(value.trim()));
        }
    }
    while buffer.len() - header_end < length {
        let mut chunk = [0; 4096];
        let count = socket.read(&mut chunk).await.unwrap();
        assert_ne!(count, 0, "request ended before its body");
        buffer.extend_from_slice(&chunk[..count]);
    }
    observed.lock().unwrap()["request"] = json!({"path":path,"method":method,"headers":headers,"body":felan_json::parse(std::str::from_utf8(&buffer[header_end..header_end+length]).unwrap()).unwrap()});
    if case["transportError"] == true {
        return;
    }
    if case["cancelDuringBody"] == true {
        socket
            .write_all(b"HTTP/1.1 201 Test\r\nTransfer-Encoding: chunked\r\n\r\n")
            .await
            .unwrap();
        caller.cancel();
        return;
    }
    let status = case["status"].as_u64().unwrap_or(201);
    let body = response_body(&case, &token);
    if case["body"] == "declared-oversized" {
        let _ = socket
            .write_all(
                format!(
                    "HTTP/1.1 {status} Test\r\nContent-Length: 65537\r\nConnection: close\r\n\r\n"
                )
                .as_bytes(),
            )
            .await;
        return;
    }
    if socket
        .write_all(
            format!(
                "HTTP/1.1 {status} Test\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n"
            )
            .as_bytes(),
        )
        .await
        .is_err()
    {
        return;
    }
    for chunk in body.chunks(8191) {
        if socket
            .write_all(format!("{:x}\r\n", chunk.len()).as_bytes())
            .await
            .is_err()
        {
            return;
        }
        if socket.write_all(chunk).await.is_err() {
            return;
        }
        if socket.write_all(b"\r\n").await.is_err() {
            return;
        }
    }
    let _ = socket.write_all(b"0\r\n\r\n").await;
}

#[tokio::test]
async fn original_provider_recordings_match() {
    let reference = reference();
    for case in reference["cases"].as_array().unwrap() {
        let name = case["name"].as_str().unwrap();
        let observed = Arc::new(Mutex::new(json!({})));
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base_url = format!("http://{}/backend///", listener.local_addr().unwrap());
        let token = reference["token"].as_str().unwrap().to_owned();
        let signal = CancellationToken::new();
        let server = tokio::spawn(serve(
            listener,
            case.clone(),
            token.clone(),
            observed.clone(),
            signal.clone(),
        ));
        let models = case["catalog"]
            .as_array()
            .unwrap()
            .iter()
            .map(|spec| {
                let mut model = felan_catalog::builtin_catalog()
                    .find("anthropic", "claude-opus-5")
                    .unwrap()
                    .clone();
                model.id = spec["id"].as_str().unwrap().into();
                model.provider = spec["provider"].as_str().unwrap().into();
                model.api = spec["api"].as_str().unwrap().into();
                model
            })
            .collect();
        let models = Arc::new(Models {
            case: case.clone(),
            models,
            token,
            base_url,
            observed: observed.clone(),
            caller: signal.clone(),
        });
        let host = LocalHostVoice::with_connect_timeout(
            models.clone(),
            models,
            std::time::Duration::from_millis(if case["authTimeout"] == true {
                10
            } else {
                20000
            }),
        );
        if case["cancel"] == true {
            signal.cancel();
        }
        let result = match case["op"].as_str().unwrap() {
            "models" => host
                .models(&signal)
                .await
                .map(|r| serde_json::to_value(r).unwrap()),
            "connect" => host
                .connect(
                    &serde_json::from_value(case["params"].clone()).unwrap(),
                    &signal,
                )
                .await
                .map(|r| serde_json::to_value(r).unwrap()),
            "route" => host
                .route(
                    &serde_json::from_value(case["params"].clone()).unwrap(),
                    &signal,
                )
                .await
                .map(|r| serde_json::to_value(r).unwrap()),
            _ => unreachable!(),
        };
        server.abort();
        let _ = server.await;
        let actual = match result {
            Ok(result) => json!({"result":result}),
            Err(error) => {
                assert_eq!(error.code, "unavailable", "{name}");
                json!({"error":error.message})
            }
        };
        assert_eq!(actual, case["expected"], "provider result for {name}");
        let observed =
            felan_json::parse(&felan_json::to_string(&observed.lock().unwrap())).unwrap();
        assert_eq!(observed, case["observed"], "provider requests for {name}");
    }
}
