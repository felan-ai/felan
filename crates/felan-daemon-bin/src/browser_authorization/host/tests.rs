use super::*;
use felan_ext_browser::attachment::AttachmentResult;
use serde_json::{Value, json};
use std::sync::{
    Mutex,
    atomic::{AtomicUsize, Ordering},
};

struct Fake {
    options: Value,
    events: Mutex<Vec<String>>,
    signal: CancellationToken,
    inspections: AtomicUsize,
}

impl Fake {
    fn step(&self, name: &str) -> Result<(), ()> {
        self.events.lock().unwrap().push(name.into());
        if self.options["cancel"] == name {
            self.signal.cancel();
        }
        if self.options["fail"] == name {
            Err(())
        } else {
            Ok(())
        }
    }
}

struct FakeLease {
    fake: Arc<Fake>,
    connection: Connection,
    signal: CancellationToken,
}

#[async_trait]
impl Lease for FakeLease {
    fn signal(&self) -> CancellationToken {
        self.signal.clone()
    }
    async fn close(&self) -> Result<(), String> {
        self.fake
            .step("close")
            .map_err(|()| "private fixture error".to_owned())?;
        self.signal.cancel();
        Ok(())
    }
}

impl ApprovalLease for FakeLease {
    fn connected(&self) -> bool {
        self.fake.options["disconnected"] != true
    }
    fn connection(&self) -> &Connection {
        &self.connection
    }
}

#[async_trait]
impl HostIo for Arc<Fake> {
    async fn consent(
        &self,
        origin: &str,
        reason: &str,
        signal: &CancellationToken,
    ) -> Result<Option<Consent>, ()> {
        assert_eq!(origin, "https://example.com");
        assert_eq!(reason, "Read the account report.");
        self.step("consent")?;
        assert_eq!(signal.is_cancelled(), self.signal.is_cancelled());
        Ok(match self.options["choice"].as_str() {
            Some("deny") => None,
            Some("always") => Some(Consent::Always),
            _ => Some(Consent::Once),
        })
    }

    async fn open_setup(&self, path: &Path, _: &CancellationToken) -> Result<bool, ()> {
        assert_eq!(path, Path::new("/Applications/Google Chrome.app"));
        self.step("open")?;
        if self.options["setup"] == false {
            return Ok(false);
        }
        self.step("opener")?;
        Ok(true)
    }

    async fn ready(&self, _: &CancellationToken) -> Result<bool, ()> {
        self.step("ready")?;
        Ok(self.options["ready"] != false)
    }

    async fn inspect(&self, _: &CancellationToken) -> Result<Preflight, ()> {
        let count = self.inspections.fetch_add(1, Ordering::Relaxed) + 1;
        self.step(&format!("inspect{count}"))?;
        if (count == 1 && self.options["disabled"] == true) || self.options["stillDisabled"] == true
        {
            return Ok(Preflight::Disabled(
                123,
                "/Applications/Google Chrome.app".into(),
            ));
        }
        if self.options["unavailable"] == true {
            return Ok(Preflight::Unavailable("Enabled but unavailable."));
        }
        let pid = if self.options["replaced"] == true {
            456
        } else {
            123
        };
        Ok(Preflight::Ready(
            pid,
            Connection {
                port: 4141,
                web_socket_path: "/devtools/browser".into(),
            },
        ))
    }

    async fn lease(
        &self,
        connection: Connection,
        _: &CancellationToken,
    ) -> Result<Arc<dyn ApprovalLease>, ()> {
        assert_eq!(connection.port, 4141);
        assert_eq!(connection.web_socket_path, "/devtools/browser");
        self.step("lease")?;
        let signal = CancellationToken::new();
        if self.options["terminated"] == true {
            signal.cancel();
        }
        Ok(Arc::new(FakeLease {
            fake: self.clone(),
            signal,
            connection: Connection {
                port: 4242,
                web_socket_path: "/felan-browser/fake".into(),
            },
        }))
    }

    async fn persist(&self) -> Result<(), ()> {
        self.step("persist")
    }
    fn status(&self, text: Option<&str>) -> Result<(), ()> {
        self.step(text.unwrap_or("clear"))
    }
    fn notify(&self, severity: UiStatusSeverity, text: &str) -> Result<(), ()> {
        self.step(&format!("{}: {text}", severity.as_str()))
    }
}

async fn compare(cases: &[&str]) {
    let source = felan_json::parse(include_str!("../reference.json")).unwrap();
    for &name in cases {
        let reference = &source["cases"][name];
        let fake = Arc::new(Fake {
            options: reference["options"].clone(),
            events: Mutex::default(),
            signal: CancellationToken::new(),
            inspections: AtomicUsize::new(0),
        });
        if fake.options["cancel"] == "before" {
            fake.signal.cancel();
        }
        let request = Request {
            origin: "https://example.com".into(),
            reason: "Read the account report.".into(),
            authorization_policy: fake.options["policy"].as_str().unwrap_or("ask").into(),
            context: Default::default(),
            signal: fake.signal.clone(),
            attach: Arc::new({
                let fake = fake.clone();
                move |connection, lease| {
                    let fake = fake.clone();
                    Box::pin(async move {
                        assert_eq!(connection.port, 4242);
                        assert_eq!(connection.web_socket_path, "/felan-browser/fake");
                        assert_eq!(
                            lease.unwrap().signal().is_cancelled(),
                            fake.options["terminated"] == true
                        );
                        fake.step("attach").unwrap();
                        AttachmentResult {
                            ready: fake.options["rejected"] != true,
                            reason: fake.options["attachReason"].as_str().map(str::to_owned),
                        }
                    })
                }
            }),
        };
        let host = (fake.options["presentation"] != false).then_some(&fake as &dyn HostIo);
        let result = authorize(&request, fake.options["local"] != false, host).await;
        let actual = match result {
            Ok(Outcome::Authorized) => json!({"status":"authorized"}),
            Ok(Outcome::Cancelled(None)) => json!({"status":"cancelled"}),
            Ok(Outcome::Cancelled(Some(message))) => {
                json!({"status":"cancelled","message":message})
            }
            Ok(Outcome::Unavailable(message)) => json!({"status":"unavailable","message":message}),
            Err(error) => json!({"error":error}),
        };
        assert_eq!(actual, reference["outcome"], "{name}");
        assert_eq!(
            json!(*fake.events.lock().unwrap()),
            reference["events"],
            "{name}"
        );
    }
}

#[tokio::test]
async fn ask_one_time_always_and_decline_match_reference() {
    compare(&["once", "always", "deny", "persistFailed"]).await;
}

#[tokio::test]
async fn always_allow_policy_skips_consent() {
    compare(&["policy"]).await;
}

#[tokio::test]
async fn disabled_setup_rechecks_and_rejects_replaced_chrome() {
    compare(&[
        "enabledAfterSetup",
        "setupDeclined",
        "readyDeclined",
        "stillDisabled",
        "replaced",
        "unavailableAfterSetup",
    ])
    .await;
}

#[tokio::test]
async fn unavailable_skips_discovery_or_connection_as_appropriate() {
    compare(&[
        "noPresentation",
        "nonLocal",
        "unavailable",
        "privateException",
    ])
    .await;
}

#[tokio::test]
async fn rejected_unconnected_or_revoked_lease_is_closed() {
    compare(&[
        "rejected",
        "rejectedWithReason",
        "disconnected",
        "terminated",
    ])
    .await;
}

#[tokio::test]
async fn cancellation_at_each_await_matches_reference() {
    compare(&[
        "cancelBefore",
        "cancelConsent",
        "cancelPersist",
        "cancelInspect",
        "cancelOpen",
        "cancelOpener",
        "cancelReady",
        "cancelReinspect",
        "cancelLease",
        "cancelAttach",
        "cancelClose",
    ])
    .await;
}

#[tokio::test]
async fn cleanup_failure_is_sanitized_and_status_always_clears() {
    compare(&["cleanupFailed", "clearFailed"]).await;
}
