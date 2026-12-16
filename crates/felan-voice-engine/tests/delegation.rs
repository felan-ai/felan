use async_trait::async_trait;
use felan_voice_engine::delegation::{
    Answer, DelegationEffect, Exchange, Request, RouteContext, route_one,
};
use felan_voice_protocol::*;
use futures::{FutureExt, future::BoxFuture};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::sync::{mpsc, oneshot, watch};

const TOOL_FAILED: &str = r#"{"error":"session tool failed; do not retry an uncertain action"}"#;

#[derive(Deserialize)]
struct Fixture {
    tools: Vec<VoiceToolDefinition>,
    cases: Vec<Case>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Case {
    name: String,
    request: RecordedRequest,
    provider: String,
    instructions: String,
    memory: Vec<Exchange>,
    transcript: Vec<VoiceTranscriptLine>,
    focus: Option<String>,
    snapshot: Vec<VoiceSessionSummary>,
    routes: Vec<Value>,
    tool_replies: Vec<Value>,
    steps: Vec<Step>,
    #[serde(default)]
    live_context: bool,
    #[serde(default)]
    transcript_updates: Vec<Vec<VoiceTranscriptLine>>,
    #[serde(default)]
    now: u64,
    expected: Value,
}
#[derive(Deserialize)]
struct RecordedRequest {
    id: String,
    text: String,
    deadline: u64,
}
#[derive(Deserialize)]
struct Step {
    wait: Option<String>,
    advance: Option<u64>,
    resolve: Option<String>,
    value: Option<Value>,
    cancel: Option<bool>,
}

struct ManualClock(watch::Sender<Duration>);
impl ManualClock {
    fn new(now: u64) -> Self {
        Self(watch::channel(Duration::from_millis(now)).0)
    }
    fn advance(&self, millis: u64) {
        self.0
            .send_modify(|now| *now += Duration::from_millis(millis));
    }
}
impl Clock for ManualClock {
    fn now(&self) -> Duration {
        *self.0.borrow()
    }
    fn sleep_until(&self, deadline: Duration) -> BoxFuture<'static, ()> {
        let mut clock = self.0.subscribe();
        async move {
            let _ = clock.wait_for(|now| *now >= deadline).await;
        }
        .boxed()
    }
}

struct Replies {
    pending: Mutex<HashMap<String, oneshot::Sender<Value>>>,
    entered: mpsc::UnboundedSender<String>,
}
impl Replies {
    async fn reply(&self, value: Value, entered: String) -> VoiceResult<Value> {
        if let Some(name) = value.get("pending").and_then(Value::as_str) {
            let (send, receive) = oneshot::channel();
            self.pending.lock().unwrap().insert(name.to_owned(), send);
            self.entered.send(entered).unwrap();
            return receive.await.map_err(|error| VoiceError(error.to_string()));
        }
        self.entered.send(entered).unwrap();
        if let Some(message) = value.get("reject").and_then(Value::as_str) {
            return Err(VoiceError(message.to_owned()));
        }
        Ok(value)
    }
}

struct Broker {
    replies: Arc<Replies>,
    script: Vec<Value>,
    calls: Mutex<Vec<(VoiceRouteRequest, Cancellation)>>,
}
#[async_trait]
impl VoiceBroker for Broker {
    async fn connect(
        &self,
        _: VoiceConnectRequest,
        _: Cancellation,
    ) -> VoiceResult<VoiceConnectResult> {
        panic!("a delegation must not connect a speech peer")
    }
    async fn route(
        &self,
        request: VoiceRouteRequest,
        cancel: Cancellation,
    ) -> VoiceResult<VoiceRouteResult> {
        let index = {
            let mut calls = self.calls.lock().unwrap();
            let index = calls.len();
            calls.push((request, cancel));
            index
        };
        let value = self
            .script
            .get(index)
            .cloned()
            .unwrap_or_else(|| json!({"output":[{"type":"message","text":"Done."}]}));
        let value = self.replies.reply(value, format!("route:{index}")).await?;
        VoiceRouteResult::deserialize(value).map_err(|error| VoiceError(error.to_string()))
    }
}

struct Sessions {
    replies: Arc<Replies>,
    script: Vec<Value>,
    tools: Arc<[VoiceToolDefinition]>,
    focus: Mutex<Option<String>>,
    snapshot: Arc<[VoiceSessionSummary]>,
    calls: Mutex<Vec<Execution>>,
}
struct Execution {
    call: VoiceToolCall,
    transcript: Vec<VoiceTranscriptLine>,
    cancel: Cancellation,
}
#[async_trait]
impl VoiceSessions for Sessions {
    fn tools(&self) -> Arc<[VoiceToolDefinition]> {
        self.tools.clone()
    }
    async fn execute(
        &self,
        call: VoiceToolCall,
        cancel: Cancellation,
        transcript: &[VoiceTranscriptLine],
    ) -> String {
        let index = {
            let mut calls = self.calls.lock().unwrap();
            let index = calls.len();
            calls.push(Execution {
                call,
                transcript: transcript.to_vec(),
                cancel,
            });
            index
        };
        let value = self
            .script
            .get(index)
            .cloned()
            .unwrap_or_else(|| json!("{}"));
        self.replies
            .reply(value, format!("tool:{index}"))
            .await
            .ok()
            .and_then(|value| value.as_str().map(str::to_owned))
            .unwrap_or_else(|| TOOL_FAILED.to_owned())
    }
    fn focus(&self) -> Option<String> {
        self.focus.lock().unwrap().clone()
    }
    async fn focus_context(&self, _: Cancellation) -> VoiceResult<Option<VoiceFocusContext>> {
        panic!("a delegation must not read focused context outside its session tools")
    }
    fn set_focus(&self, session: Option<String>) {
        *self.focus.lock().unwrap() = session;
    }
    fn snapshot(&self) -> Arc<[VoiceSessionSummary]> {
        self.snapshot.clone()
    }
    fn on_change(&self, _: Listener<()>) -> Subscription {
        panic!("unexpected session subscription")
    }
    fn on_announcement(&self, _: Listener<VoiceAnnouncement>) -> Subscription {
        panic!("unexpected announcement subscription")
    }
    fn on_progress(&self, _: Listener<VoiceProgress>) -> Subscription {
        panic!("unexpected progress subscription")
    }
    fn delivered(&self, _: &str) {
        panic!("a delegation must not acknowledge an announcement")
    }
    async fn start(&self) -> VoiceResult<()> {
        panic!("a delegation must not start the session watcher")
    }
    async fn close(&self) -> VoiceResult<()> {
        panic!("a delegation must not close sessions")
    }
}

fn value(value: &impl Serialize) -> Value {
    felan_json::parse(&felan_protocol::serialize(value).unwrap()).unwrap()
}

async fn replay(case: &Case, tools: &[VoiceToolDefinition]) -> Value {
    let (send, mut entered) = mpsc::unbounded_channel();
    let replies = Arc::new(Replies {
        pending: Mutex::new(HashMap::new()),
        entered: send,
    });
    let broker = Arc::new(Broker {
        replies: replies.clone(),
        script: case.routes.clone(),
        calls: Mutex::new(Vec::new()),
    });
    let sessions = Arc::new(Sessions {
        replies: replies.clone(),
        script: case.tool_replies.clone(),
        tools: tools.to_vec().into(),
        focus: Mutex::new(case.focus.clone()),
        snapshot: case.snapshot.clone().into(),
        calls: Mutex::new(Vec::new()),
    });
    let clock = Arc::new(ManualClock::new(case.now));
    let cancel = Cancellation::new();
    let effects = Arc::new(Mutex::new(Vec::<Value>::new()));
    let captured = effects.clone();
    let instructions = case.instructions.clone();
    let transcript = case.transcript.clone();
    let transcript_updates = case.transcript_updates.clone();
    let live_context = case.live_context;
    let context_effects = effects.clone();
    let context_sessions = sessions.clone();
    let mut worker = tokio::spawn(route_one(
        Request {
            id: case.request.id.clone(),
            text: case.request.text.clone(),
            deadline: Duration::from_millis(case.request.deadline),
        },
        RouteContext {
            broker: broker.clone(),
            provider: case.provider.clone(),
            sessions: sessions.clone(),
            clock: clock.clone(),
            cancel: cancel.clone(),
            memory: case.memory.clone(),
            refresh: Arc::new(move || {
                let instructions = if live_context {
                    let captions: Vec<String> = context_effects
                        .lock()
                        .unwrap()
                        .iter()
                        .filter(|effect| effect["type"] == "action")
                        .map(|effect| effect["text"].as_str().unwrap().to_owned())
                        .collect();
                    format!(
                        "{instructions}\nActions: {}",
                        felan_protocol::serialize(&captions).unwrap()
                    )
                } else {
                    instructions.clone()
                };
                let count = context_sessions.calls.lock().unwrap().len();
                let transcript = transcript_updates.get(count).unwrap_or(&transcript).clone();
                async move { (instructions, transcript) }.boxed()
            }),
            effects: Arc::new(move |effect| {
                captured.lock().unwrap().push(match effect {
                    DelegationEffect::Started { id, session } => {
                        json!({"type":"started","id":id,"session":session})
                    }
                    DelegationEffect::Action(text) => json!({"type":"action","text":text}),
                })
            }),
        },
    ));
    let mut barriers = HashSet::new();
    for step in &case.steps {
        if let Some(wait) = &step.wait {
            while !barriers.contains(wait) {
                tokio::select! {
                    biased;
                    event = entered.recv() => { barriers.insert(event.expect("worker dropped a scripted barrier")); }
                    result = &mut worker => panic!("{}: worker ended before barrier {wait}: {result:?}", case.name),
                }
            }
        }
        if let Some(advance) = step.advance {
            clock.advance(advance);
        }
        if let Some(resolve) = &step.resolve {
            let sender = replies
                .pending
                .lock()
                .unwrap()
                .remove(resolve)
                .expect("missing pending scripted response");
            let _ = sender.send(step.value.clone().unwrap_or(Value::Null));
        }
        if step.cancel == Some(true) {
            cancel.cancel();
        }
    }
    let Answer { text, started_work } = worker.await.unwrap();
    let calls = broker.calls.lock().unwrap();
    let routes: Vec<_> = calls.iter().map(|(request, _)| value(request)).collect();
    let broker_cancelled: Vec<_> = calls
        .iter()
        .map(|(_, cancel)| cancel.is_cancelled())
        .collect();
    let executions: Vec<_> = sessions.calls.lock().unwrap().iter().map(|execution| json!({
        "call":value(&execution.call),"transcript":value(&execution.transcript),"cancelled":execution.cancel.is_cancelled()
    })).collect();
    json!({"answer":{"text":text,"startedWork":started_work},"effects":*effects.lock().unwrap(),
        "routes":routes,"executions":executions,"brokerCancelled":broker_cancelled})
}

#[tokio::test(flavor = "current_thread")]
async fn replays_recorded_original_delegation_workers() {
    let fixture = Fixture::deserialize(
        felan_json::parse(include_str!("../fixtures/delegation.json")).unwrap(),
    )
    .unwrap();
    assert!(!fixture.cases.is_empty());
    for case in &fixture.cases {
        let actual = replay(case, &fixture.tools).await;
        assert_eq!(
            actual,
            case.expected,
            "{}\nactual: {}\nexpected: {}",
            case.name,
            felan_json::to_string(&actual),
            felan_json::to_string(&case.expected)
        );
    }
}

#[test]
#[cfg_attr(not(feature = "migration"), ignore = "needs the TypeScript original")]
fn recorded_original_delegations_reproduce() {
    let output = std::process::Command::new("node")
        .arg(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/record-delegation.mjs"
        ))
        .arg("--check")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}
