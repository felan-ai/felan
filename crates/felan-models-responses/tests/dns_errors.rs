use felan_models::{Context, Model, StopReason};
use felan_models_responses::{OpenAiResponses, ResponsesOptions};
use reqwest::dns::{Name, Resolve, Resolving};
use std::{io, sync::Arc};

#[derive(Debug)]
struct LookupFailure(&'static str);

impl Resolve for LookupFailure {
    fn resolve(&self, _: Name) -> Resolving {
        let message = self.0;
        Box::pin(async move { Err(io::Error::other(message).into()) })
    }
}

#[tokio::test]
async fn responses_dns_errors_match_node() {
    let matrix = felan_json::parse(include_str!("matrix.json")).unwrap();
    let cases = felan_json::parse(include_str!("dns-errors.json")).unwrap();
    for case in cases.as_array().unwrap() {
        let name = case["name"].as_str().unwrap();
        let fixture = matrix
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["name"] == format!("{name}:full"))
            .unwrap();
        let messages: &[&str] = if case["code"] == "ENOTFOUND" {
            &[
                "failed to lookup address information: nodename nor servname provided, or not known",
                "failed to lookup address information: Name or service not known",
                "failed to lookup address information: Name does not resolve",
            ]
        } else {
            &["failed to lookup address information: Temporary failure in name resolution"]
        };
        for &message in messages {
            let mut model: Model = serde_json::from_value(fixture["model"].clone()).unwrap();
            let hostname = case["hostname"].as_str().unwrap();
            model.base_url = format!("http://{hostname}/v1");
            let context: Context = serde_json::from_value(fixture["context"].clone()).unwrap();
            let mut options: ResponsesOptions =
                serde_json::from_value(fixture["options"].clone()).unwrap();
            options.azure_base_url = Some(model.base_url.clone());
            options.azure_api_version = Some("v1".into());
            options.http_client = Some(
                felan_tls::http_client_builder()
                    .no_proxy()
                    .dns_resolver(Arc::new(LookupFailure(message)))
                    .build()
                    .unwrap(),
            );
            let stream = OpenAiResponses::default().stream_full(&model, &context, options);
            let result = stream.result().await.unwrap();
            assert_eq!(result.stop_reason, StopReason::Error, "{name}: {message}");
            assert_eq!(
                result.error_message.as_deref(),
                case["errorMessage"].as_str(),
                "{name}: {message}"
            );
        }
    }
}
