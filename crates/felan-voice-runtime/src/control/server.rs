use super::transport::{Reader, Writer, writer};
use crate::{
    VoiceError, VoiceResult,
    endpoint::{
        ControlTarget, check_voice_directory, missing_listener, voice_endpoint, voice_socket_stat,
    },
    error,
    ownership::{ALREADY_RUNNING, claim_unix_listener},
};
use felan_voice_protocol::{
    control::{engine_hello, read_command, read_hello, status_frame},
    limits::MAX_CONNECTIONS,
    *,
};
use std::{
    collections::HashSet,
    os::unix::fs::MetadataExt,
    sync::{Arc, Mutex},
};
use tokio::{
    net::{UnixListener, UnixStream},
    sync::{Semaphore, watch},
    task::{JoinHandle, JoinSet},
};

struct Shared {
    ready: HashSet<u64>,
    focused: HashSet<u64>,
}
type ClientListeners = Arc<Mutex<Vec<Listener<usize>>>>;

pub struct ControlServer {
    cancel: Cancellation,
    task: tokio::sync::Mutex<Option<JoinHandle<VoiceResult<()>>>>,
    clients: watch::Sender<usize>,
    client_listeners: ClientListeners,
}
impl ControlServer {
    pub fn clients(&self) -> usize {
        *self.clients.borrow()
    }
    pub fn subscribe_clients(&self) -> watch::Receiver<usize> {
        self.clients.subscribe()
    }
    pub fn on_clients(&self, listener: Listener<usize>) -> Subscription {
        self.client_listeners.lock().unwrap().push(listener.clone());
        let listeners = self.client_listeners.clone();
        Subscription::new(move || {
            listeners
                .lock()
                .unwrap()
                .retain(|item| !Arc::ptr_eq(item, &listener))
        })
    }
    pub async fn close(&self) -> VoiceResult<()> {
        self.cancel.cancel();
        if let Some(task) = self.task.lock().await.take() {
            task.await.map_err(error)??;
        }
        Ok(())
    }
}
impl Drop for ControlServer {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}
async fn remove_stale_socket(
    path: &std::path::Path,
    timeout: std::time::Duration,
) -> VoiceResult<()> {
    let Some(before) = voice_socket_stat(path)? else {
        return Ok(());
    };
    match tokio::time::timeout(timeout, UnixStream::connect(path)).await {
        Ok(Ok(_)) => return Err(VoiceError(ALREADY_RUNNING.into())),
        Ok(Err(e)) if missing_listener(&e) => {}
        Ok(Err(e)) => return Err(error(e)),
        Err(_) => {
            return Err(VoiceError(
                "Timed out checking the existing voice control listener.".into(),
            ));
        }
    }
    if let Some(current) = voice_socket_stat(path)? {
        if current.dev() != before.dev() || current.ino() != before.ino() {
            return Err(VoiceError(
                "Voice control socket changed during recovery.".into(),
            ));
        }
        std::fs::remove_file(path).map_err(error)?;
    }
    Ok(())
}
pub async fn serve_control(
    engine: Arc<dyn VoiceEngineHandle>,
    target: &ControlTarget,
) -> VoiceResult<ControlServer> {
    let hello = Arc::new(engine_hello(&target.build).map_err(error)?);
    let endpoint = voice_endpoint(&target.agent_dir)?;
    check_voice_directory(&endpoint.directory, true)?;
    let claim = claim_unix_listener(&endpoint.directory)?;
    remove_stale_socket(&endpoint.path, target.handshake_timeout).await?;
    let listener = UnixListener::bind(&endpoint.path).map_err(|e| {
        if e.kind() == std::io::ErrorKind::AddrInUse {
            VoiceError(ALREADY_RUNNING.into())
        } else {
            error(e)
        }
    })?;
    let socket_stat = voice_socket_stat(&endpoint.path)?;
    let cancel = Cancellation::new();
    let clients = watch::channel(0).0;
    let client_listeners: ClientListeners = Arc::default();
    let listeners = client_listeners.clone();
    let shared = Arc::new(Mutex::new(Shared {
        ready: HashSet::new(),
        focused: HashSet::new(),
    }));
    let client_updates = Arc::new(Mutex::new(()));
    let sockets = Arc::new(Mutex::new(Vec::<(u64, Writer)>::new()));
    let broadcast_sockets = sockets.clone();
    let subscription = engine.on_status(Arc::new(move |status| {
        let frame = status_frame(&status).map(Arc::new);
        for (_, socket) in broadcast_sockets.lock().unwrap().iter() {
            match &frame {
                Ok(frame) => socket.send(frame.clone()),
                Err(_) => socket.cancel(),
            }
        }
    }));
    let stop = cancel.clone();
    let counts = clients.clone();
    let timeout = target.handshake_timeout;
    let task = tokio::spawn(async move {
        let _subscription = subscription;
        let permits = Arc::new(Semaphore::new(MAX_CONNECTIONS));
        let mut tasks = JoinSet::new();
        let mut id = 0;
        loop {
            tokio::select! { biased;
                () = stop.cancelled() => break,
                Some(_) = tasks.join_next(), if !tasks.is_empty() => {},
                accepted = listener.accept() => {
                    let Ok((socket, _)) = accepted else { break; };
                    let Ok(permit) = permits.clone().try_acquire_owned() else { continue; };
                    id += 1;
                    let engine = engine.clone(); let shared = shared.clone(); let sockets = sockets.clone(); let counts = counts.clone(); let listeners = listeners.clone(); let client_updates = client_updates.clone(); let stop = stop.clone(); let hello = hello.clone();
                    tasks.spawn(async move {
                        let _permit = permit;
                        let (read, write) = socket.into_split();
                        let cancel = Cancellation::new();
                        let (out, task) = writer(write, cancel.clone());
                        let mut reader = Reader::new(read);
                        out.send(hello);
                        let mut key_down = false;
                        let mut ready = false;
                        let work: futures::future::BoxFuture<'_, VoiceResult<()>> = Box::pin(async {
                            let hello = tokio::time::timeout(timeout, reader.next()).await.map_err(error)??;
                            if read_hello(&hello).is_none() { return Err(VoiceError("Expected voice control hello (protocol 1).".into())); }
                            out.send(Arc::new(status_frame(&engine.status()).map_err(error)?));
                            {
                                let _update = client_updates.lock().unwrap();
                                sockets.lock().unwrap().push((id, out.clone()));
                                let count = { let mut state = shared.lock().unwrap(); state.ready.insert(id); state.ready.len() };
                                publish_clients(&counts, &listeners, count);
                            }
                            ready = true;
                            loop {
                                let frame = reader.next().await?;
                                let command = read_command(&frame).ok_or_else(|| VoiceError("Invalid voice control command.".into()))?;
                                if let VoiceCommand::Window { focused } = command {
                                    set_focus(&shared, id, focused, &*engine);
                                } else {
                                    if let VoiceCommand::Key { action } = command && action != VoiceKeyAction::Tap { key_down = action == VoiceKeyAction::Down; }
                                    engine.dispatch(command);
                                }
                            }
                        });
                        tokio::select! { _ = stop.cancelled() => {}, _ = cancel.cancelled() => {}, _ = work => {} }
                        cancel.cancel(); let _ = task.await;
                        if key_down { engine.dispatch(VoiceCommand::Key { action: VoiceKeyAction::Up }); }
                        set_focus(&shared, id, false, &*engine);
                        if ready {
                            let _update = client_updates.lock().unwrap();
                            sockets.lock().unwrap().retain(|(key, _)| *key != id);
                            let count = { let mut state = shared.lock().unwrap(); state.ready.remove(&id); state.ready.len() };
                            publish_clients(&counts, &listeners, count);
                        }
                    });
                }
            }
        }
        stop.cancel();
        while tasks.join_next().await.is_some() {}
        drop(listener);
        if let (Some(before), Ok(Some(after))) = (socket_stat, voice_socket_stat(&endpoint.path))
            && before.dev() == after.dev()
            && before.ino() == after.ino()
        {
            let _ = std::fs::remove_file(&endpoint.path);
        }
        claim.release()
    });
    Ok(ControlServer {
        cancel,
        task: tokio::sync::Mutex::new(Some(task)),
        clients,
        client_listeners,
    })
}
fn set_focus(shared: &Mutex<Shared>, id: u64, focused: bool, engine: &dyn VoiceEngineHandle) {
    let mut state = shared.lock().unwrap();
    let before = !state.focused.is_empty();
    if focused {
        state.focused.insert(id);
    } else {
        state.focused.remove(&id);
    }
    let after = !state.focused.is_empty();
    if before != after {
        engine.dispatch(VoiceCommand::Window { focused: after });
    }
}

fn publish_clients(counts: &watch::Sender<usize>, listeners: &ClientListeners, count: usize) {
    counts.send_replace(count);
    let callbacks = listeners.lock().unwrap().clone();
    for callback in callbacks {
        callback(count);
    }
}
