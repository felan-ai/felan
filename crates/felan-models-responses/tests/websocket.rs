use felan_models::{Context, Model};
use felan_models_responses::{OpenAiResponses, ResponsesOptions};
use futures::{SinkExt, StreamExt};
use serde_json::{Value, json};
use std::time::Duration;
use tokio::net::TcpListener;
use tokio_tungstenite::{
    accept_hdr_async,
    tungstenite::{
        Message,
        handshake::server::{Callback, ErrorResponse, Request, Response},
    },
};

struct CheckUpgrade<'a> {
    wire: &'a Value,
    adapter_headers: &'a Value,
    address: String,
}
impl Callback for CheckUpgrade<'_> {
    fn on_request(self, request: &Request, response: Response) -> Result<Response, ErrorResponse> {
        assert_eq!(request.method().as_str(), self.wire["method"]);
        assert_eq!(request.uri().path(), self.wire["path"]);
        assert_eq!(request.headers()["host"], self.address);
        for (k, v) in self.adapter_headers.as_object().unwrap() {
            assert_eq!(
                request.headers()[k].to_str().unwrap(),
                v,
                "WebSocket header {k}"
            );
        }
        Ok(response)
    }
}
async fn record(listener: TcpListener, rows: Vec<Value>) {
    let mut socket = None;
    for row in rows {
        let mut upgrades = 0;
        for (idx, script) in row["script"].as_array().unwrap().iter().enumerate() {
            if socket.is_none() {
                let check = CheckUpgrade {
                    wire: &row["upgrades"][upgrades],
                    adapter_headers: &row["adapterHeaders"][upgrades],
                    address: listener.local_addr().unwrap().to_string(),
                };
                socket = Some(
                    accept_hdr_async(listener.accept().await.unwrap().0, check)
                        .await
                        .unwrap(),
                );
                upgrades += 1;
            }
            let ws = socket.as_mut().unwrap();
            let next = ws.next().await.unwrap().unwrap();
            assert_eq!(
                next.into_text().unwrap().as_str(),
                row["frames"][idx].as_str().unwrap(),
                "{} frame {idx}",
                row["name"]
            );
            let events = script.as_array().unwrap();
            for event in events {
                ws.send(Message::Text(felan_json::to_string(event).into()))
                    .await
                    .unwrap();
            }
            if events.last().is_some_and(|e| e["type"] == "error") {
                socket = None;
            }
        }
        assert_eq!(upgrades, row["upgrades"].as_array().unwrap().len());
    }
}
fn normalize(m: &mut Value) {
    assert!(m["timestamp"].as_i64().is_some_and(|n| n > 0));
    m["timestamp"] = json!(0);
    if let Some(d) = m.get_mut("durationMs") {
        assert!(d.is_u64());
        *d = json!(0);
    }
}
async fn replay(rows: &[Value]) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/v1", listener.local_addr().unwrap());
    let server = tokio::spawn(record(listener, rows.to_vec()));
    let adapter = OpenAiResponses::default();
    for row in rows {
        let name = row["name"].as_str().unwrap();
        let mut model: Model = serde_json::from_value(row["model"].clone()).unwrap();
        model.base_url = url.clone();
        let ctx: Context = serde_json::from_value(row["context"].clone()).unwrap();
        let o: ResponsesOptions = serde_json::from_value(row["options"].clone()).unwrap();
        let mut events = adapter.stream_with_options(&model, &ctx, o).unwrap();
        let mut seen = vec![];
        while let Some(ev) = events.next().await {
            let mut e = felan_json::parse(&felan_json::serialize(&ev).unwrap()).unwrap();
            let key = match e["type"].as_str() {
                Some("done") => "message",
                Some("error") => "error",
                _ => "partial",
            };
            normalize(&mut e[key]);
            seen.push(e);
        }
        let mut last =
            felan_json::parse(&felan_json::serialize(&events.result().await.unwrap()).unwrap())
                .unwrap();
        normalize(&mut last);
        assert_eq!(last, row["final"], "{name} final");
        assert_eq!(json!(seen), row["events"], "{name} events");
    }
    adapter.close_sessions(None);
    server.await.unwrap();
}
#[tokio::test]
async fn pi_websocket_turns() {
    let rows = felan_json::parse(include_str!("websocket.json")).unwrap();
    for group in rows
        .as_array()
        .unwrap()
        .chunk_by(|a, b| a["options"]["sessionId"] == b["options"]["sessionId"])
    {
        tokio::time::timeout(Duration::from_secs(30), replay(group))
            .await
            .unwrap_or_else(|_| panic!("{} timed out", group[0]["name"]));
    }
}

#[tokio::test]
async fn pi_websocket_tool_result_continues_on_the_socket() {
    let rows = felan_json::parse(include_str!("websocket-worker.json")).unwrap();
    tokio::time::timeout(Duration::from_secs(30), replay(rows.as_array().unwrap()))
        .await
        .expect("worker WebSocket replay timed out");
}

#[tokio::test]
async fn credential_rotation_opens_a_new_socket() {
    let cases = felan_json::parse(include_str!("websocket.json")).unwrap();
    let row = cases
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["name"] == "websocket-cached-1")
        .unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut model: Model = serde_json::from_value(row["model"].clone()).unwrap();
    model.base_url = format!("http://{}/v1", listener.local_addr().unwrap());
    let script = row["script"][0].clone();
    let server = async move {
        let mut open = vec![];
        for _ in 0..2 {
            let mut socket = tokio_tungstenite::accept_async(listener.accept().await.unwrap().0)
                .await
                .unwrap();
            socket.next().await.unwrap().unwrap();
            for data in script.as_array().unwrap() {
                socket
                    .send(Message::Text(felan_json::to_string(data).into()))
                    .await
                    .unwrap();
            }
            open.push(socket);
        }
    };
    let runs = async {
        let adapter = OpenAiResponses::default();
        let context: Context = serde_json::from_value(row["context"].clone()).unwrap();
        let mut options: ResponsesOptions = serde_json::from_value(row["options"].clone()).unwrap();
        for suffix in ["first", "rotated"] {
            options.api_key = Some(format!(
                "{}.{suffix}",
                row["options"]["apiKey"]
                    .as_str()
                    .unwrap()
                    .rsplit_once('.')
                    .unwrap()
                    .0
            ));
            let stream = adapter
                .stream_with_options(&model, &context, options.clone())
                .unwrap();
            let msg = stream.result().await.unwrap();
            assert_eq!(msg.stop_reason, felan_models::StopReason::Stop);
        }
    };
    tokio::time::timeout(Duration::from_secs(30), async {
        tokio::join!(runs, server);
    })
    .await
    .expect("credential rotation must establish a new connection");
}
