#[cfg(unix)]
mod credentials;
#[cfg(unix)]
mod platform;
#[cfg(unix)]
mod process_adapter;

#[cfg(unix)]
use std::sync::Arc;
#[cfg(unix)]
type Factory = fn(&Arc<credentials::StoredCredentials>) -> Box<dyn felan_extension::Extension>;
#[cfg(unix)]
const EXTENSIONS: &[(&str, Factory)] = &[
    ("@felan-ai/ext-ask-user", |_| {
        Box::new(felan_ext_ask_user::AskUserExtension::default())
    }),
    ("@felan-ai/ext-subagents", |_| {
        Box::new(felan_ext_subagents::SubagentsExtension)
    }),
    ("@felan-ai/ext-tasks", |_| {
        Box::new(felan_ext_tasks::TasksExtension)
    }),
    ("@felan-ai/ext-prewalk", |_| {
        Box::new(felan_ext_prewalk::PrewalkExtension)
    }),
    ("@felan-ai/ext-felan-api", |_| {
        Box::new(felan_ext_felan_api::FelanApiExtension::default())
    }),
    ("@felan-ai/ext-model-tools", |_| {
        Box::new(felan_ext_model_tools::ModelToolsExtension)
    }),
    ("@felan-ai/ext-fusion", |_| {
        Box::new(felan_ext_fusion::FusionExtension)
    }),
    ("@felan-ai/ext-background-bash", |_| {
        Box::new(felan_ext_background_bash::BackgroundBashExtension)
    }),
    ("@felan-ai/ext-codex", |_| {
        Box::new(felan_ext_codex::CodexExtension)
    }),
    ("@felan-ai/ext-discretestack", |credentials| {
        Box::new(
            felan_ext_discretestack::DiscreteStackExtension::with_credentials(credentials.clone()),
        )
    }),
    ("@felan-ai/ext-session-compaction", |_| {
        Box::new(felan_ext_session_compaction::SessionCompactionExtension)
    }),
    ("@felan-ai/ext-markitdown", |_| {
        Box::new(felan_ext_markitdown::MarkitdownExtension::default())
    }),
    ("@felan-ai/ext-context", |_| {
        Box::new(felan_ext_context::ContextExtension)
    }),
    ("@felan-ai/ext-context-view", |_| {
        Box::new(felan_ext_context_view::ContextViewExtension)
    }),
    ("@felan-ai/ext-powerline", |_| {
        Box::new(felan_ext_powerline::PowerlineExtension)
    }),
    ("@felan-ai/ext-output-style", |_| {
        Box::new(felan_ext_output_style::OutputStyleExtension::default())
    }),
    ("@felan-ai/ext-prompt-history", |_| {
        Box::new(felan_ext_prompt_history::PromptHistoryExtension)
    }),
    ("@felan-ai/ext-session-title", |_| {
        Box::new(felan_ext_session_title::SessionTitleExtension)
    }),
];
#[cfg(unix)]
async fn start(
    args: felan_daemon::target::LaunchArgs,
) -> felan_daemon::Result<felan_daemon::lifecycle::DaemonService> {
    use felan_daemon::{
        Error,
        lifecycle::{ServiceOptions, sibling_coordinator, start_service},
        provider::local_installation,
        server::SessionServer,
    };
    use std::path::Path;
    let invalid = || {
        Error::new(
            "invalid_target",
            "The daemon requires an isolated runtime, home and agent directory inside a temporary fixture.",
        )
    };
    let tmp = Path::new("/tmp").canonicalize()?;
    let dir = args.target.directory.canonicalize()?;
    let root = dir.parent().ok_or_else(invalid)?;
    let env_path = |key| {
        std::env::var_os(key)
            .ok_or_else(invalid)
            .and_then(|p| std::fs::canonicalize(p).map_err(Into::into))
    };
    if root.parent() != Some(tmp.as_path())
        || !env_path("HOME")?.starts_with(root)
        || env_path("FELAN_AGENT_DIR")? != dir.join("agent")
        || args
            .target
            .store_roots
            .as_ref()
            .is_some_and(|roots| roots.iter().any(|r| r != &dir))
        || args
            .host_config
            .as_ref()
            .is_some_and(|p| !p.canonicalize().is_ok_and(|p| p.starts_with(root)))
    {
        return Err(invalid());
    }
    let (mut manager, mut factories) = local_installation(
        EXTENSIONS.iter().map(|(name, _)| (*name).to_owned()),
        Default::default(),
    )?;
    factories.insert(
        platform::SPEC.into(),
        Arc::new(platform::PlatformFactory::from_environment(|name| {
            std::env::var(name).ok()
        })),
    );
    manager
        .exports
        .insert(platform::SPEC.into(), platform::IDENTITY.into());
    manager.reported_digest =
        felan_daemon::host_config::ReportedDigest::new(args.provider_digest.clone());
    manager.reported_config_digest =
        felan_daemon::host_config::ReportedDigest::new(args.config_digest.clone());
    let coordinator = sibling_coordinator(&dir)?;
    let credentials = Arc::new(credentials::StoredCredentials::open(&dir.join("agent"))?);
    let work = SessionServer::new(Arc::new(move |package| {
        EXTENSIONS
            .iter()
            .find(|(name, _)| *name == package)
            .map(|(_, create)| create(&credentials))
    }))
    .with_detached_process_adapter(Arc::new(process_adapter::LocalProcessAdapter))
    .with_message_projector(Arc::new(|entry, message| {
        use felan_ext_session_compaction::presentation;
        if entry["type"] != "compaction" {
            return Ok(None);
        }
        let mut message = message.clone();
        message["customType"] = presentation::COMPACTION_MESSAGE_TYPE.into();
        message["details"] =
            presentation::for_entry(entry).map_err(|s| Error::new("unavailable", s))?;
        Ok(Some(message))
    }));
    start_service(
        args,
        ServiceOptions::new(manager, factories, coordinator),
        Arc::new(work),
    )
    .await
}
#[cfg(unix)]
felan_daemon::daemon_main!(start);
#[cfg(not(unix))]
fn main() -> std::process::ExitCode {
    std::process::ExitCode::FAILURE
}
