use crate::{Error, Result, ipc::LocalConnection};
use felan_models::CancellationToken;
use felan_protocol::limits;
use serde_json::Value;
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    task::Poll,
};
use tokio::{
    io::{AsyncWriteExt, WriteHalf},
    sync::{Mutex as AsyncMutex, OwnedMutexGuard, mpsc, oneshot},
};

type Writer = WriteHalf<LocalConnection>;
type Scheduled = (Arc<Output>, u64);
#[derive(Clone)]
pub(crate) struct Schedule {
    tx: mpsc::UnboundedSender<Scheduled>,
    main_only: Arc<AtomicBool>,
    final_writes: Option<Arc<AsyncMutex<()>>>,
}
impl Schedule {
    pub(crate) fn new() -> Self {
        Self::start(Some(Arc::default()))
    }
    pub(crate) fn worker() -> Self {
        Self::start(None)
    }
    fn start(final_writes: Option<Arc<AsyncMutex<()>>>) -> Self {
        let (tx, mut rx) = mpsc::unbounded_channel::<Scheduled>();
        let deferred = final_writes.clone();
        tokio::spawn(async move {
            while let Some(output) = rx.recv().await {
                tokio::task::yield_now().await;
                let mut next = Some(output);
                while let Some((out, generation)) = next.take() {
                    out.flush_scheduled(generation, deferred.as_deref()).await;
                    next = rx.try_recv().ok();
                }
            }
        });
        Self {
            tx,
            main_only: Arc::default(),
            final_writes,
        }
    }
    pub(crate) async fn defer_final_writes(&self) -> OwnedMutexGuard<()> {
        self.final_writes
            .as_ref()
            .unwrap()
            .clone()
            .lock_owned()
            .await
    }
    pub(crate) fn set_main_only(&self, main_only: bool) {
        self.main_only.store(main_only, Ordering::Release);
    }
    pub(crate) fn connection(&self, writer: Writer) -> Arc<Output> {
        self.connect(writer, false)
    }
    pub(crate) fn threaded_connection(&self, writer: Writer) -> Arc<Output> {
        self.connect(writer, true)
    }
    fn connect(&self, writer: Writer, threaded: bool) -> Arc<Output> {
        Arc::new(Output {
            schedule: self.tx.clone(),
            main_only: threaded.then(|| self.main_only.clone()),
            closed: CancellationToken::new(),
            state: Mutex::new(State {
                writer: Some(writer),
                next_schedule: None,
                queue: Queue::default(),
                sending: (0, 0),
                generation: 0,
                acknowledgments: Vec::new(),
            }),
        })
    }
}
struct State {
    writer: Option<Writer>,
    next_schedule: Option<Schedule>,
    queue: Queue,
    sending: (usize, usize),
    generation: u64,
    acknowledgments: Vec<oneshot::Sender<()>>,
}
const FRAMES: usize = 1024;

struct Text {
    event: Value,
    length: usize,
    offset: u64,
}
impl Text {
    fn new(event: &Value) -> Option<Self> {
        let stream = &event["stream"];
        let offset = stream["offset"].as_u64().filter(|n| *n < (1 << 53))?;
        if event.get("change").is_some()
            || event.get("rev").is_some()
            || event["v"] != 1
            || !event["session"].is_string()
            || !stream["id"].is_string()
            || !stream["message"].is_string()
            || !matches!(stream["kind"].as_str(), Some("assistant" | "thinking"))
        {
            return None;
        }
        Some(Self {
            event: event.clone(),
            length: felan_protocol::code_point_length(event["text"].as_str()?),
            offset,
        })
    }

    fn adjacent(&self, next: &Self, extra_points: usize) -> bool {
        let left = &self.event["stream"];
        let right = &next.event["stream"];
        self.offset + (self.length + extra_points) as u64 == next.offset
            && self.event["session"] == next.event["session"]
            && ["id", "message", "kind"]
                .iter()
                .all(|key| left[key] == right[key])
    }

    fn text(&self) -> &str {
        self.event["text"].as_str().unwrap()
    }
}
pub(crate) struct Frame {
    encoded: Vec<u8>,
    text: Option<Text>,
}
impl Frame {
    pub(crate) fn new(event: &Value) -> Result<Arc<Self>> {
        Ok(Arc::new(Self {
            encoded: felan_protocol::encode_frame(event)?,
            text: Text::new(event),
        }))
    }
}
struct Queued {
    frame: Arc<Frame>,
    extra: String,
    extra_points: usize,
}
#[derive(Default)]
struct Queue {
    frames: Vec<Queued>,
    bytes: usize,
}
impl Queue {
    fn push(
        &mut self,
        frame: Arc<Frame>,
        sending: (usize, usize),
        max_bytes: usize,
        max_frames: usize,
    ) -> bool {
        if let Some(last) = self.frames.last_mut()
            && let (Some(left), Some(right)) = (&last.frame.text, &frame.text)
            && left.adjacent(right, last.extra_points)
            && left.text().len() + last.extra.len() + right.text().len()
                <= limits::ACTIVE_STREAM_BYTES
        {
            let added = escaped_len(right.text());
            if sending.0 + self.bytes + added > max_bytes {
                return false;
            }
            last.extra.push_str(right.text());
            last.extra_points += right.length;
            self.bytes += added;
            return true;
        }
        if sending.0 + self.bytes + frame.encoded.len() > max_bytes
            || sending.1 + self.frames.len() >= max_frames
        {
            return false;
        }
        self.bytes += frame.encoded.len();
        self.frames.push(Queued {
            frame,
            extra: String::new(),
            extra_points: 0,
        });
        true
    }

    fn encode(self) -> Batch {
        if let [queued] = self.frames.as_slice()
            && queued.extra.is_empty()
        {
            return Batch::Shared(queued.frame.clone());
        }
        let mut bytes = Vec::with_capacity(self.bytes);
        for queued in self.frames {
            if queued.extra.is_empty() {
                bytes.extend_from_slice(&queued.frame.encoded);
            } else if let Some(text) = &queued.frame.text {
                let mut event = text.event.clone();
                let Value::String(value) = &mut event["text"] else {
                    unreachable!()
                };
                value.push_str(&queued.extra);
                // Both inputs were validated, and concatenation only changes the string value.
                bytes.extend(felan_json::to_string(&event).bytes());
                bytes.push(b'\n');
            }
        }
        Batch::Joined(bytes)
    }
}

enum Batch {
    Shared(Arc<Frame>),
    Joined(Vec<u8>),
}
impl AsRef<[u8]> for Batch {
    fn as_ref(&self) -> &[u8] {
        match self {
            Self::Shared(frame) => &frame.encoded,
            Self::Joined(bytes) => bytes,
        }
    }
}

fn escaped_len(text: &str) -> usize {
    text.bytes()
        .map(|b| match b {
            b'"' | b'\\' | b'\x08' | b'\x0c' | b'\n' | b'\r' | b'\t' => 2,
            0..=0x1f => 6,
            _ => 1,
        })
        .sum()
}

pub(crate) struct Output {
    schedule: mpsc::UnboundedSender<Scheduled>,
    main_only: Option<Arc<AtomicBool>>,
    state: Mutex<State>,
    pub closed: CancellationToken,
}
impl Output {
    fn worker_writes(&self) -> bool {
        self.main_only
            .as_ref()
            .is_some_and(|main| !main.load(Ordering::Acquire))
    }
    async fn flush_scheduled(self: Arc<Self>, generation: u64, deferred: Option<&AsyncMutex<()>>) {
        if let Some(deferred) = deferred.filter(|_| self.main_only.is_some()) {
            while deferred.try_lock().is_err() {
                drop(deferred.lock().await);
                tokio::task::yield_now().await;
            }
        }
        self.flush_ready(Some(generation)).await;
    }
    pub(crate) async fn flush_ready(self: Arc<Self>, generation: Option<u64>) {
        let worker = self.main_only.is_some()
            && crate::session_threads::WRITER.with(|writer| writer.get().is_some());
        let mut write = Box::pin(self.flush(generation, worker));
        if matches!(futures::poll!(&mut write), Poll::Pending) {
            tokio::spawn(write);
        }
    }
    pub(crate) fn send(self: &Arc<Self>, v: &Value) -> Result<()> {
        self.enqueue(self.prepare(v)?, None)
    }
    pub(crate) async fn send_and_flush(self: &Arc<Self>, v: &Value) -> Result<()> {
        let (ack, sent) = oneshot::channel();
        self.enqueue(self.prepare(v)?, Some(ack))?;
        tokio::select! {
            ack = sent => ack.map_err(|_| Error::new("unavailable", "Connection is closed.")),
            _ = self.closed.cancelled() => Err(Error::new("unavailable", "Connection is closed.")),
        }
    }
    pub(crate) fn send_frame(self: &Arc<Self>, frame: &Arc<Frame>) -> Result<()> {
        self.enqueue(frame.clone(), None)
    }
    fn prepare(&self, v: &Value) -> Result<Arc<Frame>> {
        Frame::new(v).inspect_err(|_| self.closed.cancel())
    }
    fn enqueue(
        self: &Arc<Self>,
        frame: Arc<Frame>,
        ack: Option<oneshot::Sender<()>>,
    ) -> Result<()> {
        let mut s = self.state.lock().unwrap();
        let sending = s.sending;
        let empty = s.queue.frames.is_empty();
        let schedule = empty && s.writer.is_some();
        if self.closed.is_cancelled() || !s.queue.push(frame, sending, limits::UNSENT_BYTES, FRAMES)
        {
            self.closed.cancel();
            s.queue = Queue::default();
            s.acknowledgments.clear();
            return Err(Error::new("resync_required", "resync_required"));
        }
        s.acknowledgments.extend(ack);
        if schedule {
            s.generation = s.generation.wrapping_add(1);
            if self.worker_writes() {
                crate::session_threads::WRITER.with(|writer| {
                    writer
                        .get()
                        .map_or(&self.schedule, |writer| &writer.tx)
                        .send((self.clone(), s.generation))
                })
            } else {
                self.schedule.send((self.clone(), s.generation))
            }
            .map_err(|_| Error::new("unavailable", "Connection is closed."))?;
        } else if empty && self.worker_writes() {
            s.next_schedule = crate::session_threads::WRITER.with(|writer| writer.get().cloned());
        }
        Ok(())
    }
    async fn flush(self: Arc<Self>, generation: Option<u64>, worker: bool) {
        let (mut writer, queue, acknowledgments) = {
            let mut s = self.state.lock().unwrap();
            if s.queue.frames.is_empty()
                || generation.is_some_and(|generation| generation != s.generation)
            {
                return;
            }
            // A worker can already have a ticket when shutdown moves writes to main.
            if worker && !self.worker_writes() && s.writer.is_some() {
                let _ = self.schedule.send((self.clone(), s.generation));
                return;
            }
            let Some(writer) = s.writer.take() else {
                return;
            };
            s.sending = (s.queue.bytes, s.queue.frames.len());
            (
                writer,
                std::mem::take(&mut s.queue),
                std::mem::take(&mut s.acknowledgments),
            )
        };
        let bytes = queue.encode();
        if tokio::select! { result=writer.write_all(bytes.as_ref())=>result.is_err(), _=self.closed.cancelled()=>true }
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
        if !s.queue.frames.is_empty() {
            s.generation = s.generation.wrapping_add(1);
            let schedule = s.next_schedule.take().filter(|_| self.worker_writes());
            let _ = schedule
                .as_ref()
                .map_or(&self.schedule, |schedule| &schedule.tx)
                .send((self.clone(), s.generation));
        }
    }
}

pub(crate) struct Reply {
    pub out: Arc<Output>,
    pub done: Option<oneshot::Sender<()>>,
    pub flush: bool,
}
impl Reply {
    pub(crate) async fn send(self, id: &str, result: &Result<Value>) {
        let rejected;
        let frame = match result {
            Ok(value) => value,
            Err(error) => {
                rejected = crate::admission::failure(id, error);
                &rejected
            }
        };
        let sent = if self.flush {
            self.out.send_and_flush(frame).await
        } else {
            self.out.send(frame)
        };
        if sent.is_ok() {
            if let Some(done) = self.done {
                let _ = done.send(());
            }
        } else {
            self.out.closed.cancel();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use tokio::{
        io::{AsyncBufReadExt, BufReader},
        net::UnixStream,
    };

    fn text(offset: usize, delta: &str) -> Value {
        json!({"v":1,"session":"session","stream":{"id":"stream","message":"message","kind":"assistant","offset":offset},"text":delta})
    }
    fn enqueue(queue: &mut Queue, event: &Value, bytes: usize, frames: usize) -> bool {
        queue.push(Frame::new(event).unwrap(), (0, 0), bytes, frames)
    }
    fn decode(queue: Queue) -> Vec<Value> {
        felan_protocol::JsonLineDecoder::new()
            .push(queue.encode().as_ref())
            .unwrap()
    }

    #[test]
    fn merges_adjacent_code_points_at_frame_limit() {
        let mut queue = Queue::default();
        let first = text(0, "a😀");
        let second = text(2, "\n\"b\x01");
        let merged = text(0, "a😀\n\"b\x01");
        for event in [&first, &text(2, ""), &second] {
            assert!(enqueue(&mut queue, event, 1024, 1));
        }
        assert_eq!(queue.frames.len(), 1);
        assert_eq!(
            queue.bytes,
            felan_protocol::encode_frame(&merged).unwrap().len()
        );
        assert_eq!(decode(queue), vec![merged]);
        assert_eq!(first, text(0, "a😀"));
        assert_eq!(second, text(2, "\n\"b\x01"));
    }

    #[test]
    fn keeps_interleaved_and_noncontiguous_frames_in_order() {
        let first = text(0, "a");
        let delta = text(1, "b");
        let mut events = vec![
            first,
            json!({"v":1,"session":"session","rev":1,"change":{"type":"unknown"}}),
            delta,
            text(4, "c"),
        ];
        for (i, key) in ["session", "id", "message", "kind"].into_iter().enumerate() {
            let mut next = text(5 + i, "d");
            if key == "session" {
                next[key] = "other".into();
            } else {
                next["stream"][key] = if key == "kind" { "thinking" } else { "other" }.into();
            }
            events.push(next);
        }
        let mut queue = Queue::default();
        for event in &events {
            assert!(enqueue(&mut queue, event, limits::UNSENT_BYTES, FRAMES));
        }
        assert_eq!(decode(queue), events);
    }

    #[test]
    fn observes_active_stream_and_unsent_byte_limits() {
        let large = text(0, &"x".repeat(limits::ACTIVE_STREAM_BYTES));
        let tail = text(limits::ACTIVE_STREAM_BYTES, "y");
        let mut queue = Queue::default();
        assert!(enqueue(&mut queue, &large, limits::UNSENT_BYTES, FRAMES));
        assert!(enqueue(&mut queue, &tail, limits::UNSENT_BYTES, FRAMES));
        assert_eq!(decode(queue), vec![large, tail]);

        let mut queue = Queue::default();
        let first = text(0, "x");
        let limit = felan_protocol::encode_frame(&first).unwrap().len() + 1;
        assert!(enqueue(&mut queue, &first, limit, 2));
        assert!(!enqueue(&mut queue, &text(1, "\n"), limit, 2));
    }

    fn connection(schedule: &Schedule) -> (Arc<Output>, UnixStream) {
        let (socket, peer) = UnixStream::pair().unwrap();
        nix::sys::socket::setsockopt(&socket, nix::sys::socket::sockopt::SndBuf, &8192).unwrap();
        let (_, writer) = tokio::io::split(LocalConnection::for_test(socket));
        (schedule.connection(writer), peer)
    }

    #[tokio::test]
    async fn shutdown_rehomes_a_pending_worker_flush_and_later_frames() {
        let held_schedule = || {
            let (tx, rx) = mpsc::unbounded_channel();
            (
                Schedule {
                    tx,
                    main_only: Arc::default(),
                    final_writes: None,
                },
                rx,
            )
        };
        let (main, mut main_rx) = held_schedule();
        let (worker, mut worker_rx) = held_schedule();
        let (socket, peer) = UnixStream::pair().unwrap();
        let (_, writer) = tokio::io::split(LocalConnection::for_test(socket));
        let out = main.threaded_connection(writer);
        crate::session_threads::WRITER.with(|writer| assert!(writer.set(worker).is_ok()));

        let queued = json!({"value":"queued on the worker"});
        out.send(&queued).unwrap();
        let (pending, ticket) = worker_rx.try_recv().unwrap();
        main.set_main_only(true);
        pending.flush_ready(Some(ticket)).await;
        assert_eq!(
            peer.try_read(&mut [0]).unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );
        let (pending, ticket) = main_rx.try_recv().unwrap();
        pending.flush(Some(ticket), false).await;

        let later = json!({"value":"queued during shutdown"});
        out.send(&later).unwrap();
        assert!(worker_rx.try_recv().is_err());
        let (pending, ticket) = main_rx.try_recv().unwrap();
        pending.flush(Some(ticket), false).await;
        let mut lines = BufReader::new(peer).lines();
        for expected in [queued, later] {
            assert_eq!(
                felan_json::parse(&lines.next_line().await.unwrap().unwrap()).unwrap(),
                expected
            );
        }
    }

    #[tokio::test]
    async fn shutdown_does_not_flush_while_waiting_for_the_last_projection() {
        let (tx, mut scheduled) = mpsc::unbounded_channel();
        let schedule = Schedule {
            tx,
            main_only: Arc::new(true.into()),
            final_writes: Some(Arc::default()),
        };
        let (socket, peer) = UnixStream::pair().unwrap();
        let (_, writer) = tokio::io::split(LocalConnection::for_test(socket));
        let out = schedule.threaded_connection(writer);
        let frame = json!({"value":"final projection"});

        let hold = schedule.defer_final_writes().await;
        out.send(&frame).unwrap();
        let (out, ticket) = scheduled.try_recv().unwrap();
        let flush = out.flush_scheduled(ticket, schedule.final_writes.as_deref());
        tokio::pin!(flush);
        assert!(futures::poll!(&mut flush).is_pending());
        drop(hold);
        flush.await;
        let line = BufReader::new(peer)
            .lines()
            .next_line()
            .await
            .unwrap()
            .unwrap();
        assert_eq!(felan_json::parse(&line).unwrap(), frame);
    }

    #[tokio::test]
    async fn a_nonreading_client_does_not_change_another_clients_shared_frames() {
        let schedule = Schedule::new();
        let (slow, _unread) = connection(&schedule);
        let (fast, peer) = connection(&schedule);
        let fill = json!({"data":"x".repeat(limits::ACTIVE_STREAM_BYTES)});
        slow.send(&fill).unwrap();
        slow.clone().flush_ready(None).await;
        assert_eq!(slow.state.lock().unwrap().sending.1, 1);

        let first = Frame::new(&text(0, "a😀")).unwrap();
        let second = Frame::new(&text(2, "b")).unwrap();
        let attachments = crate::registry::Attachments::default();
        let native = attachments.native_flag();
        attachments.attach("slow".into(), slow.clone(), Some(1), None);
        attachments.attach("fast".into(), fast.clone(), None, None);
        assert!(native.load(std::sync::atomic::Ordering::Acquire));
        for frame in [&first, &second] {
            attachments.retain(|(out, _)| out.send_frame(frame).is_ok());
        }
        assert_eq!(attachments.clients().len(), 2);
        let mut lines = BufReader::new(peer).lines();
        assert_eq!(
            felan_json::parse(&lines.next_line().await.unwrap().unwrap()).unwrap(),
            text(0, "a😀b")
        );
        assert_eq!(first.text.as_ref().unwrap().text(), "a😀");
        let independent = Frame::new(&json!({"value":1})).unwrap();
        for _ in 2..FRAMES {
            slow.send_frame(&independent).unwrap();
        }
        assert_eq!(
            slow.send_frame(&independent).unwrap_err().code,
            "resync_required"
        );
        assert!(slow.closed.is_cancelled());
        assert!(!fast.closed.is_cancelled());
        attachments.retain(|(out, _)| !out.closed.is_cancelled());
        assert_eq!(attachments.clients().len(), 1);
        assert!(!native.load(std::sync::atomic::Ordering::Acquire));
        fast.send_and_flush(&json!({"value":2})).await.unwrap();
        assert_eq!(
            felan_json::parse(&lines.next_line().await.unwrap().unwrap()).unwrap(),
            json!({"value":2})
        );
    }
}
