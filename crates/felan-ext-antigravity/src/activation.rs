use crate::{
    cli,
    config::{self, Settings},
    models::{self, Entry},
};
use felan_extension::{LoggerLevel, config::Config};
use felan_runtime::AgentRuntime;
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

#[derive(Clone, Debug)]
pub(crate) struct Notice {
    level: LoggerLevel,
    reason: String,
}
impl Notice {
    fn warn(reason: impl Into<String>) -> Self {
        Self {
            level: LoggerLevel::Warn,
            reason: reason.into(),
        }
    }
    fn debug(reason: &str) -> Self {
        Self {
            level: LoggerLevel::Debug,
            reason: reason.into(),
        }
    }
    pub(crate) fn message(&self) -> String {
        format!(
            "Antigravity provider not registered: {}.",
            self.reason.strip_suffix('.').unwrap_or(&self.reason)
        )
    }
    pub(crate) fn log(&self, rt: &dyn AgentRuntime) {
        rt.logger()
            .emit(self.level, Default::default(), Some(&self.message()));
    }
}

#[derive(Default)]
pub(crate) struct Discovery {
    executables: Mutex<HashMap<String, Arc<Executable>>>,
    last_not_ready: Mutex<Option<String>>,
}
#[derive(Default)]
struct Executable {
    version: Mutex<Option<VersionCheck>>,
    models: tokio::sync::Mutex<Option<Listing>>,
}
type VersionCheck = Arc<tokio::sync::OnceCell<Result<(), Notice>>>;
enum Listing {
    Success(Arc<Vec<Entry>>),
    Failed(Instant, String),
}

impl Discovery {
    fn executable(&self, path: &str) -> Arc<Executable> {
        self.executables
            .lock()
            .unwrap()
            .entry(path.into())
            .or_default()
            .clone()
    }
    pub(crate) async fn ready(&self, rt: &dyn AgentRuntime, config: &Config) -> bool {
        let result = self.locate(rt, config).await;
        self.observe_ready(rt, result)
    }
    fn observe_ready(
        &self,
        rt: &dyn AgentRuntime,
        result: Result<Option<(Settings, String)>, Notice>,
    ) -> bool {
        let mut last = self.last_not_ready.lock().unwrap();
        match result {
            Ok(value) => {
                *last = None;
                value.is_some()
            }
            Err(n) => {
                let m = n.message();
                if last.as_ref() != Some(&m) {
                    *last = Some(m);
                    drop(last);
                    n.log(rt);
                }
                false
            }
        }
    }
    pub(crate) async fn locate(
        &self,
        rt: &dyn AgentRuntime,
        config: &Config,
    ) -> Result<Option<(Settings, String)>, Notice> {
        let offline = rt.get_environment_variable("PI_OFFLINE").ok().flatten();
        let path = rt.get_environment_variable("PATH").ok().flatten();
        self.locate_in(
            rt,
            config,
            std::env::consts::OS,
            offline.as_deref(),
            path.as_deref(),
        )
        .await
    }
    async fn locate_in(
        &self,
        rt: &dyn AgentRuntime,
        config: &Config,
        platform: &str,
        offline: Option<&str>,
        path: Option<&str>,
    ) -> Result<Option<(Settings, String)>, Notice> {
        let settings =
            config::settings(config).map_err(|_| Notice::warn("invalid extension settings"))?;
        if !settings.enabled {
            return Ok(None);
        }
        if !matches!(platform, "macos" | "darwin" | "linux") {
            return Err(Notice::debug("agy integration requires macOS or Linux"));
        }
        if offline.is_some_and(|s| !s.is_empty()) {
            return Err(Notice::debug("PI_OFFLINE is set"));
        }
        if rt.kind() != felan_runtime::RuntimeKind::Host {
            return Err(Notice::debug("agy integration requires a local runtime"));
        }
        let path = cli::find_command("agy", settings.path.as_deref(), path, &cli::host_cwd(rt))
            .await
            .ok_or_else(|| {
                if settings.path.is_none() {
                    Notice::debug("could not find agy on PATH")
                } else {
                    Notice::warn("pathToAgyExecutable is not an executable file")
                }
            })?;
        let executable = self.executable(&path);
        let check = executable
            .version
            .lock()
            .unwrap()
            .get_or_insert_with(Default::default)
            .clone();
        let version = check
            .get_or_init(|| async {
                let version = cli::version(rt, &path)
                    .await
                    .ok_or_else(|| Notice::warn("could not determine the agy version"))?;
                if !cli::supported(&version) {
                    return Err(Notice::warn("agy 1.5.0 or newer is required"));
                }
                Ok(())
            })
            .await;
        if let Err(error) = version {
            let mut active = executable.version.lock().unwrap();
            if active
                .as_ref()
                .is_some_and(|active| Arc::ptr_eq(active, &check))
            {
                *active = None;
            }
            return Err(error.clone());
        }
        Ok(Some((settings, path)))
    }
    pub(crate) async fn models(
        &self,
        rt: &dyn AgentRuntime,
        path: &str,
    ) -> Result<Arc<Vec<Entry>>, Notice> {
        let executable = self.executable(path);
        let mut cached = executable.models.lock().await;
        match cached.as_ref() {
            Some(Listing::Success(entries)) => return Ok(entries.clone()),
            Some(Listing::Failed(since, e)) if since.elapsed() < Duration::from_secs(60) => {
                return Err(Notice::warn(e));
            }
            _ => {}
        }
        match cli::list(rt, path).await {
            Ok(rows) => {
                let entries = Arc::new(models::group(rows));
                *cached = Some(Listing::Success(entries.clone()));
                Ok(entries)
            }
            Err(e) => {
                let error = format!("could not list agy models: {e}");
                *cached = Some(Listing::Failed(Instant::now(), error.clone()));
                Err(Notice::warn(error))
            }
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::{AntigravityExtension, PROVIDER_ID, test_support::*};
    use felan_extension::{Binding, Runner, config::ConfigOverride, hooks};
    use felan_models::{Model, ModelRegistry};
    use felan_runtime::{LoggerOptions, create_logger};
    use serde_json::{Value, json};
    use std::fs;

    #[tokio::test]
    async fn original_activation_gates_and_cache() {
        let fixture_rows = cases(include_str!("../cases/activation.json"));
        let collected = Arc::new(Mutex::new(Vec::new()));
        let sink = collected.clone();
        let logger = create_logger(LoggerOptions {
            level: LoggerLevel::Debug,
            destination: Some(Arc::new(move |record| {
                sink.lock()
                    .unwrap()
                    .push(json!({"level":record.level, "message":record.msg}));
                Ok(())
            })),
            ..Default::default()
        });
        let root = temp();
        let discovery = Discovery::default();
        let rt = runtime_with_logger(root.path(), Some(logger));
        for row in fixture_rows {
            let name = row["name"].as_str().unwrap();
            let run = root.path().join(name);
            let trace = run.join("trace");
            let config = row["config"].as_object().unwrap();
            let mut input = config.clone();
            if let Some(script) = row["stub"].as_str() {
                let exe = fixture(&run, &format!("TRACE='{}'\n{script}", trace.display()));
                if row["path"] == false {
                    input.insert("pathToAgyExecutable".into(), json!(exe));
                }
            }
            let read_calls = |phase: &Value| {
                let convert = |call: &str| match call {
                    "--version" => "version",
                    other => {
                        if other == "models" {
                            "models"
                        } else {
                            "?"
                        }
                    }
                };
                let actual = fs::read_to_string(&trace).unwrap_or_default();
                let _ = fs::remove_file(&trace);
                assert_eq!(
                    json!(actual.lines().map(convert).collect::<Vec<_>>()),
                    json!(
                        phase["calls"]
                            .as_array()
                            .unwrap()
                            .iter()
                            .filter(|v| *v != "find")
                            .collect::<Vec<_>>()
                    ),
                    "{name}"
                );
            };
            for field in ["ready", "repeatedReady"] {
                let located = discovery
                    .locate_in(
                        rt.as_ref(),
                        &input,
                        row["platform"].as_str().unwrap(),
                        row["offline"].as_str(),
                        run.to_str(),
                    )
                    .await;
                assert_eq!(
                    json!(discovery.observe_ready(rt.as_ref(), located)),
                    row["readiness"][field],
                    "{name}"
                );
            }
            read_calls(&row["readiness"]);
            byte_eq(
                &json!(std::mem::take(&mut *collected.lock().unwrap())),
                &row["readiness"]["messages"],
                name,
            );
            let mut registered = 0;
            for _ in 0..2 {
                match discovery
                    .locate_in(
                        rt.as_ref(),
                        &input,
                        row["platform"].as_str().unwrap(),
                        row["offline"].as_str(),
                        run.to_str(),
                    )
                    .await
                {
                    Ok(None) => {}
                    Err(notice) => notice.log(rt.as_ref()),
                    Ok(Some((settings, path))) => {
                        match discovery.models(rt.as_ref(), &path).await {
                            Ok(entries) => {
                                let expected =
                                    &row["activation"]["providers"][registered]["models"];
                                let models = models::to_models(&entries, settings.context_window);
                                let expected = expected
                                    .as_array()
                                    .unwrap()
                                    .iter()
                                    .map(|m| {
                                        let mut m = m.clone();
                                        for key in ["provider", "api", "baseUrl"] {
                                            m[key] = json!(PROVIDER_ID);
                                        }
                                        serde_json::from_value::<Model>(m).unwrap()
                                    })
                                    .collect::<Vec<_>>();
                                assert_eq!(models, expected, "{name}");
                                registered += 1;
                            }
                            Err(notice) => notice.log(rt.as_ref()),
                        }
                    }
                }
            }
            assert_eq!(
                registered,
                row["activation"]["providers"].as_array().unwrap().len(),
                "{name}"
            );
            read_calls(&row["activation"]);
            byte_eq(
                &json!(std::mem::take(&mut *collected.lock().unwrap())),
                &row["activation"]["messages"],
                name,
            );
        }
    }

    #[tokio::test]
    async fn registration_and_worker_hooks() {
        let root = temp();
        let rt = runtime(root.path());
        let extension = AntigravityExtension::default();
        let binding = || Binding::new(rt.clone(), Arc::new(Actions));
        let mut before = Runner::default();
        before
            .load(&extension.worker_for(&rt), &[], binding())
            .await
            .unwrap();
        assert!(!before.has_handlers::<hooks::SessionStart>());
        let executable = fixture(root.path(), "");
        let config = ConfigOverride {
            extension_id: PROVIDER_ID.into(),
            source: "fixture".into(),
            values: json!({"pathToAgyExecutable": executable, "contextWindow":12345})
                .as_object()
                .unwrap()
                .clone(),
        };
        assert!(extension.is_ready(rt.as_ref(), &config.values).await);
        let mut runner = Runner::default();
        runner.load(&extension, &[config], binding()).await.unwrap();
        let mut worker = Runner::default();
        worker
            .load(&extension.worker_for(&rt), &[], binding())
            .await
            .unwrap();
        let expected = cases(include_str!("../cases/activation.json"))
            .pop()
            .unwrap();
        let registry = runner.model_registry(Arc::new(ModelRegistry::load(root.path())));
        let model = registry.find(PROVIDER_ID, "gemini-fixture").unwrap();
        let api = registry
            .get_api_key_and_headers(&model, &Default::default())
            .await
            .unwrap();
        assert_eq!(
            api.api_key.unwrap(),
            expected["activation"]["providers"][0]["apiKey"]
        );
        assert_eq!(
            model.context_window,
            expected["activation"]["providers"][0]["models"][0]["contextWindow"]
        );
        let mut names = Vec::new();
        for runner in [runner, worker] {
            macro_rules! collect { ($($hook:ident),*) => { $(if runner.has_handlers::<hooks::$hook>() { names.push(<hooks::$hook as hooks::Hook>::NAME); })* } }
            collect!(
                SessionStart,
                SessionShutdown,
                SessionCompact,
                SessionTree,
                ModelSelect
            );
        }
        byte_eq(
            &json!(names),
            &expected["activation"]["hooks"],
            "worker hooks",
        );
    }
}
