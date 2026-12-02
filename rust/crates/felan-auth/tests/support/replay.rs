use super::*;
use crate::{
    LoginSession, LoginStep, OAUTH_PROVIDERS, refresh, resolve::oauth_auth, storage::AuthStorage,
};
use serde_json::json;
use std::{
    collections::{BTreeSet, VecDeque},
    net::SocketAddr,
    sync::{Arc, Mutex},
};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::TcpListener,
};

struct Replay {
    http: HttpRuntime,
    addr: SocketAddr,
    epoch: i64,
    random: Mutex<VecDeque<Value>>,
    urls: Mutex<VecDeque<String>>,
}
#[async_trait]
impl OAuthRuntime for Replay {
    async fn request(&self, request: Request) -> Result<Response> {
        assert_eq!(
            self.urls.lock().unwrap().pop_front().as_deref(),
            Some(request.url.as_str())
        );
        let mut req = self.http.build(request)?;
        let url = req.url();
        let host = url[url::Position::BeforeHost..url::Position::AfterPort].to_owned();
        let target = Url::parse(&format!(
            "http://{}{}",
            self.addr,
            &url[url::Position::BeforePath..]
        ))
        .unwrap();
        req.headers_mut()
            .insert("host", HeaderValue::from_str(&host).unwrap());
        *req.url_mut() = target;
        self.http.execute(req, 8 * 1024 * 1024).await
    }
    fn now(&self) -> i64 {
        self.epoch
    }
    async fn sleep(&self, _ms: u64) {}
    fn random(&self, len: usize) -> Result<Vec<u8>> {
        let v = self
            .random
            .lock()
            .unwrap()
            .pop_front()
            .ok_or_else(|| Error::msg("Unexpected randomness"))?;
        let bytes: Vec<u8> = serde_json::from_value(v)?;
        assert_eq!(bytes.len(), len);
        Ok(bytes)
    }
}

async fn serve(listener: TcpListener, requests: Vec<Value>, name: String) {
    for req in requests {
        let (sock, _) = listener.accept().await.unwrap();
        let (read, mut write) = sock.into_split();
        let mut reader = BufReader::new(read);
        let mut line = String::new();
        reader.read_line(&mut line).await.unwrap();
        let url = Url::parse(req["url"].as_str().unwrap()).unwrap();
        assert_eq!(
            line,
            format!(
                "{} {} HTTP/1.1\r\n",
                req["method"].as_str().unwrap(),
                &url[url::Position::BeforePath..]
            ),
            "{name}"
        );
        let mut headers = BTreeMap::new();
        loop {
            line.clear();
            reader.read_line(&mut line).await.unwrap();
            if line == "\r\n" {
                break;
            }
            let (key, value) = line.trim_end().split_once(':').unwrap();
            headers.insert(key.to_ascii_lowercase(), value.trim().to_owned());
        }
        assert_eq!(json!(headers), req["headers"], "{name} {}", req["url"]);
        let len = headers
            .get("content-length")
            .map(|s| s.parse().unwrap())
            .unwrap_or(0);
        let mut bytes = vec![0; len];
        reader.read_exact(&mut bytes).await.unwrap();
        assert_eq!(
            bytes,
            req["body"].as_str().unwrap_or("").as_bytes(),
            "{name}"
        );
        let resp = &req["response"];
        let body = resp["body"].as_str().unwrap();
        let mut reply = format!(
            "HTTP/1.1 {} Fixture\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: {}\r\n",
            resp["status"],
            body.len()
        );
        for (k, v) in resp["headers"].as_object().unwrap() {
            reply.push_str(&format!("{k}: {}\r\n", v.as_str().unwrap()));
        }
        reply.push_str("\r\n");
        reply.push_str(body);
        write.write_all(reply.as_bytes()).await.unwrap();
    }
}
async fn login(case: &Value, rt: Arc<Replay>) -> Result<Value> {
    let mut session = LoginSession::start(
        case["provider"].as_str().unwrap(),
        case["options"].clone(),
        rt,
    );
    let mut answer = None;
    let mut callback = None;
    let steps = case["steps"].as_array().unwrap();
    let mut steps = steps.iter();
    loop {
        let next = if let Some(url) = callback.take() {
            assert!(session.receive_callback("POST", url).await.is_err());
            session.receive_callback("GET", url).await
        } else {
            session.advance(answer.take()).await
        };
        match next {
            Err(e) => {
                assert!(steps.next().is_none());
                return Err(e);
            }
            Ok(step) => match step {
                LoginStep::Notify(event) => {
                    assert_eq!(event, steps.next().unwrap()["event"], "{}", case["name"])
                }
                LoginStep::WaitForCallback { prompt, .. } | LoginStep::Prompt(prompt) => {
                    let expected = steps.next().unwrap();
                    if let Some(url) = expected["callback"].as_str() {
                        callback = Some(url);
                    } else {
                        assert_eq!(prompt, expected["prompt"], "{}", case["name"]);
                        answer = Some(Ok(expected["answer"].as_str().unwrap().to_owned()));
                    }
                }
                LoginStep::PrepareCallback { uri } => {
                    let requested = Url::parse(&uri).unwrap();
                    let bound = if requested.port() == Some(0) {
                        steps
                            .clone()
                            .find_map(|s| {
                                let mut url = Url::parse(
                                    s["prompt"]["placeholder"]
                                        .as_str()
                                        .or_else(|| s["callback"].as_str())?,
                                )
                                .ok()?;
                                url.set_query(None);
                                (url.host() == requested.host() && url.path() == requested.path())
                                    .then(|| url.to_string())
                            })
                            .unwrap()
                    } else {
                        uri
                    };
                    answer = Some(Ok(bound));
                }
                LoginStep::Complete(credential) => {
                    assert!(steps.next().is_none());
                    return Ok(credential);
                }
            },
        }
    }
}

#[tokio::test]
async fn every_oauth_login_and_refresh_matches_pi() {
    let matrix = felan_json::parse(include_str!("../matrix.json")).unwrap();
    let cases = matrix["cases"].as_array().unwrap();
    let mut coverage = BTreeSet::new();
    for case in cases {
        let name = case["name"].as_str().unwrap();
        let provider = case["provider"].as_str().unwrap();
        let operation = case["operation"].as_str().unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let rt = Arc::new(Replay {
            http: HttpRuntime::new().unwrap(),
            addr: listener.local_addr().unwrap(),
            epoch: matrix["epoch"].as_i64().unwrap(),
            urls: Mutex::new(
                case["requests"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|r| r["url"].as_str().unwrap().to_owned())
                    .collect(),
            ),
            random: Mutex::new(case["random"].as_array().unwrap().clone().into()),
        });
        let server = tokio::spawn(serve(
            listener,
            case["requests"].as_array().unwrap().clone(),
            name.into(),
        ));
        let task = async {
            let credential = match operation {
                "login" => login(case, rt.clone()).await,
                "refresh" => {
                    refresh(provider, &case["credential"], &case["options"], rt.as_ref()).await
                }
                _ => panic!("Unknown fixture operation"),
            };
            assert!(
                rt.random.lock().unwrap().is_empty(),
                "Unused entropy in {name}"
            );

            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("auth.json");
            std::fs::write(&path, b"{}").unwrap();
            let store = AuthStorage::new(&path);
            if !case["credential"].is_null() {
                store
                    .modify(provider, |_| async { Ok(Some(case["credential"].clone())) })
                    .await
                    .unwrap();
            }
            match (credential, case["failure"].as_str()) {
                (Ok(c), None) => {
                    assert_eq!(oauth_auth(provider, &c).unwrap(), case["auth"], "{name}");
                    store
                        .modify(provider, |_| async { Ok(Some(c)) })
                        .await
                        .unwrap();
                }
                (Err(err), Some(expected)) => assert_eq!(err.to_string(), expected, "{name}"),
                (Err(err), None) => panic!("{name}: {err}"),
                _ => panic!("{name}: expected failure"),
            }
            assert_eq!(
                std::fs::read(path).unwrap(),
                case["authJson"].as_str().unwrap().as_bytes(),
                "{name}"
            );
            server.await.unwrap();
        };
        tokio::time::timeout(Duration::from_secs(30), task)
            .await
            .unwrap_or_else(|_| panic!("Timed out: {name}"));
        if case["failure"].is_null() {
            coverage.insert((provider, operation));
        }
    }
    for p in OAUTH_PROVIDERS {
        for op in ["login", "refresh"] {
            assert!(coverage.contains(&(*p, op)), "Missing: {p} {op}");
        }
    }
}
