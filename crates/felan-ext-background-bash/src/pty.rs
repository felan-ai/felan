use crate::{manager::BackgroundBashManager, store::text};
use felan_runtime::*;
use serde_json::json;
use std::{
    path::Path,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
};
use tokio::sync::{Mutex as AsyncMutex, watch};
type StopResult = Option<std::result::Result<(), String>>;

pub(crate) struct Entry {
    pub process: Arc<dyn AgentRuntimeProcess>,
    offset: AtomicU64,
    signal: Mutex<Option<TerminationSignal>>,
    stopping: Mutex<Option<watch::Receiver<StopResult>>>,
    state: AsyncMutex<Buffer>,
}
#[derive(Default)]
struct Buffer {
    output: String,
    tail: Vec<u8>,
    started: bool,
    last: Option<(u64, bool, Option<i32>, Option<TerminationSignal>)>,
}
impl Entry {
    pub fn new(process: Arc<dyn AgentRuntimeProcess>) -> Self {
        Self {
            process,
            offset: AtomicU64::new(0),
            signal: Mutex::new(None),
            stopping: Mutex::new(None),
            state: AsyncMutex::new(Buffer::default()),
        }
    }
    pub fn offset(&self) -> u64 {
        self.offset.load(Ordering::Acquire)
    }
    pub async fn stop(self: &Arc<Self>, sig: TerminationSignal) -> Result<()> {
        let mut rx = {
            let mut active = self.stopping.lock().unwrap();
            if let Some(rx) = active.as_ref() {
                rx.clone()
            } else {
                let (tx, rx) = watch::channel(None);
                *active = Some(rx.clone());
                let e = self.clone();
                tokio::spawn(async move {
                    let result = e.terminate(sig).await.map_err(|e| e.to_string());
                    let mut active = e.stopping.lock().unwrap();
                    tx.send_replace(Some(result));
                    *active = None;
                });
                rx
            }
        };
        rx.wait_for(|r| r.is_some())
            .await
            .map_err(|e| Error::message(e.to_string()))?
            .as_ref()
            .unwrap()
            .clone()
            .map_err(Error::message)
    }
    async fn terminate(&self, sig: TerminationSignal) -> Result<()> {
        if !self
            .process
            .read(self.offset(), &Default::default())
            .await?
            .running
        {
            return Ok(());
        }
        *self.signal.lock().unwrap() = Some(sig);
        if let Err(err) = self.process.terminate(sig).await {
            *self.signal.lock().unwrap() = None;
            return Err(err);
        }
        Ok(())
    }
}
impl Buffer {
    fn append(&mut self, bytes: &[u8], running: bool) {
        self.tail.extend_from_slice(bytes);
        let mut p = self.tail.as_slice();
        let mut decoded = String::new();
        loop {
            match std::str::from_utf8(p) {
                Ok(s) => {
                    decoded.push_str(s);
                    p = &[];
                    break;
                }
                Err(err) => {
                    let (good, rest) = p.split_at(err.valid_up_to());
                    decoded.push_str(std::str::from_utf8(good).expect("validated UTF-8 prefix"));
                    if let Some(n) = err.error_len() {
                        decoded.push('\u{fffd}');
                        p = &rest[n..]
                    } else {
                        if !running {
                            decoded.push('\u{fffd}');
                            p = &[]
                        } else {
                            p = rest
                        }
                        break;
                    }
                }
            }
        }
        self.tail = p.to_vec();
        if !decoded.is_empty() {
            let s = if self.started {
                &decoded
            } else {
                decoded.strip_prefix('\u{feff}').unwrap_or(&decoded)
            };
            self.started = true;
            self.output.push_str(s)
        }
        let cut = self
            .output
            .ceil_char_boundary(self.output.len().saturating_sub(8 * 1024 * 1024));
        self.output.drain(..cut);
    }
}
impl BackgroundBashManager {
    pub(crate) async fn snapshot(&self, id: &str, e: &Entry) -> Result<(String, bool)> {
        let mut state = e.state.lock().await;
        let s = e.process.read(e.offset(), &Default::default()).await?;
        e.offset.store(s.next_offset, Ordering::Release);
        state.append(&s.output, s.running);
        let sig = s.signal.or(*e.signal.lock().unwrap());
        let key = (s.next_offset, s.running, s.exit_code, sig);
        if state.last != Some(key) {
            let v = self.store.read(id).await?;
            self.store
                .storage()
                .write_file(Path::new(text(&v, "logPath")), state.output.as_bytes())
                .await?;
            if !s.running {
                let patch = if let Some(sig) = sig {
                    json!({"status":"killed","exitCode":null,"signal":sig})
                } else if let Some(code) = s.exit_code {
                    json!({"status":if code==0{"completed"}else{"failed"},"exitCode":code})
                } else {
                    json!({"status":"unknown","exitCode":null,"error":"Interactive process exited without reporting an exit code."})
                };
                self.store.mark(id, patch).await?;
            }
            state.last = Some(key)
        }
        Ok((state.output.clone(), s.running))
    }
    pub(crate) async fn interactive(
        &self,
        id: &str,
        wait: u64,
        signal: &CancellationToken,
        chars: Option<&str>,
    ) -> Result<(String, bool)> {
        let e = self.entry(id)?;
        crate::manager::check(signal)?;
        if let Some(chars) = chars {
            e.process.write(chars.as_bytes()).await?
        }
        if wait > 0 {
            e.process
                .read(
                    e.offset(),
                    &ProcessReadOptions {
                        wait_ms: wait,
                        signal: Some(signal.clone()),
                        ..Default::default()
                    },
                )
                .await?;
        }
        crate::manager::check(signal)?;
        let l = tokio::select! {l=self.store.lock(id)=>l,_=signal.cancelled()=>return Err(Error::message("Command cancelled"))};
        crate::manager::check(signal)?;
        let snapshot = self.snapshot(id, &e).await;
        drop(l);
        self.store.retention.drain(self).await;
        snapshot
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sha2::{Digest, Sha256};
    #[test]
    fn coordinator_streams_and_bounds_interleaved_utf8() {
        let cases = [
            vec![
                vec![0xef],
                vec![0xbb, 0xbf, 0xf0],
                vec![0x9f],
                vec![0x8c, 0x8d],
            ],
            vec![vec![0xff, 0xe2], vec![0x98], vec![0x83, 0xc0]],
            vec![vec![0xe5], vec![]],
            vec![
                "🌍".repeat(2 * 1024 * 1024 + 10).into_bytes(),
                b"x".to_vec(),
            ],
        ];
        let expected = felan_json::parse(include_str!("../tests/pty-snapshots.json")).unwrap();
        let mut buffers: Vec<_> = cases.iter().map(|_| Buffer::default()).collect();
        for index in 0..4 {
            for (n, c) in cases.iter().enumerate() {
                if let Some(part) = c.get(index) {
                    let buf = &mut buffers[n];
                    buf.append(part, index + 1 < c.len());
                    assert_eq!(
                        json!({"length":buf.output.len(),"digest":hex::encode(Sha256::digest(buf.output.as_bytes()))}),
                        expected[n][index],
                        "process {n}, snapshot {index}"
                    );
                }
            }
        }
    }
}
