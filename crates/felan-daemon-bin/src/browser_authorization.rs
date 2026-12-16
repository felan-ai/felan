mod chrome_devtools;
mod connection_lease;
mod host;
mod presentation;

use async_trait::async_trait;
use felan_daemon::{
    Error, Result,
    provider::{
        CreateContext, Declaration, Instance, ProviderFactory, ProviderHooks, ProviderScope,
        Service, SessionConfigWriter,
    },
};
use felan_ext_browser::attachment::{
    BROWSER_AUTHORIZATION_SERVICE, BrowserAuthorizationService, Connection, HostOutcome, Request,
};
use felan_extension::{
    services::ProvidedService,
    ui::{PresentationChange, UiStatusSeverity},
};
use felan_runtime::{AgentRuntime, ExecOptions, RuntimeKind};
use serde_json::json;
use std::{
    ffi::OsStr,
    path::{Path, PathBuf},
    sync::Arc,
};
use tokio_util::sync::CancellationToken;

use self::{
    chrome_devtools::{Discovery, Preflight},
    connection_lease::ChromeLease,
    host::{ApprovalLease, Consent, HostIo, Outcome},
};

pub(crate) const SPEC: &str = "@felan-ai/felan/providers/browser-authorization";
pub(crate) const IDENTITY: &str = "felan-daemon-bin/browser-authorization/v1";

const PACKAGE: &str = "@felan-ai/ext-browser";

pub(crate) struct Factory {
    pub(crate) fixture: bool,
}

#[async_trait]
impl ProviderFactory for Factory {
    fn declaration(&self) -> Declaration {
        Declaration {
            scope: ProviderScope::Session,
            provides: vec![BROWSER_AUTHORIZATION_SERVICE.key().to_string()],
            requires: vec![],
            optional: vec![],
            options: None,
        }
    }

    async fn create(&self, context: CreateContext) -> Result<Instance> {
        let session = context.session.ok_or_else(|| {
            Error::new(
                "unavailable",
                "Browser authorization requires a session execution port.",
            )
        })?;
        let service = ProvidedService::new(
            &BROWSER_AUTHORIZATION_SERVICE,
            Arc::new(Authorization {
                runtime: session.runtime.clone(),
                home: (!self.fixture).then(std::env::home_dir).flatten(),
                write_config: session.update_extension_config.clone(),
                scope: context.signal,
            }),
        );
        Ok(Instance {
            implementations: [(service.key.to_string(), Service::Extension(service))].into(),
            hooks: Box::new(Hooks),
            inline_extensions: vec![],
        })
    }
}

struct Hooks;

#[async_trait]
impl ProviderHooks for Hooks {
    async fn dispose(&self) -> Result<()> {
        Ok(())
    }
}

struct Authorization {
    runtime: Arc<dyn AgentRuntime>,
    home: Option<PathBuf>,
    write_config: Option<SessionConfigWriter>,
    scope: CancellationToken,
}

struct LocalIo<'a> {
    authorization: &'a Authorization,
    context: &'a felan_extension::ExtensionContext,
}

impl ApprovalLease for ChromeLease {
    fn connected(&self) -> bool {
        self.connected()
    }

    fn connection(&self) -> &Connection {
        &self.connection
    }
}

#[async_trait]
impl HostIo for LocalIo<'_> {
    async fn consent(
        &self,
        origin: &str,
        reason: &str,
        signal: &CancellationToken,
    ) -> std::result::Result<Option<Consent>, ()> {
        presentation::consent(self.context.ui.as_ref(), origin, reason, signal).await
    }

    async fn open_setup(
        &self,
        path: &Path,
        signal: &CancellationToken,
    ) -> std::result::Result<bool, ()> {
        if !presentation::open_setup(self.context.ui.as_ref(), signal).await? {
            return Ok(false);
        }
        if self.authorization.home.is_none() {
            return Err(());
        }
        let path = path
            .to_str()
            .filter(|path| path.starts_with('/') && !path.bytes().any(|b| b.is_ascii_control()))
            .ok_or(())?;
        if signal.is_cancelled() || !cfg!(target_os = "macos") {
            return Err(());
        }
        exec(
            self.authorization.runtime.as_ref(),
            "/usr/bin/open",
            vec![
                "-a".into(),
                path.into(),
                "chrome://inspect/#remote-debugging".into(),
            ],
            signal,
            5000,
            4096,
        )
        .await?;
        Ok(true)
    }

    async fn ready(&self, signal: &CancellationToken) -> std::result::Result<bool, ()> {
        presentation::ready(self.context.ui.as_ref(), signal).await
    }

    async fn inspect(&self, signal: &CancellationToken) -> std::result::Result<Preflight, ()> {
        let runner: &chrome_devtools::RunCommand<'_> = &|command, args, signal| {
            let runtime = self.authorization.runtime.clone();
            let command = command.to_owned();
            let args = args.iter().map(|arg| (*arg).into()).collect();
            let signal = signal.clone();
            Box::pin(
                async move { exec(runtime.as_ref(), &command, args, &signal, 3000, 65_536).await },
            )
        };
        chrome_devtools::inspect(
            signal,
            Discovery {
                os: if cfg!(target_os = "macos") {
                    "darwin"
                } else {
                    std::env::consts::OS
                },
                uid: Some(nix::unistd::getuid().as_raw()),
                home: self
                    .authorization
                    .home
                    .as_deref()
                    .unwrap_or_else(|| Path::new("")),
                environment_keys: &std::env::vars_os().map(|(key, _)| key).collect::<Vec<_>>(),
                run: self.authorization.home.as_ref().map(|_| runner),
            },
        )
        .await
    }

    async fn lease(
        &self,
        connection: Connection,
        signal: &CancellationToken,
    ) -> std::result::Result<Arc<dyn ApprovalLease>, ()> {
        if self.authorization.home.is_none() {
            return Err(());
        }
        let lease = connection_lease::create(connection, signal)
            .await
            .map_err(|_| ())?;
        Ok(Arc::new(lease))
    }

    async fn persist(&self) -> std::result::Result<(), ()> {
        let scope = &self.authorization.scope;
        if scope.is_cancelled() {
            return Err(());
        }
        let update = self.authorization.write_config.as_ref().ok_or(())?;
        update(
            PACKAGE,
            [("authorizationPolicy".into(), json!("always-allow"))]
                .into_iter()
                .collect(),
        )
        .await
        .map_err(|_| ())?;
        if scope.is_cancelled() {
            return Err(());
        }
        Ok(())
    }

    fn status(&self, text: Option<&str>) -> std::result::Result<(), ()> {
        self.context
            .set_status("browser-authorization", text)
            .map_err(|_| ())
    }

    fn notify(&self, severity: UiStatusSeverity, text: &str) -> std::result::Result<(), ()> {
        if let Some(ui) = &self.context.ui {
            ui.present(PresentationChange::Notify(severity, text))
                .map_err(|_| ())?;
        }
        Ok(())
    }
}

async fn exec(
    runtime: &dyn AgentRuntime,
    command: &str,
    args: Vec<String>,
    signal: &CancellationToken,
    timeout: u64,
    max_output_bytes: usize,
) -> std::result::Result<String, ()> {
    let result = runtime
        .exec(
            command,
            &args,
            &ExecOptions {
                signal: Some(signal.clone()),
                timeout: Some(timeout),
                max_output_bytes: Some(max_output_bytes),
                ..Default::default()
            },
        )
        .await
        .map_err(|_| ())?;
    if signal.is_cancelled() || result.killed || result.truncated == Some(true) {
        return Err(());
    }
    if result.code == 0
        || (matches!(command, "/usr/sbin/lsof" | "/usr/bin/pgrep")
            && result.code == 1
            && result.stdout.is_empty())
    {
        return Ok(result.stdout);
    }
    Err(())
}

fn check_environment<K: AsRef<OsStr>>(
    keys: impl IntoIterator<Item = K>,
) -> std::result::Result<(), String> {
    const PREFIX: &[u8] = b"AGENT_BROWSER_";
    if keys.into_iter().any(|key| {
        let key = key.as_ref().as_encoded_bytes();
        !key.eq_ignore_ascii_case(b"AGENT_BROWSER_IDLE_TIMEOUT_MS")
            && key
                .get(..PREFIX.len())
                .is_some_and(|start| start.eq_ignore_ascii_case(PREFIX))
    }) {
        return Err("Browser execution is unavailable with inherited agent-browser configuration. Start Felan without those overrides.".into());
    }
    Ok(())
}

#[async_trait]
impl BrowserAuthorizationService for Authorization {
    async fn check_execution(&self) -> std::result::Result<(), String> {
        check_environment(std::env::vars_os().map(|(key, _)| key))
    }

    async fn authorize(&self, request: Request) -> std::result::Result<HostOutcome, String> {
        let local = self.runtime.kind() == RuntimeKind::Host;
        let io = LocalIo {
            authorization: self,
            context: &request.context,
        };
        let result = host::authorize(&request, local, Some(&io)).await?;
        Ok(match result {
            Outcome::Authorized => HostOutcome::Authorized,
            Outcome::Cancelled(_message) => HostOutcome::Cancelled,
            Outcome::Unavailable(message) => HostOutcome::Unavailable(Some(message.into_owned())),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn child_browser_environment_matches_original() {
        use felan_runtime::{HostAgentRuntime, HostAgentRuntimeOptions, ShellOptions};
        use std::{env, fs, os::unix::fs::PermissionsExt, process::Command};

        let cases =
            felan_json::parse(include_str!("browser_authorization/environment.json")).unwrap();
        let Some(index) = env::var_os("FELAN_TEST_BROWSER_ENV_CASE") else {
            let root = tempfile::tempdir_in("/tmp").unwrap();
            for name in ["home", "agent", "tmp", "bin"] {
                fs::create_dir(root.path().join(name)).unwrap();
            }
            for name in ["claude", "agy"] {
                let path = root.path().join("bin").join(name);
                fs::write(&path, "#!/bin/sh\nexit 127\n").unwrap();
                fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
            }
            for (index, case) in cases.as_array().unwrap().iter().enumerate() {
                let mut child = Command::new(env::current_exe().unwrap());
                child
                    .args([
                        "--exact",
                        "browser_authorization::tests::child_browser_environment_matches_original",
                    ])
                    .env_clear()
                    .env("HOME", root.path().join("home"))
                    .env("FELAN_AGENT_DIR", root.path().join("agent"))
                    .env("TMPDIR", root.path().join("tmp"))
                    .env(
                        "PATH",
                        env::join_paths([
                            root.path().join("bin"),
                            "/usr/bin".into(),
                            "/bin".into(),
                        ])
                        .unwrap(),
                    )
                    .env("FELAN_DEPENDENCY_INSTALLS", "deny")
                    .env("FELAN_TEST_BROWSER_ENV_CASE", index.to_string());
                for (key, value) in case["input"].as_object().unwrap() {
                    child.env(key, value.as_str().unwrap());
                }
                let output = child.output().unwrap();
                assert!(
                    output.status.success()
                        && String::from_utf8_lossy(&output.stdout).contains("1 passed"),
                    "{}: {}\n{}",
                    case["name"],
                    String::from_utf8_lossy(&output.stdout),
                    String::from_utf8_lossy(&output.stderr)
                );
            }
            return;
        };
        let case = &cases[index.to_str().unwrap().parse::<usize>().unwrap()];
        let before = env::var_os("AGENT_BROWSER_IDLE_TIMEOUT_MS");
        let error = check_environment(env::vars_os().map(|(key, _)| key)).err();
        assert_eq!(json!(error), case["error"]);
        let root = PathBuf::from(env::var_os("HOME").unwrap());
        let runtime = HostAgentRuntime::new(
            &root,
            HostAgentRuntimeOptions::new(root.join("session"), root.join("storage")),
        )
        .unwrap();
        let result = runtime
            .exec(
                "/usr/bin/printenv",
                &["AGENT_BROWSER_IDLE_TIMEOUT_MS".into()],
                &Default::default(),
            )
            .await
            .unwrap();
        assert_eq!(result.code, 0);
        assert_eq!(result.stdout, case["timeout"]);
        let result = runtime
            .shell(
                "/usr/bin/printenv AGENT_BROWSER_IDLE_TIMEOUT_MS",
                &ShellOptions {
                    env: [("AGENT_BROWSER_IDLE_TIMEOUT_MS".into(), "0".into())].into(),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        assert_eq!(result.code, 0);
        assert_eq!(result.stdout, case["overlay"]);
        assert_eq!(env::var_os("AGENT_BROWSER_IDLE_TIMEOUT_MS"), before);
    }

    #[test]
    #[cfg_attr(not(feature = "migration"), ignore = "needs the TypeScript original")]
    fn live_original_browser_environment_fixtures() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let output = std::process::Command::new("node")
            .arg("crates/felan-daemon-bin/src/browser_authorization/record-environment.mjs")
            .current_dir(root)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }

    #[test]
    fn rejects_inherited_agent_browser_options_without_reading_values() {
        assert!(check_environment(["PATH", "FELAN_AGENT_BROWSER_HOME", "AGENT_BROWSER"]).is_ok());
        for key in [
            "AGENT_BROWSER_PROFILE",
            "agent_browser_home",
            "Agent_Browser_",
        ] {
            assert_eq!(
                check_environment(["PATH", key]).unwrap_err(),
                "Browser execution is unavailable with inherited agent-browser configuration. Start Felan without those overrides."
            );
        }
    }

    #[tokio::test]
    async fn no_console_cancels_before_attach_and_clears_status() {
        let context = felan_extension::ExtensionContext {
            status: Some(Arc::new(|id, value| {
                assert_eq!(id, "browser-authorization");
                assert_eq!(value, None);
                Ok(())
            })),
            ..Default::default()
        };
        let temp = tempfile::tempdir().unwrap();
        let runtime = felan_runtime::HostAgentRuntime::new(
            temp.path(),
            felan_runtime::HostAgentRuntimeOptions::new(
                temp.path().join("session"),
                temp.path().join("agent"),
            ),
        )
        .unwrap();
        let result = Authorization {
            runtime: Arc::new(runtime),
            home: None,
            write_config: None,
            scope: CancellationToken::new(),
        }
        .authorize(Request {
            origin: "http://127.0.0.1".into(),
            reason: "Check the fixture.".into(),
            authorization_policy: "ask".into(),
            context,
            signal: Default::default(),
            attach: Arc::new(|_, _| panic!("No attachment without consent")),
        })
        .await
        .unwrap();
        assert!(matches!(result, HostOutcome::Cancelled));
    }
}
