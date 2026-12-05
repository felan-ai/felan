use super::{Host, model, parse, same};
use crate::CodexExtension;
use async_trait::async_trait;
use felan_extension::{
    Binding, ExtensionContext, Result, Runner,
    config::ConfigOverride,
    hooks::{SessionStart, StartReason},
    providers::ProviderConfig,
    services::*,
};
use felan_models::{
    AssistantMessage, AssistantMessageEventStream, CancellationToken, Context, Model,
    ModelReference, ModelRegistry, StreamFn, StreamOptions,
};
use serde_json::{Value, json};
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};
struct Service {
    lookups: AtomicUsize,
    initial: String,
}
impl StreamFn for Service {
    fn stream(
        &self,
        _: &Model,
        _: &Context,
        _: StreamOptions,
    ) -> Result<AssistantMessageEventStream> {
        panic!("fixture login provider cannot make requests")
    }
}
#[async_trait]
impl ModelsService for Service {
    async fn get_available(
        &self,
        provider: Option<&str>,
        _: Option<&CancellationToken>,
    ) -> Result<Vec<TextModelInfo>> {
        assert_eq!(provider, Some("openai-codex"));
        self.lookups.fetch_add(1, Ordering::SeqCst);
        if self.initial == "rejected" {
            return Err("rejected".into());
        }
        let mut list = vec![];
        if self.initial == "true" {
            list.push(TextModelInfo {
                id: "gpt".into(),
                name: "gpt".into(),
                api: "test".into(),
                provider: "openai-codex".into(),
                input: vec!["text".into()],
                cost: Default::default(),
                reasoning: false,
                context_window: 4000.,
                max_tokens: 512.,
                thinking_level_map: None,
            });
        }
        Ok(list)
    }
    async fn complete_simple(
        &self,
        _: &ModelReference,
        _: Context,
        _: ModelCallOptions,
    ) -> Result<AssistantMessage> {
        unreachable!()
    }
    fn stream_simple(
        &self,
        _: &ModelReference,
        _: Context,
        _: ModelCallOptions,
    ) -> AssistantMessageEventStream {
        unreachable!()
    }
    async fn get_available_images(
        &self,
        _: Option<&str>,
        _: Option<&CancellationToken>,
    ) -> Result<Vec<ImageModelInfo>> {
        unreachable!()
    }
    async fn generate_images(
        &self,
        _: &ModelReference,
        _: ImagesContext,
        _: Option<&CancellationToken>,
    ) -> Result<AssistantImages> {
        unreachable!()
    }
}
#[tokio::test]
async fn image_provider_registration_and_login() {
    let cases = parse(include_str!("../tests/auth.json"));
    let tmp = tempfile::tempdir().unwrap();
    let rt = Arc::new(
        felan_runtime::HostAgentRuntime::new(
            tmp.path(),
            felan_runtime::HostAgentRuntimeOptions::new(
                tmp.path().join("session"),
                tmp.path().join("agent"),
            ),
        )
        .unwrap(),
    );
    let base = Arc::new(ModelRegistry::load(tmp.path()));
    for c in cases.as_array().unwrap() {
        let initial = c["initial"].as_str().unwrap();
        let service = Arc::new(Service {
            lookups: Default::default(),
            initial: initial.into(),
        });
        let binding = Binding::new(rt.clone(), Arc::new(Host::default()));
        if initial != "absent" {
            binding
                .services
                .set(&MODELS_SERVICE, service.clone())
                .unwrap();
        }
        let mut runner = Runner::new(|err| panic!("{err:?}"));
        runner
            .load(
                &CodexExtension,
                &[ConfigOverride {
                    extension_id: "codex".into(),
                    source: "fixture".into(),
                    values: json!({"imageGeneration":initial!="disabled"})
                        .as_object()
                        .unwrap()
                        .clone(),
                }],
                binding,
            )
            .await
            .unwrap();
        let login = runner.add_group("fixture-login").unwrap();
        let reg = Arc::new(runner.model_registry(base.clone()));
        let image = model(
            &json!({"id":"gpt-image-2","api":"openai-codex-images","provider":"openai-codex-images"}),
        );
        assert!(reg.get_all().is_empty());
        if c["registered"] == false {
            assert!(reg.get_available_images().await.unwrap().is_empty());
            assert!(
                reg.get_api_key_and_headers(&image, &Default::default())
                    .await
                    .is_err()
            );
        }
        for row in c["checks"].as_array().unwrap() {
            let tag = row["tag"].as_str().unwrap();
            if !tag.starts_with("initial") {
                login.register_provider_config("openai-codex",ProviderConfig{api_key:(tag!="none").then(||tag.into()),models:vec![model(&json!({"id":"gpt","api":"openai-codex-responses","provider":"openai-codex"}))],stream_simple:service.clone()}).unwrap();
                runner
                    .notify(
                        &mut SessionStart {
                            reason: StartReason::Resume,
                            previous_session_file: None,
                        },
                        &ExtensionContext {
                            model_registry: Some(reg.clone()),
                            ..Default::default()
                        },
                    )
                    .await;
            }
            assert_eq!(
                reg.has_configured_auth("openai-codex-images")
                    .await
                    .unwrap(),
                row["configured"]
            );
            assert_eq!(
                reg.get_api_key_and_headers(&image, &Default::default())
                    .await
                    .unwrap()
                    .api_key
                    .as_deref(),
                row["token"].as_str()
            );
            let images:Value=reg.get_available_images().await.unwrap().iter().map(|m|json!({"id":m.id,"name":m.name,"api":m.api,"provider":m.provider,"input":m.input,"output":m.output,"cost":m.cost})).collect();
            same(&images, &row["images"]);
        }
        if c["registered"] == true {
            assert_eq!(
                reg.stream(&image, &Default::default(), Default::default())
                    .unwrap()
                    .result()
                    .await
                    .unwrap()
                    .error_message
                    .as_deref(),
                c["error"].as_str()
            );
        }
        assert_eq!(
            service.lookups.load(Ordering::SeqCst),
            c["lookups"].as_u64().unwrap() as usize
        );
    }
}
