use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{LazyLock, Mutex},
};
use tokio::sync::watch;
struct Slot {
    done: watch::Sender<()>,
    launches: usize,
}

static STARTING: LazyLock<Mutex<HashMap<PathBuf, Slot>>> = LazyLock::new(Default::default);
pub(crate) struct Launching(PathBuf);
impl Launching {
    pub fn begin(key: PathBuf) -> Self {
        STARTING
            .lock()
            .unwrap()
            .entry(key.clone())
            .or_insert_with(|| Slot {
                done: watch::channel(()).0,
                launches: 0,
            })
            .launches += 1;
        Self(key)
    }
    pub fn pending(key: &Path) -> bool {
        STARTING.lock().unwrap().contains_key(key)
    }
    pub async fn wait(key: &Path) {
        let rx = STARTING
            .lock()
            .unwrap()
            .get(key)
            .map(|s| s.done.subscribe());
        if let Some(mut rx) = rx {
            let _ = rx.changed().await;
        }
    }
}
impl Drop for Launching {
    fn drop(&mut self) {
        let finished = {
            let mut active = STARTING.lock().unwrap();
            let slot = active.get_mut(&self.0).expect("live launch owns a slot");
            slot.launches -= 1;
            if slot.launches == 0 {
                active.remove(&self.0)
            } else {
                None
            }
        };
        if let Some(slot) = finished {
            slot.done.send_replace(());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{future::poll_fn, task::Poll, time::Duration};
    use tokio::{sync::oneshot, time::timeout};

    #[tokio::test]
    async fn colliding_launch_cannot_clear_another_runtimes_pending_job() {
        let dir = tempfile::tempdir_in("/tmp").unwrap();
        let key = dir.path().join("job");
        let first = Launching::begin(key.clone());
        let (report, waiting) = oneshot::channel();
        let second = std::thread::spawn(move || {
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap()
                .block_on(async {
                    drop(Launching::begin(key.clone()));
                    let mut wait = std::pin::pin!(Launching::wait(&key));
                    let pending =
                        poll_fn(|cx| Poll::Ready(wait.as_mut().poll(cx).is_pending())).await;
                    report.send(Launching::pending(&key) && pending).unwrap();
                    if pending {
                        timeout(Duration::from_secs(15), wait).await.unwrap();
                    }
                    assert!(!Launching::pending(&key));
                });
        });
        let saw_pending = waiting.await.unwrap();
        drop(first);
        second.join().unwrap();
        assert!(
            saw_pending,
            "a failed launch must leave the original job pending"
        );
    }
}
