use super::*;
use crate::{provider::local::ImageModels, test_support::Fixture};
use felan_extension::providers::ModelRuntime;
use felan_runtime::{HostAgentRuntime, HostAgentRuntimeOptions};
use std::{
    sync::atomic::{AtomicU64, Ordering},
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    net::{TcpListener, TcpStream},
};

fn fixture(name: &str) -> Option<Fixture> {
    let module = module_path!().split_once("::").unwrap().1;
    crate::test_support::isolated(&format!("{module}::{name}"))
}

const TTL: u64 = 14_400_000;
static NOW: AtomicU64 = AtomicU64::new(1_900_000_000_000);
fn now() -> u64 {
    NOW.load(Ordering::Relaxed)
}

async fn setup(
    fixture: &Fixture,
    provider: &str,
    config: impl FnOnce(&str) -> Value,
) -> (Arc<HostServicesRequest>, Arc<Discovery>, TcpListener) {
    let owner = fixture.owner().unwrap();
    let root = owner.target().agent_dir();
    std::fs::create_dir_all(root).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    std::fs::write(
        root.join("models.json"),
        felan_json::to_string(&config(&origin)),
    )
    .unwrap();
    std::fs::write(
        root.join("auth.json"),
        felan_json::to_string(&json!({provider:{"type":"api_key","key":"synthetic-key"}})),
    )
    .unwrap();
    let runtime =
        Arc::new(HostAgentRuntime::new(root, HostAgentRuntimeOptions::new(root, root)).unwrap());
    let models = LocalModels::load(root, runtime.clone(), None, Default::default()).unwrap();
    let mut discovery = Discovery::new(models.clone(), root);
    discovery.catalog_url = origin;
    discovery.now_ms = now;
    discovery.network_enabled = true;
    discovery
        .http
        .set(Ok(felan_tls::http_client_builder()
            .no_proxy()
            .build()
            .unwrap()))
        .unwrap();
    let host = HostServicesRequest {
        target: owner.target().clone(),
        owner: Arc::new(owner.clone()),
        agent_dir: root.into(),
        home_dir: fixture.0.join("home"),
        models: Arc::new(models),
        runtime,
        definitions: vec![],
    };
    (Arc::new(host), Arc::new(discovery), listener)
}

async fn request(listener: &TcpListener, path: &str, headers: &[&str]) -> TcpStream {
    let (socket, _) = tokio::time::timeout(Duration::from_secs(8), listener.accept())
        .await
        .unwrap()
        .unwrap();
    let mut socket = BufReader::new(socket);
    let mut received = String::new();
    while !received.ends_with("\r\n\r\n") {
        assert_ne!(socket.read_line(&mut received).await.unwrap(), 0);
        assert!(received.len() < 8192);
    }
    assert!(
        received.starts_with(&format!("GET {path} HTTP/1.1\r\n")),
        "{received}"
    );
    assert!(
        headers.iter().all(|header| received.contains(header)),
        "{received}"
    );
    socket.into_inner()
}

async fn reply(mut socket: TcpStream, status: u16, body: &Value, extra: &str) {
    let body = felan_json::to_string(body);
    socket.write_all(format!("HTTP/1.1 {status} Fixture\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n{extra}\r\n{body}", body.len()).as_bytes()).await.unwrap();
}

#[tokio::test]
async fn catalog_cache_window_and_failure_publication() {
    let Some(fixture) = fixture("catalog_cache_window_and_failure_publication") else {
        return;
    };
    let id = "deepseek";
    let reference = felan_json::parse(include_str!(
        "../../../../../../felan-catalog/tests/discovery.json"
    ))
    .unwrap();
    let agent = reference["cases"]
        .as_array()
        .unwrap()
        .iter()
        .find(|case| case["name"] == "new array shard after a retry")
        .unwrap()["requests"][0]["userAgent"]
        .as_str()
        .unwrap();
    let version = agent.split_once(' ').unwrap().0;
    let user_agent = format!("user-agent: {version} (");
    let (host, discovery, listener) = setup(&fixture, id, |_| json!({})).await;
    let path = "/api/models/providers/deepseek?types=chat%2Cimage%2Cclassifier";
    let store = FileModelsStore::new(host.agent_dir.join("models-store.json"));
    let mut model = builtin_catalog().provider_models(id)[0].clone();
    model["id"] = "fixture-catalog-model".into();
    let signal = CancellationToken::new();
    let (published, ()) = tokio::join!(discovery.refresh(&host, id, &signal), async {
        let socket = request(&listener, path, &[&user_agent, "accept: application/json"]).await;
        reply(
            socket,
            200,
            &json!([model]),
            "last-modified: Tue, 01 Jan 2030 00:00:00 GMT\r\netag: \"first\"\r\n",
        )
        .await;
    });
    published.unwrap();
    let initial = store.read(id).unwrap().unwrap();
    assert_eq!(initial["checkedAt"], now());
    assert!(
        discovery
            .current()
            .find(id, "fixture-catalog-model")
            .is_some()
    );
    NOW.fetch_add(TTL - 1, Ordering::Relaxed);
    tokio::time::timeout(
        Duration::from_secs(8),
        discovery.refresh(&host, id, &signal),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(store.read(id).unwrap(), Some(initial.clone()));

    NOW.fetch_add(1, Ordering::Relaxed);
    let (error, ()) = tokio::join!(discovery.refresh(&host, id, &signal), async {
        for _ in 0..3 {
            let socket = request(&listener, path, &["if-none-match: \"first\""]).await;
            reply(socket, 503, &Value::Null, "").await;
        }
    });
    assert_eq!(
        error.unwrap_err().message,
        "Model catalog request failed for deepseek: 503"
    );
    let failed = store.read(id).unwrap().unwrap();
    assert_eq!(failed["models"], initial["models"]);
    assert_eq!(failed["etag"], initial["etag"]);
    assert_eq!(failed["checkedAt"], now());
    assert!(
        discovery
            .current()
            .find(id, "fixture-catalog-model")
            .is_some()
    );

    NOW.fetch_add(TTL, Ordering::Relaxed);
    let (published, ()) = tokio::join!(discovery.refresh(&host, id, &signal), async {
        let socket = request(&listener, path, &["if-none-match: \"first\""]).await;
        reply(socket, 404, &Value::Null, "").await;
    });
    published.unwrap();
    assert_eq!(store.read(id).unwrap().unwrap()["lastModified"], 0);
    let new_session = LocalModels::load(
        &host.agent_dir,
        host.runtime.clone(),
        None,
        Default::default(),
    )
    .unwrap();
    assert!(new_session.find(id, "fixture-catalog-model").is_none());
    assert!(
        discovery
            .current()
            .find(id, "fixture-catalog-model")
            .is_some()
    );
}

#[tokio::test]
async fn only_current_radius_refresh_can_publish() {
    let Some(fixture) = fixture("only_current_radius_refresh_can_publish") else {
        return;
    };
    let id = "radius-fixture";
    let (host, discovery, listener) = setup(
        &fixture,
        id,
        |origin| json!({"providers":{id:{"oauth":"radius","baseUrl":format!("{origin}/v1")}}}),
    )
    .await;
    let launch = |signal: CancellationToken| {
        let (host, discovery) = (host.clone(), discovery.clone());
        tokio::spawn(async move { discovery.refresh(&host, id, &signal).await })
    };
    let old = launch(CancellationToken::new());
    let old_socket = request(
        &listener,
        "/v1/config",
        &["authorization: Bearer synthetic-key"],
    )
    .await;
    let active = launch(CancellationToken::new());
    let socket = request(
        &listener,
        "/v1/config",
        &["authorization: Bearer synthetic-key"],
    )
    .await;
    assert!(old.await.unwrap().is_err());
    drop(old_socket);
    let catalog = builtin_catalog().provider_models("radius");
    let typed = |kind| catalog.iter().find(|model| model["type"] == kind).unwrap();
    let image = typed("image");
    let classifier = typed("classifier");
    let latest = json!({"baseUrl":"https://fixture.invalid/v1","models":[{
        "id":"latest","name":"Latest","cost":{"input":0,"output":0,"cacheRead":0,"cacheWrite":0},"input":["text"],"contextWindow":10000,"maxTokens":2000,"reasoning":false,
    }], "decision":[classifier], "images":[image]});
    let store = FileModelsStore::new(host.agent_dir.join("models-store.json"));
    assert!(discovery.current().find(id, "latest").is_none());
    reply(socket, 200, &latest, "").await;
    active.await.unwrap().unwrap();
    let saved = store.read(id).unwrap().unwrap();
    assert_eq!(saved["models"][0]["id"], "latest");
    let current = discovery.current();
    assert!(current.find(id, "latest").is_some());
    let images = current
        .available_images(Some(id), &CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(images.len(), 1);
    assert_eq!(images[0].id, image["id"]);
    assert_eq!(images[0].api, image["api"]);
    let reference = format!("{id}/{}", classifier["id"].as_str().unwrap());
    let (selected, warnings) = current.classifier(&reference).await;
    assert!(selected.is_some());
    assert!(warnings.is_empty());
    let signal = CancellationToken::new();
    let last = launch(signal.clone());
    let socket = request(&listener, "/v1/config", &[]).await;
    signal.cancel();
    assert!(last.await.unwrap().is_err());
    drop(socket);
    assert_eq!(store.read(id).unwrap(), Some(saved));
    assert!(discovery.current().find(id, "latest").is_some());
}

#[tokio::test]
async fn openrouter_refresh_uses_configured_account_endpoint() {
    let Some(fixture) = fixture("openrouter_refresh_uses_configured_account_endpoint") else {
        return;
    };
    let id = "openrouter";
    let (host, discovery, listener) = setup(
        &fixture,
        id,
        |origin| json!({"providers":{id:{"baseUrl":format!("{origin}/proxy/v1")}}}),
    )
    .await;
    let builtin = builtin_catalog().provider_models(id);
    let chat = |row: &&Value| row["type"].as_str().is_none_or(|kind| kind == "chat");
    let model_id = builtin.iter().find(chat).unwrap()["id"].as_str().unwrap();
    let signal = CancellationToken::new();
    let (result, ()) = tokio::join!(discovery.refresh(&host, id, &signal), async {
        let public = request(
            &listener,
            "/api/models/providers/openrouter?types=chat%2Cimage%2Cclassifier",
            &[],
        )
        .await;
        reply(public, 404, &Value::Null, "").await;
        let account = request(
            &listener,
            "/proxy/v1/models/user",
            &["authorization: Bearer synthetic-key"],
        )
        .await;
        reply(account, 200, &json!({"data":[{"id":model_id,"context_length":7500,"top_provider":{"max_completion_tokens":1700}}]}), "").await;
    });
    result.unwrap();
    let refreshed = discovery.current();
    let entries = refreshed.0.catalog.provider_models(id);
    let chat_entries = entries.iter().filter(chat).collect::<Vec<_>>();
    assert_eq!(chat_entries.len(), 1);
    assert_eq!(chat_entries[0]["id"], model_id);
    assert_eq!(chat_entries[0]["contextWindow"], 7500);
    assert_eq!(
        entries.len() - 1,
        builtin.iter().filter(|row| !chat(row)).count()
    );
}
