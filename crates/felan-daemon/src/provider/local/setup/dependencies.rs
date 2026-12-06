use super::{Job, Manager, access_settings, cancellable::CancellableRuntime, clean, fail, text};
use crate::{Error, Result};
use async_trait::async_trait;
use felan_models::CancellationToken;
use felan_runtime::AgentRuntime;
use indexmap::IndexMap;
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};

#[async_trait]
pub trait SetupDependencies: Send + Sync {
    fn list(&self) -> &[SetupDependency];
    async fn check(&self, id: &str, runtime: &Arc<dyn AgentRuntime>) -> Result<Value>;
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
    ) -> Result<()>;
}

pub struct SetupDependency {
    pub id: &'static str,
    pub extension: &'static str,
    pub revision: u32,
    pub label: &'static str,
    pub description: &'static str,
    pub installable: bool,
    pub required_version: Option<&'static str>,
    pub provides_models: bool,
}

pub(super) fn cancelled() -> Value {
    json!({"status":"cancelled","message":"Dependency installation was cancelled."})
}
pub(super) fn unavailable() -> Value {
    json!({"status":"unavailable","message":"Dependency installation is unavailable."})
}

const UPDATED: &str = "New sessions or an explicit reload pick up changes.";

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

    pub(super) async fn inspect(&self, dep: &SetupDependency) -> Result<Value> {
        self.inspect_with(dep, &self.input.runtime).await
    }

    async fn inspect_with(
        &self,
        dep: &SetupDependency,
        runtime: &Arc<dyn AgentRuntime>,
    ) -> Result<Value> {
        let host = self
            .options
            .dependencies
            .as_ref()
            .ok_or_else(|| fail("Unknown dependency."))?;
        host.check(dep.id, runtime).await
    }

    pub(super) async fn dependency(&self, dep: &SetupDependency, settings: &Value) -> Value {
        let status = self.inspect(dep).await.unwrap_or_else(|_| json!({"available":false,"reason":"Dependency detection failed; inspect the local installation before retrying."}));
        let available = status["available"] == true;
        let enabled = settings["builtinExtensions"][dep.extension] != false;
        let onboarding = &settings["felanTui"]["onboarding"];
        let decided = onboarding["schemaVersion"] == 1
            && onboarding["extensions"][dep.extension] == dep.revision;
        let needs_setup = !decided
            || (enabled
                && !available
                && dep.required_version.is_some_and(|version| {
                    onboarding["runtimeVersions"][dep.extension] != version
                }));
        let mut view = json!({"id":dep.id,"label":dep.label,"description":dep.description,"enabled":enabled,"available":available,"installable":dep.installable,"needsSetup":needs_setup});
        for (key, limit) in [("version", 128), ("reason", 4096)] {
            if let Some(value) = status[key].as_str() {
                view[key] = clean(value, limit).into();
            }
        }
        view
    }
    pub(super) async fn install(&self, job: &Job, choices: &Value) -> Result<String> {
        let choices = choices
            .as_array()
            .ok_or_else(|| fail("Invalid dependency choices."))?;
        let lines = Mutex::new(IndexMap::<&str, String>::new());
        let runtime = CancellableRuntime::wrap(self.input.runtime.clone(), job.signal.clone());
        let runtime = &runtime;
        let results = futures::future::join_all(choices.iter().map(|choice| async {
            job.check()?;
            let dep = self
                .find_dependency(text(choice, "id")?)
                .ok_or_else(|| fail("Unknown dependency."))?;
            let action = text(choice, "action")?;
            let report = |status: &str| {
                if job.signal.is_cancelled() {
                    return;
                }
                let mut lines = lines.lock().unwrap();
                lines.insert(dep.label, format!("{}: {}", dep.label, clean(status, 8192)));
                job.info(render(&lines));
            };
            if action == "install" {
                report("Installing…");
                let result = match &self.options.dependencies {
                    Some(dependencies) => {
                        dependencies
                            .install(dep.id, runtime, job.signal.clone(), &report)
                            .await
                    }
                    None => Err(fail("Dependency installation is unavailable.")),
                };
                if let Err(error) = result {
                    report(&format!("failed: {}", error.message));
                    return Err(error);
                }
                if self.inspect_with(dep, runtime).await?["available"] != true {
                    report("failed: the installed dependency is unavailable.");
                    return Err(fail("Installed dependency is unavailable."));
                }
            }
            access_settings(
                &self.input,
                Some(|settings: &mut Value| {
                    job.check()?;
                    for key in ["felanTui", "builtinExtensions"] {
                        if settings.get(key).is_some_and(|value| !value.is_object()) {
                            return Err(fail(format!("{key} must be an object")));
                        }
                    }
                    let enabled = match action {
                        "skip" => settings["builtinExtensions"][dep.extension] != false,
                        "disable" => false,
                        _ => true,
                    };
                    let onboarding = &mut settings["felanTui"]["onboarding"];
                    if onboarding["schemaVersion"] != 1 || !onboarding["extensions"].is_object() {
                        *onboarding = json!({"schemaVersion":1,"extensions":{}});
                    }
                    onboarding["extensions"][dep.extension] = dep.revision.into();
                    if let Some(version) = dep.required_version {
                        if !onboarding["runtimeVersions"].is_object() {
                            onboarding["runtimeVersions"] = json!({});
                        }
                        onboarding["runtimeVersions"][dep.extension] = version.into();
                    }
                    super::remove(&mut settings["felanTui"], "dependencyOnboarding");
                    settings["builtinExtensions"][dep.extension] = enabled.into();
                    Ok(())
                }),
            )
            .await?;
            match action {
                "install" => report("installed"),
                "enable" => report("enabled"),
                "disable" => report("disabled"),
                _ => (),
            }
            Ok(())
        }))
        .await;
        job.check()?;
        let lines = lines.into_inner().unwrap();
        if results.iter().any(Result::is_err) {
            return Err(Error::new(
                "dependency_failed",
                format!(
                    "{}\nFailed items remain pending. Retry them with /dependencies.",
                    render(&lines)
                ),
            ));
        }
        Ok(if lines.is_empty() {
            format!("Dependencies updated. {UPDATED}")
        } else {
            format!("{}\n{UPDATED}", render(&lines))
        })
    }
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
