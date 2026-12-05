use std::{
    collections::{BTreeSet, VecDeque},
    future::{Future, pending},
    pin::Pin,
};

use felan_protocol::{
    ControlResponseOutcome, HelloParams, HostMode, PROTOCOL_VERSION, UiCapability, limits, literal,
    operation_definition, wire,
};
use serde_json::json;
use sha2::{Digest, Sha256};
use tokio::time::{sleep, sleep_until, timeout};

use super::*;
use crate::{
    diagnostics::{AttachDiagnostic, AttachTrigger, diagnostic_text, redact_tokens},
    launch_daemon,
    reducer::{MAX_RECOVERIES, RecoveryCause, SessionAction, byte_len, counter, string},
    transport::{Connection, Transport},
};

struct OpeningSocket {
    socket: Box<dyn Connection>,
    verifying: Option<DaemonIdentity>,
}

type Opening = Pin<Box<dyn Future<Output = Result<OpeningSocket>> + Send>>;

#[derive(Default)]
enum Purpose {
    #[default]
    Request,
    Hello,
    BuildStatus {
        hello: Arc<HelloResult>,
        version_differs: bool,
    },
    Attach {
        trigger: AttachTrigger,
        session: String,
        local_id: String,
        generation: u64,
        started: Instant,
    },
    Detach,
}

impl Purpose {
    fn internal(&self) -> bool {
        !matches!(self, Self::Request)
    }
}

struct Record {
    op: Operation,
    session: Option<String>,
    attachment: Option<String>,
    purpose: Purpose,
    payload: Payload,
    frame: Option<Arc<[u8]>>,
    bytes: usize,
    attempts: u8,
    response: Option<Arc<Value>>,
    deadline: Option<Instant>,
    listeners: Vec<Reply>,
    login: bool,
}

pub(super) struct Driver {
    options: SessionClientOptions,
    target: Arc<ResolvedDaemonTarget>,
    connector: Connector,
    view: Arc<RwLock<View>>,
    status: ConnectionStatus,
    changes: watch::Sender<u64>,
    native: broadcast::Sender<Arc<Value>>,
    diagnostics: broadcast::Sender<ClientDiagnostic>,
    opening: Option<Opening>,
    transport: Option<Transport>,
    expected: Option<DaemonIdentity>,
    pinned: Option<DaemonIdentity>,
    hello: Option<Arc<HelloResult>>,
    connect_replies: Vec<ConnectReply>,
    explicit_after: bool,
    launch_allowed: bool,
    replace_idle: bool,
    replacing: Option<DaemonIdentity>,
    established: bool,
    ready_at: Instant,
    reconnect_count: u64,
    reconnect_at: Option<Instant>,
    records: IndexMap<String, Record>,
    pending_count: usize,
    pending_bytes: usize,
    retained_bytes: usize,
    completed: usize,
    restore_queue: VecDeque<String>,
    restoring: IndexMap<String, String>,
    deadlines: BTreeSet<(Instant, String)>,
    presentation_sequences: IndexMap<String, u64>,
    queued_interactions: Vec<Value>,
    queued_interaction_bytes: usize,
}

impl Driver {
    pub(super) fn new(
        client: &SessionClient,
        options: SessionClientOptions,
        changes: watch::Sender<u64>,
    ) -> Self {
        Self {
            pinned: options.expected.clone(),
            options,
            target: client.target.clone(),
            connector: client.connector.clone(),
            view: client.view.clone(),
            status: ConnectionStatus::Disconnected,
            changes,
            native: client.native.clone(),
            diagnostics: client.diagnostics.clone(),
            opening: None,
            transport: None,
            expected: None,
            hello: None,
            connect_replies: Vec::new(),
            explicit_after: false,
            launch_allowed: false,
            replace_idle: false,
            replacing: None,
            established: false,
            ready_at: Instant::now(),
            reconnect_count: 0,
            reconnect_at: None,
            records: IndexMap::new(),
            pending_count: 0,
            pending_bytes: 0,
            retained_bytes: 0,
            completed: 0,
            restore_queue: VecDeque::new(),
            restoring: IndexMap::new(),
            deadlines: BTreeSet::new(),
            presentation_sequences: IndexMap::new(),
            queued_interactions: Vec::new(),
            queued_interaction_bytes: 0,
        }
    }

    pub(super) async fn run(mut self, mut commands: mpsc::Receiver<Command>) {
        loop {
            let deadline = self.deadlines.first().map(|(at, _)| *at);
            tokio::select! {
                command = commands.recv() => match command {
                    Some(Command::Close(reply)) => { self.close(); let _ = reply.send(()); return; }
                    Some(command) => self.command(command),
                    None => { self.close(); return; }
                },
                socket = wait_open(&mut self.opening) => {
                    self.opening = None;
                    match socket { Ok(socket) => self.opened(socket), Err(error) => self.open_failed(error) }
                },
                frame = wait_frame(&mut self.transport) => match frame {
                    Ok(frame) => self.receive(frame),
                    Err(error) => self.lost(&error.code, Some(&error.message)),
                },
                () = wait_until(deadline) => self.request_deadline(),
                () = wait_until(self.reconnect_at) => {
                    self.cancel_reconnect();
                    self.reconnect_count += 1;
                    self.start_open(false, false);
                },
            }
        }
    }

    fn write<T>(&self, f: impl FnOnce(&mut View) -> T) -> T {
        f(&mut self
            .view
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner))
    }

    fn changed(&self) {
        self.changes.send_modify(|rev| *rev = rev.wrapping_add(1));
    }
    fn status(&mut self, status: ConnectionStatus) {
        self.status = status;
        self.write(|v| v.status = status);
    }
    fn pin(&mut self, identity: DaemonIdentity) {
        self.write(|v| v.identity = Some(identity.clone()));
        self.pinned = Some(identity);
    }
    fn diagnose(&self, event: ClientDiagnostic) {
        let _ = self.diagnostics.send(event);
    }

    fn command(&mut self, command: Command) {
        match command {
            Command::Connect(replacing, reply) => self.connect(replacing, reply),
            Command::Request(op, params, options, reply) => {
                self.exchange(op, params, options, Purpose::Request, Some(reply))
            }
            Command::Attach(session, options, reply) => self.attach(session, options, reply),
            Command::RetryAttach(session, reply) => self.retry_attach(session, reply),
            Command::Detach(session, reply) => self.detach(session, reply),
            Command::Close(_) => unreachable!(),
        }
    }

    fn connect(&mut self, replacing: Option<DaemonIdentity>, reply: ConnectReply) {
        if let Some(identity) = replacing {
            if let Err(error) = self.target.assert_identity(&identity, &identity) {
                let _ = reply.send(Err(error));
                return;
            }
            self.replacing = Some(identity);
        }
        self.cancel_reconnect();
        self.reconnect_count = 0;
        if self.status == ConnectionStatus::Ready
            && let Some(hello) = &self.hello
        {
            let _ = reply.send(Ok(hello.clone()));
            return;
        }
        self.connect_replies.push(reply);
        if self.status == ConnectionStatus::Connecting || self.opening.is_some() {
            self.explicit_after |= !self.launch_allowed;
        } else {
            self.start_open(true, true);
        }
    }

    fn start_open(&mut self, allow_launch: bool, allow_replace: bool) {
        self.prepare_open(allow_launch, allow_replace);
        let launch = self.launch_options();
        let connector = self.connector.clone();
        let target = self.target.clone();
        let wait = self.options.request_timeout;
        let delay = self.options.reconnect_delay;
        self.opening = Some(Box::pin(async move {
            open_socket(target, connector, wait, delay, launch).await
        }));
    }

    fn prepare_open(&mut self, allow_launch: bool, allow_replace: bool) {
        self.expected = self.options.expected.clone();
        self.launch_allowed = allow_launch;
        self.replace_idle = allow_replace
            && !self.established
            && allow_launch
            && self.options.expected.is_none()
            && self.options.launch.is_some();
        self.hello = None;
        self.status(ConnectionStatus::Connecting);
        self.write(|v| {
            v.hello = None;
            v.mismatch = None;
            v.connection_error = None;
            v.incompatible_active_work = None;
        });
        self.changed();
    }

    fn launch_options(&self) -> Option<LaunchCommand> {
        if self.launch_allowed && self.options.expected.is_none() {
            let mut launch = self.options.launch.clone()?;
            if self.replacing.is_some() {
                launch.replacing = self.replacing.clone();
            }
            Some(launch)
        } else {
            None
        }
    }

    fn opened(&mut self, opened: OpeningSocket) {
        if self.status == ConnectionStatus::Incompatible {
            self.prepare_open(true, false);
        }
        if let Some(identity) = opened.verifying {
            self.expected = Some(identity.clone());
            self.pin(identity);
        }
        self.transport = Some(Transport::new(opened.socket));
        let params = HelloParams {
            client_version: self.options.client_version.clone(),
            protocol: literal::One,
            kind: self.options.kind,
            interaction_kinds: self.options.interaction_kinds.clone(),
            capabilities: Some(self.options.capabilities.clone()),
            target: self.target.protocol_target(),
        };
        match serde_json::to_value(params) {
            Ok(params) => self.exchange(
                Operation::Hello,
                params,
                RequestOptions::default(),
                Purpose::Hello,
                None,
            ),
            Err(error) => self.open_failed(error.into()),
        }
    }

    fn on_hello(&mut self, response: &Value) -> Result<()> {
        if response["outcome"] != "accepted" {
            return Err(Error::new(
                "handshake_rejected",
                "Daemon handshake rejected",
            ));
        }
        let hello: Arc<HelloResult> = Arc::new(serde_json::from_value(response["result"].clone())?);
        self.target.assert_identity(
            self.expected.as_ref().unwrap_or(&hello.identity),
            &hello.identity,
        )?;
        self.pin(hello.identity.clone());
        let version_differs = self
            .options
            .expected_daemon_version
            .as_ref()
            .is_some_and(|version| *version != hello.daemon_version);
        let composition_differs =
            self.options
                .expected_composition
                .as_ref()
                .is_some_and(|expected| {
                    hello.composition.as_ref().is_none_or(|actual| {
                        expected.manager_package != actual.manager_package
                            || expected.manager_version != actual.manager_version
                            || expected.provider_digest != actual.provider_digest
                    })
                });
        if (version_differs || composition_differs)
            && hello.operations.iter().any(|op| op == "host.status")
        {
            self.exchange(
                Operation::HostStatus,
                json!({}),
                RequestOptions::default(),
                Purpose::BuildStatus {
                    hello,
                    version_differs,
                },
                None,
            );
        } else if version_differs || composition_differs {
            self.handle_build(hello, version_differs, None)?;
        } else {
            self.negotiated(hello)?;
        }
        Ok(())
    }

    fn handle_build(
        &mut self,
        hello: Arc<HelloResult>,
        version_differs: bool,
        work: Option<u64>,
    ) -> Result<()> {
        let expected = self.options.expected_composition.as_ref();
        let newer = expected.is_some_and(|expected| {
            hello.composition.as_ref().is_none_or(|current| {
                expected.manager_package == current.manager_package
                    && is_newer_version(&expected.manager_version, &current.manager_version)
            })
        });
        if self.replace_idle && work == Some(0) && (version_differs || newer) {
            self.write(|v| v.incompatible_active_work = work);
            self.status(ConnectionStatus::Incompatible);
            self.replace_build(hello.identity.clone());
            return Ok(());
        }
        self.write(|v| {
            v.mismatch = Some(DaemonBuildMismatch {
                daemon_version: hello.daemon_version.clone(),
                expected_daemon_version: self.options.expected_daemon_version.clone(),
                composition: hello.composition.clone(),
                expected_composition: expected.cloned(),
                active_work: work,
            })
        });
        self.negotiated(hello)
    }

    fn replace_build(&mut self, identity: DaemonIdentity) {
        self.transport = None;
        self.replacing = Some(identity.clone());
        let launch = self.launch_options();
        let connector = self.connector.clone();
        let target = self.target.clone();
        let wait = self.options.request_timeout;
        let delay = self.options.reconnect_delay;
        self.opening = Some(Box::pin(async move {
            let control = control::exchange(
                &target,
                &connector,
                &identity,
                wait,
                ControlOperation::Restart(HostMode::Drain),
            )
            .await?;
            if control.outcome != ControlResponseOutcome::Accepted {
                return Err(Error::new(
                    "restart_rejected",
                    "The running daemon did not accept a restart.",
                ));
            }
            control::wait_until_stopped(
                &target,
                &connector,
                &identity,
                wait,
                crate::DaemonRecovery::default(),
            )
            .await?;
            open_socket(target, connector, wait, delay, launch).await
        }));
        self.changed();
    }

    fn negotiated(&mut self, hello: Arc<HelloResult>) -> Result<()> {
        self.hello = Some(hello.clone());
        self.write(|v| v.hello = Some(hello));
        for interaction in std::mem::take(&mut self.queued_interactions) {
            self.accept_interaction(interaction)?;
        }
        self.queued_interaction_bytes = 0;
        self.restore_queue = self.write(|v| v.attachments.keys().cloned().collect());
        self.restore_next();
        Ok(())
    }

    fn restore_next(&mut self) {
        if let Some(session) = self.restore_queue.pop_front() {
            self.restore(session, AttachTrigger::Reconnect, None);
            return;
        }
        let Some(hello) = self.hello.clone() else {
            return;
        };
        self.status(ConnectionStatus::Ready);
        self.established = true;
        self.ready_at = Instant::now();
        self.replacing = None;
        self.explicit_after = false;
        self.diagnose(ClientDiagnostic::ConnectionReady {
            daemon_version: hello.daemon_version.clone(),
            instance_id: hello.identity.instance_id.clone(),
        });
        let ids = self.outstanding(|r| !r.purpose.internal());
        for id in ids {
            self.transmit(&id);
        }
        for reply in self.connect_replies.drain(..) {
            let _ = reply.send(Ok(hello.clone()));
        }
        self.changed();
    }

    fn open_failed(&mut self, error: Error) {
        self.opening = None;
        self.transport = None;
        self.hello = None;
        self.clear_connection();
        self.diagnose(ClientDiagnostic::ConnectionFailed {
            error: diagnostic_text(&error.message),
        });
        let terminal = (error.code == "elevation_mismatch").then(|| error.clone());
        self.write(|v| {
            v.mismatch = None;
            v.connection_error = terminal.clone();
        });
        if self.status != ConnectionStatus::Incompatible {
            let retry = self.established && terminal.is_none() && self.can_retry();
            self.status(if retry {
                ConnectionStatus::Disconnected
            } else {
                ConnectionStatus::Blocked
            });
        }
        self.settle(terminal.as_ref().map_or(
            "Daemon connection could not be established; execution may still be running",
            |e| &e.message,
        ));
        if std::mem::take(&mut self.explicit_after) {
            self.start_open(true, true);
        } else {
            for reply in self.connect_replies.drain(..) {
                let _ = reply.send(Err(error.clone()));
            }
            if terminal.is_none() {
                self.retry_later();
            }
        }
        self.changed();
    }

    fn can_retry(&self) -> bool {
        self.options
            .reconnect_attempts
            .is_none_or(|n| self.reconnect_count < n)
    }
    fn retry_later(&mut self) -> bool {
        if !self.established
            || !self.can_retry()
            || matches!(
                self.status,
                ConnectionStatus::Incompatible | ConnectionStatus::Closed
            )
        {
            return false;
        }
        if self.reconnect_at.is_some() {
            return true;
        }
        let random = f64::from(Uuid::new_v4().as_bytes()[0]) / 255.0;
        let delay = (self.options.reconnect_delay * (1 << self.reconnect_count.min(30)))
            .mul_f64(0.9 + random * 0.2)
            .min(self.options.reconnect_max_delay);
        let retry_at = Instant::now() + delay;
        self.reconnect_at = Some(retry_at);
        self.write(|v| {
            v.reconnection = Some(Reconnection {
                attempt: self.reconnect_count + 1,
                retry_at,
            })
        });
        self.status(ConnectionStatus::Disconnected);
        true
    }
    fn cancel_reconnect(&mut self) {
        self.reconnect_at = None;
        self.write(|v| v.reconnection = None);
    }

    fn clear_connection(&mut self) {
        self.queued_interactions.clear();
        self.queued_interaction_bytes = 0;
        self.presentation_sequences.clear();
        self.restoring.clear();
        self.restore_queue.clear();
        self.write(|v| {
            v.interactions.clear();
        });
    }

    fn close(&mut self) {
        self.opening = None;
        self.transport = None;
        self.cancel_reconnect();
        self.clear_connection();
        self.status(ConnectionStatus::Closed);
        self.write(|v| v.mismatch = None);
        self.disconnect_attachments();
        self.settle("Client detached; execution may still be running");
        for reply in self.connect_replies.drain(..) {
            let _ = reply.send(Err(closed_error()));
        }
        self.changed();
    }

    fn disconnect_attachments(&self) {
        self.write(|v| {
            for attachment in v.attachments.values_mut() {
                let _ = attachment.state.reduce(SessionAction::Disconnected);
            }
        });
    }

    fn lost(&mut self, reason: &str, error: Option<&str>) {
        self.diagnose(ClientDiagnostic::ConnectionLost {
            reason: reason.into(),
            error: error.map(diagnostic_text),
        });
        let was_ready = self.status == ConnectionStatus::Ready;
        let was_connecting = self.status == ConnectionStatus::Connecting;
        self.transport = None;
        self.write(|v| v.mismatch = None);
        self.status(if reason == "invalid_frame" {
            ConnectionStatus::Blocked
        } else {
            ConnectionStatus::Disconnected
        });
        self.clear_connection();
        self.disconnect_attachments();
        for (_, id) in std::mem::take(&mut self.deadlines) {
            if let Some(record) = self.records.get_mut(&id) {
                record.deadline = None;
            }
        }
        for id in self.outstanding(|r| r.purpose.internal() || r.login) {
            let message = if self.records.get(&id).is_some_and(|r| r.purpose.internal()) {
                "Connection lost"
            } else {
                LOGIN_LOST
            };
            self.finish(
                &id,
                failure(&id, "indeterminate", "unavailable", message),
                false,
            );
        }
        if was_connecting {
            self.open_failed(Error::new("superseded", "Connection was superseded"));
            return;
        }
        if was_ready && self.ready_at.elapsed() >= self.options.reconnect_max_delay {
            self.reconnect_count = 0;
        }
        if !was_ready || reason == "invalid_frame" || !self.retry_later() {
            self.settle("Daemon connection lost; execution may still be running");
        }
        self.changed();
    }

    fn exchange(
        &mut self,
        op: Operation,
        params: Value,
        options: RequestOptions,
        purpose: Purpose,
        reply: Option<Reply>,
    ) {
        let result = self.prepare_request(op, params, options);
        let (id, session, payload, frame, login, retained_request_bytes) = match result {
            Ok(prepared) => prepared,
            Err(error) => {
                self.purpose_error(purpose, reply, error);
                return;
            }
        };
        if let Some(record) = self.records.get_mut(&id) {
            if record.payload != payload {
                self.immediate(
                    purpose,
                    reply,
                    failure(
                        &id,
                        "rejected",
                        "request_conflict",
                        "Request ID already names a different command",
                    ),
                );
            } else if let Some(reply) = reply {
                if let Some(response) = &record.response {
                    let _ = reply.send(Ok(response.clone()));
                } else {
                    record.listeners.push(reply);
                }
            }
            return;
        }
        if !purpose.internal()
            && (self.status != ConnectionStatus::Ready
                || !self
                    .hello
                    .as_ref()
                    .is_some_and(|hello| hello.operations.iter().any(|o| o == op.as_str())))
        {
            let (code, message) = if self.status == ConnectionStatus::Ready {
                (
                    "unsupported_operation",
                    "Operation is not available on this connection",
                )
            } else {
                ("unavailable", "Daemon is not connected")
            };
            self.immediate(purpose, reply, failure(&id, "rejected", code, message));
            return;
        }
        let bytes = frame.len();
        if self.pending_count >= limits::INFLIGHT_REQUESTS
            || self.pending_bytes + bytes > limits::UNSENT_BYTES
        {
            self.immediate(
                purpose,
                reply,
                failure(
                    &id,
                    "rejected",
                    "request_capacity",
                    "Client in-flight request limit reached",
                ),
            );
            return;
        }
        let attachment = self.write(|v| {
            session
                .as_ref()
                .and_then(|s| v.attachments.get(s).map(|a| a.id.clone()))
        });
        self.pending_count += 1;
        self.pending_bytes += bytes;
        self.retained_bytes += retained_request_bytes;
        self.records.insert(
            id.clone(),
            Record {
                op,
                session,
                attachment,
                purpose,
                payload,
                frame: Some(frame),
                bytes: retained_request_bytes,
                attempts: 0,
                response: None,
                deadline: None,
                listeners: reply.into_iter().collect(),
                login,
            },
        );
        self.transmit(&id);
        self.changed();
    }

    fn prepare_request(
        &self,
        op: Operation,
        params: Value,
        options: RequestOptions,
    ) -> Result<PreparedRequest> {
        let mutation = operation_definition(op.as_str()).is_some_and(|op| op.mutation);
        let id = match (options.id, mutation) {
            (Some(id), true) => id.to_ascii_lowercase(),
            (Some(id), false) => id,
            (None, true) => new_request_id(None)?,
            (None, false) => Uuid::new_v4().to_string(),
        };
        let mut envelope = json!({"v": PROTOCOL_VERSION, "id": id, "op": op, "params": params});
        if let Some(session) = &options.session {
            envelope["session"] = json!(session);
        }
        let envelope = wire::parse_client_envelope(&envelope)?;
        let login = op == Operation::RemoteConfigure && envelope["params"]["action"] == "login";
        let setup_answer = op.as_str() == "host.setup.answer";
        let payload = felan_protocol::canonical_request_payload(&envelope)?;
        let payload = if setup_answer || login {
            Payload::Hash(Sha256::digest(payload.as_bytes()).into())
        } else {
            Payload::Text(payload)
        };
        let frame: Arc<[u8]> = wire::encode_frame(&envelope)?.into();
        let retained_bytes = if setup_answer {
            frame
                .len()
                .saturating_sub(byte_len(&envelope["params"]["text"]).saturating_sub(2))
        } else {
            frame.len()
        };
        Ok((id, options.session, payload, frame, login, retained_bytes))
    }

    fn immediate(&mut self, purpose: Purpose, reply: Option<Reply>, response: Value) {
        let response = Arc::new(response);
        self.purpose_response(purpose, &response);
        if let Some(reply) = reply {
            let _ = reply.send(Ok(response));
        }
    }

    fn transmit(&mut self, id: &str) {
        let Some(record) = self
            .records
            .get_mut(id)
            .filter(|r| r.response.is_none() && r.deadline.is_none())
        else {
            return;
        };
        if record.attempts > 0 && record.login {
            self.finish(
                id,
                failure(id, "indeterminate", "unavailable", LOGIN_LOST),
                true,
            );
            return;
        }
        if record.attempts > self.options.retries {
            self.finish(
                id,
                failure(
                    id,
                    "indeterminate",
                    "indeterminate",
                    "No authoritative reply before retry limit",
                ),
                true,
            );
            return;
        }
        let frame = record.frame.clone();
        let result = if let (Some(transport), Some(frame)) = (&self.transport, frame) {
            record.attempts += 1;
            if matches!(record.op, Operation::Hello | Operation::HostStatus) {
                let at = Instant::now() + self.options.request_timeout;
                self.deadlines.insert((at, id.into()));
                record.deadline = Some(at);
            }
            transport.send(frame)
        } else {
            Err(Error::new("transport_lost", "No transport"))
        };
        let attempts = record.attempts;
        let op = record.op;
        self.write(|v| {
            v.requests.insert(
                id.into(),
                RequestState {
                    id: id.into(),
                    op,
                    attempts,
                    response: None,
                },
            );
        });
        if let Err(error) = result {
            self.finish(
                id,
                failure(
                    id,
                    if attempts == 0 {
                        "rejected"
                    } else {
                        "indeterminate"
                    },
                    "unavailable",
                    "Request could not be delivered",
                ),
                true,
            );
            if error.code == "overflow" && self.transport.is_some() {
                self.lost("overflow", None);
            }
        }
    }

    fn request_deadline(&mut self) {
        let now = Instant::now();
        while self.deadlines.first().is_some_and(|(at, _)| *at <= now) {
            let Some((_, id)) = self.deadlines.pop_first() else {
                break;
            };
            if let Some(record) = self.records.get_mut(&id) {
                record.deadline = None;
            }
            if self.transport.is_some() {
                self.transmit(&id);
            } else {
                self.finish(
                    &id,
                    failure(
                        &id,
                        "indeterminate",
                        "indeterminate",
                        "Connection lost before authoritative reply",
                    ),
                    true,
                );
            }
        }
        self.changed();
    }

    fn outstanding(&self, filter: impl Fn(&Record) -> bool) -> Vec<String> {
        self.records
            .iter()
            .filter(|(_, r)| r.response.is_none() && filter(r))
            .map(|(id, _)| id.clone())
            .collect()
    }

    fn finish(&mut self, id: &str, mut response: Value, invoke: bool) {
        let Some(record) = self.records.get_mut(id).filter(|r| r.response.is_none()) else {
            return;
        };
        if record.login {
            redact_value(&mut response);
        }
        self.pending_count -= 1;
        self.pending_bytes -= record.frame.take().map_or(0, |f| f.len());
        let bytes = byte_len(&response) + 1;
        record.bytes += bytes;
        self.retained_bytes += bytes;
        self.completed += 1;
        if let Some(at) = record.deadline.take() {
            self.deadlines.remove(&(at, id.into()));
        }
        let response = Arc::new(response);
        record.response = Some(response.clone());
        let replies = std::mem::take(&mut record.listeners);
        let purpose = std::mem::take(&mut record.purpose);
        let state = RequestState {
            id: id.into(),
            op: record.op,
            attempts: record.attempts,
            response: Some(response.clone()),
        };
        self.write(|v| {
            v.requests.insert(id.into(), state);
        });
        self.evict();
        if invoke {
            self.purpose_response(purpose, &response);
        }
        for reply in replies {
            let _ = reply.send(Ok(response.clone()));
        }
        self.changed();
    }

    fn evict(&mut self) {
        if self.completed <= 256 && self.retained_bytes <= limits::UNSENT_BYTES {
            return;
        }
        let mut removed = Vec::new();
        self.records.retain(|id, record| {
            if (self.completed > 256 || self.retained_bytes > limits::UNSENT_BYTES)
                && record.response.is_some()
            {
                self.completed -= 1;
                self.retained_bytes -= record.bytes;
                removed.push(id.clone());
                false
            } else {
                true
            }
        });
        self.write(|v| {
            for id in removed {
                v.requests.shift_remove(&id);
            }
        });
    }

    fn settle(&mut self, message: &str) {
        for id in self.outstanding(|_| true) {
            let outcome = if self.records.get(&id).is_some_and(|r| r.attempts != 0) {
                "indeterminate"
            } else {
                "rejected"
            };
            self.finish(&id, failure(&id, outcome, "indeterminate", message), false);
        }
    }

    fn purpose_response(&mut self, purpose: Purpose, response: &Value) {
        let handled = match purpose {
            Purpose::Request | Purpose::Detach => Ok(()),
            Purpose::Hello => self.on_hello(response),
            Purpose::BuildStatus {
                hello,
                version_differs,
            } => {
                let work = (response["outcome"] == "accepted")
                    .then(|| response["result"]["active"]["work"].as_u64())
                    .flatten();
                self.handle_build(hello, version_differs, work)
            }
            Purpose::Attach {
                session,
                trigger,
                local_id,
                generation,
                started,
            } => {
                self.attached(&session, trigger, &local_id, generation, started, response);
                Ok(())
            }
        };
        if let Err(error) = handled {
            self.open_failed(error);
        }
    }

    fn purpose_error(&mut self, purpose: Purpose, reply: Option<Reply>, error: Error) {
        match purpose {
            Purpose::Hello | Purpose::BuildStatus { .. } => self.open_failed(error.clone()),
            Purpose::Attach {
                session,
                trigger,
                local_id,
                ..
            } => {
                self.end_restore(&session, &local_id);
                if trigger == AttachTrigger::Reconnect {
                    self.open_failed(error.clone());
                } else if trigger == AttachTrigger::Recovery {
                    self.block_attachment(
                        &session,
                        BlockedReason::AttachFailed {
                            outcome: "error".into(),
                            code: None,
                            message: Some(diagnostic_text(&error.message)),
                        },
                    );
                }
            }
            _ => {}
        }
        if let Some(reply) = reply {
            let _ = reply.send(Err(error));
        }
        self.changed();
    }

    fn receive(&mut self, raw: Value) {
        if raw.get("control").is_some() {
            if let Err(error) = self.receive_control(&raw) {
                self.lost("invalid_frame", Some(&error.message));
            }
            return;
        }
        let re = raw.get("re");
        let record = re
            .and_then(Value::as_str)
            .and_then(|id| self.records.get(id));
        if re.is_some() && record.is_none() {
            self.lost("invalid_frame", Some("Uncorrelated response"));
            return;
        }
        match wire::parse_server_envelope(&raw, record.map(|r| r.op.as_str())) {
            Ok(frame) => {
                if let Err(error) = self.receive_parsed(frame) {
                    self.lost("invalid_frame", Some(&error.message));
                }
            }
            Err(error)
                if self.hello.is_some()
                    && raw["v"] == PROTOCOL_VERSION
                    && re.is_none()
                    && raw.get("interaction").is_none()
                    && raw.get("presentationEvent").is_none()
                    && (raw.get("rev").is_some()
                        || raw.get("change").is_some()
                        || raw.get("stream").is_some())
                    && raw["session"]
                        .as_str()
                        .is_some_and(|s| self.write(|v| v.attachments.contains_key(s))) =>
            {
                let session = string(&raw["session"]);
                let rev = raw["rev"]
                    .as_f64()
                    .filter(|n| *n > 0. && *n <= ((1_u64 << 53) - 1) as f64 && n.fract() == 0.)
                    .map_or(0, |n| n as u64);
                self.update(
                    session,
                    SessionAction::Resync {
                        cause: RecoveryCause::InvalidUpdate,
                        discarded_revision: Some(rev),
                    },
                    None,
                    Some(&error.message),
                );
            }
            Err(error) => self.lost("invalid_frame", Some(&error.message)),
        }
    }

    fn receive_control(&mut self, raw: &Value) -> Result<()> {
        let reply = felan_protocol::parse_control_response(raw)?;
        let record = self
            .records
            .get(&reply.re)
            .filter(|r| {
                r.op == Operation::Hello && reply.outcome == ControlResponseOutcome::Mismatch
            })
            .ok_or_else(|| Error::new("invalid_frame", "Unexpected control reply"))?;
        self.target.assert_identity(
            self.expected.as_ref().unwrap_or(&reply.identity),
            &reply.identity,
        )?;
        if record.response.is_some() {
            return Ok(());
        }
        self.pin(reply.identity);
        self.status(ConnectionStatus::Incompatible);
        self.finish(
            &reply.re,
            failure(
                &reply.re,
                "rejected",
                "protocol_mismatch",
                "Daemon uses an incompatible protocol",
            ),
            true,
        );
        Ok(())
    }

    fn receive_parsed(&mut self, mut frame: Value) -> Result<()> {
        if let Some(id) = frame.get("re").and_then(Value::as_str) {
            let id = id.to_owned();
            let record = self
                .records
                .get(&id)
                .ok_or_else(|| Error::new("invalid_frame", "Uncorrelated response"))?;
            let accepted = frame["outcome"] == "accepted";
            if accepted
                && record.op == Operation::Attach
                && frame["result"]["snapshot"]["session"].as_str() != record.session.as_deref()
            {
                return Err(Error::new("invalid_frame", "Attachment session mismatch"));
            }
            if record.response.is_some() {
                return Ok(());
            }
            let resync = if !accepted && frame["error"]["code"] == "resync_required" {
                record
                    .session
                    .as_ref()
                    .filter(|s| {
                        self.write(|v| {
                            v.attachments
                                .get(*s)
                                .is_some_and(|a| record.attachment.as_ref() == Some(&a.id))
                        })
                    })
                    .map(|s| (s.clone(), record.op))
            } else {
                None
            };
            if let Some((session, op)) = resync {
                self.update(
                    &session,
                    SessionAction::Resync {
                        cause: RecoveryCause::DaemonResync,
                        discarded_revision: None,
                    },
                    Some(op),
                    None,
                );
            }
            self.finish(&id, frame, true);
        } else if frame.get("interaction").is_some() {
            let interaction = frame["interaction"].take();
            if self.hello.is_none() {
                let bytes = byte_len(&interaction);
                if self.status != ConnectionStatus::Connecting
                    || self.queued_interactions.len() >= limits::PAGE_ENTRIES
                    || self.queued_interaction_bytes + bytes > limits::UNSENT_BYTES
                {
                    return Err(Error::new(
                        "invalid_frame",
                        "Interaction notification before handshake",
                    ));
                }
                self.queued_interactions.push(interaction);
                self.queued_interaction_bytes += bytes;
            } else {
                self.accept_interaction(interaction)?;
                self.changed();
            }
        } else if frame.get("presentationEvent").is_some() {
            let session = string(&frame["session"]);
            let Some(hello) = self
                .hello
                .as_ref()
                .filter(|_| self.write(|v| v.attachments.contains_key(session)))
            else {
                return Err(Error::new("invalid_frame", "Unbound presentation event."));
            };
            if !hello
                .capabilities
                .as_ref()
                .is_some_and(|c| c.contains(&UiCapability::NativeEvents))
            {
                return Err(Error::new("invalid_frame", "Unnegotiated native event."));
            }
            let sequence = counter(&frame["presentationEvent"]["sequence"]);
            if sequence
                != self
                    .presentation_sequences
                    .get(session)
                    .map_or(0, |n| n + 1)
            {
                return Err(Error::new("invalid_frame", "Native event sequence gap."));
            }
            self.presentation_sequences.insert(session.into(), sequence);
            let _ = self.native.send(Arc::new(frame));
        } else {
            if self.hello.is_none() {
                return Err(Error::new(
                    "invalid_frame",
                    "Session update before handshake",
                ));
            }
            let session = string(&frame["session"]).to_owned();
            self.update(&session, SessionAction::Update(frame), None, None);
        }
        Ok(())
    }

    fn accept_interaction(&self, interaction: Value) -> Result<()> {
        let kind = string(&interaction["request"]["kind"]);
        let Some(hello) = &self.hello else {
            return Err(Error::new(
                "invalid_frame",
                "Ineligible interaction notification",
            ));
        };
        if !hello.interaction_kinds.iter().any(|k| k.as_str() == kind) {
            return Err(Error::new(
                "invalid_frame",
                "Ineligible interaction notification",
            ));
        }
        self.write(|v| {
            let scope = &interaction["scope"];
            if scope["kind"] == "session" && !v.attachments.contains_key(string(&scope["session"]))
            {
                return Err(Error::new(
                    "invalid_frame",
                    "Unbound interaction notification",
                ));
            }
            if scope["kind"] == "host"
                && scope
                    .get("recipient")
                    .is_some_and(|recipient| *recipient != hello.attachment_id)
            {
                return Err(Error::new(
                    "invalid_frame",
                    "Host interaction targets another client",
                ));
            }
            let id = string(&interaction["id"]);
            if matches!(interaction["state"].as_str(), Some("waiting" | "deferred")) {
                v.interactions.insert(id.into(), interaction);
            } else {
                v.interactions.shift_remove(id);
            }
            if v.interactions.len() > limits::PAGE_ENTRIES {
                return Err(Error::new(
                    "invalid_frame",
                    "Interaction notification limit exceeded",
                ));
            }
            Ok(())
        })
    }

    fn attach(&mut self, session: String, options: AttachOptions, reply: Reply) {
        if self.status != ConnectionStatus::Ready {
            let _ = reply.send(Err(Error::new("unavailable", "Connect before attaching")));
            return;
        }
        if self.write(|v| v.attachments.contains_key(&session)) {
            let _ = reply.send(Err(Error::new(
                "already_attached",
                "Session already attached",
            )));
            return;
        }
        self.write(|v| {
            v.attachments.insert(
                session.clone(),
                AttachmentState {
                    id: Uuid::new_v4().to_string(),
                    state: SessionState::new(session.clone()),
                    options,
                    binding: None,
                    live_since: None,
                    blocked: None,
                },
            )
        });
        self.restore(session, AttachTrigger::Attach, Some(reply));
        self.changed();
    }

    fn retry_attach(&mut self, session: String, reply: Reply) {
        if self.status != ConnectionStatus::Ready {
            let _ = reply.send(Err(Error::new(
                "unavailable",
                "Connect before retrying an attachment",
            )));
            return;
        }
        let result = self.write(|v| {
            let attachment = v
                .attachments
                .get_mut(&session)
                .filter(|a| a.state.status == SessionStatus::Blocked)
                .ok_or_else(|| {
                    Error::new("invalid_attachment", "No blocked attachment to retry")
                })?;
            if attachment.state.recovery_attempts >= MAX_RECOVERIES {
                return Err(Error::new(
                    "recovery_limit",
                    "Attachment recovery limit reached; restart this client to attach again",
                ));
            }
            attachment.state.status = SessionStatus::AwaitingSnapshot;
            attachment.state.reduce(SessionAction::RecoveryStarted)
        });
        if let Err(error) = result {
            let _ = reply.send(Err(error));
        } else {
            self.restore(session, AttachTrigger::Retry, Some(reply));
            self.changed();
        }
    }

    fn restore(&mut self, session: String, trigger: AttachTrigger, reply: Option<Reply>) {
        let current = self.write(|v| {
            v.attachments.get_mut(&session).map(|a| {
                if a.state.status == SessionStatus::Disconnected {
                    a.state.status = SessionStatus::AwaitingSnapshot;
                }
                (a.id.clone(), a.options.clone(), a.state.buffer_generation)
            })
        });
        let Some((local_id, options, generation)) = current else {
            if trigger == AttachTrigger::Reconnect {
                self.restore_next();
            }
            return;
        };
        self.presentation_sequences.shift_remove(&session);
        self.restoring.insert(session.clone(), local_id.clone());
        let mut params = json!({"expected": self.pinned});
        if options.require_acp_strict {
            params["requirePolicy"] = json!("acp-strict");
        }
        if let Some(dir) = options.session_dir {
            params["sessionDir"] = json!(dir);
        }
        self.exchange(
            Operation::Attach,
            params,
            RequestOptions {
                session: Some(session.clone()),
                id: None,
            },
            Purpose::Attach {
                trigger,
                session,
                local_id,
                generation,
                started: Instant::now(),
            },
            reply,
        );
    }

    fn end_restore(&mut self, session: &str, local_id: &str) {
        if self.restoring.get(session).is_some_and(|id| id == local_id) {
            self.restoring.shift_remove(session);
        }
    }

    fn attached(
        &mut self,
        session: &str,
        trigger: AttachTrigger,
        local_id: &str,
        generation: u64,
        started: Instant,
        response: &Value,
    ) {
        self.end_restore(session, local_id);
        let accepted = response["outcome"] == "accepted";
        let reason = (!accepted).then(|| BlockedReason::AttachFailed {
            outcome: string(&response["outcome"]).into(),
            code: response["error"]["code"].as_str().map(str::to_owned),
            message: response["error"]["message"].as_str().map(diagnostic_text),
        });
        let snapshot = &response["result"]["snapshot"];
        if self.diagnostics.receiver_count() > 0 {
            let result = if let Some(reason) = reason.clone() {
                AttachDiagnostic::Failed(reason)
            } else {
                AttachDiagnostic::Accepted {
                    revision: counter(&snapshot["revision"]),
                    snapshot_bytes: byte_len(snapshot),
                    counts: [
                        items(&snapshot["history"]["entries"]).len(),
                        items(&snapshot["tools"]).len(),
                        items(&snapshot["processes"]).len(),
                        items(&snapshot["children"]).len(),
                        items(&snapshot["interactions"]).len(),
                        items(&snapshot["presentation"]).len(),
                        items(&snapshot["activeStreams"]).len(),
                    ],
                }
            };
            self.diagnose(ClientDiagnostic::Attached {
                session: session.into(),
                trigger,
                duration_ms: started.elapsed().as_millis() as u64,
                result,
            });
        }
        let current = self.write(|v| v.attachments.get(session).is_some_and(|a| a.id == local_id));
        if current {
            if let Some(reason) = reason {
                self.block_attachment(session, reason);
                if trigger == AttachTrigger::Attach && response["outcome"] == "rejected" {
                    self.write(|v| v.attachments.shift_remove(session));
                }
            } else {
                self.write(|v| {
                    if let Some(attachment) = v.attachments.get_mut(session) {
                        attachment.binding = response["result"]["attachmentId"]
                            .as_str()
                            .map(str::to_owned);
                    }
                });
                self.update(
                    session,
                    SessionAction::Snapshot {
                        snapshot: snapshot.clone(),
                        buffer_generation: generation,
                    },
                    None,
                    None,
                );
            }
        }
        if trigger == AttachTrigger::Reconnect {
            self.restore_next();
        }
    }

    fn block_attachment(&self, session: &str, reason: BlockedReason) {
        let changed = self.write(|v| {
            v.attachments.get_mut(session).and_then(|a| {
                if a.state.status == SessionStatus::Blocked {
                    return None;
                }
                a.state.status = SessionStatus::Blocked;
                a.blocked = Some(reason.clone());
                Some(a.state.recovery_attempts)
            })
        });
        if let Some(attempts) = changed {
            self.diagnose(ClientDiagnostic::Blocked {
                session: session.into(),
                attempts,
                reason,
                error: None,
            });
        }
    }

    fn update(
        &mut self,
        session: &str,
        action: SessionAction,
        op: Option<Operation>,
        error: Option<&str>,
    ) {
        let is_snapshot = matches!(action, SessionAction::Snapshot { .. });
        let is_resync = matches!(action, SessionAction::Resync { .. });
        let transition = self.write(|v| {
            let a = v.attachments.get_mut(session)?;
            let previous = a.state.status;
            if is_resync
                && matches!(
                    previous,
                    SessionStatus::Blocked | SessionStatus::Disconnected
                )
            {
                return None;
            }
            if previous == SessionStatus::Live
                && a.live_since
                    .is_some_and(|t| t.elapsed() >= self.options.reconnect_max_delay)
            {
                a.state.recovery_attempts = 0;
            }
            if let Err(error) = a.state.reduce(action) {
                let _ = a.state.reduce(SessionAction::Resync {
                    cause: RecoveryCause::InvalidUpdate,
                    discarded_revision: None,
                });
                return Some((
                    previous,
                    a.state.status,
                    a.state.recovery_cause,
                    a.state.recovery_attempts,
                    Some(diagnostic_text(&error.message)),
                ));
            }
            if is_snapshot && a.state.status == SessionStatus::Live {
                a.live_since = Some(Instant::now());
            }
            Some((
                previous,
                a.state.status,
                a.state.recovery_cause,
                a.state.recovery_attempts,
                error.map(diagnostic_text),
            ))
        });
        if let Some((previous, current, cause, attempts, error)) = transition {
            if current == SessionStatus::Recovering
                && (previous != current || is_snapshot || error.is_some())
                && let Some(cause) = cause
            {
                self.diagnose(ClientDiagnostic::Recovering {
                    session: session.into(),
                    cause,
                    attempts,
                    op,
                    error: error.clone(),
                });
            }
            if current == SessionStatus::Blocked && previous != current {
                self.recovery_blocked(session, cause, attempts, error);
            }
            self.recover(session);
            self.changed();
        }
    }

    fn recovery_blocked(
        &self,
        session: &str,
        cause: Option<RecoveryCause>,
        attempts: u8,
        error: Option<String>,
    ) {
        let reason = BlockedReason::RecoveryLimit { cause };
        self.write(|v| {
            if let Some(a) = v.attachments.get_mut(session) {
                a.blocked = Some(reason.clone());
            }
        });
        self.diagnose(ClientDiagnostic::Blocked {
            session: session.into(),
            attempts,
            reason,
            error,
        });
    }

    fn recover(&mut self, session: &str) {
        if self.restoring.contains_key(session) || self.transport.is_none() {
            return;
        }
        let transition = self.write(|v| {
            v.attachments
                .get_mut(session)
                .filter(|a| a.state.status == SessionStatus::Recovering)
                .map(|a| {
                    let _ = a.state.reduce(SessionAction::RecoveryStarted);
                    (
                        a.state.status,
                        a.state.recovery_cause,
                        a.state.recovery_attempts,
                    )
                })
        });
        match transition {
            Some((SessionStatus::Blocked, cause, attempts)) => {
                self.recovery_blocked(session, cause, attempts, None)
            }
            Some(_) => self.restore(session.into(), AttachTrigger::Recovery, None),
            None => {}
        }
    }

    fn detach(&mut self, session: String, reply: Reply) {
        let attachment = self.write(|v| {
            let attachment = v.attachments.shift_remove(&session)?;
            v.interactions
                .retain(|_, i| i["scope"]["kind"] != "session" || i["scope"]["session"] != session);
            Some(attachment)
        });
        let Some(attachment) = attachment else {
            let _ = reply.send(Err(Error::new("invalid_attachment", "No attachment")));
            return;
        };
        self.presentation_sequences.shift_remove(&session);
        if let Some(binding) = attachment
            .binding
            .filter(|_| self.status == ConnectionStatus::Ready)
        {
            self.exchange(
                Operation::Detach,
                json!({"attachmentId": binding}),
                RequestOptions {
                    session: Some(session),
                    id: None,
                },
                Purpose::Detach,
                Some(reply),
            );
        } else {
            let response = new_request_id(None).map(|id| {
                Arc::new(failure(
                    &id,
                    "indeterminate",
                    "indeterminate",
                    "Local attachment removed; server binding outcome is unknown",
                ))
            });
            let _ = reply.send(response);
        }
        self.changed();
    }
}

#[derive(Eq, PartialEq)]
enum Payload {
    Hash([u8; 32]),
    Text(String),
}

type PreparedRequest = (String, Option<String>, Payload, Arc<[u8]>, bool, usize);
const LOGIN_LOST: &str =
    "Remote login reply was lost. Check /remote status or run /remote login again.";

fn failure(id: &str, outcome: &str, code: &str, message: &str) -> Value {
    json!({"v": PROTOCOL_VERSION, "re": id, "outcome": outcome, "error": {"code": code, "message": message, "retryable": false}})
}

fn redact_value(value: &mut Value) {
    match value {
        Value::String(text) => {
            if let std::borrow::Cow::Owned(redacted) = redact_tokens(text) {
                *text = redacted;
            }
        }
        Value::Object(object) => object.values_mut().for_each(redact_value),
        Value::Array(values) => values.iter_mut().for_each(redact_value),
        _ => {}
    }
}

async fn wait_open(opening: &mut Option<Opening>) -> Result<OpeningSocket> {
    match opening {
        Some(opening) => opening.await,
        None => pending().await,
    }
}

async fn wait_frame(transport: &mut Option<Transport>) -> Result<Value> {
    match transport {
        Some(transport) => transport
            .incoming
            .recv()
            .await
            .unwrap_or_else(|| Err(Error::new("transport_lost", "Transport is closed"))),
        None => pending().await,
    }
}

async fn wait_until(at: Option<Instant>) {
    if let Some(at) = at {
        sleep_until(at).await;
    } else {
        pending().await
    }
}

async fn open_socket(
    target: Arc<ResolvedDaemonTarget>,
    connector: Connector,
    wait: Duration,
    delay: Duration,
    launch: Option<LaunchCommand>,
) -> Result<OpeningSocket> {
    let connect = || async {
        timeout(wait, connector(&target))
            .await
            .map_err(|_| Error::new("unavailable", "Connection deadline exceeded"))?
    };
    match connect().await {
        Ok(socket) => {
            return Ok(OpeningSocket {
                socket,
                verifying: None,
            });
        }
        Err(error)
            if !error.absent()
                || launch.is_none()
                || error.message == "Connection deadline exceeded" =>
        {
            return Err(error);
        }
        Err(_) => {}
    }
    let Some(launch) = launch else {
        return Err(Error::new("unavailable", "No daemon launcher configured"));
    };
    match launch_daemon(&target, &launch).await {
        Ok(receipt) => Ok(OpeningSocket {
            socket: connect().await?,
            verifying: Some(receipt.identity),
        }),
        Err(error) if error.code == "launch_failed" => {
            // A concurrent starter may have acquired daemon ownership before this child exited.
            for attempt in 0..3 {
                if attempt > 0 {
                    sleep(delay).await;
                }
                match connect().await {
                    Ok(socket) => {
                        return Ok(OpeningSocket {
                            socket,
                            verifying: None,
                        });
                    }
                    Err(error) if error.code == "elevation_mismatch" => return Err(error),
                    Err(_) => {}
                }
            }
            Err(error)
        }
        Err(error) => Err(error),
    }
}

fn is_newer_version(candidate: &str, current: &str) -> bool {
    fn parts(version: &str) -> Option<[&str; 3]> {
        let mut it = version.split('.');
        let parts = [it.next()?, it.next()?, it.next()?];
        if it.next().is_some()
            || !parts.iter().all(|s| {
                !s.is_empty()
                    && (s.len() == 1 || !s.starts_with('0'))
                    && s.bytes().all(|b| b.is_ascii_digit())
            })
        {
            return None;
        }
        Some(parts)
    }
    parts(candidate)
        .zip(parts(current))
        .is_some_and(|(candidate, current)| {
            candidate
                .into_iter()
                .zip(current)
                .map(|(a, b)| a.len().cmp(&b.len()).then_with(|| a.cmp(b)))
                .find(|ordering| !ordering.is_eq())
                .is_some_and(std::cmp::Ordering::is_gt)
        })
}
