//! Local session analytics and portable reports.
mod analytics;
mod cache;
mod cli;
mod dashboard;
mod data;
mod date;
mod history;
mod markdown;
mod open_report;
mod parser;
mod report;
mod view;

#[cfg(test)]
mod tests;

use async_trait::async_trait;
use felan_extension::{
    Command, Extension, Init, Result,
    hooks::SessionShutdown,
    services::{Requirements, SESSIONS_HISTORY_SERVICE, SessionErrorCode, SessionsHistory},
    ui::{ExtensionUi, UiStatusSeverity},
};
use felan_runtime::{AgentRuntime, StorageScope};
use serde_json::json;
use std::{
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};
use tokio::{
    sync::{Mutex, mpsc},
    task::JoinHandle,
};
use tokio_util::sync::CancellationToken;

const DESCRIPTION: &str = "Generate a Felan Code session insights report";
const STATUS: &str = "insights";
const STOPPED: &str = "Insights stopped because this session is cancelling or closing.";

pub struct InsightsExtension;

#[async_trait]
impl Extension for InsightsExtension {
    fn name(&self) -> &str {
        "@felan-ai/ext-insights"
    }

    fn service_requirements(&self) -> Requirements {
        Requirements {
            required: vec![SESSIONS_HISTORY_SERVICE.key()],
            ..Default::default()
        }
    }

    async fn register(&self, init: &mut Init<'_>) -> Result<()> {
        let api = &init.api;
        let sessions = api
            .services
            .get(&SESSIONS_HISTORY_SERVICE)?
            .ok_or_else(|| {
                format!(
                    "Required service {} has no configured provider.",
                    SESSIONS_HISTORY_SERVICE.key()
                )
            })?;
        let app = Arc::new(App::new(sessions, api.runtime.clone(), api.ui.clone()));
        let registration = &api.registration;
        registration.on::<SessionShutdown>({
            let app = app.clone();
            move |_, _| {
                let app = app.clone();
                Box::pin(async move {
                    app.lifetime.cancel();
                    let _command = app.queue.lock().await;
                    Ok(None)
                })
            }
        })?;
        registration.register_command_with_completions(
            "insights",
            Command {
                description: Some(DESCRIPTION.into()),
                handler: Arc::new({
                    let app = app.clone();
                    move |args, ctx| {
                        let app = app.clone();
                        Box::pin(async move { app.run(args, ctx.signal.as_ref()).await })
                    }
                }),
            },
            Some(Arc::new(|args| {
                Box::pin(async { Ok(Some(cli::completions(args))) })
            })),
        )?;
        registration.on::<SessionShutdown>(move |_, _| {
            let app = app.clone();
            Box::pin(async move {
                app.presentation.dispose().await?;
                Ok(None)
            })
        })?;
        Ok(())
    }
}

struct App {
    sessions: Arc<dyn SessionsHistory>,
    runtime: Arc<dyn AgentRuntime>,
    ui: Arc<dyn ExtensionUi>,
    lifetime: CancellationToken,
    presentation: Arc<view::Presentation>,
    queue: Mutex<()>,
    clock: fn() -> Result<String>,
}

impl App {
    fn new(
        sessions: Arc<dyn SessionsHistory>,
        runtime: Arc<dyn AgentRuntime>,
        ui: Arc<dyn ExtensionUi>,
    ) -> Self {
        let lifetime = CancellationToken::new();
        let presentation = Arc::new(view::Presentation::new(
            ui.clone(),
            runtime.clone(),
            lifetime.clone(),
        ));
        Self {
            sessions,
            runtime,
            ui,
            lifetime,
            presentation,
            queue: Mutex::new(()),
            clock: current_time,
        }
    }

    async fn run(&self, args: &str, context: Option<&CancellationToken>) -> Result<()> {
        let _command = self.queue.lock().await;
        let signal = self.lifetime.child_token();
        if let Some(context) = context {
            if context.is_cancelled() {
                signal.cancel();
            }
            let mut work = std::pin::pin!(self.execute(args, &signal, Some(context.clone())));
            tokio::select! {
                output = &mut work => output,
                () = context.cancelled() => { signal.cancel(); work.await }
            }
        } else {
            self.execute(args, &signal, None).await
        }
    }

    async fn execute(
        &self,
        args: &str,
        signal: &CancellationToken,
        context: Option<CancellationToken>,
    ) -> Result<()> {
        ensure_active(signal)?;
        use UiStatusSeverity::{Error, Info, Warning};
        let options = match cli::parse(args) {
            Ok(options) => options,
            Err(error) => return self.ui.notify(Error, &error).await,
        };
        self.ui.notify(Info, "Scanning available sessions…").await?;
        let list = history::list_visible(&*self.sessions, signal).await;
        ensure_active(signal)?;
        let references = match list {
            Ok(items) => items,
            Err(history::ReadError::Service(SessionErrorCode::Unavailable)) => {
                self.stopped().await;
                return Ok(());
            }
            Err(history::ReadError::Service(code)) => {
                return self
                    .ui
                    .notify(
                        Error,
                        &format!("Could not list sessions ({}).", history::code_name(code)),
                    )
                    .await;
            }
            Err(_) => return self.ui.notify(Error, "Could not list sessions.").await,
        };
        let storage = self.runtime.storage(StorageScope::Agent);
        let total = references.len();
        let (progress_tx, progress_task) = progress_ui(self.ui.clone(), total);
        let shown = AtomicUsize::new(usize::MAX);
        let progress = |done: usize| {
            let percent = done * 100 / total.max(1);
            if shown.swap(percent, Ordering::Relaxed) != percent {
                let _ = progress_tx.send(done);
            }
        };
        progress(0);
        let scan = cache::scan(
            storage,
            &*self.sessions,
            &references,
            options.refresh,
            progress,
            signal,
        )
        .await;
        if matches!(
            scan,
            Err(history::ReadError::Service(SessionErrorCode::Unavailable))
        ) {
            self.stopped().await;
        }
        drop(progress_tx);
        let _ = progress_task.await;
        let scan = match scan {
            Ok(scan) => scan,
            Err(history::ReadError::Service(SessionErrorCode::Unavailable)) => return Ok(()),
            Err(error) => return Err(error.to_string()),
        };
        let loaded = dashboard::without_shared_entries(scan.loaded);
        if !scan.skipped.is_empty() {
            let skipped = scan.skipped.values().sum::<usize>();
            let reasons = scan
                .skipped
                .iter()
                .map(|(reason, count)| format!("{reason} {count}"))
                .collect::<Vec<_>>()
                .join(", ");
            self.ui
                .notify(
                    Warning,
                    &format!(
                        "Skipped {skipped} of {total} sessions that could not be read ({reasons})."
                    ),
                )
                .await?;
        }
        let generated_at = (self.clock)()?;
        let since_range = options.since_days.map(|days| format!("{days}d"));
        let sessions = dashboard::sessions_for_range(
            &loaded,
            since_range.as_deref().unwrap_or("all"),
            &generated_at,
        );
        if sessions.is_empty() {
            return self
                .ui
                .notify(Warning, "No valid sessions found for the selected range.")
                .await;
        }
        let mut analytics = analytics::compute_analytics(sessions, &generated_at);
        analytics["cache"] = json!({"root":storage.root().to_string_lossy(),"refreshed":options.refresh,"versions":{"schema":"2","parser":cache::PARSER_VERSION},"sessionMeta":{"hits":scan.hits,"misses":scan.misses,"writes":scan.writes,"errors":scan.errors}});
        let formats: &[&str] = if options.markdown {
            &["html", "markdown"]
        } else {
            &["html"]
        };
        analytics["export"] = json!({"generatedAt":generated_at,"outputFormats":formats});
        ensure_active(signal)?;
        let report_path = self
            .write_report(
                "felan-insights.html",
                &report::render_report(&analytics),
                signal,
            )
            .await?;
        ensure_active(signal)?;
        if options.markdown {
            self.write_report(
                "felan-insights.md",
                &markdown::generate_markdown(&analytics),
                signal,
            )
            .await?;
        }
        ensure_active(signal)?;
        self.ui
            .notify(Info, &format!("Insights report ready: {report_path}"))
            .await?;
        if options.open_report {
            ensure_active(signal)?;
            self.presentation
                .show(
                    view::Report {
                        path: report_path,
                        generated_at,
                        loaded,
                    },
                    since_range.unwrap_or_else(|| "30d".into()),
                    signal.clone(),
                    context,
                )
                .await?;
        }
        Ok(())
    }

    async fn stopped(&self) {
        let _ = self.ui.notify(UiStatusSeverity::Warning, STOPPED).await;
    }

    async fn write_report(
        &self,
        name: &str,
        content: &str,
        signal: &CancellationToken,
    ) -> Result<String> {
        ensure_active(signal)?;
        if !valid_report_name(name) {
            return Err("Insights session operation failed.".into());
        }
        let storage = self.runtime.storage(StorageScope::Agent);
        let directory = Path::new("insights-reports");
        storage
            .mkdir(directory, true)
            .await
            .map_err(|_| "Insights session operation failed.")?;
        ensure_active(signal)?;
        let relative = directory.join(name);
        storage
            .write_file(&relative, content.as_bytes())
            .await
            .map_err(|_| "Insights session operation failed.")?;
        ensure_active(signal)?;
        Ok(format!(
            "{}/insights-reports/{name}",
            storage.root().display()
        ))
    }
}

fn valid_report_name(name: &str) -> bool {
    let bytes = name.as_bytes();
    bytes.len() <= 128
        && bytes.first().is_some_and(u8::is_ascii_alphanumeric)
        && bytes
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
        && !name.contains("..")
}

fn current_time() -> Result<String> {
    let now = time::OffsetDateTime::now_utc().unix_timestamp_nanos() / 1_000_000;
    i64::try_from(now)
        .ok()
        .and_then(date::iso)
        .ok_or_else(|| "Insights generation time is out of range.".into())
}

fn ensure_active(signal: &CancellationToken) -> Result<()> {
    if signal.is_cancelled() {
        Err("Insights request cancelled.".into())
    } else {
        Ok(())
    }
}

fn progress_ui(
    ui: Arc<dyn ExtensionUi>,
    total: usize,
) -> (mpsc::UnboundedSender<usize>, JoinHandle<()>) {
    let (tx, mut rx) = mpsc::unbounded_channel();
    let task = tokio::spawn(async move {
        while let Some(done) = rx.recv().await {
            let text = format!("Insights: scanning sessions {done}/{total}");
            if let Ok(status) = serde_json::from_value(
                json!({"id":STATUS,"kind":"status","key":STATUS,"value":{"kind":"text","text":text},"fallback":text}),
            ) {
                let _ = ui.status(status).await;
            }
        }
        let _ = ui.remove_status(STATUS).await;
    });
    (tx, task)
}
