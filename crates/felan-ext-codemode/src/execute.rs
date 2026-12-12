use std::{
    future::poll_fn,
    path::Path,
    pin::pin,
    sync::OnceLock,
    time::{Duration, Instant},
};

use felan_agent::{AgentToolResult, CancellationToken, ToolUpdate};
use felan_extension::{ExtensionContext, tool_context::ExecuteToolOptions};
use felan_runtime::AgentRuntime;
use futures::{StreamExt, stream::FuturesUnordered};
use serde_json::{Map, Value, json};
use tokio::sync::{Semaphore, mpsc};

use crate::{
    catalog::Catalog,
    output::{self, CallRecord},
    source::parse,
    vm::{self, Call, Outcome, Reply, VmArguments},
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
) -> Result<AgentToolResult, String> {
    let callable = ctx.callable_tools()?;
    let registered = ctx
        .session()
        .and_then(|session| session.all_tools())
        .unwrap_or_default();
    let store = store_snapshot(&ctx);
    let temp = output::local_temp(runtime);
    let session = Execution {
        id,
        ctx: &ctx,
        catalog: Catalog::new(callable, registered),
        runtime,
        temp: &temp,
        update,
    };
    session
        .run(code, store, signal, |writes| {
            if let Ok(session) = ctx.session() {
                session.append_entry(STORE_ENTRY, Some(writes))?;
            }
            Ok(())
        })
        .await
}

pub(crate) struct Execution<'a> {
    pub id: &'a str,
    pub ctx: &'a ExtensionContext,
    pub catalog: Catalog,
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
    status: &'static str,
    error: Option<String>,
    duration_ms: f64,
    reply: Reply,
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

    async fn invoke(&self, call: Call, signal: CancellationToken) -> Completion {
        let start = Instant::now();
        let Call { id, name, args } = call;
        let args = args.as_deref().map(felan_json::parse).transpose();
        let outcome = match args {
            Ok(args) => {
                self.ctx
                    .execute_tool(
                        &name,
                        args.unwrap_or(Value::Null),
                        ExecuteToolOptions {
                            signal: Some(signal.clone()),
                            on_update: None,
                        },
                    )
                    .await
            }
            Err(error) => Err(error.to_string()),
        };
        let ms = start.elapsed().as_secs_f64() * 1_000.;
        let failed = || format!("Tool \"{name}\" failed");
        let (call_id, is_error, error, value) = match outcome {
            Ok(outcome) => {
                let mut text = text(&outcome.result);
                if outcome.is_error && text.is_empty() {
                    text = failed();
                }
                let error = outcome.is_error.then(|| output::preview(&text, 500));
                let value = if let Some(value) = self
                    .catalog
                    .structured(&name)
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
            status,
            error,
            duration_ms: ms,
            reply: Reply { id, value },
        }
    }

    pub(crate) async fn run(
        &self,
        code: &str,
        store: Map<String, Value>,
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
            store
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
            catalog: self.catalog.runtime_json(),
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
                Some((index, done)) = pending.next(), if !pending.is_empty() => {
                    let record: &mut CallRecord = &mut records[index];
                    let Completion { id, status, error, duration_ms, reply } = done;
                    record.id = id;
                    record.status = status;
                    record.error = error;
                    record.duration_ms = Some(duration_ms);
                    self.publish(&records);
                    let _ = replies.send(reply);
                }
                call = incoming.recv(), if channel_open => {
                    if let Some(call) = call {
                        let tool_signal = cancelled.child_token();
                        let index = records.len();
                        records.push(CallRecord { id: format!("{}/?", self.id), name: call.name.clone(), args: call.args.as_deref().map_or_else(String::new, |s| output::preview(s, 200)), status: "running", duration_ms: None, error: None });
                        let update = progress(&records);
                        // Pi dispatches the nested start before forwarding the parent's progress for that call.
                        let invocation = invoke_then_publish(self.invoke(call, tool_signal), || (self.update)(update));
                        pending.push(async move { (index, invocation.await) });
                    } else { channel_open = false; }
                }
                result = &mut vm => break Some(result),
            }
        };
        cancelled.cancel();
        drop(replies);
        drop(incoming);
        drop(pending);
        for call in &mut records {
            if call.status == "running" {
                call.status = "cancelled";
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
