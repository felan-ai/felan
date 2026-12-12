use felan_models::{Context, Model, StopReason};
use felan_models_responses::{OpenAiResponses, ResponsesOptions};
use std::{future::pending, time::Duration};
use tokio::{io::AsyncReadExt, net::TcpListener};

#[tokio::test]
async fn connection_errors_match_pi() {
    let matrix = felan_json::parse(include_str!("matrix.json")).unwrap();
    let cases = felan_json::parse(include_str!("connection-errors.json")).unwrap();
    for case in cases.as_array().unwrap() {
        let name = case["name"].as_str().unwrap();
        let fixture = matrix
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["name"] == format!("{name}:full"))
            .unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let kind = case["kind"].as_str().unwrap();
        let server = if kind == "refused" {
            drop(listener);
            None
        } else {
            let reset = kind == "reset";
            Some(tokio::spawn(async move {
                let (mut client, _) = listener.accept().await.unwrap();
                assert_ne!(client.read(&mut [0]).await.unwrap(), 0);
                if reset {
                    client.set_zero_linger().unwrap();
                } else {
                    pending::<()>().await;
                }
            }))
        };
        let mut model: Model = serde_json::from_value(fixture["model"].clone()).unwrap();
        model.base_url = format!("http://{address}/v1");
        let context: Context = serde_json::from_value(fixture["context"].clone()).unwrap();
        let mut options: ResponsesOptions =
            serde_json::from_value(fixture["options"].clone()).unwrap();
        options.azure_base_url = Some(model.base_url.clone());
        options.azure_api_version = Some("v1".into());
        options.timeout_ms = case["timeoutMs"].as_u64();
        options.http_client = Some(felan_tls::http_client_builder().no_proxy().build().unwrap());
        let stream = OpenAiResponses::default().stream_full(&model, &context, options);
        let result = tokio::time::timeout(Duration::from_secs(8), stream.result())
            .await
            .unwrap()
            .unwrap();
        if let Some(server) = server {
            server.abort();
            if let Err(error) = server.await {
                assert!(error.is_cancelled(), "{error}");
            }
        }
        assert_eq!(result.stop_reason, StopReason::Error, "{name}: {kind}");
        let expected = case["errorMessage"]
            .as_str()
            .unwrap()
            .replace("127.0.0.1:<port>", &address.to_string());
        assert_eq!(result.error_message, Some(expected), "{name}: {kind}");
    }
}
