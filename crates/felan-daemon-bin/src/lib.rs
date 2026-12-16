#[cfg(unix)]
mod browser_authorization;
#[cfg(unix)]
mod codex;
#[cfg(unix)]
mod credentials;
#[cfg(unix)]
mod mcp_callback;
#[cfg(unix)]
mod memory;
#[cfg(unix)]
mod platform;
#[cfg(unix)]
mod process_adapter;
#[cfg(unix)]
mod secret_storage;
#[cfg(unix)]
mod setup_dependencies;

#[cfg(unix)]
use felan_ext_antigravity::AntigravityExtension;
#[cfg(unix)]
use felan_ext_claude_code::ClaudeCodeExtension;
#[cfg(unix)]
use std::sync::Arc;
#[cfg(unix)]
struct Builtins {
    credentials: Arc<credentials::StoredCredentials>,
    claude_code: ClaudeCodeExtension,
    antigravity: AntigravityExtension,
}
#[cfg(unix)]
struct ProviderWorkerHooks<C, A> {
    claude_code: C,
    antigravity: A,
}
#[cfg(unix)]
#[async_trait::async_trait]
impl<C: felan_extension::Extension, A: felan_extension::Extension> felan_extension::Extension
    for ProviderWorkerHooks<C, A>
{
    fn name(&self) -> &str {
        "provider-worker-hooks"
    }

    async fn register(&self, init: &mut felan_extension::Init<'_>) -> felan_extension::Result<()> {
        self.claude_code.register(init).await?;
        self.antigravity.register(init).await
    }
}
#[cfg(unix)]
type Factory = fn(&Builtins) -> Box<dyn felan_extension::Extension>;
#[cfg(unix)]
const DEFAULT_HOST: &str = include_str!("host.json");

/// The host configuration this build starts with when the user has none.
pub fn default_host() -> &'static str {
    DEFAULT_HOST
}

/// The providers this build serves itself, each with the identity it reports for it. A client that asks which
/// build is installed computes the daemon's provider digest from these and the host configuration.
pub fn provider_identities() -> [(&'static str, &'static str); 4] {
    [
        (platform::SPEC, platform::IDENTITY),
        (browser_authorization::SPEC, browser_authorization::IDENTITY),
        (mcp_callback::SPEC, mcp_callback::IDENTITY),
        (memory::SPEC, memory::IDENTITY),
    ]
}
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
    ("@felan-ai/ext-mcp", |_| {
        Box::new(felan_ext_mcp::McpExtension)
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
    ("@felan-ai/ext-web-access", |_| {
        Box::new(felan_ext_web_access::WebAccessExtension)
    }),
    ("@felan-ai/ext-browser", |_| {
        Box::new(felan_ext_browser::BrowserExtension)
    }),
    ("@felan-ai/ext-background-bash", |_| {
        Box::new(felan_ext_background_bash::BackgroundBashExtension)
    }),
    ("@felan-ai/ext-codex", |_| Box::new(codex::Codex)),
    ("@felan-ai/ext-claude-code", |builtins| {
        Box::new(builtins.claude_code.clone())
    }),
    ("@felan-ai/ext-antigravity", |builtins| {
        Box::new(builtins.antigravity.clone())
    }),
    ("@felan-ai/ext-discretestack", |builtins| {
        Box::new(credentials::DiscreteStackSessionProvider(
            builtins.credentials.clone(),
        ))
    }),
    ("@felan-ai/ext-session-compaction", |_| {
        Box::new(felan_ext_session_compaction::SessionCompactionExtension)
    }),
    ("@felan-ai/ext-rtk-optimizer", |_| {
        Box::new(felan_ext_rtk_optimizer::RtkOptimizerExtension)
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
    ("@felan-ai/ext-insights", |_| {
        Box::new(felan_ext_insights::InsightsExtension)
    }),
    ("@felan-ai/ext-memory", |_| {
        Box::new(felan_ext_memory::MemoryExtension::with_worker_factory(
            Arc::new(memory::Worker),
        ))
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
/// ADR-027: the variable replaces OS-level host I/O with a fixture's. A production target never takes it.
fn fixture_host_io(production: bool, value: Option<&std::ffi::OsStr>) -> bool {
    !production && value.is_some_and(|s| s == "1")
}

/// The agent directory and the coordinator of a production target, or `None` for another target.
#[cfg(feature = "production-target")]
fn production_paths(
    args: &felan_daemon::target::LaunchArgs,
) -> felan_daemon::Result<Option<(std::path::PathBuf, std::path::PathBuf)>> {
    if args.target.kind != felan_daemon::target::TargetKind::Production {
        return Ok(None);
    }
    // The feature exists for the store check, which runs in a Linux container. On the user's
    // system a production store stays closed until cutover, also in a build that has the feature.
    if !cfg!(target_os = "linux") {
        return Err(felan_daemon::Error::new(
            "invalid_target",
            "Production daemon targets are disabled before cutover. Use an explicit isolated target.",
        ));
    }
    let resolved =
        felan_daemon::target::resolve_daemon_target(&args.target, std::path::Path::new(""))?;
    Ok(Some((
        resolved.agent_dir().to_owned(),
        resolved.coordinator().to_owned(),
    )))
}

#[cfg(not(feature = "production-target"))]
fn production_paths(
    _: &felan_daemon::target::LaunchArgs,
) -> felan_daemon::Result<Option<(std::path::PathBuf, std::path::PathBuf)>> {
    Ok(None)
}

async fn start(
    mut args: felan_daemon::target::LaunchArgs,
) -> felan_daemon::Result<felan_daemon::lifecycle::DaemonService> {
    use felan_daemon::{
        Error,
        lifecycle::{ServiceOptions, sibling_coordinator, start_service},
        provider::{LocalSetupOptions, local_installation_with_builtin_configs},
        server::SessionServer,
    };
    use std::path::Path;
    let invalid = || {
        Error::new(
            "invalid_target",
            "The daemon requires an isolated runtime, home and agent directory inside a temporary fixture.",
        )
    };
    let production = production_paths(&args)?;
    let is_production = production.is_some();
    let (agent, coordinator, trial_namespace) = if let Some((agent, coordinator)) = production {
        (agent, coordinator, None)
    } else if args.target.kind == felan_daemon::target::TargetKind::Trial {
        let resolved = felan_daemon::target::resolve_trial_target(&args.target.directory)?;
        resolved.assert_trial_environment()?;
        resolved.check_trial_data_paths()?;
        if let Some(path) = &mut args.host_config {
            *path = resolved.canonical(path).ok().filter(|path| path.is_file()).ok_or_else(|| Error::new(
                "invalid_target",
                "Explicit host configuration for a trial must be a file inside the trial home.",
            ))?;
        }
        resolved.prepare_trial_home()?;
        (
            resolved.agent_dir().to_owned(),
            resolved.coordinator().to_owned(),
            Some(resolved.namespace_id().to_owned()),
        )
    } else {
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
        (dir.join("agent"), sibling_coordinator(&dir)?, None)
    };
    let fixture = fixture_host_io(
        is_production,
        std::env::var_os("FELAN_DAEMON_FIXTURE_HOST_IO").as_deref(),
    );
    let http = Arc::new(felan_daemon::network::HttpSettings::load(&agent));
    let builtins = Builtins {
        credentials: Arc::new(credentials::StoredCredentials::open(&agent)?),
        claude_code: ClaudeCodeExtension::default(),
        antigravity: AntigravityExtension::default(),
    };
    let configs = EXTENSIONS
        .iter()
        .filter_map(|(name, create)| {
            create(&builtins)
                .config_definition()
                .map(|d| ((*name).into(), d))
        })
        .collect();
    let secrets = secret_storage::backend(fixture, &agent, trial_namespace);
    let (mut manager, mut factories) = local_installation_with_builtin_configs(
        EXTENSIONS.iter().map(|(name, _)| (*name).to_owned()),
        Default::default(),
        LocalSetupOptions {
            dependencies: Some(Arc::new(setup_dependencies::HostDependencies(
                builtins.antigravity.clone(),
            ))),
            http: Some(http.clone()),
            native_model_provider: Some(credentials::discretestack_host_provider(
                builtins.credentials.clone(),
            )),
            secrets: Some(Arc::new(felan_daemon::provider::SecretBackend::new(
                secrets.clone(),
            ))),
            ..Default::default()
        },
        configs,
    )?;
    manager.default_config = Some(DEFAULT_HOST);
    factories.insert(
        platform::SPEC.into(),
        Arc::new(
            platform::PlatformFactory::from_environment(|name| std::env::var(name).ok())
                .with_http(http.clone()),
        ),
    );
    manager
        .exports
        .insert(platform::SPEC.into(), platform::IDENTITY.into());
    factories.insert(
        browser_authorization::SPEC.into(),
        Arc::new(browser_authorization::Factory { fixture }),
    );
    manager.exports.insert(
        browser_authorization::SPEC.into(),
        browser_authorization::IDENTITY.into(),
    );
    factories.insert(
        mcp_callback::SPEC.into(),
        Arc::new(mcp_callback::Factory::new(fixture)),
    );
    manager
        .exports
        .insert(mcp_callback::SPEC.into(), mcp_callback::IDENTITY.into());
    factories.insert(memory::SPEC.into(), Arc::new(memory::Factory));
    manager
        .exports
        .insert(memory::SPEC.into(), memory::IDENTITY.into());
    manager.reported_digest =
        felan_daemon::host_config::ReportedDigest::new(args.provider_digest.clone());
    manager.reported_config_digest =
        felan_daemon::host_config::ReportedDigest::new(args.config_digest.clone());
    let claude_code = builtins.claude_code.clone();
    let antigravity = builtins.antigravity.clone();
    let work = SessionServer::new_with_worker_extension(
        Arc::new(move |package| {
            EXTENSIONS
                .iter()
                .find(|(name, _)| *name == package)
                .map(|(_, create)| create(&builtins))
        }),
        move |runtime| {
            Box::new(ProviderWorkerHooks {
                claude_code: claude_code.worker_for(runtime),
                antigravity: antigravity.worker_for(runtime),
            })
        },
    )
    .with_session_extension(|settings| {
        use felan_ext_codemode::{CodemodeExtension, LocalCodemodeMode};
        let mode = LocalCodemodeMode::from_settings(settings)
            .map_err(|message| Error::new("unavailable", message))?;
        Ok((mode != LocalCodemodeMode::Off).then(|| {
            Box::new(CodemodeExtension {
                mode,
                inline_budget: settings["codemode"]["inlineBudget"].as_f64(),
            }) as Box<dyn felan_extension::Extension>
        }))
    })
    .with_remote_secrets(secrets)
    .with_remote_http(http)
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

#[cfg(all(test, unix))]
mod tests {
    use super::{DEFAULT_HOST, EXTENSIONS};

    #[test]
    fn a_production_target_ignores_the_fixture_host_io_variable() {
        use std::ffi::OsStr;
        let io = super::fixture_host_io;
        assert!(io(false, Some(OsStr::new("1"))));
        assert!(!io(false, Some(OsStr::new("0"))));
        assert!(!io(false, None));
        assert!(!io(true, Some(OsStr::new("1"))));
    }

    #[test]
    fn default_host_lists_the_registered_extensions_in_order() {
        let host = felan_json::parse(DEFAULT_HOST).unwrap();
        let packages = host["extensions"]
            .as_array()
            .unwrap()
            .iter()
            .map(|entry| entry["package"].as_str().unwrap());
        assert!(packages.eq(EXTENSIONS.iter().map(|(name, _)| *name)));
        assert_eq!(host["services"].as_array().unwrap().len(), 15);
        assert_eq!(host["policy"]["projectTrust"], "ask");
        assert_eq!(host["policy"]["dependencyInstalls"], "allow");
    }
}
#[cfg(unix)]
felan_daemon::daemon_entry!(start);
#[cfg(not(unix))]
pub fn daemon_entry(_args: Vec<String>) -> std::process::ExitCode {
    std::process::ExitCode::FAILURE
}
