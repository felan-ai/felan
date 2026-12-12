mod cancellable;
mod dependencies;
mod login;

use super::{
    ApproveDependency, HostServicesRequest, LocalSetupOptions, ServicePort,
    configuration::access_settings,
    fail,
    models::{LocalModels, discovery::Discovery},
};
use crate::{Result, commands::reject};
use async_trait::async_trait;
use felan_auth::storage::AuthStorage;
use felan_models::CancellationToken;
use felan_runtime::{AgentRuntime, ExecOptions};
use indexmap::{IndexMap, IndexSet};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex, OnceLock};
use tokio::sync::{oneshot, watch};
use uuid::Uuid;

pub(super) use dependencies::result_value as dependency_result_value;
pub use dependencies::{DependencyTiming, SetupDependencies, SetupDependency};

#[derive(Clone)]
pub(super) struct Setup(Arc<Manager>);
struct Manager {
    input: Arc<HostServicesRequest>,
    models: Discovery,
    refresh_availability: OnceLock<crate::provider::RefreshModelAvailability>,
    options: LocalSetupOptions,
    approve_dependency: OnceLock<ApproveDependency>,
    jobs: Mutex<Jobs>,
}
#[derive(Default)]
struct Jobs {
    draining: bool,
    entries: IndexMap<String, Arc<Job>>,
    installs: IndexMap<&'static str, Arc<dependencies::ActiveInstall>>,
    failures: IndexMap<&'static str, dependencies::Failure>,
}
struct Job {
    client: String,
    signal: CancellationToken,
    state: Mutex<JobState>,
    done: watch::Sender<bool>,
}
struct JobState {
    view: Value,
    answer: Option<oneshot::Sender<String>>,
}

fn text<'a>(value: &'a Value, key: &str) -> Result<&'a str> {
    value[key].as_str().ok_or_else(|| reject("invalid_request"))
}
fn terminal(view: &Value) -> bool {
    matches!(
        view["state"].as_str(),
        Some("completed" | "cancelled" | "failed")
    )
}
fn remove(view: &mut Value, key: &str) {
    if let Some(fields) = view.as_object_mut() {
        fields.shift_remove(key);
    }
}
pub(super) fn clean(value: &str, max_bytes: usize) -> String {
    static ANSI: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r"\x1b\[[0-?]*[ -/]*[@-~]|\x1b\][^\x07\x1b]*(?:\x07|\x1b\\)").unwrap()
    });
    let mut out = String::new();
    for c in ANSI.replace_all(value, "").chars() {
        let c = if c.is_control() { ' ' } else { c };
        if out.len() + c.len_utf8() > max_bytes {
            break;
        }
        out.push(c);
    }
    out
}
impl Job {
    fn cancel(&self) {
        let mut state = self.state.lock().unwrap();
        if !terminal(&state.view) {
            state.view["state"] = "cancelling".into();
            remove(&mut state.view, "prompt");
            self.signal.cancel();
            state.answer = None;
        }
    }
    async fn prompt(&self, mut prompt: Value) -> Result<String> {
        let (send, receive) = oneshot::channel();
        {
            let mut state = self.state.lock().unwrap();
            self.check()?;
            let fields = prompt
                .as_object_mut()
                .ok_or_else(|| reject("invalid_request"))?;
            fields.shift_insert(0, "id".into(), Uuid::new_v4().to_string().into());
            felan_protocol::parse_named("SetupPromptSchema", &prompt)?;
            state.view["state"] = "waiting".into();
            state.view["prompt"] = prompt;
            state.answer = Some(send);
        }
        tokio::select! {
            biased;
            _ = self.signal.cancelled() => Err(reject("unavailable")),
            answer = receive => answer.map_err(|_| reject("unavailable")),
        }
    }
    fn dismiss(&self) {
        let mut state = self.state.lock().unwrap();
        if state.view["state"] == "waiting" {
            remove(&mut state.view, "prompt");
            state.view["state"] = "running".into();
            state.answer = None;
        }
    }
    fn answer(&self, id: &str, answer: String) -> Result<()> {
        let mut state = self.state.lock().unwrap();
        if state.view["state"] != "waiting" || state.view["prompt"]["id"] != id {
            return Err(reject("already_resolved"));
        }
        let prompt = &state.view["prompt"];
        if prompt["kind"] == "select"
            && !prompt["choices"]
                .as_array()
                .is_some_and(|choices| choices.iter().any(|choice| choice["id"] == answer))
        {
            return Err(reject("invalid_request"));
        }
        let send = state
            .answer
            .take()
            .ok_or_else(|| reject("already_resolved"))?;
        remove(&mut state.view, "prompt");
        state.view["state"] = "running".into();
        send.send(answer).map_err(|_| reject("already_resolved"))
    }
    fn check(&self) -> Result<()> {
        if self.signal.is_cancelled() {
            Err(reject("unavailable"))
        } else {
            Ok(())
        }
    }
    fn info(&self, message: String) {
        let mut state = self.state.lock().unwrap();
        if !self.signal.is_cancelled() && !terminal(&state.view) {
            state.view["message"] = message.into();
        }
    }
    fn link(&self, label: &str, url: &str, auto_open: bool) -> Result<()> {
        let mut state = self.state.lock().unwrap();
        self.check()?;
        let mut url = browser_url(url)?;
        let sensitive = |name: &str| {
            matches!(
                name.to_ascii_lowercase().as_str(),
                "access_token"
                    | "refresh_token"
                    | "api_key"
                    | "client_secret"
                    | "password"
                    | "token"
            )
        };
        if url.query_pairs().any(|(key, _)| sensitive(&key)) {
            let params: Vec<_> = url
                .query_pairs()
                .map(|(key, value)| {
                    let value = if sensitive(&key) {
                        "[REDACTED]".into()
                    } else {
                        value.into_owned()
                    };
                    (key.into_owned(), value)
                })
                .collect();
            url.query_pairs_mut().clear().extend_pairs(params);
        }
        if url.fragment().is_some_and(|fragment| {
            fragment
                .split('&')
                .any(|pair| pair.split_once('=').is_some_and(|(key, _)| sensitive(key)))
        }) {
            url.set_fragment(Some("[REDACTED]"));
        }
        let mut link = json!({"label":clean(label, 4096),"url":url.as_str()});
        if auto_open {
            link["autoOpen"] = true.into();
        }
        if state.view.get("links").is_none() {
            state.view["links"] = json!([]);
        }
        if let Some(links) = state.view["links"]
            .as_array_mut()
            .filter(|links| links.len() < 16)
        {
            links.push(link);
            Ok(())
        } else {
            Err(fail("Too many authentication links."))
        }
    }
    async fn wait(&self) {
        let _ = self.done.subscribe().wait_for(|done| *done).await;
    }
}

fn browser_url(value: &str) -> Result<url::Url> {
    let invalid = || fail("Invalid browser URL.");
    let url = url::Url::parse(value).map_err(|_| invalid())?;
    if !matches!(url.scheme(), "https" | "http")
        || !url.username().is_empty()
        || url.password().is_some()
        || value.bytes().any(|b| b <= b' ' || b == 127)
    {
        return Err(invalid());
    }
    Ok(url)
}

impl Setup {
    pub(super) fn new(
        input: Arc<HostServicesRequest>,
        models: LocalModels,
        options: LocalSetupOptions,
    ) -> Self {
        let models = Discovery::new(models, &input.agent_dir);
        Self(Arc::new(Manager {
            input,
            models,
            refresh_availability: Default::default(),
            options,
            approve_dependency: Default::default(),
            jobs: Mutex::default(),
        }))
    }
    fn owned(&self, params: &Value) -> Result<Arc<Job>> {
        self.0.input.owner.assert_current()?;
        let id = text(params, "jobId")?;
        self.0
            .jobs
            .lock()
            .unwrap()
            .entries
            .get(id)
            .filter(|job| params["client"] == job.client)
            .cloned()
            .ok_or_else(|| reject("forbidden"))
    }
    fn validate(&self, request: &Value, jobs: &Jobs) -> Result<()> {
        self.0.input.owner.assert_current()?;
        if jobs.draining {
            return Err(reject("unavailable"));
        }
        let kind = text(request, "kind")?;
        let active = jobs.entries.values().filter(|job| !*job.done.borrow());
        if active.clone().count() >= 8 {
            return Err(reject("request_capacity"));
        }
        if kind == "dependencies" {
            let choices = request["choices"]
                .as_array()
                .ok_or_else(|| reject("invalid_request"))?;
            let mut seen = IndexSet::new();
            for choice in choices {
                let id = text(choice, "id")?;
                let dep = self
                    .0
                    .find_dependency(id)
                    .ok_or_else(|| reject("invalid_request"))?;
                if !seen.insert(id) || (choice["action"] == "install" && !dep.installable) {
                    return Err(reject("invalid_request"));
                }
            }
        } else if kind == "login"
            && !self
                .0
                .models
                .current()
                .can_login(text(request, "provider")?, text(request, "method")?)
        {
            return Err(reject("unavailable"));
        }
        if active.into_iter().any(|job| {
            (job.state.lock().unwrap().view["kind"] == "dependencies") == (kind == "dependencies")
        }) {
            return Err(reject("busy"));
        }
        Ok(())
    }
    fn start(&self, request: Value, client: String) -> Result<(Value, Arc<Job>)> {
        let mut jobs = self.0.jobs.lock().unwrap();
        self.validate(&request, &jobs)?;
        let id = Uuid::new_v4().to_string();
        let kind = text(&request, "kind")?.to_owned();
        let message = match kind.as_str() {
            "login" => "Starting provider sign-in…",
            "logout" => "Removing stored credentials…",
            _ => "Preparing dependencies…",
        };
        let view = json!({"id":id,"kind":kind,"state":"running","message":message});
        let job = Arc::new(Job {
            client,
            signal: CancellationToken::new(),
            state: Mutex::new(JobState {
                view: view.clone(),
                answer: None,
            }),
            done: watch::channel(false).0,
        });
        jobs.entries.insert(id.clone(), job.clone());
        let state = job.clone();
        let manager = self.0.clone();
        tokio::spawn(async move {
            let result = manager.run(&state, &request).await;
            {
                let mut value = state.state.lock().unwrap();
                let (status, message) = match result {
                    Ok(message) => ("completed", message),
                    Err(_) if state.signal.is_cancelled() => {
                        ("cancelled", "Setup cancelled.".into())
                    }
                    Err(error) if error.code == "dependency_failed" => ("failed", error.message),
                    Err(_) => (
                        "failed",
                        "Setup failed. No automatic retry was attempted.".into(),
                    ),
                };
                value.view = json!({"id":id,"kind":kind,"state":status,"message":message});
                value.answer = None;
            }
            state.done.send_replace(true);
            let mut jobs = manager.jobs.lock().unwrap();
            while jobs.entries.len() > 32 {
                let Some(i) = jobs.entries.values().position(|job| *job.done.borrow()) else {
                    break;
                };
                jobs.entries.shift_remove_index(i);
            }
        });
        Ok((view, job))
    }
}

impl Manager {
    async fn run(self: &Arc<Self>, job: &Arc<Job>, request: &Value) -> Result<String> {
        job.check()?;
        self.input.owner.assert_current()?;
        match text(request, "kind")? {
            "login" => {
                let id = text(request, "provider")?;
                let models = self.models.current();
                login::login(
                    &self.input,
                    id,
                    models.login_key_name(id),
                    text(request, "method")?,
                    job,
                    self.options.oauth_runtime.clone(),
                )
                .await?;
                let result = self.refresh_models(id, job).await;
                job.check()?;
                self.input.owner.assert_current()?;
                Ok(if result.is_ok() { "Authentication saved." } else { "Authentication saved. Model availability could not be refreshed; open a new session to retry." }.into())
            }
            "logout" => {
                let id = text(request, "provider")?;
                let path = self
                    .input
                    .owner
                    .assert_owns_path(&self.input.agent_dir.join("auth.json"))?;
                let storage = AuthStorage::new(path);
                let old = storage
                    .read(id)
                    .await
                    .map_err(|e| fail(e.to_string()))?
                    .ok_or_else(|| reject("not_found"))?;
                job.check()?;
                self.input.owner.assert_current()?;
                storage.delete(id).await.map_err(|e| fail(e.to_string()))?;
                let label = self.models.current().provider_label(id);
                let mut message = if old["type"] == "oauth" {
                    format!("Logged out of {label}")
                } else {
                    format!(
                        "Removed stored API key for {label}. Environment variables and models.json config are unchanged."
                    )
                };
                if self.refresh_models(id, job).await.is_err() {
                    message.push_str(
                        " Model availability could not be refreshed; open a new session to retry.",
                    );
                }
                self.input.owner.assert_current()?;
                Ok(message)
            }
            _ => self.install(job, &request["choices"]).await,
        }
    }
    async fn refresh_models(&self, provider: &str, job: &Job) -> Result<()> {
        self.models
            .refresh(&self.input, provider, &job.signal)
            .await?;
        if let Some(refresh) = self.refresh_availability.get() {
            tokio::select! {
                biased;
                _ = job.signal.cancelled() => job.check(),
                result = refresh(job.signal.clone()) => result,
            }?;
        }
        Ok(())
    }

    fn check(&self) -> Result<()> {
        self.input.owner.assert_current()?;
        if self.jobs.lock().unwrap().draining {
            return Err(reject("unavailable"));
        }
        Ok(())
    }

    async fn status(&self, full: bool) -> Result<Value> {
        self.check()?;
        let settings = access_settings(&self.input, None::<fn(&mut Value) -> Result<()>>).await?;
        let (providers, credentials) = self
            .models
            .current()
            .setup_catalog(&self.input.agent_dir)
            .await?;
        let dependencies = futures::future::join_all(
            self.dependency_list()
                .iter()
                .map(|dep| self.dependency(dep, &settings, full)),
        )
        .await;
        self.check()?;
        let mut result =
            json!({"providers":providers,"credentials":credentials,"dependencies":dependencies});
        if full {
            result["dependencyInstalls"] = json!(self.input.dependency_installs);
        }
        Ok(result)
    }
}

#[async_trait]
impl ServicePort for Setup {
    fn bind_dependency_approval(&self, approve: ApproveDependency) {
        let _ = self.0.approve_dependency.set(approve);
    }
    async fn start_dependency_installs(&self) {
        self.0.start_installs().await;
    }
    fn bind_model_availability(&self, refresh: crate::provider::RefreshModelAvailability) {
        let _ = self.0.refresh_availability.set(refresh);
    }
    fn refreshed_model_runtime(&self) -> Option<Arc<dyn felan_extension::providers::ModelRuntime>> {
        Some(self.0.models.current())
    }
    fn disconnected(&self, client: &str) {
        for job in self
            .0
            .jobs
            .lock()
            .unwrap()
            .entries
            .values()
            .filter(|job| job.client == client)
        {
            job.cancel();
        }
    }
    fn set_draining(&self, draining: bool) {
        let mut jobs = self.0.jobs.lock().unwrap();
        jobs.draining = draining;
        if draining {
            for job in jobs.entries.values() {
                job.cancel();
            }
            for install in jobs.installs.values() {
                install.signal.cancel();
            }
        }
    }
    async fn drain(&self) -> Result<()> {
        self.set_draining(true);
        let (jobs, installs): (Vec<_>, Vec<_>) = {
            let jobs = self.0.jobs.lock().unwrap();
            (
                jobs.entries.values().cloned().collect(),
                jobs.installs.values().cloned().collect(),
            )
        };
        tokio::join!(
            futures::future::join_all(jobs.iter().map(|job| job.wait())),
            futures::future::join_all(installs.iter().map(|install| install.wait()))
        );
        Ok(())
    }
    async fn call(
        &self,
        operation: &str,
        params: Value,
        signal: CancellationToken,
    ) -> Result<Value> {
        self.0.input.owner.assert_current()?;
        match operation {
            "catalog" | "status" => self.0.status(operation == "status").await,
            "modelProviderReady" => {
                let settings =
                    access_settings(&self.0.input, None::<fn(&mut Value) -> Result<()>>).await?;
                for dep in self
                    .0
                    .dependency_list()
                    .iter()
                    .filter(|dep| dep.provides_models)
                {
                    if settings["builtinExtensions"][dep.extension] != false
                        && self
                            .0
                            .inspect(dep, &settings)
                            .await
                            .is_ok_and(|status| status["available"] == true)
                    {
                        return Ok(json!(true));
                    }
                }
                let ready = if let Some(host) = &self.0.options.dependencies {
                    host.additional_model_provider_ready(self.0.input.runtime.as_ref(), &settings)
                        .await
                } else {
                    false
                };
                Ok(json!(ready))
            }
            "validateStart" => {
                self.validate(&params, &self.0.jobs.lock().unwrap())?;
                Ok(json!({}))
            }
            "start" => Ok(self
                .start(params["request"].clone(), text(&params, "client")?.into())?
                .0),
            "read" => Ok(self.owned(&params)?.state.lock().unwrap().view.clone()),
            "answer" => {
                self.owned(&params)?
                    .answer(text(&params, "promptId")?, text(&params, "text")?.into())?;
                Ok(json!({}))
            }
            "cancel" => {
                self.owned(&params)?.cancel();
                Ok(json!({}))
            }
            "prepareOpenLink" | "openLink" => {
                let job = self.owned(&params)?;
                let url = {
                    let state = job.state.lock().unwrap();
                    if terminal(&state.view) {
                        return Err(reject("not_found"));
                    }
                    let index = params["index"]
                        .as_u64()
                        .and_then(|i| usize::try_from(i).ok())
                        .ok_or_else(|| reject("not_found"))?;
                    let link = state.view["links"]
                        .get(index)
                        .ok_or_else(|| reject("not_found"))?;
                    browser_url(text(link, "url")?)?
                };
                if operation == "openLink" {
                    open_url(&*self.0.input.runtime, url.as_str(), job.signal.clone()).await?;
                }
                Ok(json!({}))
            }
            "install" => Ok(dependencies::result_value(
                self.0
                    .request_dependency(text(&params, "id")?, false, &signal, |_| ())
                    .await,
            )),
            "installing" => Ok(json!(
                self.0
                    .jobs
                    .lock()
                    .unwrap()
                    .installs
                    .contains_key(text(&params, "id")?)
            )),
            _ => Err(reject("unavailable")),
        }
    }
}

async fn open_url(
    runtime: &dyn AgentRuntime,
    value: &str,
    signal: CancellationToken,
) -> Result<()> {
    let (program, args) = match std::env::consts::OS {
        "macos" => ("/usr/bin/open", vec!["--".into(), value.into()]),
        "linux" => ("xdg-open", vec![value.into()]),
        _ => {
            return Err(fail(
                "Opening local applications is unsupported on this platform.",
            ));
        }
    };
    let options = ExecOptions {
        signal: Some(signal.clone()),
        timeout: Some(5000),
        max_output_bytes: Some(4096),
        ..Default::default()
    };
    let result = runtime.exec(program, &args, &options).await;
    if signal.is_cancelled()
        || !result.is_ok_and(|r| r.code == 0 && !r.killed && r.truncated != Some(true))
    {
        return Err(fail("The local application could not be opened."));
    }
    Ok(())
}
