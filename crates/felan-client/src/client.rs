mod driver;

use std::{
    sync::{Arc, RwLock},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use felan_protocol::{
    ClientKind, ControlResponse, DaemonIdentity, HelloResult, HostComposition, InteractionKind,
    Operation, OperationParams, OperationResponse, OperationResult, OperationSpec, UiCapability,
};
use indexmap::IndexMap;
use serde_json::Value;
use tokio::{
    sync::{broadcast, mpsc, oneshot, watch},
    time::Instant,
};
use uuid::Uuid;

use crate::{
    DaemonTarget, Error, LaunchCommand, ResolvedDaemonTarget, Result,
    control::{self, ControlOperation},
    diagnostics::{BlockedReason, ClientDiagnostic},
    reducer::{SessionState, SessionStatus, items},
    transport::{Connector, local_connector},
};

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum ConnectionStatus {
    #[default]
    Disconnected,
    Connecting,
    Ready,
    Incompatible,
    Blocked,
    Closed,
}

#[derive(Clone, Debug, Default)]
pub struct AttachOptions {
    pub require_acp_strict: bool,
    pub session_dir: Option<String>,
}

#[derive(Clone, Debug)]
pub struct AttachmentState {
    pub id: String,
    pub state: SessionState,
    pub options: AttachOptions,
    pub binding: Option<String>,
    pub live_since: Option<Instant>,
    pub blocked: Option<BlockedReason>,
}

#[derive(Clone, Debug, Default)]
pub struct RequestOptions {
    pub session: Option<String>,
    pub id: Option<String>,
}

#[derive(Clone, Debug)]
pub struct RequestState {
    pub id: String,
    pub op: Operation,
    pub attempts: u8,
    pub response: Option<Arc<Value>>,
}

#[derive(Clone, Copy, Debug)]
pub struct Reconnection {
    pub attempt: u64,
    pub retry_at: Instant,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ExpectedComposition {
    pub manager_package: String,
    pub manager_version: String,
    pub provider_digest: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct DaemonBuildMismatch {
    pub daemon_version: String,
    pub expected_daemon_version: Option<String>,
    pub composition: Option<HostComposition>,
    pub expected_composition: Option<ExpectedComposition>,
    pub active_work: Option<u64>,
}

#[derive(Clone, Debug, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InstalledClientBuild {
    pub daemon_version: String,
    pub composition: HostComposition,
}

pub fn daemon_matches_installed_build(
    mismatch: &DaemonBuildMismatch,
    installed: &InstalledClientBuild,
) -> bool {
    mismatch.daemon_version == installed.daemon_version
        && mismatch.composition.as_ref().is_some_and(|running| {
            running.manager_package == installed.composition.manager_package
                && running.manager_version == installed.composition.manager_version
                && running.provider_digest == installed.composition.provider_digest
        })
}

pub struct SessionClientOptions {
    pub target: DaemonTarget,
    pub client_version: String,
    pub kind: ClientKind,
    pub interaction_kinds: Vec<InteractionKind>,
    pub capabilities: Vec<UiCapability>,
    pub expected: Option<DaemonIdentity>,
    pub expected_daemon_version: Option<String>,
    pub expected_composition: Option<ExpectedComposition>,
    pub connector: Option<Connector>,
    pub launch: Option<LaunchCommand>,
    pub request_timeout: Duration,
    pub retries: u8,
    pub reconnect_attempts: Option<u64>,
    pub reconnect_delay: Duration,
    pub reconnect_max_delay: Duration,
}

impl SessionClientOptions {
    pub fn new(target: DaemonTarget, client_version: impl Into<String>, kind: ClientKind) -> Self {
        Self {
            target,
            client_version: client_version.into(),
            kind,
            interaction_kinds: Vec::new(),
            capabilities: Vec::new(),
            expected: None,
            expected_daemon_version: None,
            expected_composition: None,
            connector: None,
            launch: None,
            request_timeout: Duration::from_secs(5),
            retries: 2,
            reconnect_attempts: None,
            reconnect_delay: Duration::from_millis(250),
            reconnect_max_delay: Duration::from_secs(10),
        }
    }
}

#[derive(Default)]
struct View {
    status: ConnectionStatus,
    connection_error: Option<Error>,
    reconnection: Option<Reconnection>,
    identity: Option<DaemonIdentity>,
    hello: Option<Arc<HelloResult>>,
    mismatch: Option<DaemonBuildMismatch>,
    incompatible_active_work: Option<u64>,
    attachments: IndexMap<String, AttachmentState>,
    requests: IndexMap<String, RequestState>,
    interactions: IndexMap<String, Value>,
}

type Reply = oneshot::Sender<Result<Arc<Value>>>;
type ConnectReply = oneshot::Sender<Result<Arc<HelloResult>>>;

enum Command {
    Connect(Option<DaemonIdentity>, ConnectReply),
    Request(Operation, Value, RequestOptions, Reply),
    Attach(String, AttachOptions, Reply),
    RetryAttach(String, Reply),
    Detach(String, Reply),
    Close(oneshot::Sender<()>),
}

#[derive(Clone)]
pub struct SessionClient {
    target: Arc<ResolvedDaemonTarget>,
    connector: Connector,
    request_timeout: Duration,
    commands: mpsc::Sender<Command>,
    view: Arc<RwLock<View>>,
    changes: watch::Receiver<u64>,
    native: broadcast::Sender<Arc<Value>>,
    diagnostics: broadcast::Sender<ClientDiagnostic>,
}

fn closed_error() -> Error {
    Error::new("closed", "Client is closed")
}

impl SessionClient {
    pub fn new(mut options: SessionClientOptions) -> Result<Self> {
        let target = Arc::new(ResolvedDaemonTarget::resolve(options.target.clone())?);
        if let Some(expected) = &options.expected {
            target.assert_identity(expected, expected)?;
        }
        if options
            .expected_daemon_version
            .as_ref()
            .is_some_and(|version| version.is_empty() || version.len() > 128)
        {
            return Err(Error::new(
                "invalid_client",
                "Invalid expected daemon version.",
            ));
        }
        if !(Duration::from_millis(1)..=Duration::from_secs(60)).contains(&options.request_timeout)
            || options.retries > 5
            || options.reconnect_delay > Duration::from_secs(10)
            || options.reconnect_max_delay > Duration::from_secs(300)
            || options
                .reconnect_attempts
                .is_some_and(|n| n > (1_u64 << 53) - 1)
        {
            return Err(Error::new("invalid_client", "Invalid client limit"));
        }
        options.reconnect_max_delay = options.reconnect_max_delay.max(options.reconnect_delay);
        let runtime = tokio::runtime::Handle::try_current()
            .map_err(|_| Error::new("invalid_client", "SessionClient requires a Tokio runtime"))?;
        let connector = options.connector.take().unwrap_or_else(local_connector);
        let (commands, inbox) = mpsc::channel(felan_protocol::limits::INFLIGHT_REQUESTS);
        let (revision, changes) = watch::channel(0);
        let (native, _) = broadcast::channel(256);
        let (diagnostics, _) = broadcast::channel(256);
        let view = Arc::new(RwLock::new(View {
            identity: options.expected.clone(),
            ..View::default()
        }));
        let client = Self {
            target,
            connector,
            request_timeout: options.request_timeout,
            commands,
            view,
            changes,
            native,
            diagnostics,
        };
        runtime.spawn(driver::Driver::new(&client, options, revision).run(inbox));
        Ok(client)
    }

    pub fn target(&self) -> &ResolvedDaemonTarget {
        &self.target
    }
    pub(crate) fn connector(&self) -> &Connector {
        &self.connector
    }
    pub(crate) fn request_timeout(&self) -> Duration {
        self.request_timeout
    }
    pub fn status(&self) -> ConnectionStatus {
        self.read(|v| v.status)
    }
    pub fn connection_error(&self) -> Option<Error> {
        self.read(|v| {
            v.connection_error
                .clone()
                .filter(|_| v.status == ConnectionStatus::Blocked)
        })
    }
    pub fn identity(&self) -> Option<DaemonIdentity> {
        self.read(|v| v.identity.clone())
    }
    pub fn capabilities(&self) -> Option<Arc<HelloResult>> {
        self.read(|v| v.hello.clone())
    }
    pub fn build_mismatch(&self) -> Option<DaemonBuildMismatch> {
        self.read(|v| {
            v.mismatch
                .clone()
                .filter(|_| v.status == ConnectionStatus::Ready)
        })
    }
    pub fn incompatible_active_work(&self) -> Option<u64> {
        self.read(|v| {
            v.incompatible_active_work
                .filter(|_| v.status == ConnectionStatus::Incompatible)
        })
    }
    pub fn reconnection(&self) -> Option<Reconnection> {
        self.read(|v| v.reconnection)
    }
    pub fn subscribe(&self) -> watch::Receiver<u64> {
        self.changes.clone()
    }
    pub fn subscribe_presentation(&self) -> broadcast::Receiver<Arc<Value>> {
        self.native.subscribe()
    }
    pub fn subscribe_diagnostics(&self) -> broadcast::Receiver<ClientDiagnostic> {
        self.diagnostics.subscribe()
    }

    pub fn with_attachment<T>(
        &self,
        session: &str,
        inspect: impl FnOnce(Option<&AttachmentState>) -> T,
    ) -> T {
        self.read(|v| inspect(v.attachments.get(session)))
    }

    pub fn get_attachment(&self, session: &str) -> Option<AttachmentState> {
        self.with_attachment(session, |attachment| attachment.cloned())
    }

    pub fn get_request(&self, id: &str) -> Option<RequestState> {
        self.read(|v| {
            v.requests
                .get(id)
                .or_else(|| v.requests.get(&id.to_ascii_lowercase()))
                .cloned()
        })
    }

    pub fn get_interactions(&self, include_sessions: bool) -> Vec<Value> {
        self.read(|v| {
            let mut rows: IndexMap<&str, &Value> = v
                .interactions
                .iter()
                .map(|(k, v)| (k.as_str(), v))
                .collect();
            if include_sessions {
                for attachment in v
                    .attachments
                    .values()
                    .filter(|a| a.state.status == SessionStatus::Live)
                {
                    if let Some(snapshot) = &attachment.state.snapshot {
                        for item in items(&snapshot["interactions"])
                            .iter()
                            .filter(|i| matches!(i["state"].as_str(), Some("waiting" | "deferred")))
                        {
                            if let Some(id) = item["id"].as_str() {
                                rows.insert(id, item);
                            }
                        }
                    }
                }
            }
            rows.into_values().cloned().collect()
        })
    }

    fn read<T>(&self, inspect: impl FnOnce(&View) -> T) -> T {
        inspect(
            &self
                .view
                .read()
                .unwrap_or_else(std::sync::PoisonError::into_inner),
        )
    }

    async fn submit<T>(&self, command: impl FnOnce(oneshot::Sender<T>) -> Command) -> Result<T> {
        let (send, receive) = oneshot::channel();
        self.commands
            .send(command(send))
            .await
            .map_err(|_| closed_error())?;
        receive.await.map_err(|_| closed_error())
    }

    pub async fn connect(&self) -> Result<Arc<HelloResult>> {
        self.connect_replacing(None).await
    }

    pub async fn connect_replacing(
        &self,
        replacing: Option<DaemonIdentity>,
    ) -> Result<Arc<HelloResult>> {
        self.submit(|reply| Command::Connect(replacing, reply))
            .await?
    }

    pub async fn request(
        &self,
        op: Operation,
        params: Value,
        options: RequestOptions,
    ) -> Result<Arc<Value>> {
        if matches!(op, Operation::Hello | Operation::Attach | Operation::Detach) {
            return Err(Error::new(
                "invalid_request",
                "Use connect, attach or detach for connection bindings",
            ));
        }
        self.submit(|reply| Command::Request(op, params, options, reply))
            .await?
    }

    pub async fn request_typed<O: OperationSpec>(
        &self,
        params: OperationParams<O>,
        options: RequestOptions,
    ) -> Result<OperationResponse<OperationResult<O>>> {
        let reply = self
            .request(O::OP, serde_json::to_value(params)?, options)
            .await?;
        Ok(serde_json::from_value((*reply).clone())?)
    }

    pub async fn attach(
        &self,
        session: impl Into<String>,
        options: AttachOptions,
    ) -> Result<Arc<Value>> {
        self.submit(|reply| Command::Attach(session.into(), options, reply))
            .await?
    }

    pub async fn retry_attach(&self, session: impl Into<String>) -> Result<Arc<Value>> {
        self.submit(|reply| Command::RetryAttach(session.into(), reply))
            .await?
    }

    pub async fn detach(&self, session: impl Into<String>) -> Result<Arc<Value>> {
        self.submit(|reply| Command::Detach(session.into(), reply))
            .await?
    }

    pub async fn control(&self, op: ControlOperation) -> Result<ControlResponse> {
        self.control_with_timeout(op, self.request_timeout).await
    }

    pub async fn request_daemon_restart(
        &self,
        force: bool,
        status: Option<&ControlResponse>,
        on_hold: impl FnOnce(),
    ) -> Result<ControlResponse> {
        control::request_daemon_restart(self, force, status, on_hold).await
    }

    pub(crate) async fn control_with_timeout(
        &self,
        op: ControlOperation,
        wait: Duration,
    ) -> Result<ControlResponse> {
        if self.status() == ConnectionStatus::Closed {
            return Err(closed_error());
        }
        let identity = self.identity().ok_or_else(|| {
            Error::new(
                "target_mismatch",
                "Control requires a verified daemon identity",
            )
        })?;
        tokio::select! {
            result = control::exchange(&self.target, &self.connector, &identity, wait, op) => result,
            () = self.closed() => Err(Error::new("indeterminate", "Control outcome is indeterminate")),
        }
    }

    pub async fn close(&self) {
        let _ = self.submit(Command::Close).await;
    }

    pub(crate) async fn closed(&self) {
        let mut changes = self.subscribe();
        while self.status() != ConnectionStatus::Closed && changes.changed().await.is_ok() {}
    }
}

pub(crate) fn epoch_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |time| time.as_millis() as u64)
}

pub fn new_request_id(now_millis: Option<u64>) -> Result<String> {
    let now = now_millis.unwrap_or_else(epoch_millis);
    if now > 0xffff_ffff_ffff {
        return Err(Error::new("invalid_request", "Invalid request timestamp"));
    }
    let mut bytes = *Uuid::new_v4().as_bytes();
    bytes[..6].copy_from_slice(&now.to_be_bytes()[2..]);
    bytes[6] = (bytes[6] & 15) | 0x70;
    Ok(Uuid::from_bytes(bytes).to_string())
}

pub fn format_daemon_build_mismatch(mismatch: &DaemonBuildMismatch, recovery: &str) -> String {
    if let Some(expected) = mismatch
        .expected_daemon_version
        .as_ref()
        .filter(|v| **v != mismatch.daemon_version)
    {
        format!(
            "Daemon {} is running; this installation expects {expected}. {recovery}",
            mismatch.daemon_version
        )
    } else {
        format!(
            "Daemon {} is running a different package/provider build from this installation. {recovery}",
            mismatch.daemon_version
        )
    }
}

pub async fn watch_daemon_build_mismatch(
    client: &SessionClient,
    recovery: &str,
    mut warn: impl FnMut(&str),
) {
    let mut changes = client.subscribe();
    let mut previous = None;
    loop {
        match client.status() {
            ConnectionStatus::Closed => break,
            ConnectionStatus::Ready => {
                if let Some(mismatch) = client.build_mismatch() {
                    let mut build = mismatch.clone();
                    build.active_work = None;
                    let key = (client.identity(), build);
                    if previous.as_ref() != Some(&key) {
                        previous = Some(key);
                        warn(&format_daemon_build_mismatch(&mismatch, recovery));
                    }
                } else {
                    previous = None;
                }
            }
            _ => {}
        }
        if changes.changed().await.is_err() {
            break;
        }
    }
}
