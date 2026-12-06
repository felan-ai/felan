use crate::contracts::AGENT_NAME;
use felan_extension::Result;
use felan_runtime::{
    AgentRuntime, AgentRuntimeStdioProcess, ProcessReadOptions, StdioProcessOptions,
    TerminationSignal,
};
use serde::Serialize;
use serde_json::{Value, json};
use std::{path::Path, sync::Arc};

const MAX_LINE_BYTES: usize = 16 * 1024 * 1024;
const MAX_STDERR_BYTES: usize = 8 * 1024;

#[derive(Debug, Serialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub(crate) enum Event {
    Init {
        #[serde(rename = "conversationId", skip_serializing_if = "Option::is_none")]
        conversation_id: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        agent: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        model: Option<String>,
    },
    Step {
        step: Value,
    },
    Result {
        result: Value,
    },
    Exit {
        code: Option<i32>,
        signal: Option<&'static str>,
        stderr: String,
    },
}

fn optional(record: &Value, keys: &[&str], valid: fn(&Value) -> bool) -> bool {
    record.is_object() && keys.iter().all(|key| record.get(key).is_none_or(valid))
}
fn usage(record: &Value) -> bool {
    record.get("usage").is_none_or(|u| {
        optional(
            u,
            &[
                "input_tokens",
                "output_tokens",
                "thinking_tokens",
                "cache_read_tokens",
                "total_tokens",
            ],
            Value::is_number,
        )
    })
}
fn tool_info(record: &Value) -> bool {
    record.get("tool_info").is_none_or(|info| {
        optional(info, &["name"], Value::is_string)
            && info
                .get("error")
                .is_none_or(|e| optional(e, &["type", "message"], Value::is_string))
    })
}

pub(crate) fn parse(line: &str) -> Option<Event> {
    let mut value = felan_json::parse(line).ok()?;
    let get = |value: &Value, key| value.get(key).and_then(Value::as_str).map(str::to_owned);
    match value.as_object_mut()?.shift_remove("event")?.as_str()? {
        "init" => Some(Event::Init {
            conversation_id: get(&value, "conversation_id"),
            agent: get(&value["init"], "agent"),
            model: get(&value["init"], "model"),
        }),
        "step_update" => {
            let step = value["step_update"].take();
            (optional(
                &step,
                &[
                    "state",
                    "step_type",
                    "text_delta",
                    "thinking_delta",
                    "tool_name",
                ],
                Value::is_string,
            ) && step.get("step_index").is_none_or(Value::is_number)
                && usage(&step)
                && tool_info(&step))
            .then_some(Event::Step { step })
        }
        "result" => {
            let result = if value.get("result").is_some() {
                value["result"].take()
            } else {
                value
            };
            (optional(
                &result,
                &["conversation_id", "status", "response", "error"],
                Value::is_string,
            ) && usage(&result))
            .then_some(Event::Result { result })
        }
        _ => None,
    }
}

pub(crate) fn arguments(model: &str, settings: &str, conversation: Option<&str>) -> Vec<String> {
    let mut args = [
        "--input-format",
        "stream-json",
        "--output-format",
        "stream-json",
        "--disable-slash-commands",
        "--model",
        model,
        "--agent",
        AGENT_NAME,
        "--settings",
        settings,
    ]
    .map(str::to_owned)
    .to_vec();
    if let Some(id) = conversation {
        args.extend(["--conversation".into(), id.into()]);
    }
    args
}

pub(crate) struct Agy {
    handle: Arc<dyn AgentRuntimeStdioProcess>,
    offset: u64,
    tail: Vec<u8>,
    chunk: Vec<u8>,
    cursor: usize,
    exit: Option<(Option<i32>, Option<TerminationSignal>)>,
    stopped: bool,
}

impl Agy {
    pub(crate) async fn start(
        runtime: &dyn AgentRuntime,
        executable: &str,
        cwd: &Path,
        model: &str,
        settings: &str,
        conversation: Option<&str>,
    ) -> Result<Self> {
        let processes = runtime
            .processes()
            .ok_or("Antigravity requires runtime stdio process support")?;
        let handle = processes
            .start_stdio(
                executable,
                &arguments(model, settings, conversation),
                &StdioProcessOptions {
                    cwd: Some(cwd.into()),
                    env: [("NO_COLOR".into(), "1".into())].into_iter().collect(),
                    ..Default::default()
                },
            )
            .await
            .map_err(|e| e.to_string())?;
        Ok(Self {
            handle,
            offset: 0,
            tail: Vec::new(),
            chunk: Vec::new(),
            cursor: 0,
            exit: None,
            stopped: false,
        })
    }
    pub(crate) async fn send(&self, prompt: &str) {
        let mut frame =
            felan_json::to_string(&json!({"event": "user", "message": {"content": prompt}}));
        frame.push('\n');
        let _ = self.handle.write(frame.as_bytes()).await;
    }
    #[cfg(test)]
    async fn stop(&mut self) {
        let _ = self
            .handle
            .terminate(felan_runtime::TerminationSignal::Term)
            .await;
    }
    pub(crate) async fn dispose(&mut self) {
        let handle = self.handle.clone();
        let disposal = tokio::spawn(async move {
            let _ = handle.dispose().await;
        });
        self.stopped = true;
        let _ = disposal.await;
    }
    pub(crate) async fn next(&mut self) -> Result<Event> {
        loop {
            while self.cursor < self.chunk.len() {
                let remaining = &self.chunk[self.cursor..];
                let newline = remaining.iter().position(|&b| b == b'\n');
                let end = newline.unwrap_or(remaining.len());
                if self.tail.len() + end > MAX_LINE_BYTES {
                    return Err("agy output exceeded the maximum record length".into());
                }
                self.cursor += end + usize::from(newline.is_some());
                let part = &remaining[..end];
                if newline.is_none() {
                    self.tail.extend_from_slice(part);
                    continue;
                }
                let event = if self.tail.is_empty() {
                    parse(&String::from_utf8_lossy(part))
                } else {
                    self.tail.extend_from_slice(part);
                    let event = parse(&String::from_utf8_lossy(&self.tail));
                    self.tail.clear();
                    event
                };
                if let Some(event) = event {
                    return Ok(event);
                }
            }
            if let Some((code, signal)) = self.exit {
                if !self.tail.is_empty() {
                    let event = parse(&String::from_utf8_lossy(&self.tail));
                    self.tail.clear();
                    if let Some(event) = event {
                        return Ok(event);
                    }
                }
                // The runtime currently exposes signals as exit status numbers.
                let signal = match (signal, code) {
                    (Some(TerminationSignal::Kill), _) | (None, Some(137)) => Some("SIGKILL"),
                    (Some(TerminationSignal::Term), _) | (None, Some(143)) => Some("SIGTERM"),
                    _ => None,
                };
                let error = code.is_some_and(|c| c < 0);
                let stderr = self
                    .handle
                    .read_stderr(
                        0,
                        &ProcessReadOptions {
                            max_bytes: Some(MAX_STDERR_BYTES),
                            ..Default::default()
                        },
                    )
                    .await
                    .map_err(|e| e.to_string())?
                    .output;
                let stderr = String::from_utf8_lossy(&stderr);
                return Ok(Event::Exit {
                    code: if signal.is_some() || error {
                        None
                    } else {
                        code
                    },
                    signal,
                    stderr: if error {
                        stderr.trim_end_matches('\n').into()
                    } else {
                        stderr.into_owned()
                    },
                });
            }
            tokio::task::consume_budget().await;
            let snapshot = self
                .handle
                .read_stdout(
                    self.offset,
                    &ProcessReadOptions {
                        wait_ms: i32::MAX as u64,
                        ..Default::default()
                    },
                )
                .await
                .map_err(|e| e.to_string())?;
            if snapshot.next_offset != self.offset + snapshot.output.len() as u64 {
                return Err("agy output exceeded the runtime buffer".into());
            }
            self.offset = snapshot.next_offset;
            self.chunk = snapshot.output;
            self.cursor = 0;
            if !snapshot.running {
                self.exit = Some((snapshot.exit_code, snapshot.signal));
            }
        }
    }
}

impl Drop for Agy {
    fn drop(&mut self) {
        if !self.stopped
            && let Ok(runtime) = tokio::runtime::Handle::try_current()
        {
            let handle = self.handle.clone();
            runtime.spawn(async move {
                let _ = handle.dispose().await;
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn original_parser_cases() {
        let rows = felan_json::parse(include_str!("../cases/process.json")).unwrap();
        for row in rows
            .as_array()
            .unwrap()
            .iter()
            .filter(|row| row.get("line").is_some())
        {
            assert_eq!(
                felan_json::to_string(&json!(parse(row["line"].as_str().unwrap()))),
                felan_json::to_string(&row["expected"]),
                "{}",
                row["name"]
            );
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn original_child_process_cases() {
        use crate::test_support::*;
        let root = temp();
        let rt = runtime(root.path());
        let executable = fixture(root.path(), "");
        let rows = cases(include_str!("../cases/process.json"));
        for row in rows.iter().filter(|row| row.get("args").is_some()) {
            let name = row["name"].as_str().unwrap();
            let options = &row["options"];
            let model = options["model"].as_str().unwrap();
            let settings = options["settingsJson"].as_str().unwrap();
            let id = options["conversationId"].as_str();
            byte_eq(&json!(arguments(model, settings, id)), &row["args"], name);
            let mut child = Agy::start(
                rt.as_ref(),
                executable.to_str().unwrap(),
                root.path(),
                model,
                settings,
                id,
            )
            .await
            .unwrap();
            let trace = tokio::time::timeout(std::time::Duration::from_secs(8), async {
                let mut trace = Vec::new();
                let mut prompts = row["prompts"].as_array().unwrap().iter();
                loop {
                    let event = child.next().await?;
                    if matches!(event, Event::Init { .. } | Event::Result { .. }) {
                        if let Some(prompt) = prompts.next() {
                            child.send(prompt.as_str().unwrap()).await;
                        } else if matches!(name, "cancel" | "double") {
                            child.stop().await;
                        }
                    }
                    let exit = matches!(event, Event::Exit { .. });
                    trace.push(event);
                    if exit {
                        return Ok::<_, String>(trace);
                    }
                }
            })
            .await;
            child.dispose().await;
            byte_eq(&json!(trace.unwrap().unwrap()), &row["trace"], name);
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn original_cli_probe_cases() {
        use crate::{cli, test_support::*};
        let root = temp();
        let rt = runtime(root.path());
        for row in cases(include_str!("../cases/process.json"))
            .iter()
            .filter(|row| row.get("env").is_some())
        {
            let exe = fixture(root.path(), row["env"].as_str().unwrap());
            let version = cli::version(rt.as_ref(), exe.to_str().unwrap()).await;
            let name = row["name"].as_str().unwrap();
            byte_eq(&json!(version), &row["version"], name);
            assert_eq!(
                version.as_deref().is_some_and(cli::supported),
                row["supported"],
                "{name}"
            );
            let models = match cli::list(rt.as_ref(), exe.to_str().unwrap()).await {
                Ok(v) => json!({"value":v}),
                Err(error) => json!({"error":error}),
            };
            byte_eq(&models, &row["models"], name);
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    #[cfg_attr(
        not(feature = "migration"),
        ignore = "needs Node.js to run the process group fixture"
    )]
    async fn original_process_group_reaps_descendants() {
        use crate::test_support::*;
        let root = temp();
        let rt = runtime(root.path());
        let exe = node_fixture(
            rt.as_ref(),
            root.path(),
            include_str!("../cases/agy-group.mjs"),
        )
        .await;
        let mut child = Agy::start(
            rt.as_ref(),
            exe.to_str().unwrap(),
            root.path(),
            "fixture",
            "{}",
            None,
        )
        .await
        .unwrap();
        let trace = tokio::time::timeout(std::time::Duration::from_secs(8), async {
            let init = child.next().await?;
            child.stop().await;
            let exit = child.next().await?;
            Ok::<_, String>([init, exit])
        })
        .await;
        child.dispose().await;
        let row = cases(include_str!("../cases/process-group.json"))
            .pop()
            .unwrap();
        byte_eq(
            &json!(trace.unwrap().unwrap()),
            &row["trace"],
            "process group",
        );
    }
}
