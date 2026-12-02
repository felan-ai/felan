use crate::{
    Error, Result,
    admission::Command,
    commands::reject,
    lifecycle::now,
    projection::bounded_text,
    registry::{Entry, Registry},
};
use felan_runtime::{
    AgentRuntimeProcess, CancellationToken, ProcessReadOptions, ShellFlavor, ShellProcessOptions,
    StorageScope, TerminationSignal,
};
use serde_json::{Value, json};
use std::{
    path::Path,
    sync::{Arc, LazyLock},
    time::{Duration, Instant},
};
use tokio::sync::oneshot;

fn failed(e: impl ToString) -> Error {
    Error::new("unavailable", e.to_string())
}
fn tail(text: &str, bytes: usize, lines: usize) -> &str {
    let mut start = text.len().saturating_sub(bytes);
    while !text.is_char_boundary(start) {
        start += 1;
    }
    if let Some((i, _)) = text[start..].rmatch_indices('\n').nth(lines - 1) {
        start += i + 1;
    }
    &text[start..]
}
struct Shell {
    entry: Arc<Entry>,
    view: Value,
    command: String,
    include: bool,
}
impl Shell {
    fn update(&self, r: &Registry, persist: bool) -> Result<()> {
        let mut s = r.input.store.lock().unwrap();
        let sid = self.view["session"].as_str().unwrap();
        let rev = if persist {
            let mut row = json!({"id":self.view["id"],"session":sid,"root":self.view["root"],"kind":"foreground","state":self.view["state"],"updatedAt":now(),"command":self.view["command"],"startedAt":self.view["startedAt"]});
            if let Some(code) = self.view.get("exitCode") {
                row["exitCode"] = code.clone();
            }
            let result = s.put_resource(&row)?;
            if let Some(&v) = result.revisions.get(sid) {
                v
            } else {
                s.advance_transient_revision(sid)?
            }
        } else {
            s.advance_transient_revision(sid)?
        };
        self.entry.publish(json!({"v":1,"session":sid,"rev":rev,"change":{"type":"process.updated","process":self.view}}));
        Ok(())
    }
    fn present(&self, text: &str, rev: u64) -> Result<()> {
        let command = bounded_text(&self.command, 16384);
        let text = tail(text, 16384, 2000);
        let content = format!("$ {command}\n{text}");
        let fence = "`".repeat(
            content
                .split(|c| c != '`')
                .map(str::len)
                .max()
                .unwrap_or(0)
                .saturating_add(1)
                .max(3),
        );
        self.entry.projection.with_state(|p,_,s|p.set_presentation(s,&json!({"id":self.view["id"],"kind":"document","revision":rev,"title":"Shell execution","hint":{"id":"shell.execution","version":"1.0.0"},"fallback":"Shell command is running.","actions":[],"markdown":format!("{fence}\n{content}\n{fence}"),"data":{"commandLength":command.encode_utf16().count(),"excludeFromContext":!self.include}})))
    }
    async fn read(
        &mut self,
        r: &Registry,
        process: &dyn AgentRuntimeProcess,
        signal: &CancellationToken,
    ) -> Result<()> {
        static ANSI: LazyLock<regex::Regex> = LazyLock::new(|| {
            regex::Regex::new(r"\x1b\[[0-?]*[ -/]*[@-~]|\x1b\][^\x07\x1b]*(?:\x07|\x1b\\)|[\x00-\x08\x0b\x0c\x0d\x0e-\x1f\u{fff9}-\u{fffb}]").unwrap()
        });
        let mut offset = 0;
        let mut output = String::new();
        let mut full = None;
        let mut partial = Vec::new();
        let mut last = Instant::now();
        let mut rev = 1;
        let store = self.entry.runtime.storage(StorageScope::Session);
        let opts = ProcessReadOptions {
            wait_ms: 1000,
            max_bytes: Some(65536),
            ..Default::default()
        };
        let mut cancelled = false;
        let code = loop {
            let snapshot = tokio::select! {biased;_=signal.cancelled(),if !cancelled=>{process.terminate(TerminationSignal::Term).await.map_err(failed)?;cancelled=true;continue;},read=process.read(offset,&opts)=>read.map_err(failed)?};
            if snapshot.next_offset != offset + snapshot.output.len() as u64 {
                return Err(failed("Foreground output range is unavailable."));
            }
            let exit = !snapshot.running;
            let advanced = snapshot.next_offset != offset;
            offset = snapshot.next_offset;
            if advanced || exit && self.view["state"] != "exited" {
                let changed = exit && self.view["state"] != "exited";
                self.view["outputOffset"] = offset.into();
                if exit {
                    self.view["state"] = "exited".into();
                    self.view["controllable"] = false.into();
                    if let Some(code) = snapshot.exit_code {
                        self.view["exitCode"] = code.into();
                    }
                }
                self.update(r, changed)?;
            }
            partial.extend(&snapshot.output);
            let n = if exit {
                partial.len()
            } else {
                std::str::from_utf8(&partial)
                    .err()
                    .filter(|e| e.error_len().is_none())
                    .map_or(partial.len(), |e| e.valid_up_to())
            };
            if n > 0 {
                let decoded = String::from_utf8_lossy(&partial[..n]);
                let text = ANSI.replace_all(&decoded, "");
                if full.is_none() && output.len() + text.len() > 51200 {
                    let dir = store.root().join("shell-output");
                    store.mkdir(&dir, true).await.map_err(failed)?;
                    let path = dir.join(format!("{}.log", self.view["id"].as_str().unwrap()));
                    store
                        .write_file(&path, output.as_bytes())
                        .await
                        .map_err(failed)?;
                    full = Some(path);
                }
                if let Some(path) = &full {
                    store
                        .append_file(path, text.as_bytes())
                        .await
                        .map_err(failed)?;
                }
                output.push_str(&text);
                partial.drain(..n);
                if output.len() > 102400 {
                    output = tail(&output, 51200, 2000).into();
                }
                if last.elapsed() >= Duration::from_millis(100) {
                    rev += 1;
                    self.present(&output, rev)?;
                    last = Instant::now();
                }
            }
            if exit && snapshot.output.is_empty() {
                break snapshot.exit_code;
            }
        };
        let retained = tail(&output, 51200, 2000);
        let truncated = retained.len() != output.len() || full.is_some();
        self.entry
            .engine
            .record_bash_result(
                &self.command,
                retained.into(),
                code,
                truncated,
                full.map(|p| p.to_string_lossy().into_owned()),
                !self.include,
            )
            .map_err(failed)?;
        self.entry.projection.with_state(|p, v, s| p.refresh(v, s))
    }
}
impl Registry {
    pub(crate) async fn shell(
        self: &Arc<Self>,
        cmd: &Command,
        sid: &str,
        origin: &Value,
        gate: oneshot::Receiver<()>,
    ) -> Result<Value> {
        let e = self.entry(sid)?;
        let params = &cmd.request["params"];
        let command = params["command"].as_str().unwrap();
        let settings = e.engine.settings();
        let (shell, _) =
            felan_runtime::get_shell_config(settings["shellPath"].as_str().map(Path::new))
                .await
                .map_err(failed)?;
        let runtime = e.runtime.processes().ok_or_else(|| reject("unavailable"))?;
        let command_line = settings["shellCommandPrefix"]
            .as_str()
            .filter(|s| !s.is_empty())
            .map_or_else(|| command.to_owned(), |p| format!("{p}\n{command}"));
        let (run, started) = self.start_run(cmd, &e, sid, origin, true).await?;
        let id = format!("foreground:{}", cmd.request["id"].as_str().unwrap());
        let view = json!({"id":id,"session":sid,"root":sid,"kind":"foreground","state":"running","command":bounded_text(&command_line,16384),"startedAt":now(),"controllable":false,"outputOffset":0});
        let mut job = Shell {
            entry: e.clone(),
            view,
            command: command.into(),
            include: params["includeInContext"] == true,
        };
        let start = async {
            job.update(self, true)?;
            let p = runtime
                .start_shell(
                    &command_line,
                    &ShellProcessOptions {
                        shell: Some(shell),
                        shell_flavor: ShellFlavor::Posix,
                        ..Default::default()
                    },
                )
                .await
                .map_err(failed)?;
            job.view["controllable"] = true.into();
            job.view["startedAt"] = now().into();
            if let Err(err) = job.update(self, true).and_then(|()| job.present("", 1)) {
                let _ = p.dispose().await;
                return Err(err);
            }
            Ok(p)
        }
        .await;
        let process = match start {
            Ok(p) => p,
            Err(err) => {
                job.view["state"] = "missing".into();
                job.view["controllable"] = false.into();
                let _ = job.update(self, true);
                if started {
                    self.finish_run(&e, &run);
                }
                return Err(err);
            }
        };
        let signal = CancellationToken::new();
        e.shells.send_modify(|s| {
            s.insert(id.clone(), signal.clone());
        });
        let result = json!({"resourceId":id,"runId":run});
        let r = self.clone();
        tokio::spawn(async move {
            let _ = gate.await;
            let read = job.read(&r, &*process, &signal).await;
            let disposed = process.dispose().await;
            let _ = e
                .projection
                .with_state(|p, _, s| p.set_presentation(s, &json!({"id":id,"remove":true})));
            if read.is_err() || disposed.is_err() {
                let _=e.projection.with_state(|p,_,s|p.set_presentation(s,&json!({"id":"shell-error","kind":"notification","level":"error","text":"Shell execution failed. Inspect the process before retrying."})));
            }
            if started {
                r.finish_run(&e, &run);
            }
            e.shells.send_modify(|s| {
                s.shift_remove(&id);
            });
        });
        Ok(result)
    }
}
