use felan_extension::{Result, config::Config};
use felan_runtime::{
    AgentRuntime, AgentRuntimeStdioProcess, ProcessReadOptions, StdioProcessOptions, StorageScope,
};
use serde_json::{Value, json};
use std::{collections::VecDeque, path::Path, sync::Arc, time::Duration};
const HELPER: &str = concat!(
    include_str!("../helper/history.mjs"),
    "\n",
    include_str!("../helper/mcp-server.mjs"),
    "\n",
    include_str!("../helper/prompt-stream.mjs"),
    "\n",
    include_str!("../helper/logging.mjs"),
    "\n",
    include_str!("../helper/main.mjs")
);

pub(crate) struct Pipe {
    process: Option<Arc<dyn AgentRuntimeStdioProcess>>,
    offset: u64,
    tail: Vec<u8>,
    ready: VecDeque<Value>,
    running: bool,
}
impl Pipe {
    pub async fn start(runtime: &dyn AgentRuntime) -> Result<Self> {
        let ps = runtime
            .processes()
            .ok_or("The Claude Agent SDK requires runtime stdio process support.")?;
        let process = ps
            .start_stdio(
                "node",
                &["--input-type=module".into(), "--eval".into(), HELPER.into()],
                &StdioProcessOptions {
                    unlisted: true,
                    ..Default::default()
                },
            )
            .await
            .map_err(|e| e.to_string())?;
        Ok(Self {
            process: Some(process),
            offset: 0,
            tail: vec![],
            ready: VecDeque::new(),
            running: true,
        })
    }
    pub async fn send(&self, v: &Value) -> Result<()> {
        let mut data = felan_json::to_string(v);
        data.push('\n');
        self.process
            .as_ref()
            .unwrap()
            .write(data.as_bytes())
            .await
            .map_err(|e| e.to_string())
    }
    pub async fn next(&mut self) -> Result<Value> {
        loop {
            if let Some(frame) = self.ready.pop_front() {
                if let Some(error) = frame["error"].as_str() {
                    return Err(error.into());
                }
                return Ok(frame);
            }
            if !self.running {
                return Err("Claude Agent SDK helper closed without a reply".into());
            }
            let snapshot = self
                .process
                .as_ref()
                .unwrap()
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
                return Err("Claude Agent SDK helper output exceeded the runtime buffer".into());
            }
            self.offset = snapshot.next_offset;
            self.running = snapshot.running;
            for part in snapshot.output.split_inclusive(|&b| b == b'\n') {
                self.tail.extend_from_slice(part);
                if self.tail.len() > 64 * 1024 * 1024 {
                    return Err("Claude Agent SDK helper frame exceeds 64 MiB".into());
                }
                if part.ends_with(b"\n") {
                    let text = std::str::from_utf8(&self.tail).map_err(|e| e.to_string())?;
                    self.ready
                        .push_back(felan_json::parse(text).map_err(|e| e.to_string())?);
                    self.tail.clear();
                }
            }
        }
    }
    pub async fn retire(mut self) -> (bool, bool) {
        let mut stale = false;
        let mut rotate = false;
        let drain = async {
            let process = self.process.as_ref().unwrap();
            let _ = process.close_input().await;
            while let Ok(frame) = self.next().await {
                stale |= frame["stale"] == true;
                rotate |= frame["rotate"] == true;
            }
        };
        if tokio::time::timeout(Duration::from_secs(10), drain)
            .await
            .is_err()
        {
            stale = true;
            rotate = true;
        }
        self.close().await;
        (stale, rotate)
    }
    pub async fn discard(mut self) {
        let release = async {
            if self.send(&json!({"op":"discard"})).await.is_ok() {
                while let Ok(frame) = self.next().await {
                    if frame["discarded"] == true {
                        break;
                    }
                }
            }
        };
        let _ = tokio::time::timeout(Duration::from_secs(10), release).await;
        self.close().await;
    }
    pub async fn close(mut self) {
        if let Some(process) = self.process.take() {
            let _ = process.dispose().await;
        }
    }
}
impl Drop for Pipe {
    fn drop(&mut self) {
        if let Some(process) = self.process.take()
            && let Ok(rt) = tokio::runtime::Handle::try_current()
        {
            rt.spawn(async move {
                let _ = process.dispose().await;
            });
        }
    }
}
pub async fn diagnostic(runtime: &dyn AgentRuntime, label: &str, data: Value) {
    let write = async {
        let mut pipe = Pipe::start(runtime).await?;
        let reply = async {
            pipe.send(&json!({"op":"diagnostic","agentDir":runtime.storage(StorageScope::Agent).root(),"label":label,"data":data})).await?;
            pipe.next().await
        }.await;
        pipe.close().await;
        reply
    };
    let _ = tokio::time::timeout(Duration::from_secs(2), write).await;
}
pub async fn probe(runtime: &dyn AgentRuntime, entry: &Path, c: &Config) -> Result<Vec<Value>> {
    let mut pipe = Pipe::start(runtime).await?;
    let mut options =
        json!({"cwd":runtime.cwd(),"tools":[],"strictMcpConfig":true,"persistSession":false});
    if let Some(path) = c.get("pathToClaudeCodeExecutable") {
        options["pathToClaudeCodeExecutable"] = path.clone();
    }
    let result = tokio::time::timeout(Duration::from_secs(25), async {
        pipe.send(&json!({"op":"probe","entry":entry,"settings":c,"options":options,"agentDir":runtime.storage(StorageScope::Agent).root()}))
            .await?;
        pipe.next().await
    })
    .await
    .map_err(|_| "Claude Code did not list its models within 20s".to_owned())
    .and_then(|r| r);
    pipe.close().await;
    result?["models"]
        .as_array()
        .cloned()
        .ok_or_else(|| "Claude Code returned an invalid model list".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use felan_runtime::{HostAgentRuntime, HostAgentRuntimeOptions};
    #[tokio::test]
    #[cfg_attr(not(feature = "migration"), ignore = "needs the TypeScript original")]
    async fn original_sdk_entry_matrix() {
        if std::process::Command::new("node")
            .arg("--version")
            .output()
            .is_err()
        {
            eprintln!("Skipping Claude entry replay: Node is unavailable");
            return;
        }
        let temp = tempfile::tempdir_in("/tmp").unwrap();
        let dir = temp.path();
        let rt = HostAgentRuntime::new(
            dir,
            HostAgentRuntimeOptions::new(dir.join("session"), dir.join("agent")),
        )
        .unwrap();
        for case in felan_json::parse(include_str!("../tests/sdk-entry.json"))
            .unwrap()
            .as_array()
            .unwrap()
        {
            let entry = dir.join(format!("{}.mjs", case["key"].as_str().unwrap()));
            std::fs::write(&entry, case["source"].as_str().unwrap()).unwrap();
            let result = probe(&rt, &entry, &Config::new()).await;
            assert_eq!(
                match result {
                    Ok(v) => json!(v),
                    Err(e) => json!(e),
                },
                case["result"]
            );
        }
    }
}
