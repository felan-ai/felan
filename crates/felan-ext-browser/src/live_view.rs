use async_trait::async_trait;
use felan_extension::services::ServiceContract;
use felan_runtime::AgentRuntime;
use indexmap::IndexMap;
use serde_json::json;
use std::{
    sync::{
        Arc, LazyLock, Mutex,
        atomic::{AtomicBool, Ordering::SeqCst},
    },
    time::Duration,
};
use tokio::sync::Mutex as Queue;

pub static BROWSER_LIVE_VIEW_SERVICE: LazyLock<ServiceContract<dyn BrowserLiveViewService>> =
    LazyLock::new(|| {
        ServiceContract::new("felan.browser.live-view", 1).expect("static browser service key")
    });
#[async_trait]
pub trait BrowserLiveViewService: Send + Sync {
    async fn report(&self, session_id: &str, port: u16) -> Result<(), String>;
    async fn withdraw(&self, session_id: &str) -> Result<(), String>;
}
struct Report {
    port: u16,
    delivered: AtomicBool,
    stale: AtomicBool,
}
#[derive(Clone)]
pub(crate) struct Reporter(Arc<Inner>);
struct Inner {
    service: Arc<dyn BrowserLiveViewService>,
    rt: Arc<dyn AgentRuntime>,
    closed: AtomicBool,
    reports: Mutex<IndexMap<String, Arc<Report>>>,
    queue: Queue<()>,
}
impl Reporter {
    pub fn new(service: Arc<dyn BrowserLiveViewService>, rt: Arc<dyn AgentRuntime>) -> Self {
        Self(Arc::new(Inner {
            service,
            rt,
            closed: Default::default(),
            reports: Default::default(),
            queue: Default::default(),
        }))
    }
    pub fn closed(&self) -> bool {
        self.0.closed.load(SeqCst)
    }
    pub fn needs_port(&self, id: &str, output: &str) -> bool {
        if self.closed() {
            return false;
        }
        if self
            .0
            .reports
            .lock()
            .unwrap()
            .get(id)
            .is_none_or(|r| !r.delivered.load(SeqCst) || r.stale.load(SeqCst))
        {
            return true;
        }
        felan_json::parse(output).ok().is_none_or(|v| {
            let lifecycle = &v["data"]["lifecycle"];
            (!lifecycle.is_object() && !lifecycle.is_array())
                || ["launched", "relaunchedBrowser", "restartedBackground"]
                    .iter()
                    .any(|k| lifecycle[k] == true)
        })
    }
    pub fn mark_stale(&self, id: &str) {
        if let Some(r) = self.0.reports.lock().unwrap().get(id) {
            r.stale.store(true, SeqCst);
        }
    }
    pub async fn report(&self, id: &str, port: u16) {
        let report = {
            let mut reports = self.0.reports.lock().unwrap();
            if self.closed() {
                return;
            }
            if let Some(r) = reports.get(id)
                && r.delivered.load(SeqCst)
                && r.port == port
            {
                r.stale.store(false, SeqCst);
                return;
            }
            let r = Arc::new(Report {
                port,
                delivered: false.into(),
                stale: false.into(),
            });
            reports.insert(id.into(), r.clone());
            r
        };
        self.send(id.to_owned(), Some(report)).await;
    }
    pub async fn withdraw(&self, id: &str) {
        let removed = self.0.reports.lock().unwrap().shift_remove(id).is_some();
        if removed {
            self.send(id.to_owned(), None).await;
        }
    }
    pub async fn close(&self) {
        self.0.closed.store(true, SeqCst);
        let ids = self
            .0
            .reports
            .lock()
            .unwrap()
            .keys()
            .cloned()
            .collect::<Vec<_>>();
        futures::future::join_all(ids.iter().map(|id| self.withdraw(id))).await;
        drop(self.0.queue.lock().await);
    }
    fn send(&self, id: String, report: Option<Arc<Report>>) -> futures::future::BoxFuture<'_, ()> {
        Box::pin(async move {
            let _guard = self.0.queue.lock().await;
            let svc = self.0.service.clone();
            let port = report.as_ref().map(|r| r.port);
            let action = if port.is_some() { "report" } else { "withdraw" };
            let key = id.clone();
            let mut call = tokio::spawn(async move {
                match port {
                    Some(p) => svc.report(&key, p).await,
                    None => svc.withdraw(&key).await,
                }
            });
            let err = match tokio::time::timeout(Duration::from_secs(5), &mut call).await {
                Ok(Ok(Ok(()))) => {
                    if let Some(r) = report {
                        r.delivered.store(true, SeqCst);
                    }
                    return;
                }
                Ok(Ok(Err(e))) => e,
                Ok(Err(e)) => e.to_string(),
                Err(_) => {
                    let this = self.clone();
                    tokio::spawn(async move {
                        if !matches!(call.await, Ok(Ok(()))) {
                            return;
                        }
                        if let Some(r) = &report {
                            r.delivered.store(true, SeqCst);
                        }
                        let current = this.0.reports.lock().unwrap().get(&id).cloned();
                        let same = match (&report, &current) {
                            (None, None) => true,
                            (Some(r), Some(c)) => Arc::ptr_eq(r, c),
                            _ => false,
                        };
                        if !same {
                            this.send(id, current).await;
                        }
                    });
                    format!("Host {action} timed out.")
                }
            };
            self.0.rt.logger().warn(
                [("error".into(), json!(err))].into_iter().collect(),
                Some(&format!("Browser live-view {action} failed")),
            );
        })
    }
}
