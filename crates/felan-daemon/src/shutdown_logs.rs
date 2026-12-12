use crate::{agent_logs::AgentLogs, ownership::DaemonOwnership};
use felan_runtime::{AgentRuntime, Logger, LoggerFields, LoggerLevel};
use std::{
    future::poll_fn,
    sync::{
        Arc,
        atomic::{AtomicU8, Ordering},
    },
};

const RUNNING: u8 = 0;
const CLOSING: u8 = 1;
const LOGGED: u8 = 2;

pub(crate) struct ShutdownLogs {
    logs: Arc<AgentLogs>,
    state: Option<Arc<AtomicU8>>,
}

impl ShutdownLogs {
    pub(crate) fn new(owner: DaemonOwnership, threaded: bool) -> Self {
        Self {
            logs: AgentLogs::new(owner),
            state: threaded.then(|| Arc::new(AtomicU8::new(RUNNING))),
        }
    }

    pub(crate) fn begin(&self) {
        if let Some(state) = &self.state {
            state.store(CLOSING, Ordering::Release);
        }
    }

    pub(crate) fn logger(&self, runtime: Arc<dyn AgentRuntime>) -> Option<Arc<dyn Logger>> {
        let logger = self.logs.logger(runtime)?;
        match &self.state {
            Some(state) => Some(Arc::new(TrackedLogger {
                logger,
                state: state.clone(),
            })),
            None => Some(logger),
        }
    }

    pub(crate) async fn close(&self) -> bool {
        let Some(state) = &self.state else {
            self.logs.close().await;
            return false;
        };
        let mut waited = false;
        let mut close = std::pin::pin!(self.logs.close());
        poll_fn(|cx| {
            let result = close.as_mut().poll(cx);
            waited |= result.is_pending();
            result
        })
        .await;
        // A log submitted on a worker may already be written by the time main joins it.
        waited || state.load(Ordering::Acquire) == LOGGED
    }
}

struct TrackedLogger {
    logger: Arc<dyn Logger>,
    state: Arc<AtomicU8>,
}

impl Logger for TrackedLogger {
    fn level(&self) -> LoggerLevel {
        self.logger.level()
    }

    fn child(&self, fields: LoggerFields) -> Arc<dyn Logger> {
        Arc::new(Self {
            logger: self.logger.child(fields),
            state: self.state.clone(),
        })
    }

    fn emit(&self, level: LoggerLevel, fields: LoggerFields, msg: Option<&str>) {
        self.logger.emit(level, fields, msg);
        if level != LoggerLevel::Off && level >= self.level() {
            let _ =
                self.state
                    .compare_exchange(CLOSING, LOGGED, Ordering::AcqRel, Ordering::Relaxed);
        }
    }
}
