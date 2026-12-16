#![cfg(unix)]
use async_trait::async_trait;
use felan_agent::{CancellationToken, ToolExecutionMode};
use felan_ext_felan_api::{FelanApiExtension, service::*};
use felan_extension::{hooks::CustomMessage, services::*, *};
use felan_models::Model;
use felan_runtime::{HostAgentRuntime, HostAgentRuntimeOptions};
use futures::{StreamExt, stream};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    path::Path,
    sync::{Arc, Mutex},
};

fn rows(bytes: &str) -> Vec<Value> {
    felan_json::parse(bytes)
        .unwrap()
        .as_array()
        .unwrap()
        .clone()
}
fn same(actual: &Value, expected: &Value, case: &str) {
    assert_eq!(
        felan_json::to_string(actual),
        felan_json::to_string(expected),
        "{case}"
    );
}
struct Actions;
#[async_trait]
impl HostActions for Actions {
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
async fn load(
    extension: &FelanApiExtension,
    platform: Option<Arc<dyn FelanPlatform>>,
) -> Result<Runner> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let runtime = HostAgentRuntime::new(root, HostAgentRuntimeOptions::new(root, root)).unwrap();
    let b = Binding::new(Arc::new(runtime), Arc::new(Actions));
    if let Some(p) = platform {
        b.services.set(&FELAN_PLATFORM_SERVICE, p)?;
    }
    let mut r = Runner::default();
    assert!(matches!(
        r.load(extension, &[], b).await?,
        LoadResult::Loaded
    ));
    Ok(r)
}
fn registration(r: &Runner) -> Value {
    let tools = r.tools();
    let caps = r.capabilities();
    if tools.is_empty() && caps.is_empty() {
        return Value::Null;
    }
    assert_eq!(tools.len(), 1);
    assert_eq!(caps.len(), 1);
    assert!(r.commands().is_empty());
    let t = &tools["felan_api"];
    let cap = &caps[0];
    assert_eq!(t.tool.execution_mode(), Some(ToolExecutionMode::Sequential));
    json!({"capability":{"id":cap.id,"instructions":cap.instructions},"declaration":t.tool.declaration(),"label":t.tool.label(),"executionMode":"sequential","promptSnippet":t.metadata.prompt_snippet,"promptGuidelines":t.metadata.prompt_guidelines})
}
#[derive(Default)]
struct Stub {
    slug: Option<String>,
    received: Mutex<Option<Value>>,
}
#[async_trait]
impl FelanPlatform for Stub {
    fn team_slug(&self) -> Option<&str> {
        self.slug.as_deref()
    }
    async fn execute(
        &self,
        request: PlatformRequest,
        signal: Option<&CancellationToken>,
    ) -> Result<PlatformResponse> {
        let mut received = json!({});
        if let Some(path) = request.path {
            received["path"] = json!(path);
        }
        if let Some(target) = request.target {
            received["target"] = json!(match target {
                ApiTarget::Api => "api",
                ApiTarget::Docs => "docs",
            });
        }
        if let Some(method) = request.method {
            received["method"] = json!(match method {
                ApiMethod::Get => "GET",
                ApiMethod::Post => "POST",
                ApiMethod::Patch => "PATCH",
                ApiMethod::Delete => "DELETE",
                ApiMethod::Put => "PUT",
            });
        }
        if !request.query.is_empty() {
            for (k, v) in request.query {
                received["query"][k] = match v {
                    ApiQueryValue::String(s) => s.into(),
                    ApiQueryValue::Bool(b) => b.into(),
                    ApiQueryValue::Number(n) => n.into(),
                };
            }
        }
        if let Some(body) = request.body {
            received["body"] = body;
        }
        let signal = signal.unwrap();
        assert!(!signal.is_cancelled());
        signal.cancel();
        *self.received.lock().unwrap() = Some(received);
        Ok(PlatformResponse {
            text: vec!["bounded fixture".into()],
            method: ApiMethod::Get,
            target: None,
            path: "/api/v1/test".into(),
            status: None,
            ok: true,
            truncated: false,
            error: None,
            is_error: false,
        })
    }
}
#[derive(Default)]
struct FakeFetch {
    case: Value,
    called: Mutex<Option<Value>>,
    caller: CancellationToken,
}
#[async_trait]
impl Fetch for FakeFetch {
    async fn fetch_without_redirects(
        &self,
        req: FetchRequest,
        _signal: &CancellationToken,
    ) -> Result<FetchResponse> {
        let mut called = json!({"url":req.url.as_str(),"method":req.method,"headers":req.headers,"redirect":"error"});
        if let Some(body) = req.body {
            called["body"] = json!(body);
        }
        assert!(self.called.lock().unwrap().replace(called).is_none());
        match self.case["fault"].as_str() {
            Some("network") => return Err("network".into()),
            Some("cancel") => {
                self.caller.cancel();
                return Err("caller aborted".into());
            }
            Some("timeout") => return std::future::pending().await,
            _ => {}
        }
        let reply = self
            .case
            .get("reply")
            .cloned()
            .unwrap_or_else(|| json!({"text":"{\"a\":1}","type":"application/json"}));
        let bytes = format!(
            "{}{}",
            reply["prefix"].as_str().unwrap_or(""),
            reply["text"]
                .as_str()
                .unwrap()
                .repeat(reply["repeat"].as_u64().unwrap_or(1) as usize)
        );
        let chunks: Vec<Result<Vec<u8>>> = if self.case["fault"] == "read" {
            vec![Err("read".into())]
        } else {
            bytes
                .as_bytes()
                .chunks(4051)
                .map(|s| Ok(s.to_vec()))
                .collect()
        };
        Ok(FetchResponse {
            status: reply["status"].as_u64().unwrap_or(200) as u16,
            content_type: Some(reply["type"].as_str().unwrap_or("text/plain").into()),
            body: stream::iter(chunks).boxed(),
        })
    }
}

#[tokio::test]
async fn registered_definition_and_optional_service() {
    let ext = FelanApiExtension::default();
    assert!(ext.config_definition().is_none());
    let req = ext.service_requirements();
    assert!(req.required.is_empty());
    let keys: Vec<_> = req
        .optional
        .iter()
        .map(|k| json!({"id":k.id(),"major":k.major(),"key":k.to_string()}))
        .collect();
    same(
        &json!({"optional":keys}),
        &felan_json::parse(include_str!("requirements.json")).unwrap(),
        "optional platform contract",
    );
    for c in rows(include_str!("registrations.json")) {
        let name = c["name"].as_str().unwrap();
        let r = if let Some(o) = c.get("options") {
            let env = c["env"].clone();
            let ext = FelanApiExtension::standalone(
                serde_json::from_value(o.clone()).unwrap(),
                move |k| env[k].as_str().map(str::to_owned),
                Arc::new(FakeFetch::default()),
            );
            load(&ext, None).await
        } else {
            let platform = c["service"].as_bool().unwrap().then(|| {
                Arc::new(Stub {
                    slug: c["teamSlug"].as_str().map(str::to_owned),
                    ..Default::default()
                }) as Arc<dyn FelanPlatform>
            });
            load(&FelanApiExtension::default(), platform).await
        };
        match r {
            Ok(r) => {
                assert!(c.get("error").is_none());
                same(&registration(&r), &c["registration"], name)
            }
            Err(e) => assert_eq!(e, c["error"], "{name}"),
        }
    }
}
#[tokio::test]
async fn standalone_reads_environment_on_each_load() {
    let key = Arc::new(Mutex::new(None::<String>));
    let fetch = Arc::new(FakeFetch::default());
    let env = key.clone();
    let ext = FelanApiExtension::standalone(
        Options::default(),
        move |k| {
            if k == "FELAN_API_KEY" {
                env.lock().unwrap().clone()
            } else {
                None
            }
        },
        fetch.clone(),
    );
    for c in rows(include_str!("rotation.json")) {
        *key.lock().unwrap() = c["key"].as_str().map(str::to_owned);
        let r = load(&ext, None).await.unwrap();
        let tools = r.tools();
        assert_eq!(!tools.is_empty(), c["active"]);
        if let Some(t) = tools.get("felan_api") {
            t.tool
                .execute(
                    "call",
                    json!({"path":"openapi.json"}),
                    &CancellationToken::new(),
                    &|_| {},
                )
                .await
                .unwrap();
        }
        let call = fetch.called.lock().unwrap().take().unwrap_or(Value::Null);
        assert_eq!(call["headers"]["Authorization"], c["authorization"]);
    }
}
#[tokio::test]
async fn forwards_requests_and_signal() {
    for c in rows(include_str!("forwarded.json")) {
        let stub = Arc::new(Stub::default());
        let r = load(&FelanApiExtension::default(), Some(stub.clone()))
            .await
            .unwrap();
        let signal = CancellationToken::new();
        let result = r.tools()["felan_api"]
            .tool
            .execute("call", c["input"].clone(), &signal, &|_| {
                panic!("unexpected update")
            })
            .await
            .unwrap();
        let req = stub.received.lock().unwrap().take().unwrap();
        same(&req, &c["request"], "forwarded request");
        same(&json!(result), &c["result"], "forwarded result");
        assert_eq!(signal.is_cancelled(), c["sameSignal"]);
    }
}
#[tokio::test(start_paused = true)]
async fn bounded_api_and_docs_requests() {
    for c in rows(include_str!("requests.json")) {
        let name = c["name"].as_str().unwrap();
        let mut options = c.get("options").cloned().unwrap_or(json!({}));
        if options.get("apiKey").is_none() {
            options["apiKey"] = json!("test-key");
        }
        let fetch = Arc::new(FakeFetch {
            case: c.clone(),
            ..Default::default()
        });
        let env = c["env"].clone();
        let ext = FelanApiExtension::standalone(
            serde_json::from_value(options).unwrap(),
            move |k| env[k].as_str().map(str::to_owned),
            fetch.clone(),
        );
        let r = load(&ext, None).await.unwrap();
        let mut args = c["request"].clone();
        if let Some(n) = c["bodyRepeat"].as_u64() {
            args["body"] = json!("é".repeat(n as usize));
        }
        if c["fault"] == "cancel-before" {
            fetch.caller.cancel();
        }
        let got = r.tools()["felan_api"]
            .tool
            .execute("call", args, &fetch.caller, &|_| {
                panic!("unexpected update")
            })
            .await;
        same(
            &json!(fetch.called.lock().unwrap().take()),
            &c["called"],
            name,
        );
        if let Some(digest) = c["digest"].as_str() {
            let hash = Sha256::digest(felan_json::to_string(&json!(got.unwrap())).as_bytes());
            assert_eq!(hex::encode(hash), digest, "{name}");
        } else if let Some(e) = c["error"].as_str() {
            assert_eq!(got.unwrap_err(), e, "{name}");
        } else {
            same(&json!(got.unwrap()), &c["expected"], name);
        }
    }
}
#[tokio::test]
async fn explicit_platform_provider() {
    for c in rows(include_str!("explicit.json")) {
        let mut opts = json!({"apiKey":"test-key","baseUrl":"https://api.test","docsBaseUrl":"https://docs.test"});
        let k = c["key"].as_str().unwrap();
        let fetch = if k == "fetch" {
            None
        } else {
            opts[k] = json!(" ");
            Some(Arc::new(FakeFetch::default()) as Arc<dyn Fetch>)
        };
        let msg = PlatformService::explicit(serde_json::from_value(opts).unwrap(), fetch)
            .err()
            .unwrap();
        assert_eq!(msg, c["error"]);
    }
    let c = rows(include_str!("requests.json"))
        .into_iter()
        .find(|c| c["name"] == "explicit key")
        .unwrap();
    let fetch = Arc::new(FakeFetch {
        case: c.clone(),
        ..Default::default()
    });
    let opts = Options {
        api_key: Some("test-key".into()),
        base_url: Some("https://app.felan.ai".into()),
        docs_base_url: Some("https://felan.ai/docs".into()),
        ..Default::default()
    };
    let p = PlatformService::explicit(opts, Some(fetch.clone())).unwrap();
    let r = load(&FelanApiExtension::default(), Some(Arc::new(p)))
        .await
        .unwrap();
    let result = r.tools()["felan_api"]
        .tool
        .execute(
            "call",
            c["request"].clone(),
            &CancellationToken::new(),
            &|_| {},
        )
        .await
        .unwrap();
    same(&json!(result), &c["expected"], "explicit service");
    same(
        &json!(fetch.called.lock().unwrap().take()),
        &c["called"],
        "explicit service",
    );
}
fn repository_text(path: &str) -> &'static str {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join(path);
    Box::leak(std::fs::read_to_string(path).unwrap().into_boxed_str())
}
#[test]
#[cfg_attr(not(feature = "migration"), ignore = "needs the TypeScript original")]
fn package_and_notice() {
    let pkg = felan_json::parse(repository_text(
        "original/packages/ext-felan-api/package.json",
    ))
    .unwrap();
    assert_eq!(FelanApiExtension::default().name(), pkg["name"]);
    assert_eq!(env!("CARGO_PKG_LICENSE"), pkg["license"]);
    assert_eq!(
        include_str!("../LICENSE"),
        repository_text("original/packages/ext-felan-api/LICENSE")
    );
    assert_eq!(
        include_str!("../NOTICE"),
        repository_text("original/packages/ext-felan-api/NOTICE")
    );
}
