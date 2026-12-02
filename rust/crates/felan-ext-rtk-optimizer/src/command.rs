use crate::{Optimizer, runtime::Status, shapes::js_space};
use felan_extension::{
    Command, CompletionItem, ExtensionContext, Registration, Result,
    services::InstallResult,
    ui::UiStatusSeverity::{self, Error, Info, Warning},
};
use std::sync::Arc;

const USAGE: &str = "Usage: /rtk [show|verify|install|help]";
const SUBCOMMANDS: [(&str, &str); 4] = [
    ("show", "Show current RTK configuration and runtime status"),
    ("verify", "Check whether rtk is available in the runtime"),
    ("install", "Run the pinned official RTK installer"),
    ("help", "Show command usage"),
];

pub(crate) fn register(reg: &Registration, optimizer: Arc<Optimizer>) -> Result<()> {
    let can_install = optimizer.dependencies.is_some();
    reg.register_command_with_completions(
        "rtk",
        Command {
            description: Some("Configure RTK rewriting and output compaction".into()),
            handler: Arc::new(move |args, ctx| {
                let optimizer = optimizer.clone();
                Box::pin(async move { optimizer.command(args, ctx).await })
            }),
        },
        Some(Arc::new(move |prefix| {
            Box::pin(async move {
                let prefix = prefix.trim_start_matches(js_space).to_lowercase();
                if prefix.contains(' ') {
                    return Ok(None);
                }
                let matches: Vec<_> = SUBCOMMANDS
                    .iter()
                    .filter(|(name, _)| {
                        name.starts_with(&prefix) && (*name != "install" || can_install)
                    })
                    .map(|(name, description)| CompletionItem {
                        value: (*name).into(),
                        label: (*name).into(),
                        description: Some((*description).into()),
                    })
                    .collect();
                Ok((!matches.is_empty()).then_some(matches))
            })
        })),
    )
}

impl Optimizer {
    async fn command(&self, args: &str, ctx: &ExtensionContext) -> Result<()> {
        let (level, text): (UiStatusSeverity, String) = match args
            .trim_matches(js_space)
            .to_lowercase()
            .as_str()
        {
            "" => (
                Info,
                "Configure RTK through /settings. Use /rtk show to inspect the resolved settings."
                    .into(),
            ),
            "help" => (Info, USAGE.into()),
            "show" => (Info, self.summary()),
            "verify" => {
                let status = self.refresh(false).await;
                status_notice(&status, "RTK is available", "RTK is unavailable", Warning)
            }
            "install" => self.install(ctx).await?,
            _ => (Warning, USAGE.into()),
        };
        self.ui.notify(level, &text).await
    }

    fn summary(&self) -> String {
        let status = self.status();
        let runtime = if status.available {
            "available".to_owned() + &in_parens(status.version.as_deref())
        } else {
            "missing".to_owned() + &in_parens(status.error.as_deref())
        };
        let mode = if self.config.suggest {
            "suggest"
        } else {
            "rewrite"
        };
        let o = &self.config.output;
        format!(
            "enabled={}, mode={mode}, rtk={runtime}, compaction={}, readCompaction={}, sourceFilter={}, commandTools=bash,exec_command,write_stdin",
            self.config.enabled, o.enabled, o.read_compaction, o.source_filtering
        )
    }

    async fn install(&self, ctx: &ExtensionContext) -> Result<(UiStatusSeverity, String)> {
        let Some(dependencies) = &self.dependencies else {
            return Ok((
                Warning,
                "RTK installation is unavailable: no runtime-dependencies provider is configured."
                    .into(),
            ));
        };
        let Ok(_job) = self.install_job.try_lock() else {
            return Ok((Warning, "RTK installation is already in progress.".into()));
        };
        let signal = self.setup.child_token();
        if signal.is_cancelled() || ctx.signal.as_ref().is_some_and(|s| s.is_cancelled()) {
            return Err("This operation was aborted".into());
        }
        let request = dependencies.install("rtk", Some(&signal));
        let result = if let Some(caller) = &ctx.signal {
            tokio::pin!(request);
            tokio::select! {
                biased;
                () = caller.cancelled() => {
                    signal.cancel();
                    request.await
                }
                result = &mut request => result,
            }
        } else {
            request.await
        };
        match result {
            Ok(InstallResult::Installed) => {
                let _refresh = self.refresh.lock().await;
                let status = self.inspect().await;
                Ok(status_notice(
                    &status,
                    "RTK installed successfully",
                    "RTK installation failed",
                    Error,
                ))
            }
            Ok(InstallResult::Cancelled(message) | InstallResult::Unavailable(message)) => {
                Ok((Warning, message))
            }
            Err(error)
                if signal.is_cancelled()
                    && matches!(error.as_str(), "This operation was aborted" | "AbortError") =>
            {
                Ok((Warning, "RTK setup request cancelled.".into()))
            }
            Err(error) => Err(error),
        }
    }
}

fn in_parens(value: Option<&str>) -> String {
    value
        .filter(|v| !v.is_empty())
        .map_or(String::new(), |v| format!(" ({v})"))
}

fn status_notice(
    status: &Status,
    success: &str,
    failure: &str,
    failure_level: UiStatusSeverity,
) -> (UiStatusSeverity, String) {
    if status.available {
        (
            Info,
            format!("{success}{}.", in_parens(status.version.as_deref())),
        )
    } else {
        let detail = status
            .error
            .as_deref()
            .filter(|v| !v.is_empty())
            .map_or(".".into(), |v| format!(": {v}"));
        (failure_level, format!("{failure}{detail}"))
    }
}
