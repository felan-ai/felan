use super::*;
use crate::provider::ImageModels;
use felan_extension::{
    Runner,
    providers::{ModelProvider, ProviderConfig},
};
use felan_models::{ModelRegistry, RequestAuth};
use felan_runtime::{HostAgentRuntime, HostAgentRuntimeOptions};
use serde_json::Value;
use std::{
    sync::atomic::{AtomicUsize, Ordering},
    sync::{Arc, OnceLock},
};

struct Images {
    models: Vec<ImageModelInfo>,
    reads: AtomicUsize,
}

#[async_trait]
impl ImageModels for Images {
    async fn available_images(
        &self,
        provider: Option<&str>,
        _: &CancellationToken,
    ) -> Result<Vec<ImageModelInfo>> {
        self.reads.fetch_add(1, Ordering::Relaxed);
        Ok(self
            .models
            .iter()
            .filter(|m| provider.is_none_or(|p| p == m.provider))
            .cloned()
            .collect())
    }

    async fn generate_images(
        &self,
        _: &ModelReference,
        _: ImagesContext,
        _: &CancellationToken,
    ) -> Result<AssistantImages> {
        panic!("test does not generate images")
    }
}

struct Replacement {
    configured: bool,
    models: Vec<ImageModelInfo>,
}

impl StreamFn for Replacement {
    fn stream(
        &self,
        _: &Model,
        _: &Context,
        _: StreamOptions,
    ) -> Result<AssistantMessageEventStream> {
        panic!("test does not stream chat")
    }
}

#[async_trait]
impl ModelProvider for Replacement {
    fn id(&self) -> &str {
        "openrouter"
    }
    fn models(&self) -> &[Model] {
        &[]
    }
    fn image_models(&self) -> &[ImageModelInfo] {
        &self.models
    }
    async fn configured(&self) -> Result<bool> {
        Ok(self.configured)
    }
    async fn resolve_auth(&self, _: &Model, _: &StreamOptions) -> Result<RequestAuth> {
        panic!("test does not resolve chat auth")
    }
}

fn images(values: &Value) -> Vec<ImageModelInfo> {
    values
        .as_array()
        .unwrap()
        .iter()
        .map(|i| ImageModelInfo {
            id: i["id"].as_str().unwrap().into(),
            provider: i["provider"].as_str().unwrap().into(),
            name: i["name"].as_str().unwrap().into(),
            api: i["api"].as_str().unwrap().into(),
            input: serde_json::from_value(i["input"].clone()).unwrap(),
            output: serde_json::from_value(i["output"].clone()).unwrap(),
            cost: serde_json::from_value(i["cost"].clone()).unwrap(),
        })
        .collect()
}

#[tokio::test]
async fn replacing_a_provider_hides_its_builtin_images() {
    let oracle = felan_json::parse(include_str!("image-provider.json")).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path();
    let runtime =
        Arc::new(HostAgentRuntime::new(path, HostAgentRuntimeOptions::new(path, path)).unwrap());
    let model_runtime = Arc::new(ModelRegistry::load(path));
    let cases = oracle["cases"].as_array().unwrap();
    for case in cases {
        let mut runner = Runner::default();
        let registration = runner.add_group("fixture").unwrap();
        let extension = Arc::new(Replacement {
            configured: case["configured"] == true,
            models: images(&case["images"]),
        });
        match case["kind"].as_str().unwrap() {
            "native" => registration.register_provider(extension).unwrap(),
            "config" => registration
                .register_provider_config(
                    "openrouter",
                    ProviderConfig {
                        models: vec![],
                        api_key: Some("fixture".into()),
                        stream_simple: extension,
                    },
                )
                .unwrap(),
            "baseline" => {}
            _ => panic!("unexpected case"),
        }
        let host_images = Arc::new(Images {
            models: images(&oracle["seed"]),
            reads: AtomicUsize::new(0),
        });
        let inputs = SessionInputs {
            session_id: "fixture".into(),
            root_id: "fixture".into(),
            runtime: runtime.clone(),
            models: model_runtime.clone(),
            session_models: Arc::new(OnceLock::from(Arc::new(
                runner.model_registry(model_runtime.clone()),
            ))),
            image_models: Some(host_images.clone()),
            ports: Default::default(),
            secrets: None,
            allowed_models: None,
            update_extension_config: None,
        };
        let token = CancellationToken::new();
        for (provider, key) in [(None, "all"), (Some("openrouter"), "filtered")] {
            let available = available_images(&inputs, provider, &token).await.unwrap();
            let refs: Vec<_> = available
                .iter()
                .map(|(m, _)| json!({"provider": m.provider, "id": m.id}))
                .collect();
            assert_eq!(json!(refs), case[key], "{}", case["kind"]);
            for (m, source) in available {
                assert_eq!(
                    matches!(source, ImageSource::Extension),
                    m.id == "fixture-image"
                );
            }
        }
        assert_eq!(
            host_images.reads.load(Ordering::Relaxed),
            if case["kind"] == "baseline" { 2 } else { 1 }
        );
    }
    eprintln!("checked {} image provider cases", cases.len());
}
