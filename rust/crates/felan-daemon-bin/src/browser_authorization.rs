use async_trait::async_trait;
use felan_daemon::{
    Error, Result,
    provider::{
        CreateContext, Declaration, Instance, ProviderFactory, ProviderHooks, ProviderScope,
        Service,
    },
};
use felan_ext_browser::attachment::{
    BROWSER_AUTHORIZATION_SERVICE, BrowserAuthorizationService, HostOutcome, Request,
};
use felan_extension::services::ProvidedService;
use felan_runtime::RuntimeKind;
use std::{ffi::OsStr, sync::Arc};

pub(crate) const SPEC: &str = "@felan-ai/felan/providers/browser-authorization";
pub(crate) const IDENTITY: &str = "felan-daemon-bin/browser-authorization/v1";

pub(crate) struct Factory;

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
                local: session.runtime.kind() == RuntimeKind::Host,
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
    local: bool,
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
        if !self.local {
            return Ok(HostOutcome::Unavailable);
        }
        if request.signal.is_cancelled() {
            return Ok(HostOutcome::Cancelled);
        }
        let _ = request.context.set_status("browser-authorization", None);
        // Until the host can present consent, no policy can start Chrome discovery.
        Ok(if request.authorization_policy == "always-allow" {
            HostOutcome::Unavailable
        } else {
            HostOutcome::Cancelled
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
        let result = Authorization { local: true }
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
