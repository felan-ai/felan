use crate::{
    Error, Result,
    commands::{self, CommandContext, Sharing},
    daemon::{self, Daemon},
    journal::Journal,
    pairing::HostPairing,
    platform::PlatformClient,
    publication::Publisher,
    realtime::Realtime,
    token::{self, Clock, HostTokenSource},
};
use felan_store::ControlDatabase;
use serde_json::{Value, json};
use std::path::Path;
use tokio::time::{Duration, sleep};
pub struct Options {
    pub api_url: String,
    pub name: String,
    pub daemon_version: String,
    pub remote: Option<Value>,
    pub capabilities: Value,
    pub clock: Clock,
    http: Option<reqwest::Client>,
}
impl Options {
    pub fn new(api_url: String, name: String, daemon_version: String) -> Self {
        Self {
            api_url,
            name,
            daemon_version,
            remote: None,
            capabilities: daemon::capabilities(),
            clock: token::system_clock(),
            http: None,
        }
    }
    pub fn with_http(
        mut self,
        configure: impl FnOnce(reqwest::ClientBuilder) -> reqwest::ClientBuilder,
    ) -> Result<Self> {
        self.http = Some(configure(token::client_builder()).build()?);
        Ok(self)
    }
    fn http(&self) -> Result<reqwest::Client> {
        match &self.http {
            Some(http) => Ok(http.clone()),
            None => Ok(token::client_builder().build()?),
        }
    }
}
pub struct Connector<'a> {
    db: &'a ControlDatabase,
    daemon: &'a dyn Daemon,
    pub publisher: Publisher<'a>,
    journal: Journal<'a>,
    options: Options,
    platform: Option<PlatformClient>,
    socket: Option<Realtime>,
    draining: bool,
    text: crate::text::TextSanitizer,
}
impl<'a> Connector<'a> {
    pub fn new(db: &'a ControlDatabase, daemon: &'a dyn Daemon, options: Options) -> Result<Self> {
        let share = options.remote.as_ref().and_then(|v| v["share"].as_str());
        Ok(Self {
            db,
            daemon,
            publisher: Publisher::new(db, daemon, share)?,
            journal: Journal::new(db)?,
            options,
            platform: None,
            socket: None,
            draining: false,
            text: Default::default(),
        })
    }
    fn api_url(&self) -> Result<String> {
        let s = self.publisher.store.settings()?;
        token::endpoint(s["apiUrl"].as_str().unwrap_or(&self.options.api_url))
    }
    fn request(&self) -> Result<Value> {
        let s = self.publisher.store.settings()?;
        token::host_request(
            s["installId"].as_str().unwrap_or_default(),
            &self.options.name,
            &self.options.daemon_version,
        )
    }
    pub fn pairing(&self) -> Result<HostPairing> {
        self.pairing_at(&self.api_url()?)
    }
    pub fn pairing_at(&self, api_url: &str) -> Result<HostPairing> {
        HostPairing::with_http(
            api_url,
            &self.request()?,
            self.options.clock.clone(),
            self.options.http()?,
        )
    }
    pub fn api_origin(&self) -> Result<String> {
        let url = url::Url::parse(&self.api_url()?).map_err(|_| offline())?;
        Ok(url.origin().ascii_serialization())
    }
    pub fn host_id(&self) -> Option<String> {
        self.platform.as_ref()?.info().ok()?["host"]["id"]
            .as_str()
            .map(str::to_owned)
    }
    pub fn set_shared(&mut self, session: &str, enabled: bool) -> Result<()> {
        self.publisher
            .set_explicit_sharing(session, enabled, (self.options.clock)(), true)?;
        self.prune_text()
    }
    pub fn configured(&self) -> bool {
        self.publisher.configured()
    }
    pub fn projects(&self) -> Result<Value> {
        let s = self.publisher.store.settings()?;
        Ok(self
            .options
            .remote
            .as_ref()
            .and_then(|v| v.get("projects"))
            .unwrap_or(&s["projects"])
            .clone())
    }
    pub async fn configure_sharing(&mut self, value: &Value) -> Result<()> {
        if self.save_sharing(value)? && self.platform.is_some() {
            self.register().await?;
        }
        Ok(())
    }
    fn save_sharing(&mut self, value: &Value) -> Result<bool> {
        let action = value["action"].as_str().unwrap_or_default();
        let params =
            felan_protocol::parse_named("RemoteConfigureParamsSchema", value).map_err(|_| {
                Error::new(
                    "invalid_request",
                    if action == "open_project" {
                        "Remote project path must be absolute and its name must be 1–256 bytes."
                    } else {
                        "Invalid remote configuration."
                    },
                )
            })?;
        if !matches!(action, "share" | "open_project" | "close_project") {
            return Err(Error::new(
                "invalid_request",
                "Invalid remote configuration.",
            ));
        }
        if self.options.remote.is_some() {
            return Err(Error::new(
                "forbidden",
                "Remote sharing and projects are managed by host.json.",
            ));
        }
        if action == "share" {
            let share = params["share"].as_str().ok_or_else(offline)?;
            let previous = self.publisher.share().to_owned();
            self.publisher
                .store
                .configure(&json!({"share":share}))
                .map_err(|_| save_failed())?;
            self.publisher
                .apply_share_from(&previous, share, (self.options.clock)())
                .map_err(|_| save_failed())?;
            self.prune_text()?;
            return Ok(false);
        }
        if action == "open_project" {
            self.publisher.store.add_project(Path::new(params["path"].as_str().ok_or_else(offline)?), params["name"].as_str()).map_err(|e| if e.code == "invalid_request" { Error::new("invalid_request", "Remote project path must name an existing directory and its name must be 1–256 bytes.") } else { save_failed() })?;
        } else {
            self.publisher
                .store
                .remove_project(params["id"].as_str().ok_or_else(offline)?)
                .map_err(|_| save_failed())?;
        }
        Ok(true)
    }
    fn registration(&self) -> Result<Value> {
        let mut name = String::new();
        for c in self.options.name.chars() {
            if name.len() + c.len_utf8() <= 128 {
                name.push(c);
            }
        }
        Ok(
            json!({"name":name,"daemonVersion":self.options.daemon_version,"rowSchemaVersion":1,"capabilities":self.options.capabilities,"projects":self.projects()?}),
        )
    }
    async fn register(&mut self) -> Result<()> {
        loop {
            let registration = self.registration()?;
            self.platform
                .as_mut()
                .ok_or_else(offline)?
                .register(&registration)
                .await?;
            if registration == self.registration()? {
                return Ok(());
            }
        }
    }
    pub async fn connect(&mut self, credential: String) -> Result<()> {
        self.close().await?;
        let now = (self.options.clock)();
        self.publisher.configure(now)?;
        let source = HostTokenSource::with_http(
            &self.api_url()?,
            credential,
            self.request()?,
            self.options.clock.clone(),
            self.options.http()?,
        )?;
        let platform = PlatformClient::connect(source).await?;
        let info = platform.info()?;
        self.publisher.connected(
            info["host"]["id"]
                .as_str()
                .ok_or_else(|| Error::msg("Host identity is unavailable."))?,
        )?;
        self.platform = Some(platform);
        if let Err(e) = self.register().await {
            self.platform.take();
            return Err(e);
        }
        Ok(())
    }
    pub async fn subscribe(&mut self) -> Result<()> {
        let info = self
            .platform
            .as_mut()
            .ok_or_else(offline)?
            .authorize()
            .await?;
        self.socket = Some(Realtime::connect(info).await?);
        Ok(())
    }
    pub async fn next_command(&mut self) -> Result<Value> {
        loop {
            let delay = self
                .socket
                .as_ref()
                .and_then(Realtime::deadline)
                .map(|t| self.delay(t));
            let notice = tokio::select! {
                notice = self.socket.as_mut().ok_or_else(offline)?.next_activity(&self.options.clock) => notice?,
                () = wait(delay) => None,
            };
            self.service_realtime().await?;
            if let Some(notice) = notice {
                return Ok(notice);
            }
        }
    }
    pub async fn reconnect_socket(&mut self) -> Result<()> {
        let token = self
            .platform
            .as_mut()
            .ok_or_else(offline)?
            .authorize()
            .await?["token"]
            .as_str()
            .ok_or_else(offline)?;
        self.socket
            .as_mut()
            .ok_or_else(offline)?
            .reconnect_authorized(token)
            .await?;
        self.prune_text()?;
        self.service_realtime().await
    }
    pub async fn socket_heartbeat(&mut self) -> Result<()> {
        self.socket.as_mut().ok_or_else(offline)?.heartbeat().await
    }
    pub async fn heartbeat(&mut self) -> Result<()> {
        self.refresh().await?;
        self.platform
            .as_mut()
            .ok_or_else(offline)?
            .heartbeat()
            .await?;
        self.claim().await?;
        self.publish().await
    }
    pub fn refresh_at(&self) -> Option<i64> {
        self.platform.as_ref()?.refresh_at()
    }
    pub async fn refresh(&mut self) -> Result<()> {
        let info = self
            .platform
            .as_mut()
            .ok_or_else(offline)?
            .authorize()
            .await?;
        if let Some(s) = self.socket.as_mut() {
            s.update_token(info["token"].as_str().ok_or_else(offline)?)
                .await?;
        }
        Ok(())
    }
    pub async fn publish(&mut self) -> Result<()> {
        self.refresh().await?;
        self.publisher
            .publish_with_clock(
                self.platform.as_mut().ok_or_else(offline)?,
                &self.options.clock,
            )
            .await?;
        self.prune_text()?;
        self.refresh().await
    }
    fn prune_text(&mut self) -> Result<()> {
        if let Some(socket) = &mut self.socket {
            let sessions: indexmap::IndexSet<_> = socket.sessions_with_text().collect();
            let mut denied = std::collections::HashSet::new();
            for id in sessions {
                if !self.publisher.live(id)? {
                    denied.insert(id.to_owned());
                    self.text.discard(id);
                }
            }
            if !denied.is_empty() {
                socket.retain_text(|id| !denied.contains(id));
            }
        }
        Ok(())
    }
    pub async fn service_realtime(&mut self) -> Result<()> {
        let now = (self.options.clock)();
        if self
            .socket
            .as_ref()
            .and_then(Realtime::deadline)
            .is_some_and(|at| at <= now)
        {
            self.prune_text()?;
            if let Some(socket) = &mut self.socket {
                socket.service(now).await?;
            }
        }
        Ok(())
    }
    pub async fn observe(&mut self, event: &Value) -> Result<()> {
        let session = event["session"].as_str().unwrap_or_default();
        let now = (self.options.clock)();
        if let Some(change) = event.get("change") {
            self.publisher.observe(event, now)?;
            if change["type"] == "message.completed" {
                let tail = self.text.finish(
                    session,
                    change["message"]["id"].as_str().unwrap_or_default(),
                );
                if self.publisher.live(session)?
                    && let Some(socket) = &mut self.socket
                {
                    for v in tail {
                        socket.queue_text(v, now)?;
                    }
                }
            }
        } else if self.publisher.is_shared(session)?
            && !self.publisher.issues().contains_key(session)
            && let Some(socket) = &mut self.socket
        {
            if let Some(v) = self.text.push(event)?
                && self.publisher.indexed(session)
            {
                socket.queue_text(v, now)?;
            }
        } else {
            self.text.discard(session);
        }
        self.service_realtime().await
    }
    pub fn set_draining(&mut self, draining: bool) {
        self.draining = draining;
    }
    pub async fn claim(&mut self) -> Result<()> {
        if self.draining {
            return Ok(());
        }
        let started = (self.options.clock)();
        self.refresh().await?;
        let mut rows = self.platform.as_mut().ok_or_else(offline)?.claim().await?;
        let projects = self.projects()?;
        let platform = self.platform.as_mut().ok_or_else(offline)?;
        let received = (self.options.clock)();
        let host = &platform.info()?["host"];
        let host_id = host["id"].as_str().ok_or_else(offline)?.to_owned();
        let owner = host["userId"].as_str().map(str::to_owned);
        let lost = self.db.rebuilt() && self.db.record("command_recovery", &host_id)?.is_none();
        if rows.is_empty() && lost {
            self.db
                .transaction(|db| db.put_record("command_recovery", &host_id, "drained"))?;
        }
        rows.sort_by(|a, b| a["id"].as_str().cmp(&b["id"].as_str()));
        for row in rows {
            let Some(id) = row["id"].as_str().filter(|s| !s.is_empty()) else {
                continue;
            };
            let mut ctx = CommandContext {
                daemon: self.daemon,
                sharing: &mut self.publisher,
                owner: owner.as_deref(),
                capabilities: &self.options.capabilities,
                projects: projects
                    .as_array()
                    .ok_or_else(|| Error::msg("Invalid host projects."))?,
                started_at: started,
                received_at: received,
                unrecorded_is_indeterminate: lost,
            };
            let Some(outcome) = commands::execute(&mut self.journal, &row, &mut ctx).await? else {
                return Ok(());
            };
            if let Err(e) = platform.complete(id, &outcome).await {
                match e.code.as_str() {
                    "invalid" => {
                        let fallback = commands::failure(
                            id,
                            "unavailable",
                            "Remote command outcome could not be published.",
                        );
                        if let Err(e) = platform.complete(id, &fallback).await
                            && e.code != "conflict"
                        {
                            continue;
                        }
                    }
                    "conflict" | "forbidden" | "session_deleted" => {}
                    _ => return Err(e),
                }
            }
            self.journal.forget(id)?;
        }
        Ok(())
    }
    async fn input(&mut self, event: daemon::Event) -> Result<()> {
        match event {
            daemon::Event::Projection(v) => self.observe(&v).await?,
            daemon::Event::Resident(id) => self.publisher.resident(&id, (self.options.clock)())?,
            daemon::Event::Share { session, enabled } => {
                self.publisher
                    .set_shared(&session, enabled, (self.options.clock)())?;
                self.prune_text()?;
            }
            daemon::Event::ConfigureSharing { params, reply } => {
                let result = self.save_sharing(&params);
                let project_changed = matches!(result, Ok(true));
                let _ = reply.send(result.map(|_| ()));
                if project_changed && self.platform.is_some() {
                    self.register().await?;
                }
            }
            daemon::Event::Drain(drain) => {
                self.set_draining(drain);
                if !drain && self.platform.is_some() {
                    self.claim().await?;
                }
                return Ok(());
            }
        }
        if self.platform.is_some() {
            self.publish().await?;
        }
        Ok(())
    }
    pub async fn run(&mut self, credential: String, events: &dyn daemon::Events) -> Result<()> {
        let mut rx = events.subscribe()?;
        let mut attempt = 0;
        loop {
            match self.connected_run(&credential, &mut rx, &mut attempt).await {
                Ok(()) => return self.close().await,
                Err(e) if matches!(e.code.as_str(), "retry" | "revoked" | "unavailable") => {}
                Err(e) => {
                    let _ = self.close().await;
                    return Err(e);
                }
            }
            self.platform.take();
            if let Some(mut socket) = self.socket.take() {
                let _ = socket.close().await;
            }
            self.text.clear();
            self.publisher.disconnect();
            let wait = tokio::time::sleep(token::retry_delay(attempt));
            tokio::pin!(wait);
            attempt = u32::saturating_add(attempt, 1);
            loop {
                tokio::select! { _=&mut wait=>break,event=rx.recv()=>match event {Some(e)=>self.input(e).await?,None=>return self.close().await} }
            }
        }
    }
    async fn connected_run(
        &mut self,
        credential: &str,
        rx: &mut tokio::sync::mpsc::Receiver<daemon::Event>,
        attempt: &mut u32,
    ) -> Result<()> {
        use tokio::time::{Instant, MissedTickBehavior, interval_at};
        self.connect(credential.into()).await?;
        self.claim().await?;
        self.publish().await?;
        self.subscribe().await?;
        self.claim().await?;
        *attempt = 0;
        let mut beat = interval_at(
            Instant::now() + Duration::from_secs(30),
            Duration::from_secs(30),
        );
        let mut socket_beat = interval_at(
            Instant::now() + Duration::from_secs(25),
            Duration::from_secs(25),
        );
        beat.set_missed_tick_behavior(MissedTickBehavior::Delay);
        socket_beat.set_missed_tick_behavior(MissedTickBehavior::Delay);
        loop {
            let delay = self.refresh_at().map(|t| self.delay(t));
            let details = self.publisher.task_retry_at().map(|t| self.delay(t));
            let text = self
                .socket
                .as_ref()
                .and_then(Realtime::deadline)
                .map(|t| self.delay(t));
            tokio::select! {
                event = rx.recv() => match event {
                    Some(e) => self.input(e).await?,
                    None => return Ok(()),
                },
                result = self.socket.as_mut().ok_or_else(offline)?.next_activity(&self.options.clock) => {
                    match result {
                        Err(_) => { self.reconnect_socket().await?; self.claim().await?; }
                        Ok(Some(_)) => { self.claim().await?; self.service_realtime().await?; }
                        Ok(None) => self.service_realtime().await?,
                    }
                },
                _ = beat.tick() => self.heartbeat().await?,
                _ = socket_beat.tick() => self.socket_heartbeat().await?,
                () = wait(delay) => self.refresh().await?,
                () = wait(details) => self.publish().await?,
                () = wait(text) => self.service_realtime().await?,
            }
        }
    }
    fn delay(&self, deadline: i64) -> Duration {
        Duration::from_millis(deadline.saturating_sub((self.options.clock)()).max(0) as u64)
    }
    pub async fn close(&mut self) -> Result<()> {
        self.text.clear();
        self.platform.take();
        self.publisher.disable();
        if let Some(mut s) = self.socket.take() {
            s.close().await?;
        }
        Ok(())
    }
}
async fn wait(delay: Option<Duration>) {
    match delay {
        Some(delay) => sleep(delay).await,
        None => std::future::pending().await,
    }
}
fn save_failed() -> Error {
    Error::new(
        "unavailable",
        "Remote configuration could not be saved. Check the directory and credential storage, then retry.",
    )
}
fn offline() -> Error {
    Error::msg("Remote connection is unavailable.")
}
