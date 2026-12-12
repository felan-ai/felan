use std::{
    collections::HashMap,
    future::poll_fn,
    path::Path,
    pin::pin,
    sync::{
        Arc, OnceLock,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use felan_agent::{AgentToolResult, CancellationToken, ToolUpdate};
use felan_extension::{ExtensionContext, PendingNamespace, tool_context::ExecuteToolOptions};
use felan_runtime::AgentRuntime;
use futures::{StreamExt, stream::FuturesUnordered};
use serde_json::{Map, Value, json};
use tokio::sync::{Semaphore, mpsc};

use crate::{
    catalog::Catalog,
    output::{self, CallRecord},
    pending::PendingCalls,
    source::parse,
    vm::{self, Call, Outcome, Reply, Request, VmArguments},
};

pub(crate) const STORE_ENTRY: &str = "codemode-store";
const WORKER_WAIT_MS: u64 = 60_000;

struct Workers {
    slots: std::sync::Arc<Semaphore>,
    max: usize,
}

static WORKERS: OnceLock<Workers> = OnceLock::new();

fn workers(runtime: &dyn AgentRuntime) -> &'static Workers {
    WORKERS.get_or_init(|| {
        let max = runtime
            .get_environment_variable("PI_CODEMODE_MAX_WORKERS")
            .ok()
            .flatten()
            .and_then(|v| v.trim().parse::<f64>().ok())
            .filter(|v| *v >= 1. && v.fract() == 0.)
            .map_or(2, |v| (v as usize).min(Semaphore::MAX_PERMITS));
        Workers {
            slots: std::sync::Arc::new(Semaphore::new(max)),
            max,
        }
    })
}

fn store_snapshot(ctx: &ExtensionContext) -> Map<String, Value> {
    ctx.read_transcript(|transcript| {
        let mut store = Map::new();
        for entry in transcript.get_branch(None) {
            if entry["type"] != "custom" || entry["customType"] != STORE_ENTRY {
                continue;
            }
            let data = &entry["data"];
            if let (Some(set), Some(deleted)) = (data["set"].as_object(), data["delete"].as_array())
                && deleted.iter().all(Value::is_string)
            {
                for key in deleted.iter().filter_map(Value::as_str) {
                    store.shift_remove(key);
                }
                store.extend(set.iter().map(|(key, value)| (key.clone(), value.clone())));
            }
        }
        store
    })
    .unwrap_or_default()
}

pub(crate) async fn execute(
    id: &str,
    code: &str,
    signal: &CancellationToken,
    update: &ToolUpdate<'_>,
    ctx: ExtensionContext,
    runtime: &dyn AgentRuntime,
    pending: Vec<PendingNamespace>,
) -> Result<AgentToolResult, String> {
    let callable = ctx.callable_tools()?;
    let registered = || {
        ctx.session()
            .and_then(|session| session.all_tools())
            .unwrap_or_default()
    };
    let temp = output::local_temp(runtime);
    let session = Execution {
        id,
        ctx: &ctx,
        catalog: Catalog::new(callable, registered()),
        pending: PendingCalls::new(pending, &registered),
        runtime,
        temp: &temp,
        update,
    };
    session
        .run(
            code,
            || store_snapshot(&ctx),
            signal,
            |writes| {
                if let Ok(session) = ctx.session() {
                    session.append_entry(STORE_ENTRY, Some(writes))?;
                }
                Ok(())
            },
        )
        .await
}

pub(crate) struct Execution<'a> {
    pub id: &'a str,
    pub ctx: &'a ExtensionContext,
    pub catalog: Catalog,
    pub pending: PendingCalls<'a>,
    pub runtime: &'a dyn AgentRuntime,
    pub temp: &'a Path,
    pub update: &'a ToolUpdate<'a>,
}

fn text(result: &AgentToolResult) -> String {
    result
        .get("content")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|block| block["type"] == "text")
        .filter_map(|block| block["text"].as_str())
        .collect::<Vec<_>>()
        .join("\n")
}

struct Completion {
    id: String,
    name: String,
    status: &'static str,
    error: Option<String>,
    duration_ms: f64,
    reply: Reply,
}

struct NamespaceWait {
    started: Instant,
    waiting: AtomicBool,
}

enum Work<'a> {
    Tool {
        index: usize,
        call: Call,
        wait: Option<(&'a PendingNamespace, Arc<NamespaceWait>)>,
        update: Option<AgentToolResult>,
    },
    Discovery {
        id: u32,
        wait_for: Vec<String>,
    },
}

enum Finished {
    Tool(usize, Completion),
    Discovery(Reply),
}

async fn invoke_then_publish<F: Future>(invocation: F, publish: impl FnOnce()) -> F::Output {
    let mut invocation = pin!(invocation);
    let mut publish = Some(publish);
    poll_fn(|cx| {
        let result = invocation.as_mut().poll(cx);
        if let Some(publish) = publish.take() {
            publish();
        }
        result
    })
    .await
}

fn progress(calls: &[CallRecord]) -> AgentToolResult {
    AgentToolResult::from_iter([
        ("content".into(), json!([])),
        ("details".into(), output::details(calls)),
    ])
}

impl Execution<'_> {
    fn publish(&self, calls: &[CallRecord]) {
        (self.update)(progress(calls));
    }

    async fn invoke(
        &self,
        call: Call,
        wait: Option<(&PendingNamespace, Arc<NamespaceWait>)>,
        signal: CancellationToken,
    ) -> Completion {
        let start = wait
            .as_ref()
            .map_or_else(Instant::now, |(_, wait)| wait.started);
        let Call { id, mut name, args } = call;
        let result = async {
            let structured = if let Some((entry, wait)) = wait {
                let resolved = self.pending.resolve(self.ctx, entry, &name).await;
                wait.waiting.store(false, Ordering::Relaxed);
                let (resolved, structured) = resolved?;
                name = resolved;
                structured
            } else {
                self.catalog.structured(&name)
            };
            let args = args
                .as_deref()
                .map(felan_json::parse)
                .transpose()
                .map_err(|error| error.to_string())?;
            let outcome = self
                .ctx
                .execute_tool(
                    &name,
                    args.unwrap_or(Value::Null),
                    ExecuteToolOptions {
                        signal: Some(signal.clone()),
                        on_update: None,
                    },
                )
                .await?;
            Ok::<_, String>((outcome, structured))
        }
        .await;
        let ms = start.elapsed().as_secs_f64() * 1_000.;
        let (call_id, is_error, error, value) = match result {
            Ok((outcome, structured)) => {
                let mut text = text(&outcome.result);
                if outcome.is_error && text.is_empty() {
                    text = format!("Tool \"{name}\" failed");
                }
                let error = outcome.is_error.then(|| output::preview(&text, 500));
                let value = if let Some(value) = structured
                    .then(|| outcome.result.get("structuredContent"))
                    .flatten()
                {
                    Ok(Some(felan_json::to_string(value)))
                } else if outcome.is_error {
                    Err(text)
                } else {
                    Ok(Some(felan_json::to_string(&Value::String(text))))
                };
                (outcome.tool_call.id, outcome.is_error, error, value)
            }
            Err(error) => (
                format!("{}/?", self.id),
                true,
                Some(output::preview(&error, 500)),
                Err(error),
            ),
        };
        let status = if !is_error {
            "ok"
        } else if signal.is_cancelled() {
            "cancelled"
        } else {
            "error"
        };
        Completion {
            id: call_id,
            name,
            status,
            error,
            duration_ms: ms,
            reply: Reply::Tool { id, value },
        }
    }

    fn pending_entry(&self, name: &str) -> Option<&PendingNamespace> {
        let entry = self.pending.entry(name)?;
        (!self.catalog.contains(name)).then_some(entry)
    }

    pub(crate) async fn run(
        &self,
        code: &str,
        store: impl FnOnce() -> Map<String, Value>,
        signal: &CancellationToken,
        persist: impl FnOnce(Value) -> Result<(), String>,
    ) -> Result<AgentToolResult, String> {
        let started = Instant::now();
        let source = parse(code)?;
        let mut records = Vec::new();
        self.publish(&records);
        let worker = workers(self.runtime);
        let waiting = Instant::now();
        let wait_ms = source
            .timeout_ms
            .unwrap_or(WORKER_WAIT_MS)
            .min(WORKER_WAIT_MS);
        let acquired = tokio::select! {
            biased;
            _ = signal.cancelled() => Err("Script aborted: Execution aborted".into()),
            grant = tokio::time::timeout(Duration::from_millis(wait_ms), worker.slots.clone().acquire_owned()) => match grant {
                Ok(permit) => permit.map_err(|e| e.to_string()),
                Err(_) if source.timeout_ms.is_some_and(|t| t <= WORKER_WAIT_MS) => Err(format!("Script timed out: Execution timed out after {wait_ms} ms while waiting for a free codemode worker")),
                Err(_) => Err(format!("No codemode worker became free within {} seconds. All {} workers, shared by every session in this process, are held by other scripts. Retry after they finish.", WORKER_WAIT_MS / 1000, worker.max)),
            },
        };
        let permit = match acquired {
            Ok(permit) => permit,
            Err(error) => return Ok(output::did_not_start(started, error, &records)),
        };
        let timeout = source.timeout_ms.map(|ms| {
            ((ms as f64) - waiting.elapsed().as_secs_f64() * 1000.)
                .round()
                .max(1.) as u64
        });
        let deadline = timeout.map(|ms| Instant::now() + Duration::from_millis(ms));
        let store = Value::Object(
            store()
                .into_iter()
                .filter(|(key, _)| key != "__proto__")
                .map(|(key, value)| (key, Value::String(felan_json::to_string(&value))))
                .collect(),
        );
        let (calls, mut incoming) = mpsc::channel(16);
        let (replies, receiver) = mpsc::unbounded_channel();
        let cancelled = signal.child_token();
        let _stop = cancelled.clone().drop_guard();
        let args = VmArguments {
            code: source.code.into(),
            catalog: self.catalog.discovery_json([]),
            pending: self.pending.names(),
            store: felan_json::to_string(&store),
            calls,
            cancelled: cancelled.clone(),
            deadline,
        };
        let mut vm = tokio::task::spawn_blocking(move || {
            let _permit = permit;
            vm::execute(args, receiver)
        });
        let mut pending = FuturesUnordered::new();
        let mut namespace_rows = HashMap::new();
        let deadline_tick = async {
            if let Some(d) = deadline {
                tokio::time::sleep_until(d.into()).await
            } else {
                std::future::pending::<()>().await
            }
        };
        tokio::pin!(deadline_tick);
        let mut channel_open = true;
        let mut reason = None;
        let outcome = loop {
            tokio::select! {
                biased;
                _ = cancelled.cancelled() => { reason = Some("Script aborted: Execution aborted".into()); break None; }
                _ = &mut deadline_tick => { reason = timeout.map(|ms| format!("Script timed out: Execution timed out after {ms} ms")); break None; }
                Some(finished) = pending.next(), if !pending.is_empty() => {
                    let reply = match finished {
                        Finished::Tool(index, Completion { id, name, status, error, duration_ms, reply }) => {
                            namespace_rows.remove(&index);
                            let record: &mut CallRecord = &mut records[index];
                            record.id = id;
                            record.name = name;
                            record.status = status;
                            record.error = error;
                            record.duration_ms = Some(duration_ms);
                            self.publish(&records);
                            reply
                        }
                        Finished::Discovery(reply) => reply,
                    };
                    let _ = replies.send(reply);
                }
                request = incoming.recv(), if channel_open => {
                    let Some(request) = request else { channel_open = false; continue };
                    let work = match request {
                        Request::Tool(call) => {
                            let index = records.len();
                            records.push(CallRecord { id: format!("{}/?", self.id), name: call.name.clone(), args: call.args.as_deref().map_or_else(String::new, |s| output::preview(s, 200)), status: "running", duration_ms: None, error: None });
                            let (wait, update) = if let Some(entry) = self.pending_entry(&call.name) {
                                self.publish(&records);
                                let wait = Arc::new(NamespaceWait { started: Instant::now(), waiting: AtomicBool::new(true) });
                                namespace_rows.insert(index, wait.clone());
                                (Some((entry, wait)), None)
                            } else {
                                (None, Some(progress(&records)))
                            };
                            Work::Tool { index, call, wait, update }
                        }
                        Request::Discovery { id, wait_for } => Work::Discovery { id, wait_for },
                    };
                    let tool_signal = cancelled.child_token();
                    pending.push(async move {
                        match work {
                            Work::Tool { index, call, wait, update } => {
                                let invocation = self.invoke(call, wait, tool_signal);
                                // Pi forwards the parent's update after starting a ready nested call.
                                let completion = if let Some(update) = update {
                                    invoke_then_publish(invocation, || (self.update)(update)).await
                                } else {
                                    invocation.await
                                };
                                Finished::Tool(index, completion)
                            }
                            Work::Discovery { id, wait_for } => {
                                let catalog = self.pending.discovery(self.ctx, &self.catalog, &wait_for).await;
                                Finished::Discovery(Reply::Discovery { id, catalog })
                            }
                        }
                    });
                }
                result = &mut vm => break Some(result),
            }
        };
        cancelled.cancel();
        drop(replies);
        drop(incoming);
        drop(pending);
        for (index, call) in records.iter_mut().enumerate() {
            if call.status == "running" {
                call.status = "cancelled";
                if reason.is_some()
                    && let Some(wait) = namespace_rows.get(&index)
                    && wait.waiting.load(Ordering::Relaxed)
                {
                    call.error = Some("This operation was aborted".into());
                    call.duration_ms = Some(wait.started.elapsed().as_secs_f64() * 1_000.);
                }
            }
        }
        let mut outcome = match outcome {
            Some(result) => result,
            None => vm.await,
        }
        .unwrap_or_else(|e| Outcome {
            output: Vec::new(),
            result: Err(format!("Script sandbox failed: {e}")),
        });
        if let Some(reason) = reason {
            outcome.result = Err(reason);
        } else if let (Some(ms), Some(d)) = (timeout, deadline)
            && Instant::now() >= d
            && outcome.result.is_err()
        {
            outcome.result = Err(format!(
                "Script timed out: Execution timed out after {ms} ms"
            ));
        }
        let writes = outcome.result.as_mut().ok().and_then(|done| {
            (!done.set.is_empty() || !done.delete.is_empty()).then(|| json!({"set":std::mem::take(&mut done.set),"delete":std::mem::take(&mut done.delete)}))
        });
        if let Some(writes) = writes {
            persist(writes)?;
        }
        let result = output::format(
            self.runtime,
            self.temp,
            started,
            outcome,
            &records,
            source.max_output_tokens,
        )
        .await;
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use felan_runtime::{HostAgentRuntime, HostAgentRuntimeOptions};
    use std::{future::Future, task::Poll};
    use tokio::{sync::oneshot, time::timeout};

    fn root(path: &Path) -> HostAgentRuntime {
        HostAgentRuntime::new(
            path,
            HostAgentRuntimeOptions::new(path.join("session"), path.join("agent")),
        )
        .unwrap()
    }

    #[tokio::test]
    async fn queued_script_reads_store_after_worker_admission() {
        let recorded = include_str!("../tests/original.jsonl")
            .lines()
            .map(|line| felan_json::parse(line).unwrap())
            .find(|case| case["name"] == "store-load")
            .unwrap();
        let dir = tempfile::tempdir_in("/tmp").unwrap();
        let runtime = root(dir.path());
        let worker = workers(&runtime);
        let cap = Duration::from_secs(15);
        let all = timeout(
            cap,
            worker
                .slots
                .clone()
                .acquire_many_owned(worker.max.try_into().unwrap()),
        )
        .await
        .unwrap()
        .unwrap();
        let store = std::cell::RefCell::new(Map::new());
        let reads = std::cell::Cell::new(0);
        let ctx = ExtensionContext::default();
        let session = Execution {
            id: "queued",
            ctx: &ctx,
            catalog: Catalog::new(Vec::new(), Vec::new()),
            pending: PendingCalls::default(),
            runtime: &runtime,
            temp: dir.path(),
            update: &|_| (),
        };
        let signal = CancellationToken::new();
        let mut queued = pin!(session.run(
            recorded["code"][1].as_str().unwrap(),
            || {
                reads.set(reads.get() + 1);
                store.borrow().clone()
            },
            &signal,
            |_| Ok(()),
        ));
        assert!(poll_fn(|cx| Poll::Ready(queued.as_mut().poll(cx).is_pending())).await);
        assert_eq!(reads.get(), 0);
        store.replace(
            recorded["runs"][0]["writes"]["set"]
                .as_object()
                .unwrap()
                .clone(),
        );
        drop(all);
        let result = timeout(cap, queued).await.unwrap().unwrap();
        assert_eq!(reads.get(), 1);
        assert_eq!(
            result["content"][1]["text"],
            recorded["runs"][1]["result"]["content"][1]["text"]
        );
    }

    #[tokio::test]
    async fn codemode_worker_limit_is_shared_across_session_runtimes() {
        let first = tempfile::tempdir_in("/tmp").unwrap();
        let second = tempfile::tempdir_in("/tmp").unwrap();
        let first = workers(&root(first.path()));
        let cap = Duration::from_secs(15);
        let all = timeout(
            cap,
            first
                .slots
                .clone()
                .acquire_many_owned(first.max.try_into().unwrap()),
        )
        .await
        .unwrap()
        .unwrap();
        let (queued, waiting) = oneshot::channel();
        let other = std::thread::spawn(move || {
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap()
                .block_on(async {
                    let second = workers(&root(second.path()));
                    assert!(std::ptr::eq(first, second));
                    let mut permit = pin!(second.slots.clone().acquire_owned());
                    let pending =
                        poll_fn(|cx| Poll::Ready(permit.as_mut().poll(cx).is_pending())).await;
                    queued.send(pending).unwrap();
                    drop(timeout(cap, permit).await.unwrap().unwrap());
                });
        });
        let blocked = timeout(cap, waiting).await.unwrap().unwrap();
        drop(all);
        other.join().unwrap();
        assert!(blocked);
    }
}
