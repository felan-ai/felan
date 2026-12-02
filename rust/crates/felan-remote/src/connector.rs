use crate::{
    Error, Result,
    commands::{self, CommandContext},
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
pub struct Options {
    pub api_url: String,
    pub name: String,
    pub daemon_version: String,
    pub remote: Option<Value>,
    pub capabilities: Value,
    pub clock: Clock,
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
        HostPairing::new(
            &self.api_url()?,
            &self.request()?,
            self.options.clock.clone(),
        )
    }
    fn projects(&self) -> Result<Value> {
        let s = self.publisher.store.settings()?;
        Ok(self
            .options
            .remote
            .as_ref()
            .and_then(|v| v.get("projects"))
            .unwrap_or(&s["projects"])
            .clone())
    }
    pub async fn connect(&mut self, credential: String) -> Result<()> {
        self.close().await?;
        let now = (self.options.clock)();
        self.publisher.configure(now)?;
        let source = HostTokenSource::new(
            &self.api_url()?,
            credential,
            self.request()?,
            self.options.clock.clone(),
        )?;
        let mut platform = PlatformClient::connect(source).await?;
        let info = platform.info()?;
        self.publisher.connected(
            info["host"]["id"]
                .as_str()
                .ok_or_else(|| Error::msg("Host identity is unavailable."))?,
        )?;
        let mut name = String::new();
        for c in self.options.name.chars() {
            if name.len() + c.len_utf8() <= 128 {
                name.push(c);
            }
        }
        platform.register(&json!({"name":name,"daemonVersion":self.options.daemon_version,"rowSchemaVersion":1,"capabilities":self.options.capabilities,"projects":self.projects()?})).await?;
        self.platform = Some(platform);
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
        self.socket
            .as_mut()
            .ok_or_else(offline)?
            .next_command()
            .await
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
        self.text.clear();
        self.socket
            .as_mut()
            .ok_or_else(offline)?
            .reconnect_authorized(token)
            .await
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
            .publish(self.platform.as_mut().ok_or_else(offline)?)
            .await
    }
    pub async fn observe(&mut self, event: &Value) -> Result<()> {
        use crate::commands::Sharing;
        let session = event["session"].as_str().unwrap_or_default();
        if let Some(change) = event.get("change") {
            self.publisher.observe(event, (self.options.clock)())?;
            if change["type"] == "message.completed" {
                let tail = self.text.finish(
                    session,
                    change["message"]["id"].as_str().unwrap_or_default(),
                );
                if self.publisher.indexed(session)
                    && self.publisher.is_shared(session)?
                    && let Some(socket) = &mut self.socket
                {
                    for v in tail {
                        socket.broadcast_text(&v).await?;
                    }
                }
            }
        } else if self.publisher.is_shared(session)?
            && let Some(socket) = &mut self.socket
        {
            if let Some(v) = self.text.push(event)?
                && self.publisher.indexed(session)
            {
                socket.broadcast_text(&v).await?;
            }
        } else {
            self.text.discard(session);
        }
        Ok(())
    }
    pub fn set_draining(&mut self, draining: bool) {
        self.draining = draining;
    }
    pub async fn claim(&mut self) -> Result<()> {
        if self.draining {
            return Ok(());
        }
        let projects = self.projects()?;
        let started = (self.options.clock)();
        self.refresh().await?;
        let platform = self.platform.as_mut().ok_or_else(offline)?;
        let mut rows = platform.claim().await?;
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
                self.text.clear();
                self.publisher
                    .set_shared(&session, enabled, (self.options.clock)())?;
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
        use tokio::time::{Duration, Instant, MissedTickBehavior, interval_at};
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
            let delay = self
                .refresh_at()
                .map(|t| t.saturating_sub((self.options.clock)()).max(1) as u64)
                .unwrap_or(60000);
            tokio::select! {
                event = rx.recv() => match event {
                    Some(e) => self.input(e).await?,
                    None => return Ok(()),
                },
                result = self.next_command() => {
                    if result.is_err() { self.reconnect_socket().await?; }
                    self.claim().await?;
                },
                _ = beat.tick() => self.heartbeat().await?,
                _ = socket_beat.tick() => self.socket_heartbeat().await?,
                _ = tokio::time::sleep(Duration::from_millis(delay)) => self.refresh().await?,
            }
        }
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
fn offline() -> Error {
    Error::msg("Remote connection is unavailable.")
}
