use async_trait::async_trait;
use felan_auth::{
    OAuthRuntime, Request, Response, Result,
    resolve::{AuthContext, Overrides, Resolver},
    storage::AuthStorage,
};
use serde_json::{Value, json};
use std::sync::Arc;

struct Offline;
#[async_trait]
impl OAuthRuntime for Offline {
    async fn request(&self, _: Request) -> Result<Response> {
        panic!("API-key resolution attempted HTTP")
    }
}
struct Context(Value);
impl AuthContext for Context {
    fn env(&self, name: &str) -> Option<String> {
        self.0[name].as_str().map(str::to_owned)
    }
}
#[tokio::test]
async fn api_keys_match_pi_storage_and_resolver() {
    let matrix = felan_json::parse(include_str!("matrix.json")).unwrap();
    for case in matrix["keys"].as_array().unwrap() {
        let tmp = tempfile::tempdir().unwrap();
        let store = Arc::new(AuthStorage::new(tmp.path().join("auth.json")));
        let credential = case.get("credential").cloned().or_else(|| {
            let mut c = json!({"type":"api_key","key":case.get("key")?});
            if let Some(env) = case.get("env") {
                c["env"] = env.clone();
            }
            Some(c)
        });
        store
            .modify("fixture", |_| async { Ok(credential) })
            .await
            .unwrap();
        let resolver = Resolver::new(store, Arc::new(Offline));
        let raw = &case["overrides"];
        let options = Overrides {
            api_key: raw["apiKey"].as_str(),
            env: raw.get("env"),
            ..Overrides::default()
        };
        let value = resolver
            .resolve(
                "fixture",
                Some(&["FIXTURE_A", "FIXTURE_B"]),
                &Context(case["ambient"].clone()),
                options,
                &Value::Null,
            )
            .await
            .unwrap();
        assert_eq!(value.unwrap_or(Value::Null), case["result"], "{case}");
    }
}

#[tokio::test]
async fn cancelled_caller_does_not_discard_a_rotated_token() {
    use std::{
        collections::BTreeMap,
        sync::atomic::{AtomicUsize, Ordering},
        time::Duration,
    };
    use tokio::sync::Notify;
    struct Rotate {
        epoch: i64,
        body: String,
        started: Notify,
        release: Notify,
        calls: AtomicUsize,
    }
    #[async_trait]
    impl OAuthRuntime for Rotate {
        fn now(&self) -> i64 {
            self.epoch
        }
        async fn request(&self, _: Request) -> Result<Response> {
            assert_eq!(
                self.calls.fetch_add(1, Ordering::SeqCst),
                0,
                "Refreshed twice"
            );
            self.started.notify_one();
            self.release.notified().await;
            Ok(Response {
                status: 200,
                body: self.body.clone(),
                headers: BTreeMap::new(),
            })
        }
    }
    let matrix = felan_json::parse(include_str!("matrix.json")).unwrap();
    let case = matrix["cases"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| {
            c["provider"] == "anthropic" && c["operation"] == "refresh" && c["failure"].is_null()
        })
        .unwrap();
    let rt = Arc::new(Rotate {
        epoch: matrix["epoch"].as_i64().unwrap(),
        body: case["requests"][0]["response"]["body"]
            .as_str()
            .unwrap()
            .into(),
        started: Notify::new(),
        release: Notify::new(),
        calls: AtomicUsize::new(0),
    });
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("auth.json");
    let store = Arc::new(AuthStorage::new(&path));
    let mut cred = case["credential"].clone();
    cred["expires"] = json!(0);
    store
        .modify("anthropic", |_| async { Ok(Some(cred)) })
        .await
        .unwrap();
    let resolver = Arc::new(Resolver::new(store, rt.clone()));
    let resolve = |r: Arc<Resolver>| async move {
        r.resolve(
            "anthropic",
            None,
            &Context(Value::Null),
            Overrides::default(),
            &Value::Null,
        )
        .await
    };
    let first = tokio::spawn(resolve(resolver.clone()));
    tokio::time::timeout(Duration::from_secs(10), rt.started.notified())
        .await
        .unwrap();
    first.abort();
    assert!(first.await.unwrap_err().is_cancelled());
    let next = tokio::spawn(resolve(resolver));
    rt.release.notify_one();
    let resolved = tokio::time::timeout(Duration::from_secs(10), next)
        .await
        .unwrap()
        .unwrap()
        .unwrap()
        .unwrap();
    assert_eq!(resolved["auth"], case["auth"]);
    assert_eq!(
        std::fs::read(path).unwrap(),
        case["authJson"].as_str().unwrap().as_bytes()
    );
}

#[tokio::test]
async fn saving_a_command_key_forgets_its_remembered_result() {
    use felan_auth::resolve::{forget_command, remember_command, remembered_command};

    let fixture = tempfile::tempdir().unwrap();
    let command = format!("printf fixture # {}", fixture.path().display());
    assert_eq!(remembered_command(&command), None);
    assert_eq!(
        remember_command(&command, Some(" fixture\n")).as_deref(),
        Some("fixture")
    );
    assert_eq!(
        remembered_command(&command),
        Some(Some("fixture".to_owned()))
    );
    assert_eq!(remember_command(&command, Some(" \n")), None);
    assert_eq!(remembered_command(&command), Some(None));

    let storage = AuthStorage::new(fixture.path().join("auth.json"));
    let key = format!("!{command}");
    storage
        .modify("fixture", |_| async {
            Ok(Some(json!({"type": "api_key", "key": key})))
        })
        .await
        .unwrap();
    assert_eq!(remembered_command(&command), None);

    remember_command(&command, None);
    forget_command(&command);
    assert_eq!(
        remembered_command(&command),
        Some(None),
        "only a config value that starts with ! names a command"
    );
}
