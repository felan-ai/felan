use async_trait::async_trait;
use felan_auth::host::subscription::{Auth, ModelRuntime as AuthRuntime};
use felan_extension::providers::ModelRuntime;
use felan_models::{
    AssistantMessage, AssistantMessageEvent, AssistantMessageEventStream, CancellationToken,
    Context, Model, RequestAuth, StreamFn, StreamOptions,
};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};
pub(super) struct Models {
    pub(super) case: Value,
    pub(super) models: Vec<Model>,
    pub(super) token: String,
    pub(super) base_url: String,
    pub(super) observed: Arc<Mutex<Value>>,
    pub(super) caller: CancellationToken,
    pub(super) pending: Mutex<Option<felan_models::EventSender>>,
    pub(super) completion_signal: Mutex<Option<CancellationToken>>,
}
impl StreamFn for Models {
    fn stream(
        &self,
        model: &Model,
        context: &Context,
        options: StreamOptions,
    ) -> felan_extension::Result<AssistantMessageEventStream> {
        let mut context = serde_json::to_value(context).unwrap();
        for message in context["messages"].as_array_mut().unwrap() {
            message["timestamp"] = json!(0);
        }
        self.observed.lock().unwrap()["completion"] = json!({
            "model":{"id":model.id,"provider":model.provider,"api":model.api},
            "context":context,
            "options":{"reasoning":options.reasoning,"maxTokens":options.max_tokens}
        });
        if self.case["cancelDuringCompletion"] == true {
            self.caller.cancel();
            return Err("synthetic secret".into());
        }
        if self.case["completionError"] == true {
            return Err("synthetic secret".into());
        }
        let answer: AssistantMessage = serde_json::from_value(self.case["reply"].clone()).unwrap();
        let (sender, stream) = AssistantMessageEventStream::channel();
        if self.case["holdCompletion"] == true {
            *self.pending.lock().unwrap() = Some(sender);
            *self.completion_signal.lock().unwrap() = Some(options.signal);
            return Ok(stream);
        }
        sender.push(AssistantMessageEvent::Done {
            reason: answer.stop_reason,
            message: answer,
        });
        Ok(stream)
    }
}
#[async_trait]
impl ModelRuntime for Models {
    fn models(&self) -> Box<dyn Iterator<Item = &Model> + '_> {
        Box::new(self.models.iter())
    }
    fn find(&self, provider: &str, id: &str) -> Option<&Model> {
        self.models
            .iter()
            .find(|m| m.provider == provider && m.id == id)
    }
    async fn available_models(&self, _: Option<&str>) -> felan_extension::Result<Vec<&Model>> {
        if self.case["holdCatalog"] == true {
            return std::future::pending().await;
        }
        if self.case["catalogError"] == true {
            return Err("synthetic secret".into());
        }
        Ok(self.models.iter().collect())
    }
    async fn resolve_auth(
        &self,
        _: &Model,
        _: &StreamOptions,
    ) -> felan_extension::Result<RequestAuth> {
        Err("Voice must use provider authentication".into())
    }
}
#[async_trait]
impl AuthRuntime for Models {
    fn is_using_subscription(&self, _: &str) -> bool {
        self.case["subscription"] != false
    }
    async fn current_subscription(&self, provider: &str) -> felan_auth::Result<bool> {
        if self.case["subscriptionError"] == true {
            self.observed.lock().unwrap()["calls"] = json!([provider]);
            return Err(felan_auth::Error::msg(
                "synthetic private credential details",
            ));
        }
        Ok(self.is_using_subscription(provider))
    }
    fn model_base_url(&self, _: &str, _: &str) -> Option<String> {
        None
    }
    async fn auth(&self, _: &str, _: Option<&str>) -> felan_auth::Result<Option<Auth>> {
        if self.case["authTimeout"] == true {
            return std::future::pending().await;
        }
        let token = match self.case["auth"].as_str() {
            Some("error") => return Err(felan_auth::Error::msg("synthetic secret")),
            Some("missing") => return Ok(None),
            Some("invalid") => "header.invalid.signature".into(),
            Some("blank-account") => {
                use base64::Engine;
                format!(
                    "header.{}.sig",
                    base64::engine::general_purpose::URL_SAFE_NO_PAD
                        .encode(br#"{"https://api.openai.com/auth":{"chatgpt_account_id":" "}}"#)
                )
            }
            Some("extra-parts") => format!("{}.extra", self.token),
            _ => self.token.clone(),
        };
        let headers = self.case["headers"]
            .as_object()
            .map(|o| {
                o.iter()
                    .map(|(k, v)| (k.clone(), v.as_str().unwrap().into()))
                    .collect()
            })
            .unwrap_or_default();
        Ok(Some(Auth {
            source: "OAuth".into(),
            api_key: Some(token),
            headers,
            base_url: Some(self.base_url.clone()),
        }))
    }
}
