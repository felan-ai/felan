use std::{
    cell::{Cell, RefCell},
    collections::{HashMap, HashSet},
    rc::Rc,
    sync::Arc,
};

use felan_client::{
    AttachOptions, AttachmentState, ConnectionStatus, Error, RequestOptions, SessionClient,
    agent_host::history_join::join_older_history, reducer::SessionStatus,
};
use felan_protocol::Operation;
use felan_tui_view::{
    subagents::types::NoteLevel,
    transcript::{PromptEcho, TranscriptNote},
};
use serde_json::{Value, json};
use tokio::sync::{Mutex, watch};

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Clone, Debug, Default)]
pub struct TuiSessionOptions {
    pub cwd: String,
    pub session_id: Option<String>,
    pub session_dir: Option<String>,
    pub continue_recent: bool,
    pub resume: bool,
    pub extensions: Vec<String>,
    pub config: Option<Value>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SessionEntry {
    New,
    #[default]
    Resume,
    Fork,
}

struct History {
    branch: String,
    entries: Vec<Value>,
}

#[derive(Default)]
struct Presentation {
    history: Option<History>,
    notes: Vec<TranscriptNote>,
    echoes: Vec<PromptEcho>,
    notifications: HashMap<String, (String, String)>,
    notice: String,
    last_status: bool,
    generation: u64,
}

pub struct TuiSessionController {
    pub client: SessionClient,
    selected: RefCell<Option<String>>,
    entry: Cell<SessionEntry>,
    state: RefCell<Presentation>,
    selection: Mutex<()>,
    change: watch::Sender<u64>,
    closed: Cell<bool>,
    busy: Cell<bool>,
}

impl TuiSessionController {
    pub fn new(client: SessionClient) -> Rc<Self> {
        Rc::new(Self {
            client,
            selected: RefCell::default(),
            entry: Cell::default(),
            state: RefCell::default(),
            selection: Mutex::new(()),
            change: watch::channel(0).0,
            closed: Cell::default(),
            busy: Cell::default(),
        })
    }

    pub fn session_id(&self) -> Option<String> {
        self.selected.borrow().clone()
    }
    pub(crate) fn has_session(&self) -> bool {
        self.selected.borrow().is_some()
    }
    pub fn session_entry(&self) -> SessionEntry {
        self.entry.get()
    }
    pub fn busy(&self) -> bool {
        self.busy.get()
    }
    pub(crate) fn supports(&self, op: Operation) -> bool {
        self.client
            .capabilities()
            .is_some_and(|hello| hello.operations.iter().any(|name| name == op.as_str()))
    }
    pub fn subscribe(&self) -> watch::Receiver<u64> {
        self.change.subscribe()
    }
    pub fn generation(&self) -> u64 {
        self.state.borrow().generation
    }

    fn emit(&self) {
        self.change
            .send_modify(|current| *current = current.wrapping_add(1));
    }

    pub fn with_attachment<T>(&self, inspect: impl FnOnce(Option<&AttachmentState>) -> T) -> T {
        if let Some(selected) = self.selected.borrow().as_ref() {
            self.client.with_attachment(selected, inspect)
        } else {
            inspect(None)
        }
    }

    pub fn with_snapshot<T>(&self, inspect: impl FnOnce(Option<&Value>) -> T) -> T {
        self.with_attachment(|attachment| {
            inspect(attachment.and_then(|a| a.state.snapshot.as_ref()))
        })
    }

    pub fn with_transcript<T>(
        &self,
        inspect: impl FnOnce(&[Value], &[TranscriptNote], &[PromptEcho]) -> T,
    ) -> T {
        let state = self.state.borrow();
        inspect(
            state.history.as_ref().map_or(&[], |h| &h.entries),
            &state.notes,
            &state.echoes,
        )
    }

    pub fn set_notice(&self, message: impl Into<String>) {
        let message = message.into();
        let mut state = self.state.borrow_mut();
        state.notice.clone_from(&message);
        if !message.is_empty() {
            add_note(&mut state, message, NoteLevel::Info, true);
        }
        drop(state);
        self.emit();
    }

    pub fn announce(&self, message: impl Into<String>, level: NoteLevel) {
        add_note(&mut self.state.borrow_mut(), message.into(), level, false);
        self.emit();
    }

    pub fn refresh(&self) {
        self.with_snapshot(|snapshot| {
            let Some(snapshot) = snapshot else { return };
            let mut state = self.state.borrow_mut();
            merge_history(&mut state, snapshot);
            let mut present = HashSet::new();
            for item in rows(&snapshot["presentation"])
                .iter()
                .filter(|item| item["kind"] == "notification")
            {
                let (id, level, text) = (
                    string(&item["id"]),
                    string(&item["level"]),
                    string(&item["text"]),
                );
                present.insert(id);
                if state
                    .notifications
                    .get(id)
                    .is_some_and(|(l, t)| l == level && t == text)
                {
                    continue;
                }
                state
                    .notifications
                    .insert(id.into(), (level.into(), text.into()));
                let level = match level {
                    "warning" => NoteLevel::Warning,
                    "error" => NoteLevel::Error,
                    _ => NoteLevel::Info,
                };
                add_note(&mut state, text.into(), level, level == NoteLevel::Info);
            }
            state
                .notifications
                .retain(|id, _| present.contains(id.as_str()));
        });
    }

    pub async fn perform(
        &self,
        op: Operation,
        params: Value,
        session: Option<String>,
    ) -> Result<Arc<Value>> {
        let result = self.request(op, params, session).await;
        if let Err(error) = &result {
            self.set_notice(&error.message);
        }
        result
    }

    pub async fn request(
        &self,
        op: Operation,
        params: Value,
        session: Option<String>,
    ) -> Result<Arc<Value>> {
        if self.closed.get() {
            return Err(Error::new("closed", "Terminal client is closed."));
        }
        if self.client.status() != ConnectionStatus::Ready {
            return Err(Error::new(
                "unavailable",
                connection_text(&self.client).unwrap_or_default(),
            ));
        }
        if !self.supports(op) {
            return Err(Error::new(
                "unsupported",
                format!("The daemon does not support {}.", op.as_str()),
            ));
        }
        let reply = self
            .client
            .request(
                op,
                params,
                RequestOptions {
                    session,
                    ..RequestOptions::default()
                },
            )
            .await?;
        accepted(&reply)?;
        Ok(reply)
    }

    pub async fn attach(
        &self,
        session: &str,
        entry: SessionEntry,
        session_dir: Option<String>,
    ) -> Result<()> {
        let _lock = self.selection.lock().await;
        let old = self.session_id();
        if self.closed.get() || old.as_deref() == Some(session) {
            return Ok(());
        }
        let reply = self
            .client
            .attach(
                session,
                AttachOptions {
                    session_dir,
                    ..AttachOptions::default()
                },
            )
            .await?;
        accepted(&reply)?;
        self.selected.replace(Some(session.into()));
        self.entry.set(entry);
        {
            let mut state = self.state.borrow_mut();
            state.history = None;
            state.echoes.clear();
            state.notifications.clear();
            if old.is_some() {
                state.notes.clear();
            }
            state.generation = state.generation.wrapping_add(1);
        }
        self.refresh();
        self.emit();
        if let Some(old) = old {
            self.client.detach(old).await?;
        }
        self.load_history(session).await;
        Ok(())
    }

    pub async fn create(&self, options: &TuiSessionOptions) -> Result<()> {
        let mut params = json!({"cwd": options.cwd});
        if let Some(dir) = &options.session_dir {
            params["sessionDir"] = json!(dir);
        }
        if !options.extensions.is_empty() {
            params["extensions"] = json!(options.extensions);
        }
        if let Some(config) = &options.config {
            params["config"] = config.clone();
        }
        let reply = self
            .perform(Operation::SessionsCreate, params, None)
            .await?;
        self.attach(
            string(&reply["result"]["sessionId"]),
            SessionEntry::New,
            None,
        )
        .await
    }

    pub async fn open_session(&self, options: &TuiSessionOptions) -> Result<()> {
        let mut attached = false;
        if let Some(id) = &options.session_id {
            match self
                .attach(id, SessionEntry::Resume, options.session_dir.clone())
                .await
            {
                Ok(()) => attached = true,
                Err(error) if error.code == "not_found" => {
                    let mut cursor = None;
                    loop {
                        let (rows, next) = self.session_page(None, cursor.as_deref(), 100).await?;
                        if let Some(row) = rows
                            .iter()
                            .find(|row| string(&row["session"]).starts_with(id))
                        {
                            self.attach(
                                string(&row["session"]),
                                SessionEntry::Resume,
                                options.session_dir.clone(),
                            )
                            .await?;
                            attached = true;
                            break;
                        }
                        if next.is_none() || next == cursor {
                            break;
                        }
                        cursor = next;
                    }
                    if !attached {
                        self.set_notice(format!(
                            "Session '{id}' was not found. Starting a new session."
                        ));
                    }
                }
                Err(error) => return Err(error),
            }
        } else if options.continue_recent {
            let (rows, _) = self.session_page(Some(&options.cwd), None, 100).await?;
            if let Some(row) = rows.iter().find(|row| row["state"] == "open") {
                self.attach(string(&row["session"]), SessionEntry::Resume, None)
                    .await?;
                attached = true;
            }
        }
        if !attached {
            return self.create(options).await;
        }
        self.apply_resume_options(options).await
    }

    pub async fn apply_resume_options(&self, options: &TuiSessionOptions) -> Result<()> {
        if !options.extensions.is_empty() {
            self.set_notice("Resumed sessions keep their saved extensions; --extension applies to new sessions.");
        }
        if let Some(config) = options
            .config
            .as_ref()
            .filter(|config| config.as_object().is_some_and(|fields| !fields.is_empty()))
        {
            self.perform(
                Operation::ConfigSet,
                json!({"scope":"session", "values":config}),
                self.session_id(),
            )
            .await?;
        }
        Ok(())
    }

    pub async fn session_page(
        &self,
        cwd: Option<&str>,
        cursor: Option<&str>,
        limit: u64,
    ) -> Result<(Vec<Value>, Option<String>)> {
        let mut params = json!({"limit": limit});
        if let Some(cwd) = cwd {
            params["cwd"] = json!(cwd);
        }
        if let Some(cursor) = cursor {
            params["cursor"] = json!(cursor);
        }
        let reply = self.perform(Operation::SessionsList, params, None).await?;
        let result = &reply["result"];
        Ok((
            rows(&result["entries"])
                .iter()
                .filter(|row| row["root"] == row["session"])
                .cloned()
                .collect(),
            result["cursor"].as_str().map(str::to_owned),
        ))
    }

    pub async fn submit(&self, text: &str, requested: Option<Operation>) -> Result<bool> {
        if text.trim().is_empty() || self.busy.get() || self.closed.get() {
            return Ok(false);
        }
        if self.client.status() != ConnectionStatus::Ready {
            self.set_notice(format!(
                "{} The input remains in the editor.",
                connection_text(&self.client).unwrap_or_default()
            ));
            return Ok(false);
        }
        let Some((session, idle)) = self.with_attachment(|attachment| {
            let attachment = attachment.filter(|a| a.state.status == SessionStatus::Live)?;
            let snapshot = attachment.state.snapshot.as_ref()?;
            Some((attachment.state.session.clone(), is_idle(snapshot)))
        }) else {
            self.set_notice("Session is not ready. The input remains in the editor.");
            return Ok(false);
        };
        let op = requested.unwrap_or(if idle {
            Operation::Prompt
        } else {
            Operation::Steer
        });
        let stamp = now_ms();
        if op == Operation::Prompt {
            let mut state = self.state.borrow_mut();
            state.echoes.push(PromptEcho {
                text: text.into(),
                timestamp: stamp,
                message: None,
            });
            state.generation = state.generation.wrapping_add(1);
        }
        self.busy.set(true);
        self.emit();
        let result = self.perform(op, json!({"text": text}), Some(session)).await;
        self.busy.set(false);
        let mut state = self.state.borrow_mut();
        if result.is_err() {
            state.echoes.retain(|echo| echo.timestamp != stamp);
        }
        state.generation = state.generation.wrapping_add(1);
        drop(state);
        self.emit();
        result.map(|_| true)
    }

    pub async fn cancel(&self) -> Result<()> {
        let session = self
            .session_id()
            .ok_or_else(|| Error::new("not_found", "No session is attached."))?;
        let params = self
            .with_snapshot(|snapshot| {
                snapshot
                    .and_then(|snapshot| snapshot["run"]["id"].as_str())
                    .map(|run| json!({"runId":run}))
            })
            .unwrap_or_else(|| json!({}));
        self.perform(Operation::Cancel, params, Some(session))
            .await?;
        Ok(())
    }

    pub async fn close_session(&self) -> Result<()> {
        let Some(session) = self.session_id() else {
            return Ok(());
        };
        self.perform(Operation::Close, json!({}), Some(session.clone()))
            .await?;
        if self.client.with_attachment(&session, |a| a.is_some()) {
            self.client.detach(&session).await?;
        }
        if self.session_id().as_deref() == Some(&session) {
            self.selected.take();
            self.state.replace(Presentation::default());
            self.emit();
        }
        Ok(())
    }

    pub async fn reload_history(&self) {
        if let Some(session) = self.session_id() {
            self.load_history(&session).await;
        }
    }

    pub async fn reconnect(&self) -> Result<()> {
        self.client.connect().await?;
        if let Some(session) = self.session_id() {
            if self.with_attachment(|a| a.is_some_and(|a| a.state.status == SessionStatus::Blocked))
            {
                accepted(self.client.retry_attach(&session).await?.as_ref())?;
            }
            self.load_history(&session).await;
        }
        Ok(())
    }

    pub async fn dispose(&self) {
        self.closed.set(true);
        if let Some(session) = self.session_id() {
            let _ = self.client.detach(session).await;
        }
        self.client.close().await;
    }

    async fn load_history(&self, session: &str) {
        for _ in 0..3 {
            if self.closed.get() || self.selected.borrow().as_deref() != Some(session) {
                return;
            }
            let Some((mut cursor, revision, branch, seam)) = self.with_snapshot(|snapshot| {
                let snapshot = snapshot?;
                Some((
                    snapshot["history"]["cursor"].as_str().map(str::to_owned),
                    snapshot["revision"].as_u64()?,
                    snapshot["branch"].as_str()?.to_owned(),
                    rows(&snapshot["history"]["entries"])
                        .first()
                        .and_then(|row| row["entryId"].as_str())
                        .map(str::to_owned),
                ))
            }) else {
                return;
            };
            let paging = cursor.as_deref().is_some_and(|s| !s.is_empty());
            let mut pages = Vec::new();
            let mut seen = HashSet::new();
            let mut retry = false;
            while let Some(previous) = cursor.take().filter(|s| !s.is_empty()) {
                if !seen.insert(previous.clone()) {
                    self.set_notice("Session history cursor repeated.");
                    return;
                }
                let reply = self
                    .request(
                        Operation::SessionHistory,
                        json!({"cursor":previous, "limit":felan_protocol::limits::PAGE_ENTRIES, "revision":revision, "branch":branch}),
                        Some(session.into()),
                    )
                    .await;
                if self.closed.get() || self.selected.borrow().as_deref() != Some(session) {
                    return;
                }
                match reply {
                    Ok(reply) => {
                        cursor = reply["result"]["cursor"].as_str().map(str::to_owned);
                        pages.push(reply);
                    }
                    Err(error) if error.code == "resync_required" => {
                        retry = true;
                        break;
                    }
                    Err(error) => {
                        self.set_notice(error.message);
                        return;
                    }
                }
            }
            if retry {
                continue;
            }
            let joined = self.with_snapshot(|snapshot| {
                let Some(snapshot) = snapshot else {
                    return false;
                };
                let mut state = self.state.borrow_mut();
                merge_history(&mut state, snapshot);
                let Some(history) = &mut state.history else {
                    return false;
                };
                if paging {
                    let older = pages
                        .iter()
                        .rev()
                        .flat_map(|reply| rows(&reply["result"]["entries"]))
                        .cloned()
                        .collect();
                    if !join_older_history(older, &mut history.entries, seam.as_deref()) {
                        return false;
                    }
                } else {
                    history.entries = rows(&snapshot["history"]["entries"]).to_vec();
                }
                let Presentation {
                    history, echoes, ..
                } = &mut *state;
                let history = history.as_ref().map_or(&[][..], |h| h.entries.as_slice());
                echoes.retain(|echo| {
                    echo.message
                        .as_deref()
                        .is_none_or(|id| history.iter().any(|entry| entry["id"] == id))
                });
                state.generation = state.generation.wrapping_add(1);
                true
            });
            if joined {
                self.emit();
                return;
            }
        }
        if !self.closed.get() {
            self.set_notice(
                "Session history changed while loading. Retry history after the current turn settles.",
            );
        }
    }
}

pub(crate) fn string(value: &Value) -> &str {
    value.as_str().unwrap_or_default()
}
pub(crate) fn rows(value: &Value) -> &[Value] {
    value.as_array().map_or(&[], Vec::as_slice)
}
pub(crate) fn is_idle(snapshot: &Value) -> bool {
    matches!(
        snapshot["run"]["state"].as_str(),
        Some("idle" | "interrupted")
    )
}
pub(crate) fn now_ms() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs_f64()
        * 1000.0
}

fn accepted(reply: &Value) -> Result<()> {
    if reply["outcome"] == "accepted" {
        return Ok(());
    }
    let code = string(&reply["error"]["code"]);
    let message = string(&reply["error"]["message"]);
    let prefix = if code == "host_blocked" {
        ""
    } else if reply["outcome"] == "indeterminate" {
        "Outcome uncertain: "
    } else {
        "Rejected: "
    };
    Err(Error::new(code, format!("{prefix}{message}")))
}

fn add_note(state: &mut Presentation, text: String, level: NoteLevel, status: bool) {
    let after = state
        .history
        .as_ref()
        .and_then(|history| history.entries.last())
        .and_then(|entry| entry["id"].as_str())
        .map(str::to_owned);
    let note = TranscriptNote { text, level, after };
    if let Some(last) = state.notes.last_mut().filter(|last| {
        last.after == note.after
            && (status && state.last_status || last.level == note.level && last.text == note.text)
    }) {
        *last = note;
    } else {
        state.notes.push(note);
    }
    state.last_status = status;
    state.generation = state.generation.wrapping_add(1);
}

fn merge_history(state: &mut Presentation, snapshot: &Value) {
    let branch = string(&snapshot["branch"]);
    let entries = rows(&snapshot["history"]["entries"]);
    let last = state
        .history
        .as_ref()
        .and_then(|history| history.entries.last())
        .map(|entry| &entry["id"]);
    if state
        .history
        .as_ref()
        .is_some_and(|history| history.branch == branch)
        && last == entries.last().map(|entry| &entry["id"])
    {
        return;
    }
    let old_len = state
        .history
        .as_ref()
        .map_or(0, |history| history.entries.len());
    let reset = state.history.as_ref().is_none_or(|history| {
        history.branch != branch
            && last.is_some_and(|id| !entries.iter().any(|entry| entry["id"] == *id))
    });
    let mut retained: indexmap::IndexMap<String, Value> = if reset {
        Default::default()
    } else {
        state
            .history
            .take()
            .into_iter()
            .flat_map(|history| history.entries)
            .map(|entry| (string(&entry["id"]).into(), entry))
            .collect()
    };
    for entry in entries {
        let id = string(&entry["id"]);
        if retained.get(id) != Some(entry) {
            retained.insert(id.into(), entry.clone());
        }
    }
    let entries: Vec<Value> = retained.into_values().collect();
    if reset {
        state.echoes.clear();
    }
    for entry in entries
        .iter()
        .skip(old_len)
        .filter(|entry| entry["role"] == "user")
    {
        let text = &entry["content"][0]["text"];
        if let Some(echo) = state
            .echoes
            .iter_mut()
            .find(|echo| echo.message.is_none() && *text == echo.text)
        {
            echo.message = entry["id"].as_str().map(str::to_owned);
        }
    }
    let remove = state.echoes.len().saturating_sub(32);
    state.echoes.drain(..remove);
    state.history = Some(History {
        branch: branch.into(),
        entries,
    });
    state.generation = state.generation.wrapping_add(1);
}

pub fn connection_text(client: &SessionClient) -> Option<String> {
    if let Some(error) = client.connection_error() {
        return Some(error.message);
    }
    match client.status() {
        ConnectionStatus::Ready => None,
        ConnectionStatus::Incompatible => {
            Some("Daemon incompatible. Use /restart to restart with this installation.".into())
        }
        status => {
            if let Some(retry) = client.reconnection() {
                let secs = retry
                    .retry_at
                    .saturating_duration_since(tokio::time::Instant::now())
                    .as_millis()
                    .div_ceil(1000)
                    .max(1);
                return Some(format!(
                    "Daemon disconnected · reconnecting in {secs}s · /reconnect to retry now"
                ));
            }
            if status == ConnectionStatus::Connecting {
                return Some("Connecting to daemon…".into());
            }
            Some(format!(
                "Daemon {}. Use /reconnect to retry.",
                format!("{status:?}").to_ascii_lowercase()
            ))
        }
    }
}
