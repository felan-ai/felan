use crate::{VoiceError, VoiceResult, error};
use felan_protocol::JsonValue;
use felan_voice_protocol::{Cancellation, control::FrameDecoder, limits::MAX_QUEUED_BYTES};
use std::{
    collections::VecDeque,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::unix::{OwnedReadHalf, OwnedWriteHalf},
    sync::mpsc,
};

pub(super) struct Reader {
    read: OwnedReadHalf,
    decoder: FrameDecoder,
    frames: VecDeque<JsonValue>,
    failure: Option<VoiceError>,
}
impl Reader {
    pub fn new(read: OwnedReadHalf) -> Self {
        Self {
            read,
            decoder: FrameDecoder::new(),
            frames: VecDeque::new(),
            failure: None,
        }
    }
    pub async fn next(&mut self) -> VoiceResult<JsonValue> {
        loop {
            if let Some(frame) = self.frames.pop_front() {
                return Ok(frame);
            }
            if let Some(error) = self.failure.take() {
                return Err(error);
            }
            let mut bytes = [0; 8192];
            let n = self.read.read(&mut bytes).await.map_err(error)?;
            if n == 0 {
                return Err(VoiceError(
                    "Voice control disconnected before the initial status.".into(),
                ));
            }
            if let Err(failure) = self
                .decoder
                .push(&bytes[..n], |frame| self.frames.push_back(frame))
            {
                self.failure = Some(error(failure));
            }
        }
    }
}
#[derive(Clone)]
pub(super) struct Writer {
    tx: mpsc::UnboundedSender<Arc<Vec<u8>>>,
    queued: Arc<AtomicUsize>,
    cancel: Cancellation,
}
impl Writer {
    pub fn cancel(&self) {
        self.cancel.cancel();
    }
    pub fn send(&self, frame: Arc<Vec<u8>>) {
        let len = frame.len();
        if self.cancel.is_cancelled() {
            return;
        }
        if self
            .queued
            .try_update(Ordering::AcqRel, Ordering::Acquire, |n| {
                n.checked_add(len).filter(|n| *n <= MAX_QUEUED_BYTES)
            })
            .is_err()
        {
            self.cancel.cancel();
            return;
        }
        if self.tx.send(frame).is_err() {
            self.queued.fetch_sub(len, Ordering::AcqRel);
            self.cancel.cancel();
        }
    }
}
pub(super) fn writer(
    mut write: OwnedWriteHalf,
    cancel: Cancellation,
) -> (Writer, tokio::task::JoinHandle<()>) {
    let (tx, mut rx) = mpsc::unbounded_channel::<Arc<Vec<u8>>>();
    let queued = Arc::new(AtomicUsize::new(0));
    let handle = Writer {
        tx,
        queued: queued.clone(),
        cancel: cancel.clone(),
    };
    let task = tokio::spawn(async move {
        loop {
            tokio::select! { biased;
                () = cancel.cancelled() => break,
                frame = rx.recv() => {
                    let Some(frame) = frame else { break; };
                    let result = tokio::select! { () = cancel.cancelled() => break, result = write.write_all(&frame) => result };
                    queued.fetch_sub(frame.len(), Ordering::AcqRel);
                    if result.is_err() { break; }
                }
            }
        }
        cancel.cancel();
    });
    (handle, task)
}
