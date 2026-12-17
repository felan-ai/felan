use crate::{Error, Result, server::output::Schedule};
use std::{
    cell::OnceCell,
    collections::HashMap,
    future::Future,
    sync::{Arc, Mutex},
    thread::{self, JoinHandle},
};
use tokio::{runtime::Handle, sync::watch};

thread_local! {
    pub(crate) static WRITER: OnceCell<Schedule> = const { OnceCell::new() };
}

struct Worker {
    runtime: Handle,
    thread: JoinHandle<()>,
}

const DEFAULT_THREADS: usize = 4;

pub(crate) struct SessionThreads {
    workers: Mutex<Vec<Worker>>,
    directory: Arc<Mutex<Directory>>,
    stop: watch::Sender<bool>,
    main: (thread::ThreadId, Handle),
}

impl SessionThreads {
    pub(crate) fn from_env() -> Result<Option<Self>> {
        let count = match std::env::var("FELAN_DAEMON_THREADS") {
            Err(std::env::VarError::NotPresent) => {
                thread::available_parallelism().map_or(1, |cores| cores.get().min(DEFAULT_THREADS))
            }
            value => value
                .ok()
                .and_then(|v| v.parse::<usize>().ok())
                .filter(|n| (1..=64).contains(n))
                .ok_or_else(|| {
                    Error::new(
                        "unavailable",
                        "FELAN_DAEMON_THREADS must be between 1 and 64.",
                    )
                })?,
        };
        if count == 1 {
            return Ok(None);
        }
        Self::start(count).map(Some)
    }

    pub(crate) fn start(count: usize) -> Result<Self> {
        let (stop, _) = watch::channel(false);
        let mut threads = Self {
            workers: Mutex::new(Vec::with_capacity(count)),
            directory: Arc::new(Mutex::new(Directory::new(count))),
            stop,
            main: (thread::current().id(), Handle::current()),
        };
        for index in 0..count {
            let start = || -> Result<Worker> {
                let runtime = crate::supervisor::process_runtime()?;
                let handle = runtime.handle().clone();
                let mut stop = threads.stop.subscribe();
                let thread = thread::Builder::new()
                    .name(format!("felan-root-{index}"))
                    .spawn(move || {
                        runtime.block_on(async {
                            WRITER.with(|writer| {
                                let _ = writer.set(Schedule::worker());
                            });
                            let _ = stop.wait_for(|stop| *stop).await;
                        });
                    })?;
                Ok(Worker {
                    runtime: handle,
                    thread,
                })
            };
            match start() {
                Ok(worker) => threads.workers.get_mut().unwrap().push(worker),
                Err(error) => {
                    threads.stop.send_replace(true);
                    for worker in threads.workers.into_inner().unwrap() {
                        let _ = worker.thread.join();
                    }
                    return Err(error);
                }
            }
        }
        Ok(threads)
    }

    pub(crate) fn remote_main(&self) -> Option<Handle> {
        (self.main.0 != thread::current().id()).then(|| self.main.1.clone())
    }

    pub(crate) fn reserve(&self, root: &str) -> Result<SessionOwner> {
        let workers = self.workers.lock().unwrap();
        if workers.is_empty() {
            return Err(Error::new("unavailable", "Session threads stopped."));
        }
        let index = self.directory.lock().unwrap().reserve(root);
        let worker = &workers[index];
        Ok(SessionOwner {
            root: root.into(),
            directory: self.directory.clone(),
            runtime: worker.runtime.clone(),
            thread: worker.thread.thread().id(),
        })
    }

    pub(crate) async fn stop(&self) -> Result<()> {
        let workers = std::mem::take(&mut *self.workers.lock().unwrap());
        self.stop.send_replace(true);
        tokio::task::spawn_blocking(move || {
            let mut failed = false;
            for worker in workers {
                failed |= worker.thread.join().is_err();
            }
            if failed {
                Err(Error::new("unavailable", "A session thread failed."))
            } else {
                Ok(())
            }
        })
        .await
        .map_err(stopped)?
    }
}

struct Directory {
    roots: HashMap<String, (usize, usize)>,
    loads: Vec<usize>,
}
impl Directory {
    fn new(count: usize) -> Self {
        Self {
            roots: HashMap::new(),
            loads: vec![0; count],
        }
    }

    fn reserve(&mut self, root: &str) -> usize {
        if let Some((index, leases)) = self.roots.get_mut(root) {
            *leases += 1;
            return *index;
        }
        let index = (0..self.loads.len())
            .min_by_key(|i| self.loads[*i])
            .unwrap();
        self.loads[index] += 1;
        self.roots.insert(root.into(), (index, 1));
        index
    }

    fn release(&mut self, root: &str) {
        let (index, leases) = self.roots.get_mut(root).unwrap();
        *leases -= 1;
        if *leases == 0 {
            self.loads[*index] -= 1;
            self.roots.remove(root);
        }
    }
}

pub(crate) struct SessionOwner {
    root: String,
    directory: Arc<Mutex<Directory>>,
    runtime: Handle,
    thread: thread::ThreadId,
}

impl SessionOwner {
    pub(crate) fn is_remote(&self) -> bool {
        self.thread != thread::current().id()
    }

    pub(crate) fn runtime(&self) -> Handle {
        self.runtime.clone()
    }
}

impl Drop for SessionOwner {
    fn drop(&mut self) {
        self.directory.lock().unwrap().release(&self.root);
    }
}

pub(crate) fn stopped(error: tokio::task::JoinError) -> Error {
    Error::new("unavailable", format!("Session thread stopped: {error}"))
}

pub(crate) async fn on<T: Send + 'static>(
    owner: SessionOwner,
    future: impl Future<Output = Result<T>> + Send + 'static,
) -> Result<T> {
    let runtime = owner.runtime();
    runtime
        .spawn(async move {
            let _owner = owner;
            future.await
        })
        .await
        .map_err(stopped)?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn assigns_the_least_loaded_worker_and_releases_it_at_the_last_eviction() {
        let mut directory = Directory::new(2);
        assert_eq!(directory.reserve("a"), 0);
        assert_eq!(directory.reserve("b"), 1);
        assert_eq!(directory.reserve("c"), 0);
        assert_eq!(directory.reserve("a"), 0);
        directory.release("a");
        assert_eq!(directory.reserve("d"), 1);
        assert_eq!(directory.roots["a"], (0, 1));
        directory.release("a");
        assert!(!directory.roots.contains_key("a"));
        assert_eq!(directory.loads, [1, 2]);
        assert_eq!(directory.reserve("a"), 0);
    }
}
