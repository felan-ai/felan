use super::*;
use felan_auth::{Request, Response};
use felan_runtime::{HostAgentRuntime, HostAgentRuntimeOptions};
use serde_json::json;

struct TokenService {
    case: Value,
    requests: Mutex<Vec<Value>>,
}

const ORIGIN: &str = "http://127.0.0.1:12345";

#[async_trait]
impl OAuthRuntime for TokenService {
    fn now(&self) -> i64 {
        self.case["now"].as_i64().unwrap()
    }

    async fn request(&self, request: Request) -> felan_auth::Result<Response> {
        self.requests.lock().unwrap().push(json!({
            "method": request.method,
            "path": request.url.as_str().strip_prefix(ORIGIN).unwrap(),
            "body": request.body,
        }));
        Ok(Response {
            status: 200,
            headers: Default::default(),
            body: felan_json::to_string(&self.case["reply"]),
        })
    }
}

#[tokio::test]
async fn radius_alias_uses_its_gateway_and_its_own_credential() {
    let case = felan_json::parse(include_str!("radius-alias.json")).unwrap();
    let fixture = tempfile::tempdir().unwrap();
    let path = fixture.path();
    std::fs::write(
        path.join("models.json"),
        felan_json::to_string(&case["config"]).replace("{origin}", ORIGIN),
    )
    .unwrap();
    let provider = case["provider"].as_str().unwrap();
    std::fs::write(
        path.join("auth.json"),
        felan_json::to_string(&json!({provider: case["credential"], "radius": case["canonical"]})),
    )
    .unwrap();
    let runtime =
        Arc::new(HostAgentRuntime::new(path, HostAgentRuntimeOptions::new(path, path)).unwrap());
    let tokens = Arc::new(TokenService {
        case: case.clone(),
        requests: Mutex::new(vec![]),
    });
    let models = LocalModels::with_oauth(path, runtime, tokens.clone(), None, Default::default());
    let (providers, _) = models.setup_catalog(path).await.unwrap();
    let configured = providers.iter().find(|row| row["id"] == provider).unwrap();
    assert_eq!(configured["configured"], case["configured"]);
    let available = models.available_models(Some(provider)).await.unwrap();
    assert_eq!(available.len(), 1);
    let model = available[0];
    let auth = models
        .resolve_auth(model, &StreamOptions::default())
        .await
        .unwrap();
    assert_eq!(
        auth.api_key.as_deref(),
        case["auth"]["auth"]["apiKey"].as_str()
    );
    let stored = models.0.storage.snapshot().await.unwrap();
    assert_eq!(stored[provider], case["stored"]);
    assert_eq!(stored["radius"], case["canonical"]);
    assert_eq!(json!(*tokens.requests.lock().unwrap()), case["requests"]);
}
