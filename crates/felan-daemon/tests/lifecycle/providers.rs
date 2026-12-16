use super::{host::FixtureHost, node, repo};
use crate::{
    Error, Result,
    host_config::{HostConfig, HostManager},
    lifecycle::{DaemonWork, Mode},
    provider::*,
    supervisor::{BoundedDaemonLogs, LogStream},
    test_support::isolated,
};
use async_trait::async_trait;
use serde_json::{Value, json};
use std::{
    fs,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};
struct Fake {
    row: Value,
    events: Arc<Mutex<Vec<Value>>>,
    failed: AtomicBool,
}
impl Fake {
    fn event(&self, op: &str) -> Result<()> {
        self.events
            .lock()
            .unwrap()
            .push(json!([self.row["id"], op]));
        if self.row["fails"] == op && !self.failed.swap(true, Ordering::SeqCst) {
            return Err(Error::new("unavailable", format!("{op} failed")));
        }
        Ok(())
    }
}
#[async_trait]
impl ProviderHooks for Arc<Fake> {
    async fn activate(&self) -> Result<()> {
        self.event("activate")
    }
    async fn settle(&self, _: Mode) -> Result<()> {
        self.event("settle")
    }
    async fn dispose(&self) -> Result<()> {
        self.event("dispose")
    }
}
struct Factory(Arc<Fake>);
#[async_trait]
impl ProviderFactory for Factory {
    fn declaration(&self) -> Declaration {
        let d = &self.0.row;
        let list = |k: &str| {
            d[k].as_array()
                .unwrap()
                .iter()
                .map(|k| k.as_str().unwrap().into())
                .collect()
        };
        Declaration {
            scope: if d["scope"] == "daemon" {
                ProviderScope::Daemon
            } else {
                ProviderScope::Session
            },
            provides: list("provides"),
            requires: list("requires"),
            optional: list("optional"),
            options: None,
        }
    }
    async fn create(&self, c: CreateContext) -> Result<Instance> {
        self.0.event("create")?;
        let d = self.declaration();
        for k in &d.requires {
            assert!(c.dependencies.contains_key(k));
        }
        let implementations = if self.0.row["omit"] == true {
            Services::new()
        } else {
            d.provides
                .into_iter()
                .map(|k| (k, Service::Data(FixtureHost::default().maintenance())))
                .collect()
        };
        Ok(Instance {
            implementations,
            hooks: Box::new(self.0.clone()),
            inline_extensions: vec![],
        })
    }
}
#[tokio::test]
#[cfg_attr(not(feature = "migration"), ignore = "needs the TypeScript original")]
async fn graph_scope_hooks_and_log_bytes() {
    let Some(f) = isolated("lifecycle::tests::providers::graph_scope_hooks_and_log_bytes") else {
        return;
    };
    if !repo()
        .join("original/apps/daemon/dist/daemon/provider-loader.js")
        .exists()
    {
        eprintln!("Skipping reference comparison: built TypeScript daemon is absent.");
        return;
    }
    let Some(out) = node("loader_oracle.mjs", &[&repo(), &f.0]) else {
        return;
    };
    let oracle = felan_json::parse(std::str::from_utf8(&out).unwrap()).unwrap();
    for case in oracle["rows"].as_array().unwrap() {
        let events = Arc::new(Mutex::new(Vec::new()));
        let mut manager = HostManager {
            package: "test-manager".into(),
            version: "1".into(),
            default_config: None,
            reported_config_digest: Default::default(),
            exports: Default::default(),
            reported_digest: Default::default(),
        };
        let mut factories = Factories::new();
        let mut services = Vec::new();
        for row in case["modules"].as_array().unwrap() {
            let spec = row["id"].as_str().unwrap();
            manager
                .exports
                .insert(spec.into(), format!("file:///test/{spec}.js"));
            factories.insert(
                spec.into(),
                Arc::new(Factory(Arc::new(Fake {
                    row: row.clone(),
                    events: events.clone(),
                    failed: Default::default(),
                }))),
            );
            services.push(json!({"id":spec,"major":1,"use":spec}));
        }
        let cfg =
            HostConfig::parse(&json!({"version":1,"services":services,"extensions":[]})).unwrap();
        let mut errors = Vec::new();
        match ProviderPlan::resolve(&cfg, &manager, &factories, &[]) {
            Err(e) => errors.push(e.message),
            Ok(plan) => {
                let p = LoadedProviders::new(plan, FixtureHost::default().maintenance());
                if let Err(e) = p.create().await {
                    errors.push(e.message);
                    p.dispose().await.unwrap();
                } else {
                    for op in [
                        "activate", "activate", "settle", "settle", "dispose", "dispose",
                    ] {
                        let r = match op {
                            "activate" => p.activate().await,
                            "settle" => p.settle(Mode::Drain).await,
                            _ => p.dispose().await,
                        };
                        if let Err(e) = r {
                            errors.push(e.message);
                        }
                    }
                }
            }
        }
        assert_eq!(json!(errors), case["errors"], "{case}");
        assert_eq!(json!(*events.lock().unwrap()), case["events"], "{case}");
    }
    let owner = f.owner().unwrap();
    let stdout = owner.target().runtime_directory().join("stdout.log");
    fs::copy(f.0.join("stdout.log"), &stdout).unwrap();
    fs::write(&stdout, "start".repeat(50)).unwrap();
    let mut sink = BoundedDaemonLogs::open(owner.clone(), 128).unwrap();
    assert_eq!(sink.read(LogStream::Stdout).unwrap(), oracle["initial"]);
    for line in oracle["lines"].as_array().unwrap() {
        sink.write(LogStream::Stdout, line.as_str().unwrap())
            .unwrap();
    }
    assert_eq!(sink.read(LogStream::Stdout).unwrap(), oracle["tail"]);
    sink.close();
    assert_eq!(hex::encode(fs::read(stdout).unwrap()), oracle["bytes"]);
    owner.release().unwrap();
}
#[derive(Default)]
struct TestSecrets(Mutex<Option<String>>);
#[async_trait]
impl SecretStorage for TestSecrets {
    async fn read(
        &self,
        _: &str,
        _: &str,
        _: felan_models::CancellationToken,
    ) -> Result<Option<String>> {
        Ok(self.0.lock().unwrap().clone())
    }
    async fn write(
        &self,
        _: &str,
        _: &str,
        value: String,
        _: felan_models::CancellationToken,
    ) -> Result<()> {
        *self.0.lock().unwrap() = Some(value);
        Ok(())
    }
    async fn remove(&self, _: &str, _: &str, _: felan_models::CancellationToken) -> Result<()> {
        self.0.lock().unwrap().take();
        Ok(())
    }
}
#[tokio::test]
#[cfg_attr(not(feature = "migration"), ignore = "needs the TypeScript original")]
async fn m1_session_scope_matches_local_providers() {
    let Some(f) = isolated("lifecycle::tests::providers::m1_session_scope_matches_local_providers")
    else {
        return;
    };
    if !repo()
        .join("original/apps/felan/dist/providers/session-runtime.js")
        .exists()
    {
        eprintln!("Skipping reference comparison: built TypeScript session runtime is absent.");
        return;
    }
    let target = f.input();
    let Some(out) = node("session_oracle.mjs", &[&repo(), &target.directory]) else {
        return;
    };
    let oracle = felan_json::parse(std::str::from_utf8(&out).unwrap()).unwrap();
    let owner = f.owner().unwrap();
    let opt = super::options(f.coord());
    let agent = owner.target().agent_dir();
    let host =
        crate::host_config::load_host_config(agent, Some(&super::host_json()), None).unwrap();
    let plan = ProviderPlan::resolve(
        &host.config,
        &opt.manager,
        &opt.factories,
        &[RUNTIME, SESSION_RUNTIME],
    )
    .unwrap();
    let p = LoadedProviders::new(plan, FixtureHost::default().maintenance());
    p.create().await.unwrap();
    let services = p.services().await;
    let Service::SessionRuntime(r) = &services[SESSION_RUNTIME] else {
        panic!("missing session runtime")
    };
    let packages = M1_EXTENSIONS.map(String::from);
    let defs = r.configuration(&packages).unwrap();
    assert_eq!(json!(defs), oracle["defs"]);
    let model = r.create_model_runtime(agent).unwrap();
    let home = f.0.join("home");
    let e = r
        .resolve_environment(EnvironmentRequest {
            cwd: target.directory.join("work"),
            agent_dir: agent.into(),
            home_dir: home.clone(),
            session_dir: None,
        })
        .unwrap();
    assert_eq!(json!(e.writable_roots), oracle["env"]["writableRoots"]);
    let prepared = r
        .prepare(SessionCompositionRequest {
            environment: e,
            root_id: "a b/+id".into(),
            parent_id: None,
            packages: packages.into(),
            overrides: oracle["overrides"].as_array().unwrap().clone(),
            model: None,
            thinking_level: None,
        })
        .await
        .unwrap();
    assert_eq!(prepared.extension_configs, oracle["config"]);
    assert_eq!(
        json!(prepared.approval_exempt_tools),
        oracle["policy"]["approvalExemptTools"]
    );
    assert_eq!(
        json!(prepared.trusted_inline_paths),
        oracle["policy"]["trustedInlinePaths"]
    );
    assert_eq!(json!(prepared.packages), oracle["extensions"]);
    assert_eq!(json!(prepared.diagnostics), oracle["diagnostics"]);
    assert_eq!(json!(prepared.append_system_prompt), oracle["append"]);
    assert_eq!(json!(prepared.skill_paths), oracle["skills"]);
    assert_eq!(
        json!(
            prepared
                .runtime
                .storage(felan_runtime::StorageScope::Session)
                .root()
        ),
        oracle["sessionRoot"]
    );
    assert_eq!(json!(prepared.dynamic_thinking), oracle["dynamic"]);
    let host = r
        .create_host_services(HostServicesRequest {
            dependency_installs: felan_protocol::DependencyInstalls::Deny,
            agent_dir: agent.into(),
            home_dir: home,
            runtime: prepared.runtime.clone(),
            owner: Arc::new(owner.clone()),
            target: owner.target().clone(),
            models: model.clone(),
            definitions: defs,
        })
        .unwrap();
    assert_eq!(
        host.configuration
            .call("get", json!({"scope":"global"}), Default::default())
            .await
            .unwrap(),
        oracle["snapshot"]
    );
    p.activate().await.unwrap();
    let inputs = SessionInputs {
        session_id: "scope".into(),
        root_id: "scope".into(),
        runtime: prepared.runtime,
        models: model,
        session_models: Default::default(),
        image_models: prepared.image_models,
        ports: ["felan.sessions@1", "felan.browser.authorization@1"]
            .into_iter()
            .map(|k| (k.into(), FixtureHost::default().maintenance()))
            .collect(),
        secrets: Some(Arc::new(SecretBackend::new(Arc::new(
            TestSecrets::default(),
        )))),
        allowed_models: None,
        update_extension_config: None,
    };
    let (id, scope) = p.open_session(inputs).await.unwrap();
    assert!(p.dispose().await.is_err());
    let mut scope = scope.lock().await;
    scope.activate().await.unwrap();
    let Service::Data(secrets) = &scope.services()["felan.secrets@1"] else {
        panic!("missing secrets")
    };
    for (a, expected) in oracle["attempts"]
        .as_array()
        .unwrap()
        .iter()
        .zip(oracle["responses"].as_array().unwrap())
    {
        let v = match secrets
            .call(a[0].as_str().unwrap(), a[1].clone(), Default::default())
            .await
        {
            Err(e) => json!({"error":e.code,"message":e.message}),
            Ok(v) if v.is_null() => v,
            Ok(v) => json!({"value":v["value"],"length":v["version"].as_str().unwrap().len()}),
        };
        assert_eq!(&v, expected);
    }
    drop(scope);
    p.settle(Mode::Drain).await.unwrap();
    p.close_session(id).await.unwrap();
    p.dispose().await.unwrap();
    owner.release().unwrap();
}
