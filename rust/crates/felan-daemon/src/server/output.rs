use crate::{Error, Result, ipc::LocalConnection};
use felan_models::CancellationToken;
use felan_protocol::limits;
use serde_json::Value;
use std::{
    sync::{Arc, Mutex},
    task::Poll,
};
use tokio::{
    io::{AsyncWriteExt, WriteHalf},
    sync::{mpsc, oneshot},
};

type Writer = WriteHalf<LocalConnection>;
pub(crate) struct Schedule(mpsc::UnboundedSender<Arc<Output>>);
impl Schedule {
    pub(crate) fn new() -> Self {
        let (tx, mut rx) = mpsc::unbounded_channel::<Arc<Output>>();
        tokio::spawn(async move {
            while let Some(output) = rx.recv().await {
                tokio::task::yield_now().await;
                let mut next = Some(output);
                while let Some(out) = next.take() {
                    let mut write = Box::pin(out.flush());
                    if matches!(futures::poll!(&mut write), Poll::Pending) {
                        tokio::spawn(write);
                    }
                    next = rx.try_recv().ok();
                }
            }
        });
        Self(tx)
    }
    pub(crate) fn connection(&self, writer: Writer) -> Arc<Output> {
        Arc::new(Output {
            schedule: self.0.clone(),
            closed: CancellationToken::new(),
            state: Mutex::new(State {
                writer: Some(writer),
                bytes: Vec::new(),
                count: 0,
                sending: (0, 0),
                acknowledgments: Vec::new(),
            }),
        })
    }
}
struct State {
    writer: Option<Writer>,
    bytes: Vec<u8>,
    count: usize,
    sending: (usize, usize),
    acknowledgments: Vec<oneshot::Sender<()>>,
}
pub(crate) struct Output {
    schedule: mpsc::UnboundedSender<Arc<Output>>,
    state: Mutex<State>,
    pub closed: CancellationToken,
}
impl Output {
    pub(crate) fn send(self: &Arc<Self>, v: &Value) -> Result<()> {
        self.enqueue(v, None)
    }
    pub(crate) async fn send_and_flush(self: &Arc<Self>, v: &Value) -> Result<()> {
        let (ack, sent) = oneshot::channel();
        self.enqueue(v, Some(ack))?;
        tokio::select! {
            ack = sent => ack.map_err(|_| Error::new("unavailable", "Connection is closed.")),
            _ = self.closed.cancelled() => Err(Error::new("unavailable", "Connection is closed.")),
        }
    }
    fn enqueue(self: &Arc<Self>, v: &Value, ack: Option<oneshot::Sender<()>>) -> Result<()> {
        let bytes = felan_protocol::encode_frame(v)?;
        let mut s = self.state.lock().unwrap();
        if self.closed.is_cancelled()
            || s.sending.0 + s.bytes.len() + bytes.len() > limits::UNSENT_BYTES
            || s.sending.1 + s.count >= 1024
        {
            self.closed.cancel();
            return Err(Error::new("resync_required", "resync_required"));
        }
        let schedule = s.count == 0 && s.writer.is_some();
        s.bytes.extend(bytes);
        s.count += 1;
        s.acknowledgments.extend(ack);
        if schedule {
            self.schedule
                .send(self.clone())
                .map_err(|_| Error::new("unavailable", "Connection is closed."))?;
        }
        Ok(())
    }
    async fn flush(self: Arc<Self>) {
        let (mut writer, bytes, acknowledgments) = {
            let mut s = self.state.lock().unwrap();
            let Some(writer) = s.writer.take() else {
                return;
            };
            s.sending = (s.bytes.len(), s.count);
            s.count = 0;
            (
                writer,
                std::mem::take(&mut s.bytes),
                std::mem::take(&mut s.acknowledgments),
            )
        };
        if tokio::select! { result=writer.write_all(&bytes)=>result.is_err(), _=self.closed.cancelled()=>true }
        {
            self.closed.cancel();
            return;
        }
        let mut s = self.state.lock().unwrap();
        s.sending = (0, 0);
        s.writer = Some(writer);
        for ack in acknowledgments {
            let _ = ack.send(());
        }
        if s.count != 0 {
            let _ = self.schedule.send(self.clone());
        }
    }
}
