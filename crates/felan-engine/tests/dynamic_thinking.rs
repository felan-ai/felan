#![cfg(unix)]

use async_trait::async_trait;
use felan_engine::{AgentSession, SessionOptions};
use felan_extension::hooks::ShutdownReason;
use felan_models::{
    AssistantMessageEventStream, Context, Model, ModelRegistry, StreamFn, StreamOptions,
};
use felan_runtime::{
    CancellationToken, Classifier, ClassifierEvaluation, ClassifierQuestions, HostAgentRuntime,
    HostAgentRuntimeOptions,
};
use felan_session::Transcript;
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};
use tokio::sync::oneshot;

struct BlockedClassifier(Mutex<Option<oneshot::Sender<CancellationToken>>>);
#[async_trait]
impl Classifier for BlockedClassifier {
    async fn classify(
        &self,
        _: &Value,
        questions: &ClassifierQuestions,
        signal: Option<&CancellationToken>,
    ) -> felan_runtime::Result<ClassifierEvaluation> {
        assert_eq!(questions.keys().collect::<Vec<_>>(), ["thinking:effort"]);
        let signal = signal.unwrap();
        self.0
            .lock()
            .unwrap()
            .take()
            .unwrap()
            .send(signal.clone())
            .unwrap();
        std::future::pending().await
    }
}

struct NoChat;
impl StreamFn for NoChat {
    fn stream(
        &self,
        _: &Model,
        _: &Context,
        _: StreamOptions,
    ) -> Result<AssistantMessageEventStream, String> {
        panic!("a cancelled classifier preflight must not start chat")
    }
}

async fn cancel_preflight(close: bool) {
    let scratch = tempfile::tempdir_in("/tmp").unwrap();
    let cwd = scratch.path();
    let agent = cwd.join("agent");
    std::fs::create_dir(&agent).unwrap();
    let config = json!({"providers":{"anthropic":{"api":"anthropic-messages","apiKey":"fixture-only",
        "baseUrl":"http://127.0.0.1:1","models":[{"id":"claude-fixture","name":"Fixture","reasoning":true,
            "compat":{"supportsMidConvoEffort":true}, "input":["text"],"contextWindow":1024,"maxTokens":256,
            "cost":{"input":0,"output":0,"cacheRead":0,"cacheWrite":0}}]}}});
    std::fs::write(agent.join("models.json"), felan_json::to_string(&config)).unwrap();
    let (sender, running) = oneshot::channel();
    let mut runtime = HostAgentRuntimeOptions::new(cwd.join("session"), agent.clone());
    runtime.classifier = Some(Arc::new(BlockedClassifier(Mutex::new(Some(sender)))));
    let mut options = SessionOptions::new(
        Arc::new(HostAgentRuntime::new(cwd, runtime).unwrap()),
        Transcript::in_memory(cwd).unwrap(),
        Arc::new(ModelRegistry::load(&agent)),
    );
    options.settings = json!({"defaultProvider":"anthropic","defaultModel":"claude-fixture"});
    options.dynamic_thinking = true;
    options.stream_fn = Some(Arc::new(NoChat));
    let session = AgentSession::create(options).await.unwrap();
    let prompt = tokio::spawn({
        let session = session.clone();
        async move { session.prompt("Choose the reasoning effort.").await }
    });
    let token = running.await.unwrap();
    if close {
        session.shutdown(ShutdownReason::Quit, None).await;
    } else {
        session.abort().await;
    }
    assert!(token.is_cancelled());
    assert!(prompt.await.unwrap().is_ok());
    assert!(session.is_idle());
}

#[tokio::test]
async fn cancelling_the_turn_cancels_preflight() {
    cancel_preflight(false).await;
}

#[tokio::test]
async fn closing_the_session_cancels_preflight() {
    cancel_preflight(true).await;
}
