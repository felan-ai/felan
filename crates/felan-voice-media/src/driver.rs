mod process;
mod protocol;

use async_trait::async_trait;
use felan_protocol::JsonValue;
use felan_voice_protocol::{ports::*, types::*};
use protocol::{Event, MAX_DEVICE_ID_BYTES, MAX_LINE_BYTES, MAX_MESSAGE_BYTES};
pub use protocol::{HelperDevice, HelperDevices};
use serde_json::json;
use std::{
    collections::BTreeMap,
    ffi::OsString,
    path::PathBuf,
    sync::{Arc, Mutex, MutexGuard, Weak},
    time::Duration,
};
use tokio::sync::{mpsc, oneshot, watch};

pub type LogListener = Arc<dyn Fn(String) + Send + Sync>;

#[derive(Clone)]
pub struct HelperCommand {
    pub executable: PathBuf,
    pub audio_args: Vec<OsString>,
    pub key_args: Vec<OsString>,
    pub env: BTreeMap<OsString, OsString>,
    pub binary_override: Option<PathBuf>,
    pub on_log: Option<LogListener>,
}

impl HelperCommand {
    pub fn new(
        executable: impl Into<PathBuf>,
        audio_args: Vec<OsString>,
        key_args: Vec<OsString>,
    ) -> Self {
        Self {
            executable: executable.into(),
            audio_args,
            key_args,
            env: BTreeMap::new(),
            binary_override: None,
            on_log: None,
        }
    }
}

#[derive(Clone)]
pub struct ProcessMediaFactory {
    command: HelperCommand,
}
impl ProcessMediaFactory {
    pub fn new(command: HelperCommand) -> Self {
        Self { command }
    }
}
#[async_trait]
impl MediaFactory for ProcessMediaFactory {
    async fn create_peer(&self) -> VoiceResult<Arc<dyn AudioPeer>> {
        ProcessAudioPeer::start(self.command.clone())
            .await
            .map(|peer| Arc::new(peer) as Arc<dyn AudioPeer>)
            .map_err(|failure| {
                if failure.0 == "Felan voice helper executable was not found" {
                    error(format!(
                        "The voice helper is not available for {}-{}.",
                        process::platform(),
                        process::architecture()
                    ))
                } else {
                    failure
                }
            })
    }
}

pub struct ProcessAudioPeer {
    core: Arc<Core>,
}
pub struct ProcessKeyMonitor {
    core: Arc<Core>,
}
type Reply = VoiceResult<JsonValue>;
struct Pending {
    id: u64,
    sender: oneshot::Sender<Reply>,
}
#[derive(Clone)]
enum Output {
    Audio(AudioPeerEvent),
    Key(KeyMonitorEvent),
}
struct State {
    ready: bool,
    closing: bool,
    failure: Option<VoiceError>,
    audio_state: Option<AudioPeerState>,
    key_status: Option<KeyMonitorStatus>,
    pending: BTreeMap<&'static str, Pending>,
    listeners: Vec<(u64, Listener<Output>)>,
    next_id: u64,
    queued_bytes: usize,
}
struct Core {
    keys: bool,
    state: Mutex<State>,
    input: mpsc::UnboundedSender<Vec<u8>>,
    shutdown: watch::Sender<Option<bool>>,
    completion: watch::Receiver<Option<VoiceResult<()>>>,
}
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}
fn error(message: impl Into<String>) -> VoiceError {
    VoiceError(message.into())
}

impl Core {
    async fn start(command: HelperCommand, keys: bool) -> VoiceResult<Arc<Self>> {
        let core = process::spawn(command, keys)?;
        if let Err(failure) = core.request("ready", 5_000, None).await {
            let _ = core.close().await;
            return Err(failure);
        }
        Ok(core)
    }

    fn write(&self, command: JsonValue) -> VoiceResult<()> {
        let mut bytes = felan_json::to_string(&command).into_bytes();
        bytes.push(b'\n');
        let mut state = lock(&self.state);
        if let Some(failure) = &state.failure {
            return Err(failure.clone());
        }
        if state.closing || state.queued_bytes + bytes.len() > MAX_LINE_BYTES {
            drop(state);
            let failure = error("Felan voice helper input is unavailable or backpressured");
            self.abort(failure.clone());
            return Err(failure);
        }
        state.queued_bytes += bytes.len();
        if let Err(send_error) = self.input.send(bytes) {
            state.queued_bytes -= send_error.0.len();
            drop(state);
            let failure = error("Felan voice helper input closed");
            self.abort(failure.clone());
            return Err(failure);
        }
        Ok(())
    }

    async fn request(
        self: &Arc<Self>,
        slot: &'static str,
        milliseconds: u64,
        command: Option<JsonValue>,
    ) -> Reply {
        let (sender, receiver) = oneshot::channel();
        let id;
        {
            let mut state = lock(&self.state);
            if let Some(failure) = &state.failure {
                return Err(failure.clone());
            }
            if slot == "ready" && state.ready {
                return Ok(JsonValue::Null);
            }
            if state.pending.contains_key(slot) {
                return Err(error(format!("Felan voice helper already awaiting {slot}")));
            }
            id = state.next_id;
            state.next_id += 1;
            state.pending.insert(slot, Pending { id, sender });
        }
        let _guard = PendingGuard {
            core: Arc::downgrade(self),
            slot,
            id,
        };
        if let Some(command) = command {
            self.write(command)?;
        }
        match tokio::time::timeout(Duration::from_millis(milliseconds), receiver).await {
            Ok(Ok(reply)) => reply,
            Ok(Err(_)) => Err(error("Felan voice helper input closed")),
            Err(_) => {
                let failure = error(format!(
                    "Felan voice helper did not report {slot} within {milliseconds} ms"
                ));
                self.abort(failure.clone());
                Err(failure)
            }
        }
    }

    fn resolve(state: &mut State, slot: &str, reply: Reply) {
        if let Some(pending) = state.pending.remove(slot) {
            let _ = pending.sender.send(reply);
        }
    }
    fn reject(state: &mut State, failure: &VoiceError) {
        for (_, pending) in std::mem::take(&mut state.pending) {
            let _ = pending.sender.send(Err(failure.clone()));
        }
    }
    fn emit(&self, output: Output) {
        let listeners: Vec<_> = lock(&self.state)
            .listeners
            .iter()
            .map(|(_, f)| f.clone())
            .collect();
        let Some((last, rest)) = listeners.split_last() else {
            return;
        };
        for listener in rest {
            listener(output.clone());
        }
        last(output);
    }
    fn subscribe(self: &Arc<Self>, listener: Listener<Output>) -> Subscription {
        let mut state = lock(&self.state);
        let id = state.next_id;
        state.next_id += 1;
        if !state.closing {
            state.listeners.push((id, listener));
        }
        let weak = Arc::downgrade(self);
        Subscription::new(move || {
            if let Some(core) = weak.upgrade() {
                lock(&core.state).listeners.retain(|(key, _)| *key != id);
            }
        })
    }
    fn abort(&self, failure: VoiceError) {
        self.terminate(failure, false);
    }
    fn terminate(&self, failure: VoiceError, graceful: bool) {
        let output = {
            let mut state = lock(&self.state);
            if state.closing {
                return;
            }
            state.closing = true;
            state.failure = Some(failure.clone());
            Self::reject(&mut state, &failure);
            if self.keys {
                if graceful {
                    None
                } else {
                    let status = KeyMonitorStatus::Unavailable {
                        reason: KeyUnavailableReason::Failed,
                        message: failure.0,
                    };
                    state.key_status = Some(status.clone());
                    Some(Output::Key(KeyMonitorEvent::Status(status)))
                }
            } else {
                let next = if graceful {
                    AudioPeerState::Closed
                } else {
                    AudioPeerState::Failed
                };
                if state.audio_state == Some(next) {
                    None
                } else {
                    state.audio_state = Some(next);
                    Some(Output::Audio(AudioPeerEvent::State(next)))
                }
            }
        };
        self.shutdown.send_replace(Some(graceful));
        if let Some(output) = output {
            self.emit(output);
        }
        lock(&self.state).listeners.clear();
    }
    async fn close(&self) -> VoiceResult<()> {
        self.terminate(error("Felan voice helper closed"), true);
        let mut completion = self.completion.clone();
        loop {
            if let Some(result) = completion.borrow().clone() {
                return result;
            }
            if completion.changed().await.is_err() {
                return Err(error("Felan voice helper input closed"));
            }
        }
    }
    fn receive(&self, event: Event) {
        let mut state = lock(&self.state);
        if state.closing {
            return;
        }
        if !state.ready
            && !matches!(event, Event::Ready(_))
            && (self.keys || !matches!(event, Event::Error(_)))
        {
            drop(state);
            self.abort(error("Felan voice helper did not send ready first"));
            return;
        }
        let output = match event {
            Event::Ready(version) => {
                let failure = if state.ready {
                    Some(error("Felan voice helper sent ready twice"))
                } else if version != 1.0 {
                    Some(error(format!(
                        "Unsupported Felan voice helper protocol version {}; expected 1",
                        felan_json::number_to_string(version)
                    )))
                } else {
                    None
                };
                if let Some(failure) = failure {
                    drop(state);
                    self.abort(failure);
                    return;
                }
                state.ready = true;
                Self::resolve(&mut state, "ready", Ok(JsonValue::Null));
                None
            }
            Event::Devices(devices) => {
                Self::resolve(
                    &mut state,
                    "devices",
                    serde_json::to_value(devices).map_err(|e| error(e.to_string())),
                );
                None
            }
            Event::Offer(sdp) => {
                Self::resolve(&mut state, "offer", Ok(JsonValue::String(sdp)));
                None
            }
            Event::Stopped => {
                Self::resolve(&mut state, "stopped", Ok(JsonValue::Null));
                None
            }
            Event::Error(message) => {
                Self::reject(&mut state, &error(message));
                None
            }
            Event::State(next) => {
                if next == AudioPeerState::Connected {
                    Self::resolve(&mut state, "connected", Ok(JsonValue::Null));
                }
                if matches!(next, AudioPeerState::Failed | AudioPeerState::Closed) {
                    Self::resolve(
                        &mut state,
                        "connected",
                        Err(error(format!(
                            "Felan voice helper call {}",
                            if next == AudioPeerState::Failed {
                                "failed"
                            } else {
                                "closed"
                            }
                        ))),
                    );
                }
                if state.audio_state == Some(next) {
                    None
                } else {
                    state.audio_state = Some(next);
                    Some(Output::Audio(AudioPeerEvent::State(next)))
                }
            }
            Event::Data(value) => Some(Output::Audio(AudioPeerEvent::Data(value))),
            Event::Playback(active) => Some(Output::Audio(AudioPeerEvent::Playback(active))),
            Event::Listening => {
                state.key_status = Some(KeyMonitorStatus::Available);
                Some(Output::Key(KeyMonitorEvent::Status(
                    KeyMonitorStatus::Available,
                )))
            }
            Event::Unavailable(reason, message) => {
                let status = KeyMonitorStatus::Unavailable { reason, message };
                state.key_status = Some(status.clone());
                Some(Output::Key(KeyMonitorEvent::Status(status)))
            }
            Event::Key(action) => Some(Output::Key(KeyMonitorEvent::Key(action))),
        };
        drop(state);
        if let Some(output) = output {
            self.emit(output);
        }
    }
}
struct PendingGuard {
    core: Weak<Core>,
    slot: &'static str,
    id: u64,
}
impl Drop for PendingGuard {
    fn drop(&mut self) {
        if let Some(core) = self.core.upgrade() {
            let mut state = lock(&core.state);
            if state
                .pending
                .get(self.slot)
                .is_some_and(|pending| pending.id == self.id)
            {
                state.pending.remove(self.slot);
            }
        }
    }
}

impl ProcessAudioPeer {
    pub async fn start(command: HelperCommand) -> VoiceResult<Self> {
        Ok(Self {
            core: Core::start(command, false).await?,
        })
    }
    pub async fn list_devices(&self) -> VoiceResult<HelperDevices> {
        serde_json::from_value(
            self.core
                .request("devices", 5_000, Some(json!({"type":"list_devices"})))
                .await?,
        )
        .map_err(|e| error(e.to_string()))
    }
    pub async fn create_offer_with_devices(
        &self,
        microphone: Option<&str>,
        speaker: Option<&str>,
        input_muted: Option<bool>,
    ) -> VoiceResult<String> {
        if microphone.is_some_and(|id| id.len() > MAX_DEVICE_ID_BYTES)
            || speaker.is_some_and(|id| id.len() > MAX_DEVICE_ID_BYTES)
        {
            return Err(error(
                "Voice helper device IDs must be strings of at most 512 bytes",
            ));
        }
        let mut command = json!({"type":"start"});
        if let Some(value) = microphone {
            command["microphone"] = json!(value);
        }
        if let Some(value) = speaker {
            command["speaker"] = json!(value);
        }
        if let Some(value) = input_muted {
            command["input_muted"] = json!(value);
        }
        let reply = self.core.request("offer", 15_000, Some(command)).await?;
        reply
            .as_str()
            .map(str::to_owned)
            .ok_or_else(|| error("Invalid Felan voice helper event"))
    }
    pub fn try_set_input_muted(&self, muted: bool) -> VoiceResult<()> {
        self.core
            .write(json!({"type":"set_input_muted","muted":muted}))
    }
    pub fn try_set_speaker_suppressed(&self, suppressed: bool) -> VoiceResult<()> {
        self.core
            .write(json!({"type":"set_speaker_suppressed","suppressed":suppressed}))
    }
    pub fn try_send(&self, event: &JsonValue) -> VoiceResult<()> {
        let message = felan_json::to_string(event);
        if !event.is_object() || message.len() > MAX_MESSAGE_BYTES {
            return Err(error(
                "Voice helper events must be JSON objects of at most 64 KiB",
            ));
        }
        self.core
            .write(json!({"type":"send_data","message":message}))
    }
    pub async fn stop(&self) -> VoiceResult<()> {
        if lock(&self.core.state).failure.is_none() {
            self.core
                .request("stopped", 5_000, Some(json!({"type":"stop"})))
                .await?;
        }
        Ok(())
    }
}
#[async_trait]
impl AudioPeer for ProcessAudioPeer {
    async fn create_offer(&self, options: AudioOfferOptions) -> VoiceResult<String> {
        self.create_offer_with_devices(None, None, options.input_muted)
            .await
    }
    async fn apply_answer(&self, sdp: &str) -> VoiceResult<()> {
        if sdp.len() > MAX_MESSAGE_BYTES {
            return Err(error("Voice helper SDP must be a string of at most 64 KiB"));
        }
        {
            let state = lock(&self.core.state);
            if let Some(failure) = &state.failure {
                return Err(failure.clone());
            }
            if matches!(
                state.audio_state,
                Some(AudioPeerState::Failed | AudioPeerState::Closed)
            ) {
                return Err(error(format!(
                    "Felan voice helper call {}",
                    if state.audio_state == Some(AudioPeerState::Failed) {
                        "failed"
                    } else {
                        "closed"
                    }
                )));
            }
        }
        self.core
            .request(
                "connected",
                15_000,
                Some(json!({"type":"apply_answer","sdp":sdp})),
            )
            .await?;
        Ok(())
    }
    fn set_input_muted(&self, muted: bool) {
        let _ = self.try_set_input_muted(muted);
    }
    fn set_speaker_suppressed(&self, suppressed: bool) {
        let _ = self.try_set_speaker_suppressed(suppressed);
    }
    fn send(&self, event: &JsonValue) {
        let _ = self.try_send(event);
    }
    fn on_event(&self, listener: Listener<AudioPeerEvent>) -> Subscription {
        self.core.subscribe(Arc::new(move |output| {
            if let Output::Audio(event) = output {
                listener(event);
            }
        }))
    }
    async fn close(&self) -> VoiceResult<()> {
        self.core.close().await
    }
}
impl ProcessKeyMonitor {
    pub async fn start(command: HelperCommand) -> VoiceResult<Self> {
        Ok(Self {
            core: Core::start(command, true).await?,
        })
    }
    pub fn try_arm(&self, armed: bool) -> VoiceResult<()> {
        if lock(&self.core.state).closing {
            return Ok(());
        }
        self.core.write(json!({"type":"arm","armed":armed}))
    }
}
#[async_trait]
impl KeyMonitor for ProcessKeyMonitor {
    fn status(&self) -> Option<KeyMonitorStatus> {
        lock(&self.core.state).key_status.clone()
    }
    fn arm(&self, armed: bool) {
        let _ = self.try_arm(armed);
    }
    fn on_event(&self, listener: Listener<KeyMonitorEvent>) -> Subscription {
        self.core.subscribe(Arc::new(move |output| {
            if let Output::Key(event) = output {
                listener(event);
            }
        }))
    }
    async fn close(&self) -> VoiceResult<()> {
        self.core.close().await
    }
}
