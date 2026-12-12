use super::{Job, Manager, access_settings, cancellable::CancellableRuntime, clean, fail, text};
use crate::{Error, Result, admission::redact_diagnostic, commands::reject};
use async_trait::async_trait;
use felan_extension::services::InstallResult;
use felan_models::CancellationToken;
use felan_protocol::DependencyInstalls;
pub use felan_protocol::DependencyTiming;
use felan_runtime::AgentRuntime;
use indexmap::IndexMap;
use serde_json::{Value, json};
use std::sync::{Arc, LazyLock, Mutex};
use tokio::sync::watch;

#[async_trait]
pub trait SetupDependencies: Send + Sync {
    fn list(&self) -> &[SetupDependency];
    async fn check(
        &self,
        id: &str,
        runtime: &Arc<dyn AgentRuntime>,
        settings: &Value,
    ) -> Result<Value>;
    async fn additional_model_provider_ready(
        &self,
        _runtime: &dyn AgentRuntime,
        _settings: &Value,
    ) -> bool {
        false
    }
    async fn install(
        &self,
        id: &str,
        runtime: &Arc<dyn AgentRuntime>,
        signal: CancellationToken,
        report: &(dyn for<'a> Fn(&'a str) + Send + Sync),
    ) -> Result<Option<String>>;
}

pub struct SetupDependency {
    pub id: &'static str,
    pub extension: &'static str,
    pub label: &'static str,
    pub description: &'static str,
    pub installable: bool,
    pub purpose: &'static str,
    pub timing: Option<DependencyTiming>,
    pub provides_models: bool,
}

const UPDATED: &str = "New sessions or an explicit reload pick up changes.";
const UNAVAILABLE: &str = "Dependency installation is unavailable.";

fn cancelled() -> InstallResult {
    InstallResult::Cancelled("Dependency installation was cancelled.".into())
}

fn unavailable(message: &str) -> InstallResult {
    InstallResult::Unavailable(message.into())
}

pub(in crate::provider::local) fn result_value(result: InstallResult) -> Value {
    match result {
        InstallResult::Installed => json!({"status":"installed"}),
        InstallResult::Cancelled(message) => json!({"status":"cancelled","message":message}),
        InstallResult::Unavailable(message) => json!({"status":"unavailable","message":message}),
    }
}

fn dependency_text(value: &str, bytes: usize) -> String {
    let value = clean(value, 8192).replace(['\u{2028}', '\u{2029}'], " ");
    let value = redact_diagnostic(&value);
    let text = value.trim_matches(|c: char| c.is_whitespace() || c == '\u{feff}');
    text[..text.floor_char_boundary(bytes.min(text.len()))].into()
}

fn dependency_message(value: &str) -> String {
    static SENTENCES: LazyLock<regex::Regex> =
        LazyLock::new(|| regex::Regex::new(r"[.!?]+\s+").unwrap());
    let value = dependency_text(value, 4095);
    let mut message = SENTENCES.replace_all(&value, "; ").into_owned();
    if message.is_empty() {
        message = "The installed dependency is unavailable".into();
    }
    if !message.ends_with(['.', '!', '?']) {
        message.push('.');
    }
    message
}

#[derive(Clone)]
pub(super) enum Failure {
    Denied,
    Installer(String),
}

impl Failure {
    fn message(&self) -> &str {
        match self {
            Self::Denied => "Dependency installation was not approved.",
            Self::Installer(message) => message,
        }
    }

    fn result(&self) -> InstallResult {
        match self {
            Self::Denied => InstallResult::Cancelled(self.message().into()),
            Self::Installer(message) => InstallResult::Unavailable(message.clone()),
        }
    }
}

#[derive(Clone)]
enum Update {
    Pending,
    Progress(String),
    Finished(InstallResult),
}

pub(super) struct ActiveInstall {
    pub(super) signal: CancellationToken,
    explicit: CancellationToken,
    update: watch::Sender<Update>,
}

impl ActiveInstall {
    fn new() -> Self {
        Self {
            signal: CancellationToken::new(),
            explicit: CancellationToken::new(),
            update: watch::channel(Update::Pending).0,
        }
    }

    async fn result(&self, signal: &CancellationToken, report: impl Fn(&str)) -> InstallResult {
        let mut updates = self.update.subscribe();
        loop {
            if signal.is_cancelled() {
                return cancelled();
            }
            match &*updates.borrow_and_update() {
                Update::Pending => (),
                Update::Progress(message) => report(message),
                Update::Finished(result) => return result.clone(),
            }
            tokio::select! {
                biased;
                _ = signal.cancelled() => return cancelled(),
                _ = updates.changed() => (),
            }
        }
    }

    pub(super) async fn wait(&self) {
        self.result(&CancellationToken::new(), |_| ()).await;
    }
}

impl Manager {
    pub(super) fn dependency_list(&self) -> &[SetupDependency] {
        self.options
            .dependencies
            .as_ref()
            .map_or(&[], |host| host.list())
    }

    pub(super) fn find_dependency(&self, id: &str) -> Option<&SetupDependency> {
        self.dependency_list().iter().find(|dep| dep.id == id)
    }

    pub(super) async fn inspect(&self, dep: &SetupDependency, settings: &Value) -> Result<Value> {
        self.inspect_with(dep, &self.input.runtime, settings).await
    }

    async fn inspect_with(
        &self,
        dep: &SetupDependency,
        runtime: &Arc<dyn AgentRuntime>,
        settings: &Value,
    ) -> Result<Value> {
        let host = self
            .options
            .dependencies
            .as_ref()
            .ok_or_else(|| fail("Unknown dependency."))?;
        host.check(dep.id, runtime, settings).await
    }

    pub(super) async fn dependency(
        &self,
        dep: &SetupDependency,
        settings: &Value,
        full: bool,
    ) -> Value {
        let status = self.inspect(dep, settings).await.unwrap_or_else(|_| json!({"available":false,"reason":"Dependency detection failed; inspect the local installation before retrying."}));
        let available = status["available"] == true;
        let enabled = enabled(dep, settings);
        let installable = enabled
            && dep.installable
            && self.input.dependency_installs != DependencyInstalls::Deny;
        let mut view = json!({"id":dep.id,"label":dep.label,"description":dep.description});
        if full {
            view["purpose"] = dep.purpose.into();
        }
        view["enabled"] = enabled.into();
        view["available"] = available.into();
        view["installable"] = installable.into();
        view["needsSetup"] = false.into();
        if full {
            let jobs = self.jobs.lock().unwrap();
            view["installing"] = jobs.installs.contains_key(dep.id).into();
            if let Some(timing) = dep.timing {
                view["timing"] = json!(timing);
            }
            if let Some(source) = status.get("source") {
                view["source"] = source.clone();
            }
            if let Some(failure) = jobs.failures.get(dep.id) {
                view["failure"] = failure.message().into();
            }
        }
        for (key, limit) in [("version", 128), ("reason", 4096)] {
            if let Some(value) = status[key].as_str() {
                view[key] = dependency_text(value, limit).into();
            }
        }
        view
    }

    pub(super) async fn start_installs(self: &Arc<Self>) {
        if self.input.dependency_installs != DependencyInstalls::Allow {
            return;
        }
        let Ok(settings) = access_settings(&self.input, None::<fn(&mut Value) -> Result<()>>).await
        else {
            return;
        };
        for dep in self.dependency_list() {
            if dep.installable
                && dep.timing == Some(DependencyTiming::Start)
                && enabled(dep, &settings)
            {
                let _ = self.start_install(dep.id, false);
            }
        }
    }

    fn start_install(
        self: &Arc<Self>,
        id: &'static str,
        explicit: bool,
    ) -> Result<Arc<ActiveInstall>> {
        self.input.owner.assert_current()?;
        let mut jobs = self.jobs.lock().unwrap();
        if jobs.draining {
            return Err(reject("unavailable"));
        }
        if explicit {
            jobs.failures.shift_remove(id);
        }
        if let Some(active) = jobs.installs.get(id) {
            if explicit {
                active.explicit.cancel();
            }
            return Ok(active.clone());
        }
        let active = Arc::new(ActiveInstall::new());
        if explicit {
            active.explicit.cancel();
        }
        jobs.installs.insert(id, active.clone());
        let manager = self.clone();
        let work = active.clone();
        tokio::spawn(async move {
            let result = manager.run_install(id, &work).await;
            let mut jobs = manager.jobs.lock().unwrap();
            let result = if work.signal.is_cancelled() {
                cancelled()
            } else {
                match result {
                    Ok(result) => result,
                    Err(failure) => {
                        let result = failure.result();
                        jobs.failures.insert(id, failure);
                        result
                    }
                }
            };
            jobs.installs.shift_remove(id);
            work.update.send_replace(Update::Finished(result));
        });
        Ok(active)
    }

    pub(super) async fn request_dependency(
        self: &Arc<Self>,
        id: &str,
        explicit: bool,
        signal: &CancellationToken,
        report: impl Fn(&str),
    ) -> InstallResult {
        if signal.is_cancelled() {
            return cancelled();
        }
        let Some(dep) = self.find_dependency(id) else {
            return unavailable("Unknown runtime dependency.");
        };
        let Ok(active) = self.start_install(dep.id, explicit) else {
            return unavailable(UNAVAILABLE);
        };
        active.result(signal, report).await
    }

    async fn run_install(
        &self,
        id: &'static str,
        active: &ActiveInstall,
    ) -> std::result::Result<InstallResult, Failure> {
        let Some((host, dep)) = self
            .options
            .dependencies
            .as_ref()
            .zip(self.find_dependency(id))
        else {
            return Ok(unavailable("Unknown runtime dependency."));
        };
        let settings = || access_settings(&self.input, None::<fn(&mut Value) -> Result<()>>);
        let runtime = CancellableRuntime::wrap(self.input.runtime.clone(), active.signal.clone());
        let Ok(mut current) = settings().await else {
            return Ok(unavailable("Local dependency setup is unavailable."));
        };
        if active.signal.is_cancelled() {
            return Ok(cancelled());
        }
        if !enabled(dep, &current) {
            return Ok(unavailable("The extension is disabled."));
        }
        if self
            .inspect_with(dep, &runtime, &current)
            .await
            .is_ok_and(|status| status["available"] == true)
        {
            return Ok(InstallResult::Installed);
        }
        if !dep.installable {
            return Ok(unavailable(
                "No managed installer is available for this dependency.",
            ));
        }
        if self.input.dependency_installs == DependencyInstalls::Deny {
            return Ok(unavailable("Host policy denies dependency installation."));
        }
        if let Some(failure) = self.jobs.lock().unwrap().failures.get(id) {
            return Ok(failure.result());
        }
        if self.input.dependency_installs == DependencyInstalls::Ask
            && !active.explicit.is_cancelled()
        {
            let approval = if let Some(approve) = self.approve_dependency.get() {
                let question = json!({"kind":"dependency","dependency":id,"message":format!("{}: {}", dep.label, dep.description)});
                let signal = active.signal.child_token();
                let mut answer = approve(question, signal.clone());
                tokio::select! {
                    biased;
                    _ = active.explicit.cancelled() => {
                        signal.cancel();
                        answer.await;
                        None
                    }
                    answer = &mut answer => answer,
                }
            } else {
                None
            };
            if active.signal.is_cancelled() {
                return Ok(cancelled());
            }
            if !active.explicit.is_cancelled() {
                match approval {
                    Some(true) => (),
                    Some(false) => return Err(Failure::Denied),
                    None => {
                        return Ok(unavailable(
                            "Dependency installation requires a local console.",
                        ));
                    }
                }
            }
            let Ok(latest) = settings().await else {
                return Ok(unavailable("Local dependency setup is unavailable."));
            };
            if !enabled(dep, &latest) {
                return Ok(unavailable("The extension is disabled."));
            }
            current = latest;
        }
        if active.signal.is_cancelled() {
            return Ok(cancelled());
        }
        if self.input.owner.assert_current().is_err() {
            return Ok(unavailable("Local dependency setup is unavailable."));
        }
        let report = |value: &str| {
            active
                .update
                .send_replace(Update::Progress(dependency_text(value, 4096)));
        };
        let install_reason = host
            .install(id, &runtime, active.signal.clone(), &report)
            .await
            .map_err(|error| Failure::Installer(dependency_message(&error.message)))?;
        if active.signal.is_cancelled() {
            return Ok(cancelled());
        }
        let status = self
            .inspect_with(dep, &runtime, &current)
            .await
            .map_err(|error| Failure::Installer(dependency_message(&error.message)))?;
        if status["available"] == true {
            return Ok(InstallResult::Installed);
        }
        let reason = install_reason
            .as_deref()
            .filter(|reason| !reason.trim().is_empty())
            .or_else(|| status["reason"].as_str())
            .unwrap_or("The installed dependency is unavailable.");
        Err(Failure::Installer(dependency_message(reason)))
    }

    pub(super) async fn install(self: &Arc<Self>, job: &Job, choices: &Value) -> Result<String> {
        let choices = choices
            .as_array()
            .ok_or_else(|| fail("Invalid dependency choices."))?;
        let lines = Mutex::new(IndexMap::<&str, String>::new());
        let results = futures::future::join_all(choices.iter().map(|choice| async {
            job.check()?;
            self.input.owner.assert_current()?;
            let dep = self
                .find_dependency(text(choice, "id")?)
                .ok_or_else(|| fail("Unknown dependency."))?;
            let action = text(choice, "action")?;
            let report = |status: &str| {
                if job.signal.is_cancelled() {
                    return;
                }
                let mut lines = lines.lock().unwrap();
                lines.insert(
                    dep.label,
                    format!("{}: {}", dep.label, dependency_text(status, 4096)),
                );
                job.info(render(&lines));
            };
            if action == "install" {
                report("Installing…");
                match self
                    .request_dependency(dep.id, true, &job.signal, report)
                    .await
                {
                    InstallResult::Installed => report("installed"),
                    InstallResult::Cancelled(message) | InstallResult::Unavailable(message) => {
                        report(&format!("failed: {message}"));
                        return Err(fail(message));
                    }
                }
            } else if action != "skip" {
                access_settings(
                    &self.input,
                    Some(|settings: &mut Value| {
                        job.check()?;
                        if settings
                            .get("builtinExtensions")
                            .is_some_and(|value| !value.is_object())
                        {
                            return Err(fail("builtinExtensions must be an object"));
                        }
                        settings["builtinExtensions"][dep.extension] = (action == "enable").into();
                        Ok(())
                    }),
                )
                .await?;
                report(if action == "enable" {
                    "enabled"
                } else {
                    "disabled"
                });
            }
            Ok(())
        }))
        .await;
        job.check()?;
        let lines = lines.into_inner().unwrap();
        if results.iter().any(Result::is_err) {
            return Err(Error::new(
                "dependency_failed",
                format!("{}\nReview failed items in /dependencies.", render(&lines)),
            ));
        }
        Ok(if lines.is_empty() {
            format!("Dependencies updated. {UPDATED}")
        } else {
            format!("{}\n{UPDATED}", render(&lines))
        })
    }
}

fn enabled(dep: &SetupDependency, settings: &Value) -> bool {
    settings["builtinExtensions"][dep.extension] != false
}

fn render(lines: &IndexMap<&str, String>) -> String {
    if lines.is_empty() {
        "Saving extension choices…".into()
    } else {
        lines
            .values()
            .map(String::as_str)
            .collect::<Vec<_>>()
            .join("\n")
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::provider::local::{
        LocalSetupOptions, ServicePort, models::LocalModels, setup::Setup,
    };
    use crate::{ownership::DaemonOwnership, provider::HostServicesRequest, target::DaemonTarget};
    use felan_runtime::{HostAgentRuntime, HostAgentRuntimeOptions};
    use std::{
        sync::atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst},
        time::Duration,
    };
    use tokio::sync::Notify;

    const ID: &str = "rtk";
    const DEPS: &[SetupDependency] = &[SetupDependency {
        id: ID,
        extension: "rtkOptimizer",
        label: "RTK",
        description: "Fixture installer",
        purpose: "Fixture",
        installable: true,
        timing: Some(DependencyTiming::Start),
        provides_models: false,
    }];

    #[derive(Default)]
    struct Fake {
        calls: AtomicUsize,
        available: AtomicBool,
        fail: AtomicBool,
        started: Notify,
        release: Notify,
    }

    #[async_trait]
    impl SetupDependencies for Fake {
        fn list(&self) -> &[SetupDependency] {
            DEPS
        }
        async fn check(&self, _: &str, _: &Arc<dyn AgentRuntime>, _: &Value) -> Result<Value> {
            Ok(json!({"available":self.available.load(SeqCst)}))
        }
        async fn install(
            &self,
            _: &str,
            _: &Arc<dyn AgentRuntime>,
            signal: CancellationToken,
            _: &(dyn for<'a> Fn(&'a str) + Send + Sync),
        ) -> Result<Option<String>> {
            self.calls.fetch_add(1, SeqCst);
            self.started.notify_one();
            tokio::select! {
                _ = signal.cancelled() => Err(fail("This operation was aborted")),
                _ = self.release.notified() => if self.fail.load(SeqCst) {
                    Err(fail("Download refused\nBearer fake-auth"))
                } else {
                    self.available.store(true, SeqCst);
                    Ok(None)
                },
            }
        }
    }

    fn setup(policy: DependencyInstalls) -> (tempfile::TempDir, Setup, Arc<Fake>) {
        let dir = tempfile::Builder::new()
            .permissions(std::os::unix::fs::PermissionsExt::from_mode(0o700))
            .tempdir_in("/tmp")
            .unwrap();
        let root = dir.path().canonicalize().unwrap();
        let runtime_dir = root.join("runtime");
        let target = DaemonTarget {
            kind: Default::default(),
            directory: runtime_dir.clone(),
            namespace_id: "setup-tests".into(),
            store_roots: Some(vec![runtime_dir]),
        };
        let owner = DaemonOwnership::acquire(&target, &root.join("coordinator")).unwrap();
        let agent_dir = owner.target().agent_dir().to_owned();
        let runtime: Arc<dyn AgentRuntime> = Arc::new(
            HostAgentRuntime::new(
                &agent_dir,
                HostAgentRuntimeOptions::new(
                    agent_dir.join("storage/setup"),
                    agent_dir.join("storage/agent"),
                ),
            )
            .unwrap(),
        );
        let models =
            LocalModels::load(&agent_dir, runtime.clone(), None, Default::default()).unwrap();
        let fake = Arc::new(Fake::default());
        let setup = Setup::new(
            Arc::new(HostServicesRequest {
                target: owner.target().clone(),
                owner: Arc::new(owner),
                agent_dir,
                home_dir: root,
                models: Arc::new(models.clone()),
                runtime,
                definitions: vec![],
                dependency_installs: policy,
            }),
            models,
            LocalSetupOptions {
                dependencies: Some(fake.clone()),
                ..Default::default()
            },
        );
        (dir, setup, fake)
    }

    async fn call(setup: &Setup, method: &str, token: CancellationToken) -> Value {
        setup.call(method, json!({"id":ID}), token).await.unwrap()
    }

    #[tokio::test]
    async fn startup_explicit_and_first_use_share_work_when_one_waiter_cancels() {
        tokio::time::timeout(Duration::from_secs(8), async {
            let (_dir, setup, fake) = setup(DependencyInstalls::Allow);
            setup.start_dependency_installs().await;
            fake.started.notified().await;
            assert_eq!(call(&setup, "installing", Default::default()).await, true);
            let caller = CancellationToken::new();
            let first = call(&setup, "install", caller.clone());
            let signal = CancellationToken::new();
            let explicit = setup.0.request_dependency(ID, true, &signal, |_| ());
            let finish = async {
                caller.cancel();
                fake.release.notify_one();
            };
            let (first, explicit, ()) = tokio::join!(first, explicit, finish);
            assert_eq!(first["status"], "cancelled");
            assert_eq!(result_value(explicit)["status"], "installed");
            assert_eq!(fake.calls.load(SeqCst), 1);
            assert_eq!(call(&setup, "installing", Default::default()).await, false);
        })
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn ask_remembers_refusal_and_install_failure_until_explicit_retry() {
        tokio::time::timeout(Duration::from_secs(8), async {
            let (_dir, setup, fake) = setup(DependencyInstalls::Ask);
            let request = || call(&setup, "install", Default::default());
            assert_eq!(
                request().await["message"],
                "Dependency installation requires a local console."
            );
            let approvals = Arc::new(AtomicUsize::new(0));
            let count = approvals.clone();
            setup.bind_dependency_approval(Arc::new(move |_, _| {
                count.fetch_add(1, SeqCst);
                Box::pin(async { Some(false) })
            }));
            assert_eq!(
                request().await["message"],
                "Dependency installation was not approved."
            );
            assert_eq!(
                request().await["message"],
                "Dependency installation was not approved."
            );
            assert_eq!(approvals.load(SeqCst), 1);
            assert_eq!(fake.calls.load(SeqCst), 0);
            let signal = CancellationToken::new();
            let explicit = || setup.0.request_dependency(ID, true, &signal, |_| ());
            fake.fail.store(true, SeqCst);
            fake.release.notify_one();
            assert_eq!(
                result_value(explicit().await)["message"],
                "Download refused Bearer [redacted]."
            );
            assert_eq!(
                request().await["message"],
                "Download refused Bearer [redacted]."
            );
            assert_eq!(fake.calls.load(SeqCst), 1);
            fake.fail.store(false, SeqCst);
            fake.release.notify_one();
            assert_eq!(result_value(explicit().await)["status"], "installed");
            assert_eq!(fake.calls.load(SeqCst), 2);
        })
        .await
        .unwrap();
    }
}
