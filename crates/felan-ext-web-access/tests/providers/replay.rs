use std::{
    collections::VecDeque, future::Future, path::PathBuf, pin::Pin, process::Command, sync::Mutex,
};

use crate::providers::{
    ProviderEnvironment, ProviderHttpResponse, ProviderName, ProviderRequest, ProviderSelection,
    ProviderTransport, Recency, SearchOptions, search_providers,
};
use felan_runtime::{HostAgentRuntime, HostAgentRuntimeOptions};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

struct FixtureTransport {
    replies: Mutex<VecDeque<Value>>,
    requests: Mutex<Vec<Value>>,
}
impl ProviderTransport for FixtureTransport {
    fn send(
        &self,
        mut request: ProviderRequest,
    ) -> Pin<Box<dyn Future<Output = Result<ProviderHttpResponse, String>> + Send + '_>> {
        Box::pin(async move {
            use tokio::io::{AsyncReadExt, AsyncWriteExt};
            let headers = request
                .headers
                .iter()
                .map(|(k, v)| (k.to_ascii_lowercase(), json!(v)))
                .collect::<serde_json::Map<_, _>>();
            self.requests.lock().unwrap().push(json!({"url":request.url,"method":request.method,"body":request.body,"headers":headers}));
            let reply = self
                .replies
                .lock()
                .unwrap()
                .pop_front()
                .ok_or("unexpected request")?;
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            request.url = format!("http://{}/", listener.local_addr().unwrap());
            let count = request.body.as_ref().map_or(0, String::len);
            let reply_bytes = reply["size"]
                .as_u64()
                .map(|n| "x".repeat(n as usize))
                .unwrap_or_else(|| reply["body"].as_str().unwrap_or("").into());
            let server = async {
                let (mut client, _) = listener.accept().await.unwrap();
                let mut read = Vec::new();
                let mut block = [0; 4096];
                loop {
                    let len = client.read(&mut block).await.unwrap();
                    assert_ne!(len, 0);
                    read.extend_from_slice(&block[..len]);
                    if read
                        .windows(4)
                        .position(|w| w == b"\r\n\r\n")
                        .is_some_and(|end| read.len() >= end + 4 + count)
                    {
                        break;
                    }
                }
                let status = reply["status"].as_u64().unwrap();
                let line = format!(
                    "HTTP/1.1 {status} Fixture\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    reply_bytes.len()
                );
                client.write_all(line.as_bytes()).await.unwrap();
                let _ = client.write_all(reply_bytes.as_bytes()).await;
            };
            let config = json!({"ssrf":{"allowRanges":["127.0.0.1/32"]}});
            let signal = CancellationToken::new();
            let transport = crate::http::EndpointTransport {
                config: &config,
                signal: &signal,
            };
            let (response, _) = tokio::join!(transport.send(request), server);
            if let Some(err) = reply["transportError"].as_str() {
                return Err(err.into());
            }
            response
        })
    }
}
fn provider(value: &str) -> ProviderName {
    match value {
        "searxng" => ProviderName::Searxng,
        "openai" => ProviderName::Openai,
        "exa" => ProviderName::Exa,
        "brave" => ProviderName::Brave,
        _ => panic!("unknown fixture provider"),
    }
}
fn selection(value: &Value) -> ProviderSelection {
    match value.as_str() {
        Some("auto") => ProviderSelection::Auto,
        Some("all") => ProviderSelection::All,
        Some(name) => ProviderSelection::One(provider(name)),
        None => ProviderSelection::Many(
            value
                .as_array()
                .unwrap()
                .iter()
                .map(|item| provider(item.as_str().unwrap()))
                .collect(),
        ),
    }
}
fn options(value: &Value) -> SearchOptions {
    SearchOptions {
        num_results: value["numResults"].as_u64().unwrap() as usize,
        recency: match value["recencyFilter"].as_str() {
            Some("day") => Some(Recency::Day),
            Some("week") => Some(Recency::Week),
            Some("month") => Some(Recency::Month),
            Some("year") => Some(Recency::Year),
            _ => None,
        },
        domain_filter: value["domainFilter"]
            .as_array()
            .map(|items| {
                items
                    .iter()
                    .map(|v| v.as_str().unwrap().to_owned())
                    .collect()
            })
            .unwrap_or_default(),
    }
}
#[tokio::test]
#[cfg_attr(not(feature = "migration"), ignore = "needs the TypeScript original")]
async fn original_provider_matrix() {
    if [
        "SEARXNG_BASE_URL",
        "OPENAI_API_KEY",
        "EXA_API_KEY",
        "BRAVE_API_KEY",
    ]
    .into_iter()
    .any(|name| std::env::var_os(name).is_some())
    {
        let mut cmd = Command::new(std::env::current_exe().unwrap());
        cmd.args(["--exact", "provider_tests::original_provider_matrix"]);
        for k in [
            "SEARXNG_BASE_URL",
            "OPENAI_API_KEY",
            "EXA_API_KEY",
            "BRAVE_API_KEY",
        ] {
            cmd.env_remove(k);
        }
        assert!(cmd.status().unwrap().success());
        return;
    }
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let tmp = tempfile::tempdir().unwrap();
    let scratch = tmp.path();
    if root
        .join("../../original/packages/ext-web-access/dist/providers.js")
        .exists()
    {
        let cmd = Command::new("node")
            .env("HOME", scratch)
            .env("FELAN_AGENT_DIR", scratch)
            .arg("--no-warnings")
            .arg("--loader")
            .arg(root.join("tests/providers/loader.mjs"))
            .arg(root.join("tests/providers/generate.mjs"))
            .status();
        match cmd {
            Ok(s) => assert!(s.success()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                eprintln!("Skipping live provider oracle: node is missing.")
            }
            Err(e) => panic!("provider oracle: {e}"),
        }
    } else {
        eprintln!("Skipping live provider oracle: built TypeScript package is missing.");
    }
    let matrix = felan_json::parse(include_str!("matrix.json")).unwrap();
    let runtime =
        HostAgentRuntime::new(scratch, HostAgentRuntimeOptions::new(scratch, scratch)).unwrap();
    let signal = CancellationToken::new();
    for case in matrix.as_array().unwrap() {
        let name = case["name"].as_str().unwrap();
        let transport = FixtureTransport {
            replies: Mutex::new(
                case["replies"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .cloned()
                    .collect(),
            ),
            requests: Mutex::new(vec![]),
        };
        let reg=case.get("openaiAuth").map(|auth|{
            let url=if case["registry"]=="untrusted"{"https://proxy.example/"}else{"https://chatgpt.com/backend-api"};
            let models=json!({"providers":{"openai-codex":{"baseUrl":url,"apiKey":auth["apiKey"],"api":"openai-responses","headers":{"x-pi-auth":"yes"},"models":[{"id":auth["model"]}]}}});
            std::fs::write(scratch.join("models.json"),felan_json::to_string(&models)).unwrap();
            let reg=felan_models::ModelRegistry::load(scratch);assert!(reg.diagnostics().is_empty(),"{:?}",reg.diagnostics());
            felan_extension::Runner::default().model_registry(std::sync::Arc::new(reg))
        });
        let environment = ProviderEnvironment {
            config: &case["config"],
            runtime: &runtime,
            signal: &signal,
            registry: reg.as_ref(),
        };
        let actual = search_providers(
            case["query"].as_str().unwrap_or("query"),
            selection(&case["selection"]),
            &options(&case["options"]),
            &environment,
            &transport,
        )
        .await;
        if let Some(expected) = case["thrown"].as_str() {
            assert_eq!(actual.unwrap_err(), expected, "{name}");
        } else {
            assert_eq!(
                serde_json::to_value(actual.unwrap()).unwrap(),
                case["expected"],
                "{name}"
            );
        }
        let requests = transport.requests.lock().unwrap();
        let expected = case["requests"].as_array().unwrap();
        assert_eq!(requests.len(), expected.len(), "request count: {name}");
        for (actual, expected) in requests.iter().zip(expected) {
            assert_eq!(actual["url"], expected["url"], "URL: {name}");
            assert_eq!(actual["method"], expected["method"], "method: {name}");
            assert_eq!(actual["headers"], expected["headers"], "headers: {name}");
            assert_eq!(actual["body"], expected["body"], "body: {name}");
        }
        assert!(
            transport.replies.lock().unwrap().is_empty(),
            "unused replies: {name}"
        );
    }
}
