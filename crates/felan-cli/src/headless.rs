use std::{
    collections::{HashSet, VecDeque},
    sync::{Arc, LazyLock},
    time::Duration,
};

use felan_client::{
    AttachOptions, ConnectionStatus, DaemonTarget, Error, RequestOptions, SessionClient,
    reducer::SessionStatus, watch_daemon_build_mismatch,
};
use felan_protocol::{ClientKind, InteractionKind, Operation, UiCapability, limits, wire};
use regex::Regex;
use serde_json::{Value, json};
use tokio::{
    io::{AsyncWriteExt, Stdout},
    sync::broadcast,
    time::{Instant, timeout_at},
};

use crate::{
    application::{accepted, client_options, daemon_target, launch_command, shell_quote},
    cli::{HeadlessOptions, Mode, THINKING_LEVELS, absolute},
};

pub(crate) async fn run(options: HeadlessOptions) -> Result<u8, String> {
    execute(options)
        .await
        .map_err(|error| sanitize(&error.message))
}

async fn execute(options: HeadlessOptions) -> felan_client::Result<u8> {
    let mut signals = Signals::new()?;
    let target = daemon_target(options.daemon_runtime.as_deref()).map_err(failed)?;
    let mut client = client(&target, false)?;
    let mut session = None;
    let mut watcher = None;
    let result = async {
        client.connect().await?;
        let recovery = if target.is_trial() {
            "Run felan-rs daemon restart to apply the new build.".into()
        } else {
            format!("Run felan daemon restart --daemon-runtime {} to apply the new build.", shell_quote(&target.directory.to_string_lossy()))
        };
        if options.mode == Mode::Text { watcher = Some(watch_mismatch(&client, recovery.clone())); }
        if let Some(code) = signals.take_ready().await { return Ok(code); }
        let cwd = std::env::current_dir()?;
        let attach = AttachOptions { session_dir: options.session_dir.as_deref().filter(|p| !p.as_os_str().is_empty())
                .map(absolute).transpose().map_err(failed)?.map(|p| p.to_string_lossy().into_owned()), require_acp_strict: false };
        session = options.session_id.filter(|s| !s.is_empty());
        if session.is_none() && options.continue_recent { session = latest_session(&client, &cwd.to_string_lossy()).await?; }
        let creating = session.is_none();
        if creating {
            let mut params = json!({"cwd": cwd});
            if let Some(dir) = &attach.session_dir { params["sessionDir"] = json!(dir); }
            if let Some(config) = &options.config { params["config"] = config.clone(); }
            if let Some(thinking) = &options.thinking { params["thinking"] = json!(thinking); }
            let response = client.request(Operation::SessionsCreate, params, Default::default()).await?;
            session = Some(string_field(accepted(&response)?, "sessionId")?.to_owned());
        }
        let session_id = session.as_deref().ok_or_else(|| failed("Session is unavailable"))?;
        let initial = client.attach(session_id, attach.clone()).await?;
        let initial = &accepted(&initial)?["snapshot"];
        if !creating && let Some(config) = options.config {
            request(&client, session_id, Operation::ConfigSet, json!({"scope": "session", "values": config})).await?;
            wait_live(&client, session_id).await?;
        }
        let selected = options.model.as_deref().map(|reference| resolve_model(reference, options.provider.as_deref(), items(&initial["catalog"]["models"]))).transpose()?;
        if let Some((model, _)) = selected {
            request(&client, session_id, Operation::SetModel, json!({"provider": model["provider"], "id": model["id"]})).await?;
        }
        if let Some(thinking) = options.thinking.as_deref().or_else(|| selected.and_then(|(_, level)| level)) {
            request(&client, session_id, Operation::SetThinking, json!({"thinking": thinking})).await?;
        }
        if let Some(code) = signals.take_ready().await { return Ok(code); }
        if options.mode == Mode::Json {
            accepted(&*client.detach(session_id).await?)?;
            client.close().await;
            client = self::client(&target, true)?;
            let hello = client.connect().await?;
            watcher = Some(watch_mismatch(&client, recovery));
            if !hello.capabilities.as_ref().is_some_and(|caps| caps.contains(&UiCapability::NativeEvents)) {
                return Err(failed("The daemon does not support native headless JSON output"));
            }
            let mut output = NativeOutput::new(&client);
            let response = client.attach(session_id, attach).await?;
            accepted(&response)?;
            let prompt = prompt_and_wait(&client, session_id, &options.initial_message, &mut signals);
            tokio::pin!(prompt);
            let mut connection = client.subscribe();
            let code = loop {
                tokio::select! {
                    biased;
                    frame = output.events.recv() => output.write(session_id, frame).await?,
                    _ = connection.changed() => {
                        if client.status() != ConnectionStatus::Ready { return Err(failed("Native headless JSON connection was interrupted; output cannot be replayed")); }
                    }
                    result = &mut prompt => break result?,
                }
            };
            // The final run revision can arrive before the last native event.
            let status = client.request(Operation::HostStatus, json!({}), Default::default());
            tokio::pin!(status);
            loop {
                tokio::select! {
                    biased;
                    frame = output.events.recv() => output.write(session_id, frame).await?,
                    reply = &mut status => { accepted(&*reply?)?; break; }
                }
            }
            output.flush(session_id).await?;
            if let Some(code) = code { return Ok(code); }
            if interrupted(&client, session_id) { return Err(failed("Request interrupted")); }
            return Ok(0);
        }
        let code = prompt_and_wait(&client, session_id, &options.initial_message, &mut signals).await?;
        let (history, interrupted) = read_history(&client, session_id).await?;
        if let Some(code) = code.or(signals.take_ready().await) { return Ok(code); }
        if let Some(assistant) = history.iter().rev().flat_map(|page| items(&page["result"]["entries"]).iter().rev()).find(|message| message["role"] == "assistant") {
            let display = wire::read_message_display(&assistant["details"]).unwrap_or(None);
            if let Some(display) = display.filter(|v| v["kind"] == "assistant")
                && let Some(reason @ ("error" | "aborted")) = display["stopReason"].as_str() {
                return Err(failed(display["errorMessage"].as_str().map_or_else(|| format!("Request {reason}"), str::to_owned)));
            }
            let mut stdout = tokio::io::stdout();
            for text in items(&assistant["content"]).iter().filter(|v| v["type"] == "text").filter_map(|v| v["text"].as_str()) {
                stdout.write_all(text.as_bytes()).await?;
                stdout.write_all(b"\n").await?;
            }
            stdout.flush().await?;
        }
        if interrupted { return Err(failed("Request interrupted")); }
        Ok(0)
    }.await;
    if let Some(session) = session
        && client.with_attachment(&session, |a| a.is_some())
    {
        let _ = client.detach(session).await;
    }
    client.close().await;
    if let Some(watcher) = watcher {
        let _ = watcher.await;
    }
    result
}

fn client(target: &DaemonTarget, native: bool) -> felan_client::Result<SessionClient> {
    let mut options = client_options(target.clone(), ClientKind::Headless);
    options.interaction_kinds = InteractionKind::ALL.to_vec();
    if native {
        options.capabilities.push(UiCapability::NativeEvents);
    }
    options.launch = Some(launch_command(target).map_err(failed)?);
    options.reconnect_attempts = Some(8);
    SessionClient::new(options)
}

fn watch_mismatch(client: &SessionClient, recovery: String) -> tokio::task::JoinHandle<()> {
    let client = client.clone();
    tokio::spawn(async move {
        watch_daemon_build_mismatch(&client, &recovery, |message| eprintln!("{message}")).await;
    })
}

fn failed(message: impl Into<String>) -> Error {
    Error::new("headless_error", message)
}
fn items(value: &Value) -> &[Value] {
    value.as_array().map_or(&[], Vec::as_slice)
}
fn string_field<'a>(value: &'a Value, key: &str) -> felan_client::Result<&'a str> {
    value[key]
        .as_str()
        .ok_or_else(|| failed(format!("Missing {key} in daemon reply")))
}

async fn request(
    client: &SessionClient,
    session: &str,
    op: Operation,
    params: Value,
) -> felan_client::Result<Arc<Value>> {
    let response = client
        .request(
            op,
            params,
            RequestOptions {
                session: Some(session.to_owned()),
                id: None,
            },
        )
        .await?;
    accepted(&response)?;
    Ok(response)
}

async fn latest_session(client: &SessionClient, cwd: &str) -> felan_client::Result<Option<String>> {
    let mut session = None;
    let mut latest = -1.0;
    let mut seen = HashSet::new();
    let mut params = json!({"cwd": cwd, "limit": limits::PAGE_ENTRIES});
    loop {
        let reply = client
            .request(Operation::SessionsList, params, Default::default())
            .await?;
        let page = accepted(&reply)?;
        for row in items(&page["entries"]) {
            if row["state"] == "open"
                && row["session"] == row["root"]
                && let Some(time) = row["lastActivity"].as_f64().filter(|t| *t > latest)
            {
                latest = time;
                session = row["session"].as_str().map(str::to_owned);
            }
        }
        let Some(cursor) = page["cursor"].as_str().filter(|s| !s.is_empty()) else {
            return Ok(session);
        };
        if !seen.insert(cursor.to_owned()) {
            return Err(failed("Session inventory cursor repeated"));
        }
        params = json!({"cwd": cwd, "limit": limits::PAGE_ENTRIES, "cursor": cursor});
    }
}

async fn prompt_and_wait(
    client: &SessionClient,
    session: &str,
    message: &str,
    signals: &mut Signals,
) -> felan_client::Result<Option<u8>> {
    let mut changes = client.subscribe();
    let response = request(client, session, Operation::Prompt, json!({"text": message})).await?;
    let run = string_field(&response["result"], "runId")?;
    let mut dismissed = HashSet::new();
    let mut signal = None;
    let mut deadline = None;
    loop {
        if signal.is_none()
            && let Some(code) = signals.take_ready().await
        {
            signal = Some(code);
            request(client, session, Operation::Cancel, json!({"runId": run})).await?;
        }
        let status = client.status();
        let (state, done, waiting) = client.with_attachment(session, |attachment| {
            let state = attachment.map(|a| a.state.status);
            let mut waiting = Vec::new();
            let mut done = false;
            if status == ConnectionStatus::Ready
                && let Some(snapshot) = attachment
                    .filter(|a| a.state.status == SessionStatus::Live)
                    .and_then(|a| a.state.snapshot.as_ref())
            {
                let other = snapshot["run"]["id"].as_str().is_some_and(|id| id != run);
                done = other
                    || matches!(
                        snapshot["run"]["state"].as_str(),
                        Some("idle" | "interrupted")
                    );
                if !other {
                    for item in items(&snapshot["interactions"]) {
                        if item["state"] == "waiting"
                            && let Some(id) = item["id"].as_str()
                            && !dismissed.contains(id)
                        {
                            waiting.push(id.to_owned());
                        }
                    }
                }
            }
            (state, done, waiting)
        });
        if state.is_none_or(|s| s == SessionStatus::Blocked)
            || matches!(
                status,
                ConnectionStatus::Closed
                    | ConnectionStatus::Blocked
                    | ConnectionStatus::Incompatible
            )
        {
            return Err(client.connection_error().unwrap_or_else(|| {
                failed("Session connection is unavailable; daemon execution may still be running")
            }));
        }
        for item in waiting {
            dismissed.insert(item.clone());
            let _ = request(
                client,
                session,
                Operation::InteractionAnswer,
                json!({"interactionId": item, "answer": {"cancelled": true, "reason": "user"}}),
            )
            .await;
        }
        if done {
            return Ok(signal);
        }
        if status != ConnectionStatus::Ready || state != Some(SessionStatus::Live) {
            deadline.get_or_insert_with(reconnect_deadline);
        } else {
            deadline = None;
        }
        let next_change = async {
            match deadline {
                Some(until) => timeout_at(until, changes.changed()).await.map_err(|_| {
                    failed("Session reconnect timed out; daemon execution may still be running")
                })?,
                None => changes.changed().await,
            }
            .map_err(|_| {
                failed("Session connection is unavailable; daemon execution may still be running")
            })
        };
        tokio::select! {
            update = next_change => update?,
            code = signals.next(), if signal.is_none() => {
                signal = Some(code);
                request(client, session, Operation::Cancel, json!({"runId": run})).await?;
            }
        }
    }
}

fn reconnect_deadline() -> Instant {
    Instant::now() + Duration::from_secs(30)
}

async fn wait_live(client: &SessionClient, session: &str) -> felan_client::Result<()> {
    let mut changes = client.subscribe();
    let mut deadline = None;
    loop {
        let state = client.with_attachment(session, |a| {
            a.map(|a| (a.state.status, a.state.snapshot.is_some()))
        });
        let status = client.status();
        if matches!(state, None | Some((SessionStatus::Blocked, _)))
            || matches!(
                status,
                ConnectionStatus::Closed
                    | ConnectionStatus::Blocked
                    | ConnectionStatus::Incompatible
            )
        {
            return Err(client
                .connection_error()
                .unwrap_or_else(|| failed("Session recovery failed")));
        }
        if status == ConnectionStatus::Ready && state == Some((SessionStatus::Live, true)) {
            return Ok(());
        }
        let change = if status == ConnectionStatus::Ready {
            deadline = None;
            changes.changed().await
        } else {
            let until = *deadline.get_or_insert_with(reconnect_deadline);
            timeout_at(until, changes.changed())
                .await
                .map_err(|_| failed("Session reconnect timed out"))?
        };
        change.map_err(|_| failed("Session recovery failed"))?;
    }
}

fn interrupted(client: &SessionClient, session: &str) -> bool {
    client.with_attachment(session, |a| {
        a.and_then(|a| a.state.snapshot.as_ref())
            .is_some_and(|v| v["run"]["state"] == "interrupted")
    })
}

async fn read_history(
    client: &SessionClient,
    session: &str,
) -> felan_client::Result<(VecDeque<Arc<Value>>, bool)> {
    'retry: for _ in 0..4 {
        wait_live(client, session).await?;
        let Some((revision, branch, interrupted)) = client.with_attachment(session, |a| {
            let snapshot = a?.state.snapshot.as_ref()?;
            Some((
                snapshot["revision"].clone(),
                snapshot["branch"].clone(),
                snapshot["run"]["state"] == "interrupted",
            ))
        }) else {
            continue;
        };
        let mut pages = VecDeque::new();
        let mut seen = HashSet::new();
        let mut params =
            json!({"revision": revision, "branch": branch, "limit": limits::PAGE_ENTRIES});
        let mut history_stamp = None;
        loop {
            let response = match request(client, session, Operation::SessionHistory, params).await {
                Ok(response) => response,
                Err(error) if error.code == "resync_required" => continue 'retry,
                Err(error) => return Err(error),
            };
            let page = &response["result"];
            let stamp = history_stamp
                .get_or_insert_with(|| (page["revision"].clone(), page["branch"].clone()));
            if page["revision"] != stamp.0 || page["branch"] != stamp.1 {
                return Err(failed(
                    "Session changed while loading history; retry the attachment",
                ));
            }
            let Some(cursor) = page["cursor"].as_str().filter(|s| !s.is_empty()) else {
                pages.push_front(response);
                return Ok((pages, interrupted));
            };
            if !seen.insert(cursor.to_owned()) {
                return Err(failed("Session history cursor repeated"));
            }
            params = json!({"revision": stamp.0, "branch": stamp.1, "cursor": cursor, "limit": limits::PAGE_ENTRIES});
            pages.push_front(response);
        }
    }
    Err(failed(
        "Session changed repeatedly while reading completed history",
    ))
}

fn resolve_model<'a>(
    reference: &'a str,
    requested: Option<&str>,
    models: &'a [Value],
) -> felan_client::Result<(&'a Value, Option<&'a str>)> {
    if models.is_empty() {
        return Err(failed(
            "No models available. Check your installation or add models to models.json.",
        ));
    }
    let provider_for = |name: &str| {
        let lower = name.to_lowercase();
        models
            .iter()
            .filter_map(|m| m["provider"].as_str())
            .rfind(|p| p.to_lowercase() == lower)
    };
    let requested = requested.filter(|s| !s.is_empty());
    let mut provider = requested.and_then(provider_for);
    if let Some(requested) = requested
        && provider.is_none()
    {
        return Err(failed(format!(
            "Unknown provider \"{requested}\". Use --list-models to see available providers/models."
        )));
    }
    let mut pattern = reference;
    let mut inferred = false;
    if let Some((prefix, suffix)) = reference.split_once('/')
        && !prefix.is_empty()
    {
        if let Some(p) = provider {
            if prefix.to_lowercase() == p.to_lowercase() {
                pattern = suffix;
            }
        } else if let Some(found) = provider_for(prefix) {
            provider = Some(found);
            pattern = suffix;
            inferred = true;
        }
    }
    for (pattern, provider) in [(pattern, provider), (reference, None)]
        .into_iter()
        .take(if inferred { 2 } else { 1 })
    {
        let mut partial = pattern;
        let mut thinking = None;
        loop {
            if let Some(model) = match_model(reference, partial, provider, models)? {
                return Ok((model, thinking));
            }
            let Some((prefix, suffix)) = partial
                .rsplit_once(':')
                .filter(|(p, t)| !p.is_empty() && THINKING_LEVELS.contains(t))
            else {
                break;
            };
            partial = prefix;
            thinking = thinking.or(Some(suffix));
        }
    }
    Err(failed(format!("Model \"{reference}\" not found")))
}

fn match_model<'a>(
    reference: &str,
    pattern: &str,
    provider: Option<&str>,
    models: &'a [Value],
) -> felan_client::Result<Option<&'a Value>> {
    let pattern = pattern.to_lowercase();
    let candidates = models
        .iter()
        .filter(|m| provider.is_none_or(|p| m["provider"] == p));
    let id = |m: &'a Value| m["id"].as_str().unwrap_or_default();
    let qualified = |m: &Value| {
        format!(
            "{}/{}",
            m["provider"].as_str().unwrap_or_default(),
            m["id"].as_str().unwrap_or_default()
        )
    };
    let mut exact = candidates
        .clone()
        .filter(|m| id(m).to_lowercase() == pattern || qualified(m).to_lowercase() == pattern);
    if let Some(first) = exact.next() {
        if let Some(second) = exact.next() {
            let mut names = vec![qualified(first), qualified(second)];
            names.extend(exact.map(qualified));
            names.sort_by(|a, b| a.encode_utf16().cmp(b.encode_utf16()));
            return Err(failed(format!(
                "Model \"{reference}\" is ambiguous across providers: {}. Use --provider or provider/model.",
                names.join(", ")
            )));
        }
        return Ok(Some(first));
    }
    let collator = icu_collator::Collator::try_new(Default::default(), Default::default()).ok();
    let alias = |s: &str| {
        !s.as_bytes()
            .last_chunk::<9>()
            .is_some_and(|tail| tail[0] == b'-' && tail[1..].iter().all(u8::is_ascii_digit))
    };
    let mut best = None;
    for candidate in candidates.filter(|m| {
        id(m).to_lowercase().contains(&pattern)
            || m["label"]
                .as_str()
                .is_some_and(|s| s.to_lowercase().contains(&pattern))
    }) {
        if best.is_none_or(|model| {
            let (new, old) = (id(candidate), id(model));
            alias(new)
                .cmp(&alias(old))
                .then_with(|| {
                    collator
                        .as_ref()
                        .map_or_else(|| new.cmp(old), |c| c.compare(new, old))
                })
                .is_gt()
        }) {
            best = Some(candidate);
        }
    }
    Ok(best)
}

const NATIVE_SEQUENCE: &str =
    "Native headless JSON sequence was interrupted; output cannot be replayed";

struct NativeOutput {
    events: broadcast::Receiver<Arc<Value>>,
    sequence: u64,
    stdout: Stdout,
}

impl NativeOutput {
    fn new(client: &SessionClient) -> Self {
        Self {
            events: client.subscribe_presentation(),
            sequence: 0,
            stdout: tokio::io::stdout(),
        }
    }
    async fn write(
        &mut self,
        session: &str,
        frame: Result<Arc<Value>, broadcast::error::RecvError>,
    ) -> felan_client::Result<()> {
        let frame = frame.map_err(|_| failed(NATIVE_SEQUENCE))?;
        if frame["session"] != session {
            return Ok(());
        }
        let event = &frame["presentationEvent"];
        if event["sequence"].as_u64() != Some(self.sequence) {
            return Err(failed(NATIVE_SEQUENCE));
        }
        self.sequence += 1;
        let mut line = felan_json::to_string(&event["data"]);
        line.push('\n');
        self.stdout.write_all(line.as_bytes()).await?;
        Ok(())
    }
    async fn flush(&mut self, session: &str) -> felan_client::Result<()> {
        loop {
            match self.events.try_recv() {
                Ok(frame) => self.write(session, Ok(frame)).await?,
                Err(broadcast::error::TryRecvError::Empty) => break,
                Err(_) => return Err(failed(NATIVE_SEQUENCE)),
            }
        }
        self.stdout.flush().await?;
        Ok(())
    }
}

#[cfg(unix)]
struct Signals([tokio::signal::unix::Signal; 3]);
#[cfg(not(unix))]
struct Signals;

impl Signals {
    fn new() -> std::io::Result<Self> {
        #[cfg(unix)]
        {
            use tokio::signal::unix::{SignalKind, signal};
            Ok(Self([
                signal(SignalKind::interrupt())?,
                signal(SignalKind::terminate())?,
                signal(SignalKind::hangup())?,
            ]))
        }
        #[cfg(not(unix))]
        Ok(Self)
    }
    async fn next(&mut self) -> u8 {
        #[cfg(unix)]
        {
            let [int, term, hup] = &mut self.0;
            tokio::select! {
                _ = int.recv() => 130,
                _ = term.recv() => 143,
                _ = hup.recv() => 129,
            }
        }
        #[cfg(not(unix))]
        {
            let _ = tokio::signal::ctrl_c().await;
            130
        }
    }
    async fn take_ready(&mut self) -> Option<u8> {
        tokio::select! { biased; signal = self.next() => Some(signal), _ = std::future::ready(()) => None }
    }
}

static REDACTIONS: LazyLock<Vec<(Regex, &'static str)>> = LazyLock::new(|| {
    [
        (r"(?s)-----BEGIN [^-]*PRIVATE KEY-----.*?-----END [^-]*PRIVATE KEY-----", "[REDACTED_PRIVATE_KEY]"),
        (r"(?s)-----BEGIN [^-]*PRIVATE KEY-----.*$", "[REDACTED_PRIVATE_KEY]"),
        (r"(?-u:\b)(?:sk-[A-Za-z0-9_-]{8,}|ghp_[A-Za-z0-9]{20,}|github_pat_[A-Za-z0-9_]{20,}|xox[baprs]-[A-Za-z0-9-]{12,})(?-u:\b)", "[REDACTED_TOKEN]"),
        (r"(?-u:\b)AKIA[A-Z0-9]{16}(?-u:\b)", "[REDACTED_ACCESS_KEY]"),
        (r"(?i)(Bearer\s+)[A-Za-z0-9._~+/=-]+", "${1}[REDACTED_TOKEN]"),
        (r"(?i)(Basic\s+)[A-Za-z0-9+/=]+", "${1}[REDACTED_CREDENTIAL]"),
        (r"(?i)((?:Set-)?Cookie\s*:)[^\r\n]*", "${1} [REDACTED_COOKIE]"),
        (r"(?i)(_authToken\s*=\s*)[^\s]+", "${1}[REDACTED_TOKEN]"),
        (r"(?i)((?-u:\b)[A-Z0-9_]{0,128}(?:API_KEY|SECRET_ACCESS_KEY|ACCESS_TOKEN|REFRESH_TOKEN|SESSION_TOKEN|PASSWORD|CLIENT_SECRET)\s*=\s*)[^\s]+", "${1}[REDACTED_SECRET]"),
        (r#"(?i)(["']?(?:api[_-]?key|access[_-]?token|refresh[_-]?token|password|secret|authorization)["']?\s*[:=]\s*["']?)[^"'\s,}]+"#, "${1}[REDACTED_SECRET]"),
        (r"(?i)((?:--)?(?:api[-_]?key|access[-_]?token|refresh[-_]?token|password|secret|authorization)\s+)[^\s]+", "${1}[REDACTED_SECRET]"),
        (r"(?i)([?&](?:code|state|token|access_token|refresh_token|client_secret)=)[^&#\s]*", "${1}[REDACTED_SECRET]"),
    ].into_iter().map(|(regex, replacement)| (Regex::new(regex).expect("fixed redaction regex"), replacement)).collect()
});

static URLS: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)https?://[^\s)]+").expect("fixed URL regex"));

fn sanitize(message: &str) -> String {
    let mut message = truncate(message, 64 * 1024);
    for (pattern, replacement) in &*REDACTIONS {
        message = pattern.replace_all(&message, *replacement).into_owned();
    }
    message = URLS
        .replace_all(&message, |captures: &regex::Captures<'_>| {
            let Ok(mut url) = url::Url::parse(&captures[0]) else {
                return "[redacted URL]".to_owned();
            };
            if !url.username().is_empty() {
                let _ = url.set_username("[redacted]");
            }
            if url.password().is_some_and(|p| !p.is_empty()) {
                let _ = url.set_password(Some("[redacted]"));
            }
            url.set_query(None);
            url.set_fragment(None);
            String::from(url)
        })
        .into_owned();
    message.retain(|c| !matches!(c, '\u{0}'..='\u{8}' | '\u{b}'..='\u{1f}' | '\u{7f}'));
    let message = truncate(&message, 4 * 1024)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    if message.is_empty() {
        "Operation failed".into()
    } else {
        message
    }
}

fn truncate(text: &str, limit: usize) -> String {
    const MARKER: &str = "\n… [truncated]";
    if text.len() <= limit {
        return text.into();
    }
    let prefix = &text[..text.floor_char_boundary(limit - MARKER.len())];
    format!(
        "{}{MARKER}",
        prefix.strip_suffix('\u{fffd}').unwrap_or(prefix)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn original_model_resolution() {
        let recorded =
            felan_json::parse(include_str!("../recordings/model-resolution.json")).unwrap();
        for case in items(&recorded["cases"]) {
            let models = if case["empty"] == true {
                &[]
            } else {
                items(&recorded["models"])
            };
            let reference = case["options"]["model"].as_str().unwrap();
            let provider = case["options"]["provider"].as_str();
            match resolve_model(reference, provider, models) {
                Ok((model, thinking)) => {
                    assert_eq!(*model, case["result"]["model"], "{reference:?}");
                    assert_eq!(
                        thinking,
                        case["result"]["thinking"].as_str(),
                        "{reference:?}"
                    );
                }
                Err(error) => assert_eq!(
                    Some(error.message.as_str()),
                    case["error"].as_str(),
                    "{reference:?}"
                ),
            }
        }
    }

    #[test]
    fn original_error_redaction() {
        let recorded = felan_json::parse(include_str!("../recordings/errors.json")).unwrap();
        for case in items(&recorded) {
            assert_eq!(
                sanitize(case["input"].as_str().unwrap()),
                case["expected"].as_str().unwrap()
            );
        }
    }
}
