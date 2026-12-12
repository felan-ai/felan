use crate::{State, conversion, diagnostic, linked_call};
use felan_extension::{
    Result,
    services::{InstallResult, RuntimeDependenciesService},
    ui::UiStatusSeverity::{Info, Warning},
};
use felan_runtime::CancellationToken;
use futures::FutureExt;
use std::sync::Arc;
use tokio::sync::oneshot;

const SHUTDOWN: &str = "MarkItDown PDF conversion was cancelled by session shutdown";

impl State {
    pub(crate) async fn command(
        self: &Arc<Self>,
        args: &str,
        signal: Option<CancellationToken>,
    ) -> Result<()> {
        let action = args.trim_matches(diagnostic::whitespace);
        if action.eq_ignore_ascii_case("install") {
            let Some(provider) = self.dependencies.clone() else {
                return self.ui.notify(Warning, "MarkItDown installation is unavailable: no runtime-dependencies provider is configured.").await;
            };
            let job = {
                let mut install = self.install.lock().unwrap();
                if install.is_some() {
                    None
                } else {
                    let (tx, rx) = oneshot::channel();
                    let job = async move { rx.await.map_err(|e| e.to_string())? }
                        .boxed()
                        .shared();
                    *install = Some(job.clone());
                    let state = self.clone();
                    tokio::spawn(async move {
                        let linked = state.shutdown.child_token();
                        let outcome =
                            linked_call(signal, &linked, state.install(provider.as_ref(), &linked))
                                .await;
                        let mut admission = state.install.lock().unwrap();
                        admission.take();
                        let _ = tx.send(outcome);
                    });
                    Some(job)
                }
            };
            return match job {
                Some(job) => job.await,
                None => {
                    self.ui
                        .notify(Warning, "MarkItDown installation is already in progress.")
                        .await
                }
            };
        }
        if !action.is_empty() {
            return self
                .ui
                .notify(Warning, "Usage: /markitdown [install]")
                .await;
        }
        let (level, status) = match self.detect(true, None).await? {
            Ok(i) => (Info, format!("ready ({}, version {})", i.source, i.version)),
            Err(e) => (Warning, format!("unavailable ({e})")),
        };
        self.ui.notify(level,&format!("MarkItDown document reader\nStatus: {status}\nConverted: {}\nExcluded images: .jpg, .jpeg, .png, .bmp, .tiff, .tif, .gif, .webp\nInput limit: 20 MiB\nOutput limit: 10 MiB\nTimeout: 60 seconds\nSession cache: {}\n\nFelan installs the managed version on the first PDF or Office document read that needs it when host policy allows. Use /markitdown install or /dependencies to request installation.",conversion::EXTENSIONS.join(", "),conversion::cache_directory(self.runtime.as_ref()))).await
    }

    async fn install(
        &self,
        provider: &dyn RuntimeDependenciesService,
        signal: &CancellationToken,
    ) -> Result<()> {
        if self.shutdown.is_cancelled() {
            return Err(SHUTDOWN.into());
        }
        if signal.is_cancelled() {
            return Err("This operation was aborted".into());
        }
        let outcome = match provider.install("markitdown", Some(signal)).await {
            Ok(result) => result,
            Err(error)
                if signal.is_cancelled()
                    && matches!(
                        error.as_str(),
                        "AbortError" | "This operation was aborted" | SHUTDOWN
                    ) =>
            {
                InstallResult::Cancelled("MarkItDown setup request cancelled.".into())
            }
            Err(error) => return Err(error),
        };
        match outcome {
            InstallResult::Cancelled(message) | InstallResult::Unavailable(message) => {
                self.ui.notify(Warning, &message).await
            }
            InstallResult::Installed => match self.detect(true, None).await? {
                Ok(i) => {
                    self.ui
                        .notify(
                            Info,
                            &format!(
                                "MarkItDown installed ({}, version {}).",
                                i.source, i.version
                            ),
                        )
                        .await
                }
                Err(e) => {
                    self.ui
                        .notify(
                            Warning,
                            &format!(
                                "MarkItDown installation could not be verified: {}",
                                diagnostic::clean(
                                    &e,
                                    1200,
                                    "conversion failed without diagnostics"
                                )
                            ),
                        )
                        .await
                }
            },
        }
    }
}
