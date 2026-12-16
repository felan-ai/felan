use felan_models::{Model, StreamOptions, dns_error_detail, post_json_request};
use reqwest::dns::{Name, Resolve, Resolving};
use serde_json::json;
use std::{error::Error as _, io, sync::Arc};

#[derive(Debug)]
struct LookupFailure(&'static str);

impl Resolve for LookupFailure {
    fn resolve(&self, _: Name) -> Resolving {
        let message = self.0;
        Box::pin(async move { Err(io::Error::other(message).into()) })
    }
}

fn client(message: &'static str) -> reqwest::Client {
    felan_tls::http_client_builder()
        .no_proxy()
        .dns_resolver(Arc::new(LookupFailure(message)))
        .build()
        .unwrap()
}

#[tokio::test]
async fn json_dns_errors_match_node() {
    let cases = felan_json::parse(include_str!("dns-errors.json")).unwrap();
    let model: Model = serde_json::from_value(json!({
        "id":"test", "name":"Test", "api":"pi-image", "provider":"fixture",
        "baseUrl":"http://offline.invalid", "input":["text"], "reasoning":false,
        "contextWindow":128000, "maxTokens":16384,
        "cost":{"input":0,"output":0,"cacheRead":0,"cacheWrite":0}
    }))
    .unwrap();
    for case in cases.as_array().unwrap() {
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
            let options = StreamOptions {
                api_key: Some("fixture-only".into()),
                max_retries: Some(0),
                http_client: Some(client(message)),
                ..Default::default()
            };
            let hostname = case["hostname"].as_str().unwrap();
            let error = post_json_request(
                "fixture",
                &format!("http://{hostname}/json"),
                &model,
                json!({}),
                &options,
                &[],
            )
            .await
            .unwrap_err();
            assert_eq!(error.message, case["errorMessage"], "{message}");
            assert_eq!(error.status, None);
        }
    }
}

#[tokio::test]
async fn reqwest_dns_chain_keeps_the_lookup_cause() {
    let message = "failed to lookup address information: Temporary failure in name resolution";
    let error = client(message)
        .get("http://offline.invalid/")
        .send()
        .await
        .unwrap_err();
    let chain: Vec<_> = std::iter::successors(error.source(), |&cause| cause.source()).collect();
    let words: Vec<_> = chain.iter().map(ToString::to_string).collect();
    assert!(error.is_connect(), "{words:?}");
    assert!(words.iter().any(|cause| cause == "dns error"), "{words:?}");
    let lookup = chain.last().unwrap().downcast_ref::<io::Error>().unwrap();
    assert_eq!(lookup.to_string(), message, "{words:?}");
    assert_eq!(lookup.raw_os_error(), None);
    assert!(dns_error_detail(&error).is_some(), "{words:?}");
}

#[tokio::test]
async fn ambiguous_dns_causes_keep_the_library_words() {
    let model: Model = serde_json::from_value(json!({
        "id":"test", "name":"Test", "api":"pi-image", "provider":"fixture",
        "baseUrl":"http://offline.invalid", "input":["text"], "reasoning":false,
        "contextWindow":128000, "maxTokens":16384,
        "cost":{"input":0,"output":0,"cacheRead":0,"cacheWrite":0}
    }))
    .unwrap();
    for message in [
        "lookup failed",
        "Name or service not known",
        "failed to lookup address information: No address associated with hostname",
        "failed to lookup address information: localized or unknown error",
    ] {
        let client = client(message);
        let error = client
            .get("http://offline.invalid/")
            .send()
            .await
            .unwrap_err();
        assert_eq!(dns_error_detail(&error), None, "{message}");
        let expected = format!("fetch failed: {}", error.without_url());
        let options = StreamOptions {
            api_key: Some("fixture-only".into()),
            max_retries: Some(0),
            http_client: Some(client),
            ..Default::default()
        };
        let error = post_json_request(
            "fixture",
            "http://user:password@offline.invalid/json?secret=hidden",
            &model,
            json!({}),
            &options,
            &[],
        )
        .await
        .unwrap_err();
        assert_eq!(error.message, expected, "{message}");
    }
}

#[tokio::test]
async fn refused_json_request_keeps_its_existing_message() {
    let cases = felan_json::parse(include_str!("dns-errors.json")).unwrap();
    let model: Model = serde_json::from_value(json!({
        "id":"test", "name":"Test", "api":"pi-image", "provider":"fixture",
        "baseUrl":"http://127.0.0.1", "input":["text"], "reasoning":false,
        "contextWindow":128000, "maxTokens":16384,
        "cost":{"input":0,"output":0,"cacheRead":0,"cacheWrite":0}
    }))
    .unwrap();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    drop(listener);
    let options = StreamOptions {
        api_key: Some("fixture-only".into()),
        max_retries: Some(0),
        http_client: Some(felan_tls::http_client_builder().no_proxy().build().unwrap()),
        ..Default::default()
    };
    let error = post_json_request(
        "fixture",
        &format!("http://{address}/json"),
        &model,
        json!({}),
        &options,
        &[],
    )
    .await
    .unwrap_err();
    assert_eq!(error.message, cases[0]["rawMessage"]);
}
