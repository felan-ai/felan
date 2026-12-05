#![cfg(unix)]

use std::collections::BTreeMap;
use std::env;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use felan_agent::CancellationToken;
use felan_ext_web_access::WebAccessExtension;
use felan_extension::config::ConfigOverride;
use felan_extension::hooks::CustomMessage;
use felan_extension::named_events::{MARKITDOWN_PDF_EVENT, PdfConversion, PdfRequest};
use felan_extension::{
    Binding, ExtensionContext, HostActions, LoadResult, MessageOptions, Result, Runner,
};
use felan_models::Model;
use felan_runtime::{HostAgentRuntime, HostAgentRuntimeOptions};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::sync::{mpsc, oneshot};
use url::Url;

const LOGICAL_ORIGIN: &str = "http://127.0.0.1:00000";
const INPUT: &str = "FELAN_WEB_TOOL_CASE_INPUT";

#[test]
#[cfg_attr(not(feature = "migration"), ignore = "needs the TypeScript original")]
fn matches_original_web_access_tools() {
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/tools.mjs");
    let result = Command::new("node")
        .arg(script)
        .arg("--replay")
        .arg(env::current_exe().unwrap())
        .env_remove("NODE_OPTIONS")
        .env_remove("NODE_PATH")
        .status();
    match result {
        Ok(status) => assert!(status.success(), "web-access tool replay failed: {status}"),
        Err(error) if error.kind() == ErrorKind::NotFound => {
            eprintln!("Skipping live web-access tool parity: node is missing.");
        }
        Err(error) => panic!("start live web-access tool replay: {error}"),
    }
}

#[derive(Deserialize)]
struct Case {
    id: String,
    port: u16,
    config: Value,
    calls: Vec<Call>,
    pdf: Vec<PdfReply>,
}

#[derive(Deserialize)]
struct Call {
    tool: String,
    args: Value,
}

#[derive(Clone, Deserialize)]
struct PdfReply {
    bytes: String,
    markdown: Option<String>,
    error: Option<String>,
}

#[tokio::test]
#[ignore = "started by tools.mjs with live fixtures and an isolated environment"]
async fn replay_tool_cases_child() {
    let Some(input) = env::var_os(INPUT).map(PathBuf::from) else {
        eprintln!("Skipping child replay without its loopback fixtures.");
        return;
    };
    for key in [
        "SEARXNG_BASE_URL",
        "OPENAI_API_KEY",
        "EXA_API_KEY",
        "BRAVE_API_KEY",
    ] {
        assert!(
            env::var_os(key).is_none(),
            "unexpected provider environment: {key}"
        );
    }
    let root = PathBuf::from(env::var_os("TMPDIR").unwrap());
    assert!(root.starts_with("/tmp") && root != Path::new("/tmp"));
    assert_eq!(input, root.join("tool-inputs.json"));
    assert_eq!(
        PathBuf::from(env::var_os("HOME").unwrap()),
        root.join("home")
    );
    assert_eq!(
        PathBuf::from(env::var_os("FELAN_AGENT_DIR").unwrap()),
        root.join("agent")
    );

    let inputs = felan_json::parse(&std::fs::read_to_string(input).unwrap()).unwrap();
    let inputs: Vec<Case> = serde_json::from_value(inputs).unwrap();
    let recorded = felan_json::parse(include_str!("tool_cases/recorded.json")).unwrap();
    let recorded = recorded.as_array().unwrap();
    assert_eq!(inputs.len(), recorded.len());
    let mut differences = Vec::new();
    for (case, expected) in inputs.into_iter().zip(recorded) {
        assert_eq!(case.id, expected["id"].as_str().unwrap());
        let origin = format!("http://127.0.0.1:{}", case.port);
        assert_eq!(origin.len(), LOGICAL_ORIGIN.len());
        assert_eq!(
            case.config,
            json!({
                "searxngBaseUrl": origin,
                "ssrf": { "allowRanges": ["127.0.0.1"] },
                "fetchContent": { "domainPolicy": { "allow": ["127.0.0.1"] } },
            })
        );
        let mut runner = Runner::new(|error| panic!("fixture event failed: {error:?}"));
        let mut options = HostAgentRuntimeOptions::new(root.join("sessions"), root.join("agent"));
        options.agent_dir = Some(root.join("agent"));
        let runtime = HostAgentRuntime::new(root.join("home"), options).unwrap();
        let mut binding = Binding::new(Arc::new(runtime), Arc::new(Actions));
        binding.agent_dir = root.join("agent").to_string_lossy().into_owned();
        let overrides = [ConfigOverride {
            extension_id: "webAccess".into(),
            values: case.config.as_object().unwrap().clone(),
            source: "loopback fixture".into(),
        }];
        assert!(matches!(
            runner
                .load(&WebAccessExtension, &overrides, binding)
                .await
                .unwrap(),
            LoadResult::Loaded
        ));
        let tools = runner.tools();
        let group = runner.add_group("pdf-fixture").unwrap();
        let expected = expected["responses"].as_array().unwrap();
        assert_eq!(case.calls.len(), expected.len());
        for (index, (call, expected)) in case.calls.into_iter().zip(expected).enumerate() {
            assert_local_args(&call, &origin);
            let (send, mut received) = mpsc::unbounded_channel();
            let subscription = if case.pdf.is_empty() {
                None
            } else {
                let replies = case.pdf.clone();
                Some(
                    group
                        .on_event(MARKITDOWN_PDF_EVENT, move |request: &mut PdfRequest| {
                            let reply = replies
                                .iter()
                                .find(|reply| reply.bytes.as_bytes() == &*request.bytes)
                                .expect("unexpected PDF request bytes")
                                .clone();
                            assert!(request.claim(), "fixture could not claim PDF request");
                            let (release, proceed) = oneshot::channel();
                            send.send((reply.bytes, release)).unwrap();
                            request.respond(Box::pin(async move {
                                proceed.await.unwrap();
                                match reply.error {
                                    Some(error) => Err(error),
                                    None => Ok(PdfConversion {
                                        markdown: reply.markdown.unwrap(),
                                        version: "1.0.0".into(),
                                        cache_hit: false,
                                    }),
                                }
                            }));
                            Ok(())
                        })
                        .unwrap(),
                )
            };
            let tool = &tools[&call.tool].tool;
            let signal = CancellationToken::new();
            let execution = tool.execute("case", call.args, &signal, &|_| {
                panic!("unexpected tool update")
            });
            tokio::pin!(execution);
            let label = format!("{} call {}", case.id, index + 1);
            let result = tokio::time::timeout(Duration::from_secs(15), async {
                let mut pending = BTreeMap::new();
                for _ in &case.pdf {
                    tokio::select! {
                        biased;
                        _ = &mut execution => panic!("{label}: tool finished before PDF events"),
                        event = received.recv() => {
                            let (bytes, release) = event.unwrap();
                            assert!(pending.insert(bytes, release).is_none(), "duplicate PDF request");
                        }
                    }
                }
                for reply in &case.pdf {
                    assert!(futures::poll!(&mut execution).is_pending(), "{label}: tool finished before PDF conversion");
                    pending.remove(&reply.bytes).unwrap().send(()).unwrap();
                }
                execution.await
            }).await.unwrap_or_else(|_| panic!("{label}: tool or conversion did not finish"));
            if let Some(subscription) = subscription {
                subscription.unsubscribe();
            }
            let result = match result {
                Ok(mut result) => {
                    let text = result["content"][0]["text"].as_str().unwrap();
                    assert_eq!(
                        result["details"]["outputBytes"].as_u64().unwrap() as usize,
                        text.len(),
                        "{label}"
                    );
                    let text = text.replace(&origin, LOGICAL_ORIGIN);
                    result.get_mut("content").unwrap()[0]["text"] = Value::String(text);
                    json!({"ok": result})
                }
                Err(error) => json!({"error": error}),
            };
            if let Some(difference) = response_difference(&result, expected) {
                differences.push(format!("{label}: {difference}"));
            }
        }
    }
    assert!(differences.is_empty(), "{}", differences.join("\n"));
}

fn assert_local_args(call: &Call, origin: &str) {
    match call.tool.as_str() {
        "web_search" => assert_eq!(call.args["provider"], "searxng"),
        "fetch_content" => {
            for input in call.args["urls"].as_array().unwrap() {
                if let Ok(url) = Url::parse(input.as_str().unwrap())
                    && matches!(url.scheme(), "http" | "https")
                {
                    assert_eq!(url.origin().ascii_serialization(), origin);
                }
            }
        }
        name => panic!("unexpected tool {name}"),
    }
}

fn response_difference(actual: &Value, expected: &Value) -> Option<String> {
    let actual = felan_json::to_string(actual);
    let expected = felan_json::to_string(expected);
    (actual != expected).then(|| {
        let offset = actual
            .chars()
            .zip(expected.chars())
            .take_while(|(a, b)| a == b)
            .count();
        let excerpt = |text: &str| {
            text.chars()
                .skip(offset.saturating_sub(40))
                .take(180)
                .collect::<String>()
        };
        format!(
            "response differs at character {offset}\nTypeScript: {}\nRust: {}",
            excerpt(&expected),
            excerpt(&actual)
        )
    })
}

struct Actions;

#[async_trait]
impl HostActions for Actions {
    fn context(&self) -> ExtensionContext {
        ExtensionContext::default()
    }

    fn send_message(&self, _: CustomMessage, _: MessageOptions) -> Result<()> {
        panic!("Tool sent a message instead of returning its result")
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
