use super::chrome_devtools::Preflight;
use async_trait::async_trait;
use felan_ext_browser::attachment::{Connection, Lease, Request};
use felan_extension::ui::UiStatusSeverity;
use std::{borrow::Cow, path::Path, sync::Arc};
use tokio_util::sync::CancellationToken;

pub(super) enum Outcome {
    Authorized,
    Cancelled(Option<&'static str>),
    Unavailable(Cow<'static, str>),
}

pub(super) enum Consent {
    Once,
    Always,
}

pub(super) trait ApprovalLease: Lease {
    fn connected(&self) -> bool;
    fn connection(&self) -> &Connection;
}

#[async_trait]
pub(super) trait HostIo: Send + Sync {
    async fn consent(
        &self,
        origin: &str,
        reason: &str,
        signal: &CancellationToken,
    ) -> Result<Option<Consent>, ()>;
    async fn open_setup(&self, path: &Path, signal: &CancellationToken) -> Result<bool, ()>;
    async fn ready(&self, signal: &CancellationToken) -> Result<bool, ()>;
    async fn inspect(&self, signal: &CancellationToken) -> Result<Preflight, ()>;
    async fn lease(
        &self,
        connection: Connection,
        signal: &CancellationToken,
    ) -> Result<Arc<dyn ApprovalLease>, ()>;
    async fn persist(&self) -> Result<(), ()>;
    fn status(&self, text: Option<&str>) -> Result<(), ()>;
    fn notify(&self, severity: UiStatusSeverity, text: &str) -> Result<(), ()>;
}

pub(super) async fn authorize(
    request: &Request,
    local: bool,
    io: Option<&dyn HostIo>,
) -> Result<Outcome, String> {
    use Outcome::{Authorized, Cancelled, Unavailable};
    let Some(io) = io else {
        return Ok(Unavailable(
            "Existing-browser authorization requires a compatible authorization interface.".into(),
        ));
    };
    if !local {
        return Ok(Unavailable(
            "Existing-Chrome authorization requires the local host runtime.".into(),
        ));
    }
    let signal = &request.signal;
    if signal.is_cancelled() {
        return Ok(Cancelled(None));
    }
    let mut lease = None;
    let result: Result<Outcome, ()> = async {
        if request.authorization_policy != "always-allow" {
            let choice = io.consent(&request.origin, &request.reason, signal).await?;
            if choice.is_none() || signal.is_cancelled() {
                return Ok(Cancelled(Some("Existing-browser authorization was declined.")));
            }
            if matches!(choice, Some(Consent::Always)) && io.persist().await.is_err() {
                io.notify(UiStatusSeverity::Warning, "Always-allow could not be saved; this authorization will apply once.")?;
            }
        }
        io.status(Some(&format!("… Checking Chrome for {}", request.origin)))?;
        let mut preflight = io.inspect(signal).await?;
        check_cancelled(signal)?;
        if let Preflight::Disabled(pid, path) = preflight {
            io.notify(UiStatusSeverity::Info, "Chrome remote debugging is disabled. Enable it once in Chrome, then continue.")?;
            if !io.open_setup(&path, signal).await? {
                return Ok(Cancelled(Some("Chrome setup was cancelled.")));
            }
            check_cancelled(signal)?;
            if !io.ready(signal).await? {
                return Ok(Cancelled(Some("Existing-browser authorization retry was cancelled.")));
            }
            check_cancelled(signal)?;
            preflight = io.inspect(signal).await?;
            if matches!(&preflight, Preflight::Ready(rechecked, _) | Preflight::Disabled(rechecked, _) if *rechecked != pid) {
                return Ok(Unavailable("Chrome was replaced during setup. Request authorization again.".into()));
            }
        }
        check_cancelled(signal)?;
        let connection = match preflight {
            Preflight::Ready(_, connection) => connection,
            other => {
                let message = match other {
                    Preflight::Unavailable(reason) => reason,
                    _ => "Chrome remote debugging is still disabled.",
                };
                io.notify(UiStatusSeverity::Warning, message)?;
                return Ok(Unavailable(message.into()));
            }
        };
        let approval = io.lease(connection, signal).await?;
        lease = Some(approval.clone());
        check_cancelled(signal)?;
        io.status(Some(&format!("… Waiting for Chrome approval for {}", request.origin)))?;
        let connection = approval.connection();
        let attached = (request.attach)(Connection {
            port: connection.port,
            web_socket_path: connection.web_socket_path.clone(),
        }, Some(approval.clone())).await;
        check_cancelled(signal)?;
        if !attached.ready || !approval.connected() || approval.signal().is_cancelled() {
            let reason = attached.reason.map(Cow::Owned).unwrap_or(Cow::Borrowed("Chrome rejected the connection."));
            return Ok(Unavailable(reason));
        }
        Ok(Authorized)
    }.await;
    let result = result.unwrap_or_else(|()| {
        if signal.is_cancelled() {
            Cancelled(Some("Existing-browser authorization was cancelled."))
        } else {
            Unavailable("Chrome authorization could not be completed.".into())
        }
    });
    if !matches!(result, Authorized)
        && let Some(lease) = lease
    {
        let (closed, ()) = tokio::join!(biased; lease.close(), async { let _ = io.status(None); });
        if closed.is_err() {
            return Err("Chrome connection cleanup could not be confirmed.".into());
        }
    } else {
        let _ = io.status(None);
    }
    Ok(result)
}

fn check_cancelled(signal: &CancellationToken) -> Result<(), ()> {
    if signal.is_cancelled() {
        Err(())
    } else {
        Ok(())
    }
}

#[cfg(test)]
mod tests;
