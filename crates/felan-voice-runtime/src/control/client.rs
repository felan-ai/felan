use super::transport::{Reader, Writer, writer};
use crate::{
    VoiceError, VoiceResult,
    endpoint::{
        ControlTarget, check_voice_directory, missing_listener, voice_endpoint, voice_socket_stat,
    },
    error,
};
use async_trait::async_trait;
use felan_voice_protocol::{
    control::{HELLO, command_frame, read_hello, read_status, supports_window_commands},
    *,
};
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};
use tokio::{net::UnixStream, task::JoinHandle};

type StatusListeners = Arc<Mutex<Vec<(usize, Listener<Arc<VoiceStatus>>)>>>;
pub struct RemoteVoiceEngine {
    pub build: Option<String>,
    pub lost: Cancellation,
    status: Arc<Mutex<Arc<VoiceStatus>>>,
    listeners: StatusListeners,
    sequence: AtomicUsize,
    out: Writer,
    close: Cancellation,
    task: tokio::sync::Mutex<Option<JoinHandle<()>>>,
}
#[async_trait]
impl VoiceEngineHandle for RemoteVoiceEngine {
    fn status(&self) -> Arc<VoiceStatus> {
        self.status.lock().unwrap().clone()
    }
    fn on_status(&self, listener: Listener<Arc<VoiceStatus>>) -> Subscription {
        if self.close.is_cancelled() || self.lost.is_cancelled() {
            return Subscription::empty();
        }
        let id = self.sequence.fetch_add(1, Ordering::Relaxed);
        self.listeners.lock().unwrap().push((id, listener));
        let listeners = self.listeners.clone();
        Subscription::new(move || listeners.lock().unwrap().retain(|(key, _)| *key != id))
    }
    fn dispatch(&self, command: VoiceCommand) {
        if !supports_window_commands(self.build.as_deref())
            && matches!(
                command,
                VoiceCommand::Window { .. }
                    | VoiceCommand::Key {
                        action: VoiceKeyAction::Cancel
                    }
            )
        {
            return;
        }
        if let Ok(frame) = command_frame(&command) {
            self.out.send(Arc::new(frame));
        }
    }
    async fn close(&self) -> VoiceResult<()> {
        self.close.cancel();
        if let Some(task) = self.task.lock().await.take() {
            task.await.map_err(error)?;
        }
        Ok(())
    }
}
impl Drop for RemoteVoiceEngine {
    fn drop(&mut self) {
        self.close.cancel();
    }
}
fn publish(status: &Mutex<Arc<VoiceStatus>>, listeners: &StatusListeners, next: Arc<VoiceStatus>) {
    *status.lock().unwrap() = next.clone();
    let listeners: Vec<_> = listeners
        .lock()
        .unwrap()
        .iter()
        .map(|(_, f)| f.clone())
        .collect();
    for listener in listeners {
        let next = next.clone();
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| listener(next)));
    }
}
async fn connect_engine(target: &ControlTarget) -> VoiceResult<Option<Arc<RemoteVoiceEngine>>> {
    let endpoint = voice_endpoint(&target.agent_dir)?;
    if !check_voice_directory(&endpoint.directory, false)?
        || voice_socket_stat(&endpoint.path)?.is_none()
    {
        return Ok(None);
    }
    let handshake = async {
        let stream = match UnixStream::connect(&endpoint.path).await {
            Ok(s) => s,
            Err(e) if missing_listener(&e) => return Ok(None),
            Err(e) => return Err(error(e)),
        };
        let (read, mut write) = stream.into_split();
        use tokio::io::AsyncWriteExt;
        write.write_all(HELLO).await.map_err(error)?;
        let mut reader = Reader::new(read);
        let hello = read_hello(&reader.next().await?)
            .ok_or_else(|| VoiceError("Invalid voice control frame.".into()))?;
        let current = read_status(&reader.next().await?)
            .ok_or_else(|| VoiceError("Invalid voice control frame.".into()))?;
        Ok(Some((reader, write, hello, current)))
    };
    let Some((mut reader, write, hello, current)) =
        tokio::time::timeout(target.handshake_timeout, handshake)
            .await
            .map_err(|_| {
                VoiceError(format!(
                    "Voice control handshake timed out after {} ms.",
                    target.handshake_timeout.as_millis()
                ))
            })??
    else {
        return Ok(None);
    };
    let status = Arc::new(Mutex::new(Arc::new(current)));
    let listeners: StatusListeners = Arc::new(Mutex::new(Vec::new()));
    let lost = Cancellation::new();
    let close = Cancellation::new();
    let disconnected = Cancellation::new();
    let (out, writer_task) = writer(write, disconnected.clone());
    let state = status.clone();
    let callbacks = listeners.clone();
    let loss = lost.clone();
    let closing = close.clone();
    let task = tokio::spawn(async move {
        loop {
            tokio::select! { biased;
                () = closing.cancelled() => break,
                () = disconnected.cancelled() => break,
                frame = reader.next() => {
                    let Ok(frame) = frame else { break; };
                    let Some(next) = read_status(&frame) else { break; };
                    publish(&state, &callbacks, Arc::new(next));
                }
            }
        }
        if !closing.is_cancelled() {
            let mut next = (**state.lock().unwrap()).clone();
            next.phase = VoiceCallPhase::Off;
            next.mode = VoiceMode::Idle;
            next.mic_muted = true;
            next.error = Some("The voice engine stopped.".into());
            publish(&state, &callbacks, Arc::new(next));
            loss.cancel();
        }
        callbacks.lock().unwrap().clear();
        disconnected.cancel();
        let _ = writer_task.await;
    });
    Ok(Some(Arc::new(RemoteVoiceEngine {
        build: hello.build,
        lost,
        status,
        listeners,
        sequence: AtomicUsize::new(0),
        out,
        close,
        task: tokio::sync::Mutex::new(Some(task)),
    })))
}
pub async fn connect_control(
    target: &ControlTarget,
) -> VoiceResult<Option<Arc<RemoteVoiceEngine>>> {
    let Some(engine) = connect_engine(target).await? else {
        return Ok(None);
    };
    if engine.build.as_deref() == Some(&target.build)
        || engine.status().phase != VoiceCallPhase::Off
    {
        return Ok(Some(engine));
    }
    engine.dispatch(VoiceCommand::Shutdown);
    let _ = tokio::time::timeout(Duration::from_secs(5), engine.lost.cancelled()).await;
    engine.close().await?;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    let endpoint = voice_endpoint(&target.agent_dir)?;
    loop {
        if voice_socket_stat(&endpoint.path)?.is_none() {
            return Ok(None);
        }
        match tokio::time::timeout(Duration::from_secs(1), UnixStream::connect(&endpoint.path))
            .await
        {
            Ok(Err(e)) if missing_listener(&e) => return Ok(None),
            _ => {}
        }
        if tokio::time::Instant::now() >= deadline {
            return Err(VoiceError(
                "A voice engine from another Felan build did not stop.".into(),
            ));
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}
