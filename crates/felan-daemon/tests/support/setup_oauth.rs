use super::support::isolated;
use felan_auth::{OAuthRuntime, Request, Response, storage::AuthStorage};
use felan_daemon::{
    ipc::connect_local_ipc,
    lifecycle::{ServiceOptions, start_service},
    provider::{LocalSetupOptions, local_installation_with_setup},
    server::SessionServer,
    target::LaunchArgs,
};
use serde_json::{Value, json};
use std::{
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::{TcpStream, UnixStream},
    time::{sleep, timeout},
};
use url::Url;
use uuid::Uuid;

const LIMIT: Duration = Duration::from_secs(10);

#[derive(Default)]
struct TokenExchange(AtomicUsize);

#[async_trait::async_trait]
impl OAuthRuntime for TokenExchange {
    fn now(&self) -> i64 {
        1_800_000_000_000
    }

    async fn request(&self, request: Request) -> felan_auth::Result<Response> {
        assert_eq!(request.method, "POST");
        assert_eq!(request.url, "https://platform.claude.com/v1/oauth/token");
        let body = felan_json::parse(&request.body.unwrap()).unwrap();
        assert_eq!(body["grant_type"], "authorization_code");
        assert_eq!(body["code"], "fixture-code");
        assert_eq!(body["code_verifier"], body["state"]);
        self.0.fetch_add(1, Ordering::Relaxed);
        Ok(Response {
            status: 200,
            headers: Default::default(),
            body: r#"{"access_token":"fixture-access","refresh_token":"fixture-refresh","expires_in":3600}"#.into(),
        })
    }
}

struct Client(BufReader<UnixStream>);

impl Client {
    async fn send(&mut self, op: &str, params: Value) -> Value {
        let clock = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_millis() as u64;
        let mut bytes = *Uuid::new_v4().as_bytes();
        bytes[..6].copy_from_slice(&clock.to_be_bytes()[2..]);
        bytes[6] = (bytes[6] & 15) | 0x70;
        let id = Uuid::from_bytes(bytes).to_string();
        let request = json!({"v":1,"id":id,"op":op,"params":params});
        self.0
            .write_all(&felan_protocol::encode_frame(&request).unwrap())
            .await
            .unwrap();
        let mut line = String::new();
        timeout(LIMIT, self.0.read_line(&mut line))
            .await
            .unwrap()
            .unwrap();
        let reply = felan_json::parse(&line).unwrap();
        assert_eq!(reply["re"], id);
        reply
    }

    async fn accepted(&mut self, op: &str, params: Value) -> Value {
        let reply = self.send(op, params).await;
        assert_eq!(reply["outcome"], "accepted", "{op}: {reply}");
        reply["result"].clone()
    }

    async fn read_until(&mut self, job: &Value, mut done: impl FnMut(&Value) -> bool) -> Value {
        timeout(LIMIT, async {
            loop {
                let view = self.accepted("host.setup.read", json!({"jobId":job})).await;
                if done(&view) {
                    return view;
                }
                assert!(
                    !matches!(
                        view["state"].as_str(),
                        Some("failed" | "cancelled" | "completed")
                    ),
                    "Unexpected terminal setup state: {view}"
                );
                sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("Timed out waiting for the setup job")
    }

    async fn choose_browser(&mut self, job: &Value) -> Value {
        let choice = self
            .read_until(job, |view| view["prompt"]["kind"] == "select")
            .await;
        assert_eq!(choice["state"], "waiting");
        assert_eq!(
            choice["prompt"]["message"],
            "Select Anthropic login method:"
        );
        assert_eq!(choice["prompt"]["choices"][0]["id"], "browser");
        self.accepted(
            "host.setup.answer",
            json!({"jobId":job,"promptId":choice["prompt"]["id"],"text":"browser"}),
        )
        .await;
        self.read_until(job, |view| view["prompt"]["secret"] == true)
            .await
    }
}

async fn browser_get(callback: &Url, path: &str) -> String {
    let mut browser = TcpStream::connect(("127.0.0.1", callback.port().unwrap()))
        .await
        .unwrap();
    browser
        .write_all(
            format!("GET {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
                .as_bytes(),
        )
        .await
        .unwrap();
    let mut response = String::new();
    timeout(LIMIT, browser.read_to_string(&mut response))
        .await
        .unwrap()
        .unwrap();
    response
}

fn repository_text(path: &str) -> &'static str {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join(path);
    Box::leak(std::fs::read_to_string(path).unwrap().into_boxed_str())
}
/// Pi fixes the authorization and token URLs, so this test cannot compare against the TypeScript daemon.
#[tokio::test]
async fn oauth_setup_through_daemon_ipc() {
    let Some(fixture) = isolated("setup_oauth::oauth_setup_through_daemon_ipc") else {
        return;
    };
    let target = fixture.input();
    let host_config = fixture.0.join("host.json");
    let mut config =
        felan_json::parse(repository_text("migration/session-cases/host.m1.json")).unwrap();
    config["extensions"] = json!([]);
    std::fs::write(&host_config, felan_json::to_string(&config)).unwrap();
    let tokens = Arc::new(TokenExchange::default());
    let (manager, factories) = local_installation_with_setup(
        [],
        Default::default(),
        LocalSetupOptions {
            oauth_runtime: Some(tokens.clone()),
            ..Default::default()
        },
    )
    .unwrap();
    let daemon = start_service(
        LaunchArgs {
            target,
            foreground: true,
            host_config: Some(host_config),
            replacing: None,
            provider_digest: None,
            config_digest: None,
        },
        ServiceOptions::new(manager, factories, fixture.coord()),
        Arc::new(SessionServer::new(Arc::new(|_| None))),
    )
    .await
    .unwrap();
    let mut client = Client(BufReader::new(
        connect_local_ipc(daemon.owner.target()).await.unwrap(),
    ));
    client.accepted("hello", json!({"clientVersion":"fixture","protocol":1,"kind":"headless","interactionKinds":["form"],"target":daemon.owner.target().protocol_target()})).await;
    let login = json!({"kind":"login","provider":"anthropic","method":"oauth"});
    let start = client.accepted("host.setup.start", login.clone()).await;
    assert_eq!(start["state"], "running");
    let job = &start["id"];
    let prompt = client.choose_browser(job).await;
    assert_eq!(prompt["state"], "waiting");
    assert_eq!(
        prompt["prompt"]["message"],
        "Complete login in your browser, or paste the authorization code / redirect URL here:"
    );
    let link = &prompt["links"][0];
    assert_eq!(link["autoOpen"], true);
    let auth = Url::parse(link["url"].as_str().unwrap()).unwrap();
    assert_eq!(auth.host_str(), Some("claude.ai"));
    let callback = Url::parse(prompt["prompt"]["placeholder"].as_str().unwrap()).unwrap();
    let redirect = auth
        .query_pairs()
        .find(|(key, _)| key == "redirect_uri")
        .unwrap()
        .1;
    assert_eq!(callback.as_str(), redirect);
    let state = auth
        .query_pairs()
        .find(|(key, _)| key == "state")
        .unwrap()
        .1;

    let duplicate = client.send("host.setup.start", login.clone()).await;
    assert_eq!(duplicate["outcome"], "rejected");
    assert_eq!(duplicate["error"]["code"], "busy");
    let response = browser_get(&callback, "/unknown").await;
    assert!(response.starts_with("HTTP/1.1 404 Not Found"));
    let response = browser_get(
        &callback,
        &format!("{}?state=wrong&code=fixture-code", callback.path()),
    )
    .await;
    assert!(response.starts_with("HTTP/1.1 400 Bad Request"));
    assert!(response.contains("State mismatch."));
    let response = browser_get(
        &callback,
        &format!("{}?state={state}&code=fixture-code", callback.path()),
    )
    .await;
    assert!(response.starts_with("HTTP/1.1 200 OK"));
    assert!(response.contains("Signed in to Anthropic. You may now close this page."));
    let completed = client
        .read_until(job, |view| view["state"] == "completed")
        .await;
    assert_eq!(completed["message"], "Authentication saved.");
    let storage = AuthStorage::new(daemon.owner.target().agent_dir().join("auth.json"));
    let credential = json!({"type":"oauth","refresh":"fixture-refresh","access":"fixture-access","expires":1_800_003_300_000u64});
    assert_eq!(
        storage.read("anthropic").await.unwrap(),
        Some(credential.clone())
    );

    let second = client.accepted("host.setup.start", login).await;
    let job = &second["id"];
    let waiting = client.choose_browser(job).await;
    let port = Url::parse(waiting["prompt"]["placeholder"].as_str().unwrap())
        .unwrap()
        .port()
        .unwrap();
    client
        .accepted("host.setup.cancel", json!({"jobId":job}))
        .await;
    let cancelled = client
        .read_until(job, |view| view["state"] == "cancelled")
        .await;
    assert_eq!(cancelled["message"], "Setup cancelled.");
    assert!(TcpStream::connect(("127.0.0.1", port)).await.is_err());
    assert_eq!(tokens.0.load(Ordering::Relaxed), 1);
    assert_eq!(storage.read("anthropic").await.unwrap(), Some(credential));
    drop(client);
    assert_eq!(daemon.request_stop().await.unwrap()["outcome"], "accepted");
    timeout(LIMIT, daemon.lifecycle.stopped()).await.unwrap();
}
