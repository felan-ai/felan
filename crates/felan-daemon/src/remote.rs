use crate::{
    Error, Result,
    admission::{OrderedAdmission, Route},
    commands::{RemoteRequest, reject},
    provider::SecretStorage,
    registry::Registry,
    session_threads::SessionOwner,
};
use async_trait::async_trait;
use felan_models::CancellationToken;
use felan_remote::{
    commands::Sharing,
    connector::{Connector, Options},
    daemon::{Admission, Daemon},
    token,
};
use serde_json::{Value, json};
use std::{
    borrow::Cow,
    future::{Future, pending},
    pin::Pin,
    sync::{
        Arc, Weak,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use tokio::{
    sync::{mpsc, oneshot},
    time::{Instant, sleep_until, timeout},
};

type Reply = oneshot::Sender<Result<Value>>;
enum Message {
    Status(Reply),
    Configure(Value, Reply),
    Share(String, bool, Reply),
    Projection(Value),
    Resident(String),
    Drain(bool),
}

#[derive(Clone)]
pub(crate) struct Remote {
    sender: mpsc::UnboundedSender<Message>,
    stop: CancellationToken,
    done: CancellationToken,
    recording: Arc<AtomicBool>,
    configured: Arc<AtomicBool>,
}

impl Remote {
    pub async fn start(
        registry: &Arc<Registry>,
        admission: OrderedAdmission,
        secrets: Arc<dyn SecretStorage>,
        http: Option<&crate::network::HttpSettings>,
    ) -> Result<Self> {
        let db = registry
            .input
            .store
            .lock()
            .unwrap()
            .database()
            .open_peer()?;
        let host = nix::unistd::gethostname().map_err(|_| reject("unavailable"))?;
        let api = std::env::var("FELAN_API_URL").unwrap_or_else(|_| "https://app.felan.ai".into());
        let mut options = Options::new(
            api,
            host.to_string_lossy().into_owned(),
            crate::host_config::DAEMON_VERSION.into(),
        );
        options.remote = registry.input.config.value().get("remote").cloned();
        if let Some(http) = http {
            options = options
                .with_http(|builder| http.configure(builder))
                .map_err(remote_error)?;
        }
        let recovered = registry.recovery.lock().unwrap().changed_sessions.clone();
        let daemon = LocalDaemon {
            registry: Arc::downgrade(registry),
            admission,
        };
        let (sender, rx) = mpsc::unbounded_channel();
        let (ready, opened) = oneshot::channel();
        let remote = Self {
            sender,
            stop: CancellationToken::new(),
            done: CancellationToken::new(),
            recording: Arc::default(),
            configured: Arc::default(),
        };
        let stop = remote.stop.clone();
        let done = remote.done.clone().drop_guard();
        let recording = remote.recording.clone();
        let runtime = tokio::runtime::Handle::current();
        // The connector owns a SQLite connection and keeps it on one thread across network awaits.
        tokio::task::spawn_blocking(move || {
            let _done = done;
            runtime.block_on(async {
                let connector = Connector::new(&db, &daemon, options)
                    .and_then(|connector| {
                        for id in recovered {
                            if let Some(mut record) = connector.publisher.store.session(&id)?
                                && record["backfilled"] == true
                                && record["stateRecorded"] == true
                                && record.get("terminal").is_none()
                            {
                                record["stateRecorded"] = json!(false);
                                connector.publisher.store.set_session(&id, &record)?;
                            }
                        }
                        recording.store(
                            !connector.publisher.store.sessions()?.is_empty(),
                            Ordering::Release,
                        );
                        Ok(connector)
                    })
                    .map_err(remote_error);
                match connector {
                    Ok(connector) => {
                        let _ = ready.send(Ok(()));
                        Actor::new(connector, &daemon, secrets, stop, recording)
                            .run(rx)
                            .await;
                    }
                    Err(error) => {
                        let _ = ready.send(Err(error));
                    }
                }
            });
        });
        opened.await.map_err(|_| reject("unavailable"))??;
        Ok(remote)
    }
    async fn request(&self, message: impl FnOnce(Reply) -> Message) -> Result<Value> {
        let (tx, rx) = oneshot::channel();
        self.sender
            .send(message(tx))
            .map_err(|_| reject("unavailable"))?;
        rx.await.map_err(|_| reject("unavailable"))?
    }
    pub async fn status(&self) -> Result<Value> {
        self.request(Message::Status).await
    }
    pub async fn configure(&self, params: Value) -> Result<Value> {
        self.configured.store(true, Ordering::Release);
        self.request(|tx| Message::Configure(params, tx)).await
    }
    pub async fn share(&self, session: &str, enabled: bool) -> Result<()> {
        self.configured.store(true, Ordering::Release);
        self.request(|tx| Message::Share(session.into(), enabled, tx))
            .await
            .map(|_| ())
    }
    pub fn resident(&self, id: String) {
        let _ = self.sender.send(Message::Resident(id));
    }
    pub fn observe(&self, frame: Value) {
        if self.recording.load(Ordering::Acquire) {
            let _ = self.sender.send(Message::Projection(frame));
        }
    }
    pub fn drain(&self, drain: bool) {
        let _ = self.sender.send(Message::Drain(drain));
    }
    pub async fn stop(&self) {
        self.stop.cancel();
        // A connector with no credential, no recorded session and no request has nothing to close or flush.
        // Waiting for its thread would lengthen every shutdown. A daemon with nothing else to dispose would
        // then write session frames to a client that it otherwise closes first, as the TypeScript daemon does.
        if self.recording.load(Ordering::Acquire) || self.configured.load(Ordering::Acquire) {
            self.done.cancelled().await;
        }
    }
}

fn remote_error(error: felan_remote::Error) -> Error {
    Error::new(
        felan_protocol::ERROR_CODES
            .iter()
            .copied()
            .find(|code| *code == error.code)
            .unwrap_or("unavailable"),
        error.message,
    )
}

struct LocalDaemon {
    registry: Weak<Registry>,
    admission: OrderedAdmission,
}
impl LocalDaemon {
    fn registry(&self) -> felan_remote::Result<Arc<Registry>> {
        self.registry
            .upgrade()
            .ok_or_else(|| felan_remote::Error::msg("Registry is unavailable."))
    }
}
fn submit_ordered(
    admission: &OrderedAdmission,
    request: &Value,
    principal: &str,
    handler: crate::admission::Handler,
    owner: Option<SessionOwner>,
) -> Result<futures::future::BoxFuture<'static, Result<Value>>> {
    if let Some(owner) = owner {
        Ok(Box::pin(admission.submit_on(
            request,
            principal,
            Some(handler),
            Route { owner, reply: None },
        )?))
    } else {
        Ok(Box::pin(admission.submit(
            request,
            principal,
            Some(handler),
            None,
        )?))
    }
}

fn as_remote(error: Error) -> felan_remote::Error {
    felan_remote::Error::new(error.code, error.message)
}

pub(crate) enum ViewRead<'a> {
    Snapshot,
    History { cursor: Cow<'a, str>, revision: u64 },
}

impl ViewRead<'_> {
    fn read(self, registry: &Registry, session: &str) -> Result<Option<Value>> {
        let Ok(entry) = registry.entry(session) else {
            return Ok(None);
        };
        entry.projection.with_state(|p, v, s| {
            let value = match self {
                Self::Snapshot => {
                    let interactions = s.interactions_for_session(session)?.into_iter().filter(|item| matches!(item["state"].as_str(), Some("waiting" | "deferred"))).map(|item| (*item).clone()).collect::<Vec<_>>();
                    let children = s.child_session_metadatas(session)?.into_iter().filter(|row| row.get("deletedAt").is_none()).map(|r| json!({"session":r["id"],"parent":session,"root":r["root"],"title":r["title"],"state":r["state"],"run":r["run"]})).collect::<Vec<_>>();
                    p.snapshot(v, s, &json!({"children":children,"processes":registry.processes.views(&s.resources(s.session_metadata(session)?["root"].as_str())?),"interactions":interactions}))?
                }
                Self::History { cursor, revision } => p.history(
                    v,
                    revision as i64,
                    Some(&cursor),
                    felan_protocol::limits::PAGE_ENTRIES,
                )?,
            };
            Ok(Some(value))
        })
    }

    fn connector(self, registry: Arc<Registry>, session: &str) -> Result<Option<Value>> {
        let Some(threads) = &registry.session_threads else {
            return self.read(&registry, session);
        };
        let main = threads.remote_main().ok_or_else(|| reject("unavailable"))?;
        let read = match self {
            Self::Snapshot => ViewRead::Snapshot,
            Self::History { cursor, revision } => ViewRead::History {
                cursor: Cow::Owned(cursor.into_owned()),
                revision,
            },
        };
        let session = session.to_owned();
        let (answer, wait) = std::sync::mpsc::channel();
        main.spawn(async move {
            let _ = answer.send(read.on_owner(registry, session).await);
        });
        // The synchronous publisher runs on the connector's dedicated blocking thread.
        wait.recv().map_err(|_| reject("unavailable"))?
    }
}

impl ViewRead<'static> {
    pub(crate) async fn on_owner(
        self,
        registry: Arc<Registry>,
        session: String,
    ) -> Result<Option<Value>> {
        let Some(owner) = registry.resident_owner(&session)? else {
            return Ok(None);
        };
        crate::session_threads::on(owner, async move { self.read(&registry, &session) }).await
    }
}

#[async_trait(?Send)]
impl Daemon for LocalDaemon {
    fn sessions(&self) -> felan_remote::Result<Vec<Value>> {
        Ok(self
            .registry()?
            .input
            .store
            .lock()
            .unwrap()
            .session_metadatas()?
            .into_iter()
            .filter(|row| row.get("deletedAt").is_none())
            .collect())
    }
    fn metadata(&self, session: &str) -> felan_remote::Result<Option<Value>> {
        Ok(self
            .registry()?
            .input
            .store
            .lock()
            .unwrap()
            .find_session_metadata(session)?)
    }
    fn snapshot(&self, session: &str) -> felan_remote::Result<Option<Value>> {
        ViewRead::Snapshot
            .connector(self.registry()?, session)
            .map_err(as_remote)
    }
    fn history(&self, session: &str, cursor: &str, revision: u64) -> felan_remote::Result<Value> {
        ViewRead::History {
            cursor: cursor.into(),
            revision,
        }
        .connector(self.registry()?, session)
        .and_then(|value| value.ok_or_else(|| Error::new("not_found", "not_found")))
        .map_err(as_remote)
    }
    fn resources(&self, session: &str, root: &str) -> felan_remote::Result<Value> {
        let registry = self.registry()?;
        let mut resources = json!({});
        if let Ok(entry) = registry.entry(session) {
            resources["skills"] = json!(
                crate::projection::CatalogInputs {
                    skills: entry.engine.loaded_skills(),
                    ..Default::default()
                }
                .loaded_skills()
            );
        }
        resources["processes"] = json!(
            registry
                .processes
                .views(&registry.input.store.lock().unwrap().resources(Some(root))?)
        );
        if let Some(tasks) = registry.remote_tasks.lock().unwrap().get(root) {
            resources["tasks"] = tasks.clone();
        }
        Ok(resources)
    }
    fn retained(&self, id: &str) -> felan_remote::Result<bool> {
        Ok(self
            .registry()?
            .input
            .store
            .lock()
            .unwrap()
            .request(id)?
            .is_some())
    }
    async fn submit(&self, envelope: &Value, remote: &Value) -> felan_remote::Result<Admission> {
        let registry = self.registry()?;
        let id = envelope["id"].as_str().unwrap_or_default();
        let error = |outcome, code, message, deferred| Admission {
            response: json!({"v":1,"re":id,"outcome":outcome,"error":{"code":code,"message":message,"retryable":false}}),
            deferred,
        };
        let request = felan_protocol::wire::parse_client_envelope(envelope)?;
        let op = request["op"].as_str().unwrap_or_default();
        if !matches!(
            op,
            "sessions.create"
                | "prompt"
                | "steer"
                | "follow_up"
                | "cancel"
                | "interaction.answer"
                | "set_model"
                | "set_thinking"
                | "command.invoke"
                | "compact"
        ) {
            return Ok(error(
                "rejected",
                "forbidden",
                "Operation unavailable or rejected.",
                false,
            ));
        }
        let retained = self.retained(id)?;
        if !retained && remote["requireRetained"] == true {
            return Ok(error(
                "indeterminate",
                "indeterminate",
                "The retained remote request is unavailable. Inspect the session before retrying.",
                false,
            ));
        }
        if !retained && registry.draining.load(Ordering::Acquire) {
            return Ok(error(
                "rejected",
                "busy",
                "Operation unavailable or rejected.",
                true,
            ));
        }
        if !retained
            && let Some(sid) = request["session"].as_str()
            && let Err(e) = registry.restore(sid).await
        {
            return Ok(error("rejected", e.code, &e.message, false));
        }
        let command = remote["command"].as_str().unwrap_or_default();
        let user = remote["user"].as_str();
        let origin = if let Some(automation) = remote.get("automation") {
            json!({"kind":"automation","source":automation["source"]})
        } else if let Some(channel) = remote.get("channel") {
            let mut value = json!({"kind":"channel","provider":channel["provider"]});
            if let Some(user) = user {
                value["user"] = json!(user);
            }
            value["command"] = json!(command);
            value
        } else {
            json!({"kind":"web","user":user,"command":command})
        };
        let origin = felan_protocol::parse_named("OriginSchema", &origin)?;
        let principal =
            user.map_or_else(|| format!("remote:{command}"), |user| format!("web:{user}"));
        let remote_session_id = remote["sessionId"].as_str().map(str::to_owned);
        if let Some(session_id) = &remote_session_id {
            if op != "sessions.create" {
                return Ok(error(
                    "rejected",
                    "invalid_request",
                    "Operation unavailable or rejected.",
                    false,
                ));
            }
            felan_protocol::wire::parse_remote_command(
                &json!({"op":"sessions.create","params":{"project":"remote","sessionId":session_id}}),
            )?;
        }
        if op == "sessions.create" && request["params"].get("extensions").is_some() {
            return Ok(error(
                "rejected",
                "forbidden",
                "Operation unavailable or rejected.",
                false,
            ));
        }
        let kinds = felan_protocol::INTERACTION_KINDS
            .iter()
            .copied()
            .filter(|kind| {
                remote["interactionKinds"]
                    .as_array()
                    .is_some_and(|supported| supported.iter().any(|value| value == kind))
            })
            .collect();
        let owner = if retained {
            None
        } else {
            registry
                .session_owner(
                    request["session"]
                        .as_str()
                        .or(remote_session_id.as_deref())
                        .unwrap_or_default(),
                )
                .map_err(as_remote)?
        };
        let (sent, gate) = oneshot::channel();
        let handler = registry.handler(
            origin,
            command.into(),
            kinds,
            CancellationToken::new(),
            gate,
            Some(RemoteRequest {
                session_id: remote_session_id,
            }),
        );
        let result = submit_ordered(&self.admission, &request, &principal, handler, owner)
            .map_err(as_remote)?
            .await;
        let _ = sent.send(());
        match result {
            Ok(response) => Ok(Admission {
                deferred: response["outcome"] == "rejected"
                    && response["error"]["code"] == "busy"
                    && !self.retained(id)?,
                response,
            }),
            Err(e) => Ok(error("rejected", e.code, &e.message, false)),
        }
    }
}

struct Actor<'a> {
    connector: Connector<'a>,
    daemon: &'a LocalDaemon,
    secrets: Arc<dyn SecretStorage>,
    stop: CancellationToken,
    recording: Arc<AtomicBool>,
    pairing: Option<Pairing>,
    credential: Option<String>,
    state: &'static str,
    reason: Option<&'static str>,
    message: Option<&'static str>,
    supported: Option<Box<Value>>,
    host: Option<String>,
    retry: Option<Instant>,
    attempt: u32,
    draining: bool,
    dirty: bool,
}

struct Pairing {
    start: Value,
    poll: Pin<Box<dyn Future<Output = felan_remote::Result<Value>>>>,
}

enum Wake {
    Input(Option<Message>),
    Pair(felan_remote::Result<Value>),
    Socket(felan_remote::Result<Value>),
    Connect,
    Publish,
    Heartbeat,
    SocketHeartbeat,
    Refresh,
}

impl<'a> Actor<'a> {
    fn new(
        connector: Connector<'a>,
        daemon: &'a LocalDaemon,
        secrets: Arc<dyn SecretStorage>,
        stop: CancellationToken,
        recording: Arc<AtomicBool>,
    ) -> Self {
        Self {
            connector,
            daemon,
            secrets,
            stop,
            recording,
            pairing: None,
            credential: None,
            state: "off",
            reason: None,
            message: None,
            supported: None,
            host: None,
            retry: None,
            attempt: 0,
            draining: false,
            dirty: false,
        }
    }
    fn status(&self) -> felan_remote::Result<Value> {
        let publisher = &self.connector.publisher;
        let mut issues = Vec::new();
        let mut omissions = Vec::new();
        for id in publisher.store.sessions()? {
            let Some(row) = publisher.store.session(&id)? else {
                continue;
            };
            if let Some(reason) = row["terminal"].as_str() {
                issues.push(format!("{id}: {reason}"));
            }
            if let Some(count) = row["skippedChanges"].as_u64().filter(|n| *n != 0) {
                omissions.push(format!("{id}: {count} changes could not be published"));
            }
        }
        issues.extend(
            publisher
                .issues()
                .iter()
                .map(|(id, reason)| format!("{id}: {reason}")),
        );
        issues.extend(
            publisher
                .task_detail_issues()
                .map(|(id, reason)| format!("{id}: {reason}")),
        );
        let mut sessions = 0;
        if self.credential.is_some() {
            for row in self.daemon.sessions()? {
                sessions +=
                    usize::from(publisher.is_shared(row["id"].as_str().unwrap_or_default())?);
            }
        }
        let mut result = json!({"configured":self.credential.is_some(),"share":publisher.share(),"state":self.state});
        if let Some(reason) = self.reason {
            result["reason"] = json!(reason);
        }
        let mut messages: Vec<_> = self.message.into_iter().map(str::to_owned).collect();
        if !issues.is_empty() {
            messages.push(format!(
                "{} session issue(s). {}",
                issues.len(),
                issues
                    .iter()
                    .take(3)
                    .cloned()
                    .collect::<Vec<_>>()
                    .join("; ")
            ));
        }
        messages.extend(omissions.into_iter().take(3));
        if !messages.is_empty() {
            result["message"] = json!(felan_remote::content::redact(&messages.join(" ")));
        }
        if let Some(Pairing { start, .. }) = &self.pairing {
            result["pairing"] = json!({"userCode":start["userCode"],"verificationUri":start["verificationUri"],"verificationUriComplete":start["verificationUriComplete"],"expiresAt":start["expiresAt"]});
        }
        if let Some(host) = &self.host {
            result["host"] = json!({"id":host});
        }
        result["apiUrl"] = json!(
            self.connector
                .api_origin()
                .unwrap_or_else(|_| "https://invalid.invalid".into())
        );
        let mut projects = self.connector.projects()?;
        if let Some(projects) = projects.as_array_mut() {
            for project in projects {
                for key in ["name", "path"] {
                    if let Some(value) = project[key].as_str() {
                        project[key] = json!(felan_remote::content::redact(value));
                    }
                }
            }
        }
        result["projects"] = projects;
        result["pending"] = json!(publisher.outbox.pending_count()?);
        result["sessions"] = json!(sessions);
        if let Some(supported) = &self.supported {
            result["supported"] = (**supported).clone();
        }
        Ok(result)
    }
    fn state(
        &mut self,
        state: &'static str,
        reason: Option<&'static str>,
        message: Option<&'static str>,
    ) {
        self.state = state;
        self.reason = reason;
        self.message = message;
        self.supported = None;
    }
    fn login(&mut self, credential: String) {
        self.credential = Some(credential);
        self.recording.store(true, Ordering::Release);
        self.state("connecting", None, None);
        self.retry = Some(Instant::now());
        self.attempt = 0;
    }
    async fn read_secret(&self) -> Result<Option<String>> {
        timeout(
            Duration::from_secs(15),
            self.secrets.read("remote", "pat", self.stop.clone()),
        )
        .await
        .map_err(|_| reject("unavailable"))?
    }
    async fn disconnect(&mut self) {
        let _ = timeout(Duration::from_secs(2), self.connector.close()).await;
    }
    async fn configure(&mut self, params: &Value) -> Result<Value> {
        let save_error = || {
            Error::new(
                "unavailable",
                "Remote configuration could not be saved. Check the directory and credential storage, then retry.",
            )
        };
        match params["action"].as_str().unwrap_or_default() {
            "login" => {
                let api_url = params["apiUrl"].as_str();
                let pairing = if let Some(api) = api_url {
                    token::endpoint(api).map_err(|_| Error::new("invalid_request", "Remote API URL must use HTTPS (HTTP is allowed only for local hosts), without credentials, query or fragment."))?;
                    self.connector.pairing_at(api)
                } else {
                    self.connector.pairing()
                };
                let start_error = |error: felan_remote::Error| {
                    Error::new(
                        "unavailable",
                        if error.code == "unsupported_schema" {
                            "Felan does not support this daemon version. Update Felan (the daemon) and run /remote login again."
                        } else {
                            "Could not start browser pairing with Felan. Check the connection and run /remote login again."
                        },
                    )
                };
                let pairing = pairing.map_err(start_error)?;
                let start = pairing.start().await.map_err(start_error)?;
                if let Some(api) = api_url {
                    self.connector
                        .publisher
                        .store
                        .configure(&json!({"apiUrl":api}))
                        .map_err(|_| save_error())?;
                }
                self.retry = None;
                self.credential = None;
                self.disconnect().await;
                let view = start.clone();
                self.pairing = Some(Pairing {
                    start: view,
                    poll: Box::pin(async move { pairing.wait(&start).await }),
                });
                self.state("connecting", None, None);
            }
            "logout" => {
                timeout(
                    Duration::from_secs(15),
                    self.secrets.remove("remote", "pat", self.stop.clone()),
                )
                .await
                .map_err(|_| save_error())?
                .map_err(|_| save_error())?;
                self.pairing = None;
                self.credential = None;
                self.retry = None;
                self.disconnect().await;
                self.state("off", None, None);
            }
            "cancel_pairing" => {
                if self.pairing.take().is_some() {
                    if let Ok(Some(value)) = self.read_secret().await {
                        self.login(value);
                    } else {
                        self.state("off", None, None);
                    }
                }
            }
            _ => {
                self.connector
                    .configure_sharing(params)
                    .await
                    .map_err(remote_error)?;
                self.dirty = true;
            }
        }
        self.status().map_err(remote_error)
    }
    async fn pair_completed(&mut self, result: felan_remote::Result<Value>) {
        self.pairing = None;
        match result {
            Ok(grant) => {
                if let Some(credential) = grant["credential"].as_str() {
                    let save = timeout(
                        Duration::from_secs(15),
                        self.secrets.write(
                            "remote",
                            "pat",
                            credential.to_owned(),
                            self.stop.clone(),
                        ),
                    )
                    .await;
                    if matches!(save, Ok(Ok(()))) {
                        self.login(credential.into());
                        return;
                    }
                }
                self.state(
                    "stopped",
                    Some("unavailable"),
                    Some("Remote credentials could not be saved. Run /remote login to retry."),
                );
            }
            Err(error) => {
                let (reason, message) = match error.code.as_str() {
                    "denied" => (
                        "pairing_denied",
                        "Browser pairing was denied on Felan. Run /remote login to try again.",
                    ),
                    "expired" => (
                        "pairing_expired",
                        "The browser pairing code expired before it was approved. Run /remote login to get a new code.",
                    ),
                    "unsupported_schema" => (
                        "unsupported_schema",
                        "Update Felan (the daemon) to resume sharing with a supported schema.",
                    ),
                    _ => (
                        "unavailable",
                        "Browser pairing failed. Run /remote login to try again.",
                    ),
                };
                self.state("stopped", Some(reason), Some(message));
                self.supported = error.supported;
            }
        }
    }
    async fn failed(&mut self, error: felan_remote::Error) {
        self.disconnect().await;
        let reason = match error.code.as_str() {
            "invalid_pat" => Some((
                "invalid_pat",
                "This machine is no longer paired with Felan. Run /remote login and approve it in the browser.",
            )),
            "not_a_member" => Some((
                "not_a_member",
                "Publishing stopped: the host owner is no longer a team member.",
            )),
            "host_revoked" => Some((
                "host_revoked",
                "This machine was revoked on Felan. Run /remote login and approve it in the browser to reconnect.",
            )),
            "unsupported_schema" => Some((
                "unsupported_schema",
                "Update Felan (the daemon) to resume sharing with a supported schema.",
            )),
            _ => None,
        };
        if let Some((code, message)) = reason {
            self.state("stopped", Some(code), Some(message));
            self.supported = error.supported;
        } else {
            self.state(
                "offline",
                Some(if error.rate_limited {
                    "rate_limited"
                } else {
                    "unavailable"
                }),
                Some("Remote connection is unavailable; local work is unaffected. Retrying."),
            );
            self.retry = Some(Instant::now() + token::retry_delay(self.attempt));
            self.attempt = self.attempt.saturating_add(1);
        }
    }
    async fn handle(&mut self, message: Message) -> felan_remote::Result<()> {
        match message {
            Message::Status(reply) => {
                let _ = reply.send(self.status().map_err(remote_error));
            }
            Message::Configure(params, reply) => {
                let _ = reply.send(self.configure(&params).await);
            }
            Message::Share(id, enabled, reply) => {
                let result = self.connector.set_shared(&id, enabled);
                self.dirty |= result.is_ok();
                let _ = reply.send(result.map(|()| json!({})).map_err(remote_error));
            }
            Message::Projection(frame) => {
                self.connector.observe(&frame).await?;
                self.dirty = true;
            }
            Message::Resident(id) => {
                self.connector
                    .publisher
                    .resident(&id, crate::lifecycle::now() as i64)?;
                self.dirty = true;
            }
            Message::Drain(value) => {
                self.draining = value;
                self.connector.set_draining(value);
                if !value && self.state == "connected" {
                    self.connector.claim().await?;
                }
            }
        }
        Ok(())
    }
    async fn connect(&mut self) -> felan_remote::Result<()> {
        self.retry = None;
        if let Some(credential) = &self.credential {
            self.connector.connect(credential.clone()).await?;
        }
        self.host = self.connector.host_id().or(self.host.take());
        self.connector.claim().await?;
        if self.connector.publisher.outbox.pending_count()? != 0 {
            self.connector.publish().await?;
        }
        self.connector.subscribe().await?;
        self.connector.claim().await?;
        self.state("connected", None, None);
        self.attempt = 0;
        self.dirty = true;
        Ok(())
    }
    async fn run(mut self, mut rx: mpsc::UnboundedReceiver<Message>) {
        let stop = self.stop.clone();
        tokio::select! { biased;
            () = stop.cancelled() => {},
            () = self.run_loop(&mut rx) => {},
        }
        while let Ok(message) = rx.try_recv() {
            if let Message::Projection(frame) = message {
                let _ = self.connector.observe(&frame).await;
            }
        }
        self.disconnect().await;
    }
    async fn run_loop(&mut self, rx: &mut mpsc::UnboundedReceiver<Message>) {
        match self.read_secret().await {
            Ok(Some(credential)) => self.login(credential),
            Err(_) => {
                self.message =
                    Some("Remote credentials are unavailable. Run /remote login to retry.")
            }
            Ok(None) => (),
        }
        let mut heartbeat = Instant::now();
        let mut socket_heartbeat = heartbeat;
        loop {
            let connected = self.state == "connected";
            let refresh = self.connector.refresh_at().map(|at| {
                Instant::now()
                    + Duration::from_millis(
                        at.saturating_sub(crate::lifecycle::now() as i64).max(0) as u64,
                    )
            });
            let wake = tokio::select! { biased;
                result = async { match &mut self.pairing { Some(pairing) => pairing.poll.as_mut().await, None => pending().await } }, if self.pairing.is_some() => Wake::Pair(result),
                message = rx.recv() => Wake::Input(message),
                () = wait(self.retry) => Wake::Connect,
                () = std::future::ready(()), if connected && self.dirty && !self.draining => Wake::Publish,
                result = self.connector.next_command(), if connected => Wake::Socket(result),
                () = sleep_until(heartbeat), if connected => Wake::Heartbeat,
                () = sleep_until(socket_heartbeat), if connected => Wake::SocketHeartbeat,
                () = wait(refresh), if connected => Wake::Refresh,
            };
            let result = match wake {
                Wake::Input(Some(message)) => self.handle(message).await,
                Wake::Input(None) => break,
                Wake::Pair(result) => {
                    self.pair_completed(result).await;
                    Ok(())
                }
                Wake::Connect => {
                    heartbeat = Instant::now() + Duration::from_secs(30);
                    socket_heartbeat = Instant::now() + Duration::from_secs(25);
                    self.connect().await
                }
                Wake::Publish => {
                    self.dirty = false;
                    self.connector.publish().await
                }
                Wake::Socket(Ok(_)) => self.connector.claim().await,
                Wake::Socket(Err(_)) => self.connector.reconnect_socket().await,
                Wake::Heartbeat => {
                    heartbeat = Instant::now() + Duration::from_secs(30);
                    self.connector.heartbeat().await
                }
                Wake::SocketHeartbeat => {
                    socket_heartbeat = Instant::now() + Duration::from_secs(25);
                    self.connector.socket_heartbeat().await
                }
                Wake::Refresh => self.connector.refresh().await,
            };
            if let Err(error) = result {
                self.failed(error).await;
            }
        }
    }
}
async fn wait(at: Option<Instant>) {
    if let Some(at) = at {
        sleep_until(at).await;
    } else {
        pending().await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        admission::{Options as AdmissionOptions, Outcome, StoreProtocol},
        session_threads::SessionThreads,
        test_support::isolated,
    };
    use felan_store::{ControlStore, StoreOptions};
    use std::{sync::Mutex, thread};

    #[tokio::test]
    async fn remote_admission_dispatches_on_the_session_owner() -> Result<()> {
        let Some(fixture) =
            isolated("remote::tests::remote_admission_dispatches_on_the_session_owner")
        else {
            return Ok(());
        };
        let ownership = fixture.owner()?;
        let mut store = ControlStore::open(
            Arc::new(ownership.clone()),
            Arc::new(StoreProtocol),
            StoreOptions::default(),
        )?;
        store.create_session(json!({
            "id":"root", "root":"root", "cwd":ownership.target().directory(),
            "piPath":ownership.target().directory().join("root.jsonl"), "state":"open",
            "residency":"warm", "run":{"state":"idle"},
            "policy":{"effective":"host-default","generation":0}, "title":""
        }))?;
        let admission =
            OrderedAdmission::new(Arc::new(Mutex::new(store)), AdmissionOptions::default())?;
        let threads = SessionThreads::start(2)?;
        let owner = threads.reserve("root")?;
        let expected = owner
            .runtime()
            .spawn(async { thread::current().id() })
            .await
            .unwrap();
        let (entered, observed) = oneshot::channel();
        let (resume, gate) = oneshot::channel();
        let handler: crate::admission::Handler = Box::new(move |command| {
            Box::pin(async move {
                entered.send(thread::current().id()).unwrap();
                gate.await.unwrap();
                let result = json!({"v":1,"re":command.request["id"],"outcome":"accepted","result":{"runId":"run"}});
                Ok(command.dispatch(|| Outcome::ready(result))?)
            })
        });
        let request = json!({
            "v":1, "id":"01a3185c-5000-7000-8000-000000000001", "op":"prompt",
            "session":"root", "params":{"text":"offline"}
        });
        let pending = submit_ordered(&admission, &request, "remote:test", handler, Some(owner))?;
        let actual = observed.await.unwrap();
        resume.send(()).unwrap();
        let response = pending.await?;
        threads.stop().await?;
        assert_eq!(actual, expected);
        assert_eq!(response["outcome"], "accepted");
        Ok(())
    }
}
