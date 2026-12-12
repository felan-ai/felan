use async_trait::async_trait;
use felan_extension::{Result, services::*};
use felan_models::{AssistantMessage, AssistantMessageEventStream, Context, ModelReference};
use felan_runtime::CancellationToken;
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};
use tokio::sync::Notify;
#[derive(Default)]
pub struct ServicesMock {
    session: Option<SessionRef>,
    pub model: Notify,
    pub model_finished: Notify,
    fail_subscription: bool,
    pub entered: Notify,
    pub signals: Mutex<Vec<CancellationToken>>,
    pub savings: Notify,
    pub savings_finished: Notify,
    pub sessions: Notify,
    calls: Mutex<Vec<(String, Value)>>,
    unsubscribed: Arc<Mutex<Vec<bool>>>,
}
impl ServicesMock {
    pub fn failing_subscription() -> Self {
        Self {
            fail_subscription: true,
            ..Default::default()
        }
    }

    pub fn for_session(session: Option<SessionRef>) -> Self {
        Self {
            session,
            ..Default::default()
        }
    }
    fn enter(&self, s: Option<&CancellationToken>) {
        self.signals.lock().unwrap().push(s.unwrap().clone());
        self.entered.notify_one();
    }
    fn record(&self, k: &str, v: Value) {
        self.calls.lock().unwrap().push((k.into(), v));
    }
    pub fn trace(&self) -> Value {
        let mut result = json!({"subscription":[],"savings":[],"sessions":[],"unsubscribe":*self.unsubscribed.lock().unwrap()});
        for (k, v) in self.calls.lock().unwrap().iter() {
            result[k].as_array_mut().unwrap().push(v.clone())
        }
        result
    }
}
#[async_trait]
impl ModelsService for ServicesMock {
    async fn subscription_usage(
        &self,
        m: &ModelReference,
        s: Option<&CancellationToken>,
    ) -> Result<Option<SubscriptionUsage>> {
        self.record("subscription", json!([m, s.is_some()]));
        self.enter(s);
        self.model.notified().await;
        self.model_finished.notify_one();
        if self.fail_subscription {
            return Ok(Some(SubscriptionUsage::Error {
                code: SubscriptionErrorCode::FetchFailed,
                http_status: None,
                retry_after_ms: None,
            }));
        }
        Ok(Some(SubscriptionUsage::Data(
            json!({"five_hour":{"utilization":25},"seven_day":{"utilization":50}}),
        )))
    }
    async fn get_available(
        &self,
        _: Option<&str>,
        _: Option<&CancellationToken>,
    ) -> Result<Vec<TextModelInfo>> {
        unreachable!()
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
#[async_trait]
impl UsageService for ServicesMock {
    async fn query_savings(
        &self,
        from: i64,
        to: i64,
        s: Option<&CancellationToken>,
    ) -> Result<SavingsSummary> {
        assert_eq!(from % 86_400_000, 0);
        self.record(
            "savings",
            json!([(to / 86_400_000 - from / 86_400_000) + 1, s.is_some()]),
        );
        self.enter(s);
        self.savings.notified().await;
        self.savings_finished.notify_one();
        Ok(SavingsSummary {
            saved_cost_usd: 1.25,
            has_unpriced_measurements: false,
        })
    }
}
#[async_trait]
impl SessionsHistory for ServicesMock {
    fn current(&self) -> SessionRef {
        self.session.clone().unwrap_or_else(|| SessionRef {
            id: "root".into(),
            root: "root".into(),
            parent: None,
        })
    }
    async fn list(&self, _: HistoryScope, _: PageOptions) -> SessionResult<Page<HistoryInfo>> {
        unreachable!()
    }
    async fn history(
        &self,
        _: &str,
        _: Option<&Revision>,
        _: PageOptions,
    ) -> SessionResult<HistoryPage> {
        unreachable!()
    }
    async fn checkpoint(
        &self,
        _: &str,
        _: Option<&CancellationToken>,
    ) -> SessionResult<Checkpoint> {
        unreachable!()
    }
}
#[async_trait]
impl SessionsService for ServicesMock {
    async fn executions(&self, children: bool, o: PageOptions) -> SessionResult<Page<Execution>> {
        self.record("sessions", json!([children, o.cursor, o.signal.is_some()]));
        let first = o.cursor.is_none();
        if first {
            self.enter(o.signal.as_ref());
            self.sessions.notified().await;
        }
        let usage = ExecutionUsage {
            input: if first { 10. } else { 20. },
            output: 1.,
            cache_read: 2.,
            cache_write: 3.,
            cache_write_1h: 0.,
            cost: 0.5,
        };
        Ok(Page {
            next_cursor: first.then(|| "next".into()),
            items: vec![Execution {
                id: "child".into(),
                parent: None,
                label: None,
                description: None,
                created_at: None,
                started_at: None,
                completed_at: None,
                completion_pending: None,
                model: None,
                usage: Some(usage),
                session: None,
                state: ExecutionState::Completed,
                result: None,
            }],
        })
    }
    fn subscribe(
        &self,
        _: Arc<dyn Fn(SessionsEvent) + Send + Sync>,
    ) -> Box<dyn Fn() + Send + Sync> {
        let u = self.unsubscribed.clone();
        Box::new(move || u.lock().unwrap().push(true))
    }
    async fn set_title_if_missing(
        &self,
        _: &str,
        _: &str,
        _: Option<&CancellationToken>,
    ) -> SessionResult<bool> {
        unreachable!()
    }
    async fn create(
        &self,
        _: ExecutionInput,
        _: Option<&CancellationToken>,
    ) -> SessionResult<Execution> {
        unreachable!()
    }
    async fn execution(
        &self,
        _: &str,
        _: bool,
        _: Option<&CancellationToken>,
    ) -> SessionResult<Execution> {
        unreachable!()
    }
    async fn steer(&self, _: &str, _: &str, _: Option<&CancellationToken>) -> SessionResult<()> {
        unreachable!()
    }
    async fn cancel(
        &self,
        _: &str,
        _: Option<&str>,
        _: Option<&CancellationToken>,
    ) -> SessionResult<()> {
        unreachable!()
    }
}
