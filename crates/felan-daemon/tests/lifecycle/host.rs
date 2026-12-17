use async_trait::async_trait;
use felan_daemon::{
    Error, Result,
    admission::OrderedAdmission,
    host_config::DAEMON_VERSION,
    ipc::{LocalConnection, readiness_response},
    lifecycle::*,
    ownership::DaemonOwnership,
    provider::{HostServices, ServicePort},
};
use felan_models::CancellationToken;
use serde_json::Value;
use std::sync::{Arc, Mutex, OnceLock};

#[derive(Default)]
pub struct FixtureHost {
    pub owner: OnceLock<DaemonOwnership>,
    pub events: Mutex<Vec<&'static str>>,
    pub activity: Mutex<Activity>,
}
impl FixtureHost {
    fn event(&self, name: &'static str) {
        self.events.lock().unwrap().push(name);
    }
}
struct Maintenance;
#[async_trait]
impl ServicePort for Maintenance {
    async fn call(&self, _: &str, _: Value, _: CancellationToken) -> Result<Value> {
        Err(Error::new(
            "unavailable",
            "Host maintenance is unavailable.",
        ))
    }
}
#[async_trait]
impl DaemonWork for FixtureHost {
    fn maintenance(&self) -> Arc<dyn ServicePort> {
        Arc::new(Maintenance)
    }
    async fn create_registry_and_broker(&self, i: RegistryInputs) -> Result<()> {
        let mut store = i.store.lock().unwrap();
        if store.needs_recovery() {
            let held = store.held_runs()?;
            store.recover(&held)?;
            store.clear_held_runs()?;
        }
        self.owner.set(i.owner).ok().unwrap();
        self.event("registry");
        Ok(())
    }
    async fn bind_host_services(&self, i: HostServices) -> Result<()> {
        assert_eq!(i.request.runtime.cwd(), i.request.agent_dir);
        let snapshot = i
            .configuration
            .call(
                "get",
                serde_json::json!({"scope":"global"}),
                CancellationToken::new(),
            )
            .await?;
        assert_eq!(
            snapshot["values"]["extensionConfig"]["backgroundBash"]["foregroundTimeoutSeconds"],
            120
        );
        self.event("setup");
        Ok(())
    }
    async fn connection(&self, c: LocalConnection, lc: HostLifecycle, admission: OrderedAdmission) {
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
        let owner = self.owner.get().unwrap();
        let mut io = BufReader::new(c);
        let mut line = String::new();
        if io.read_line(&mut line).await.is_err() {
            return;
        }
        let Ok(input) = felan_json::parse(&line) else {
            return;
        };
        let management = input.get("control").is_none();
        let result = if management {
            let Ok(command) = admission.submit(&input, "fixture", Some(lc.handler()), None) else {
                return;
            };
            command.await
        } else {
            let Ok(req) = felan_protocol::wire::parse_control_request(&input) else {
                return;
            };
            let Ok(expected) = serde_json::from_value(req["params"]["expected"].clone()) else {
                return;
            };
            if owner
                .target()
                .assert_identity(&expected, owner.identity())
                .is_err()
            {
                return;
            }
            readiness_response(owner, DAEMON_VERSION, req["id"].as_str().unwrap())
        };
        if let Ok(value) = result {
            io.write_all(&felan_protocol::encode_frame(&value).unwrap())
                .await
                .unwrap();
            if management {
                lc.after_response(
                    input["id"].as_str().unwrap(),
                    value["outcome"] == "accepted",
                );
            }
        }
    }
    fn begin_drain(&self) -> Result<()> {
        self.event("beginDrain");
        Ok(())
    }
    fn hold_admission(&self) -> Result<()> {
        self.event("holdAdmission");
        Ok(())
    }
    fn end_drain(&self) -> Result<()> {
        self.event("endDrain");
        Ok(())
    }
    async fn activity(&self) -> Result<Activity> {
        Ok(*self.activity.lock().unwrap())
    }
    fn fenced(&self) -> bool {
        false
    }
    async fn drain_setup(&self) -> Result<()> {
        self.event("setup-drain");
        Ok(())
    }
    async fn drain_broker(&self, _: bool) -> Result<()> {
        self.event("broker-drain");
        Ok(())
    }
    async fn wait_for_drain(&self, _: CancellationToken) -> Result<()> {
        self.event("drain-wait");
        Ok(())
    }
    async fn shutdown_registry(&self, _: bool) -> Result<()> {
        self.event("shutdown");
        Ok(())
    }
    fn seal_commands(&self) {
        self.event("seal");
    }
    async fn settle_commands(&self) -> Result<()> {
        self.event("commands");
        Ok(())
    }
    async fn dispose_sessions(&self) -> Result<()> {
        self.event("sessions");
        Ok(())
    }
    async fn evict_idle(&self) -> Result<()> {
        Ok(())
    }
    async fn settle_early_evictions(&self) -> Result<()> {
        Ok(())
    }
    async fn warm_legacy(&self, _: CancellationToken) -> Result<()> {
        Ok(())
    }
    async fn restore_recovered(&self) -> Result<()> {
        Ok(())
    }
    async fn ownership_lost(&self) {}
}
