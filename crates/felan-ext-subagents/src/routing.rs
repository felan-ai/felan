use crate::presentation::state;
use async_trait::async_trait;
use felan_extension::{
    ExtensionApi, ExtensionContext, Mode, Result,
    automation::{
        ClassificationContribution, ClassificationRequest, Preparation, SessionEvidence,
        TurnClassification,
    },
    hooks::{BeforeAgentStart, Trigger},
    services::SessionsService,
};
use felan_runtime::{
    AgentRuntime, CancellationToken, ClassifierAnswer, ClassifierQuestions, ListFilesOptions,
    Logger,
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    path::Path,
    sync::{
        Arc, LazyLock,
        atomic::{AtomicU64, Ordering},
    },
};

#[derive(Deserialize)]
struct Discovery {
    questions: ClassifierQuestions,
    guidance: String,
}
static DISCOVERY: LazyLock<Discovery> = LazyLock::new(|| {
    serde_json::from_value(
        felan_json::parse(include_str!("discovery.json")).expect("recorded discovery contract"),
    )
    .expect("valid discovery contract")
});
struct Routing {
    subagent: bool,
    descriptor: Value,
    runtime: Arc<dyn AgentRuntime>,
    sessions: Arc<dyn SessionsService>,
    log: Arc<dyn Logger>,
    attempt: AtomicU64,
}
fn fields(v: Value) -> serde_json::Map<String, Value> {
    match v {
        Value::Object(o) => o,
        _ => unreachable!("log fields must be an object"),
    }
}
impl Routing {
    fn skipped(&self, ctx: &ExtensionContext) -> bool {
        self.subagent || matches!(ctx.mode, Mode::Json | Mode::Print)
    }
}
#[async_trait]
impl ClassificationContribution for Routing {
    fn id(&self) -> &str {
        "subagents"
    }
    async fn prepare(
        &self,
        _: &ClassificationRequest,
        _: &SessionEvidence,
        ctx: &ExtensionContext,
        signal: &CancellationToken,
    ) -> Result<Option<Preparation>> {
        if self.skipped(ctx) || signal.is_cancelled() {
            return Ok(None);
        }
        let files = self
            .runtime
            .list_files(
                Path::new("."),
                &ListFilesOptions {
                    recursive: true,
                    limit: Some(20),
                    ignore: [".git", "node_modules", ".artifacts", "dist"]
                        .map(str::to_owned)
                        .into(),
                    signal: Some(signal.clone()),
                    ..Default::default()
                },
            )
            .await;
        if signal.is_cancelled() {
            return Ok(None);
        }
        if files.is_ok_and(|f| f.len() < 20) {
            self.log.debug(fields(json!({"event":"decision","sessionId":ctx.session_id,"outcome":"skipped","reason":"small-repository","discovery":false})),Some("subagent routing decision"));
            return Ok(None);
        }
        let page = self
            .sessions
            .executions(false, Default::default())
            .await
            .map_err(|e| e.to_string())?;
        if signal.is_cancelled() {
            return Ok(None);
        }
        let children = page
            .items
            .into_iter()
            .map(|r| {
                let mut v = json!({"id":r.id});
                if let Some(s) = r.label {
                    v["type"] = s.into();
                }
                v["status"] = state(&r.state).into();
                if let Some(s) = r.description {
                    v["description"] = s.into();
                }
                v
            })
            .collect::<Vec<_>>();
        Ok(Some(Preparation {
            state: Some(fields(
                json!({"discovery_agent":self.descriptor,"active_children":children}),
            )),
            questions: DISCOVERY.questions.clone(),
        }))
    }
}
pub(crate) fn register(
    api: &ExtensionApi,
    sessions: Arc<dyn SessionsService>,
    descriptor: Option<&Value>,
) -> Result<()> {
    let log = api
        .runtime
        .logger()
        .child(fields(json!({"component":"subagent-routing"})));
    let (Some(registry), Some(descriptor)) =
        (api.automation.turn_classification.clone(), descriptor)
    else {
        log.debug(fields(json!({"event":"configuration","mode":"static","reason":if descriptor.is_none(){"discovery-agent-unavailable"}else{"turn-classification-unavailable"}})),Some("subagent routing configured"));
        return Ok(());
    };
    let current = sessions.current();
    let routing = Arc::new(Routing {
        runtime: api.runtime.clone(),
        sessions,
        descriptor: descriptor.clone(),
        subagent: current.id != current.root,
        attempt: 0.into(),
        log,
    });
    registry.register(routing.clone())?;
    api.registration.on::<BeforeAgentStart>(move |event, ctx| {
        let routing = routing.clone();
        let registry = registry.clone();
        Box::pin(async move {
            routing.consume(&*registry, event, ctx).await;
            Ok(None)
        })
    })?;
    Ok(())
}

impl Routing {
    async fn consume(
        &self,
        registry: &dyn TurnClassification,
        event: &BeforeAgentStart,
        ctx: &ExtensionContext,
    ) {
        let Trigger::User { prompt, images } = &event.trigger else {
            return;
        };
        if self.skipped(ctx) {
            return;
        }
        let attempt = self.attempt.fetch_add(1, Ordering::Relaxed) + 1;
        let request = ClassificationRequest {
            prompt: prompt.clone(),
            image_count: images.as_ref().map_or(0, Vec::len),
        };
        let problem = match registry.result(self.id(), &request, ctx).await {
            Ok(None) => return,
            Ok(Some(r)) => match r.answers.get("broad_discovery") {
                Some(ClassifierAnswer::Bool { probability })
                    if (0.0..=1.0).contains(probability) =>
                {
                    let discovery = *probability >= 0.65;
                    let mut record = json!({
                        "event": "decision", "sessionId": ctx.session_id, "attempt": attempt,
                        "outcome": "classified", "threshold": 0.65, "probability": probability,
                        "discovery": discovery,
                    });
                    if let Some(m) = r.metadata {
                        record["classifier"] = json!(m);
                    }
                    if discovery {
                        record["guidanceSection"] = "subagent_routing".into();
                        event.edit_options(|o| {
                            o.sections
                                .insert("subagent_routing".into(), DISCOVERY.guidance.clone())
                        });
                    }
                    self.log
                        .debug(fields(record), Some("subagent routing decision"));
                    return;
                }
                _ => "Classifier returned an incomplete discovery answer".into(),
            },
            Err(e) => e,
        };
        self.log.warn(
            fields(json!({
                "event": "decision", "sessionId": ctx.session_id, "attempt": attempt,
                "outcome": "failed", "error": {"name": "Error", "message": problem},
            })),
            Some("subagent routing failed"),
        );
    }
}
