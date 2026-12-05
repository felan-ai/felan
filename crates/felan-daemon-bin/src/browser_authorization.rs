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
        || (command == "/usr/sbin/lsof" && result.code == 1 && result.stdout.is_empty())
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
        key.as_ref()
            .as_encoded_bytes()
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
        // The attachment manager deliberately replaces the host's messages with public diagnostics.
        Ok(match result {
            Outcome::Authorized => HostOutcome::Authorized,
            Outcome::Cancelled(_message) => HostOutcome::Cancelled,
            Outcome::Unavailable(_message) => HostOutcome::Unavailable,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
