use crate::{launches::Launching, pty::Entry, store::*};
use felan_runtime::*;
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    path::Path,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{sync::RwLock, time::sleep};

pub(crate) fn quote(s: &str) -> String {
    let s = if cfg!(windows) {
        s.replace('\\', "/")
    } else {
        s.to_owned()
    };
    format!("'{}'", s.replace('\'', "'\\''"))
}
const UNATTACHED: &str =
    "Process is not attached to a live root session; its exit status is unavailable.";
pub struct BackgroundBashManager {
    pub(crate) store: Store,
    entries: Mutex<HashMap<String, Arc<Entry>>>,
    shutdown: RwLock<bool>,
}
pub(crate) async fn delay(ms: u64, signal: &CancellationToken) -> Result<()> {
    tokio::select! {_ = sleep(Duration::from_millis(ms))=>Ok(()),_ = signal.cancelled()=>Err(Error::message("aborted"))}
}
pub(crate) fn check(signal: &CancellationToken) -> Result<()> {
    if signal.is_cancelled() {
        Err(Error::message("Command cancelled"))
    } else {
        Ok(())
    }
}
impl BackgroundBashManager {
    pub fn new(rt: Arc<dyn AgentRuntime>) -> Self {
        Self {
            store: Store::new(rt),
            entries: Default::default(),
            shutdown: Default::default(),
        }
    }
    pub(crate) async fn shell(
        &self,
        cmd: &str,
        timeout: Option<u64>,
        max: Option<usize>,
    ) -> Result<ExecResult> {
        self.store
            .rt
            .shell(
                cmd,
                &ShellOptions {
                    shell_flavor: ShellFlavor::Posix,
                    exec: ExecOptions {
                        cwd: Some(self.store.rt.cwd().into()),
                        timeout,
                        max_output_bytes: max,
                        ..Default::default()
                    },
                    ..Default::default()
                },
            )
            .await
    }
    pub async fn runtime_available(&self) -> bool {
        inspect_background_bash_runtime(self.store.rt.as_ref())
            .await
            .is_ok()
    }
    pub(crate) async fn start(
        &self,
        cmd: &str,
        pty: bool,
        fg: bool,
        session: &str,
    ) -> Result<Value> {
        let _lifetime = if pty {
            let l = self.shutdown.read().await;
            if *l {
                return Err(Error::message(
                    "Background process coordinator is shut down",
                ));
            }
            Some(l)
        } else {
            None
        };
        for attempt in 0..5 {
            let v = self.store.prepare(cmd, pty, fg, (!pty).then_some(session));
            let id = text(&v, "id");
            let _l = self.store.lock(id).await;
            let launch = Launching::begin(self.store.jobs.join(id));
            if fg {
                match self.fast_launch(&v).await? {
                    crate::foreground::Launch::Started(v) => {
                        drop(_l);
                        self.store.retention.drain(self).await;
                        return Ok(v);
                    }
                    crate::foreground::Launch::Retry if attempt < 4 => continue,
                    crate::foreground::Launch::Retry => {
                        return Err(Error::message("Background runner failed to launch"));
                    }
                    crate::foreground::Launch::Fallback => (),
                }
            }
            if let Err(e) = self.store.create(&v).await {
                if attempt < 4 && e.code().as_deref() == Some("EEXIST") {
                    continue;
                }
                return Err(e);
            }
            drop(_l);
            let mut launched = None;
            let startup = match self.launch(&v, pty, &mut launched).await {
                Ok(v) => Ok(v),
                Err(error) if pty => {
                    if let Ok(e) = self.entry(id)
                        && self.stop_entry(id, "SIGKILL", &e).await.is_err()
                    {
                        return Err(Error::message(format!(
                            "Failed to clean up interactive startup {id}"
                        )));
                    }
                    let _l = self.store.lock(id).await;
                    self.store.mark(id,json!({"status":"failed","exitCode":null,"signal":null,"error":error.to_string()})).await?;
                    Err(error)
                }
                Err(error) => {
                    let _l = self.store.lock(id).await;
                    Err(self.failed_detached(&v, launched, error).await)
                }
            };
            drop(launch);
            self.store.retention.drain(self).await;
            return startup;
        }
        unreachable!()
    }
    async fn launch(
        &self,
        v: &Value,
        pty: bool,
        launched: &mut Option<(u32, Option<u32>)>,
    ) -> Result<Value> {
        let id = text(v, "id");
        let cmd = text(v, "command");
        let storage = self.store.storage();
        storage
            .write_file(Path::new(text(v, "logPath")), b"")
            .await?;
        storage
            .write_file(
                Path::new(text(v, "commandPath")),
                format!("{cmd}\n").as_bytes(),
            )
            .await?;
        let (pid, group) = if pty {
            let terminals = self.store.rt.terminals().ok_or_else(|| {
                Error::message("Interactive background processes require PTY support")
            })?;
            let p = terminals
                .start_shell(
                    cmd,
                    &TerminalOptions {
                        id: Some(id.into()),
                        process: ShellProcessOptions {
                            cwd: Some(self.store.rt.cwd().into()),
                            shell_flavor: ShellFlavor::Posix,
                            ..Default::default()
                        },
                    },
                )
                .await?;
            let pid = p.pid().unwrap_or(0);
            let e = Arc::new(Entry::new(p.clone()));
            self.entries.lock().unwrap().insert(id.into(), e.clone());
            let _l = self.store.lock(id).await;
            if let Err(err) = self.snapshot(id, &e).await {
                let stop = p.terminate(TerminationSignal::Term).await;
                let dispose = p.dispose().await;
                if stop.is_err() || dispose.is_err() {
                    return Err(Error::message(format!(
                        "Failed to clean up interactive startup {id}"
                    )));
                }
                self.entries.lock().unwrap().remove(id);
                return Err(err);
            }
            (pid, None)
        } else {
            let runner = crate::foreground::runner(v);
            storage
                .write_file(Path::new(text(v, "runnerPath")), runner.as_bytes())
                .await?;
            let launch = crate::foreground::launch(v);
            let r = self.shell(&launch, Some(10000), None).await?;
            if r.code != 0 || r.killed {
                return Err(Error::message(if !r.stderr.is_empty() {
                    r.stderr
                } else if !r.stdout.is_empty() {
                    r.stdout
                } else {
                    "Background runner failed to launch".into()
                }));
            }
            parse_launch(&r.stdout)
                .ok_or_else(|| Error::message("Background runner did not report a process id"))?
        };
        *launched = Some((pid, group));
        let _l = self.store.lock(id).await;
        self.persist_pid(id, pid, group).await
    }
    async fn persist_pid(&self, id: &str, pid: u32, group: Option<u32>) -> Result<Value> {
        let mut info = self.store.read(id).await?;
        info["pid"] = json!(pid);
        if let Some(pg) = group {
            info["processGroupId"] = json!(pg)
        }
        if !terminal(&info) {
            info["updatedAt"] = json!(now())
        }
        self.store.save(&info).await?;
        Ok(info)
    }
    pub(crate) async fn failed_detached(
        &self,
        v: &Value,
        launched: Option<(u32, Option<u32>)>,
        error: Error,
    ) -> Error {
        let id = text(v, "id");
        let mut patch = json!({"status":"failed"});
        if let Some((pid, group)) = launched {
            if self.clean_failed_launch(v, pid).await.is_err() {
                let _ = self.persist_pid(id, pid, group).await;
                return Error::message(format!(
                    "Failed to clean up background startup {id} (PID {pid})"
                ));
            }
            patch["pid"] = json!(pid)
        }
        patch["exitCode"] = Value::Null;
        patch["signal"] = Value::Null;
        patch["error"] = json!(error.to_string());
        match self.store.mark(id, patch).await {
            Err(e) if e.to_string() != missing(id).to_string() => e,
            _ => Error::message(format!("Failed to start background bash process: {error}")),
        }
    }
    pub(crate) async fn clean_failed_launch(&self, v: &Value, pid: u32) -> Result<()> {
        let end = now() + 5000;
        loop {
            if let Some(pg) = self.inspect_process(v, pid).await? {
                let target = if pg == pid { -(pid as i64) } else { pid as i64 };
                let r = self
                    .shell(&format!("kill -KILL {target}"), None, None)
                    .await?;
                if r.code != 0 && self.alive(pid).await? {
                    return Err(Error::message(format!(
                        "Unable to stop background startup {} (PID {pid})",
                        text(v, "id")
                    )));
                }
                break;
            }
            if !self.alive(pid).await? {
                return Ok(());
            }
            if now() >= end {
                return Err(Error::message(format!(
                    "Unable to verify background startup {} (PID {pid})",
                    text(v, "id")
                )));
            }
            sleep(Duration::from_millis(50)).await
        }
        let end = now() + 5000;
        while self.alive(pid).await? {
            if now() >= end {
                return Err(Error::message(format!(
                    "Background startup process {} (PID {pid}) did not exit",
                    text(v, "id")
                )));
            }
            sleep(Duration::from_millis(50)).await;
        }
        Ok(())
    }
    pub(crate) fn entry(&self, id: &str) -> Result<Arc<Entry>> {
        let mut entries = self.entries.lock().unwrap();
        if let Some(e) = entries.get(id) {
            return Ok(e.clone());
        }
        let p = self
            .store
            .rt
            .terminals()
            .and_then(|t| t.attach(id))
            .ok_or_else(|| {
                Error::message(format!("Interactive background process not found: {id}"))
            })?;
        let e = Arc::new(Entry::new(p));
        entries.insert(id.into(), e.clone());
        Ok(e)
    }
    pub(crate) async fn shutdown(&self) -> Result<()> {
        let mut closed = self.shutdown.write().await;
        if *closed {
            return Ok(());
        }
        *closed = true;
        let ids: Vec<_> = self.entries.lock().unwrap().keys().cloned().collect();
        let mut failed = false;
        for id in ids {
            if self
                .store
                .rt
                .terminals()
                .and_then(|t| t.attach(&id))
                .is_none()
            {
                let e = self.entry(&id)?;
                let p = e.process.clone();
                failed |= self.stop(&id, "SIGTERM").await.is_err();
                failed |= p.dispose().await.is_err()
            }
            self.entries.lock().unwrap().remove(&id);
        }
        if failed {
            Err(Error::message(
                "Failed to shut down interactive background processes",
            ))
        } else {
            Ok(())
        }
    }
    async fn inspect_process(&self, v: &Value, pid: u32) -> Result<Option<u32>> {
        if pid == 0 {
            return Ok(None);
        }
        let r = self
            .shell(
                &format!(
                    "ps -o pgid= -o command= -p '{pid}' 2>/dev/null || ps -l -p '{pid}' 2>/dev/null"
                ),
                None,
                None,
            )
            .await?;
        if r.code != 0 {
            return Ok(None);
        }
        let Some((pg, cmd)) = inspection(&r.stdout) else {
            return Ok(None);
        };
        let runner = text(v, "runnerPath").replace('\\', "/");
        let cmd = cmd.replace('\\', "/");
        let path = cmd.contains(&runner)
            || (runner.as_bytes().get(1..3) == Some(b":/")
                && runner.as_bytes()[0].is_ascii_alphabetic()
                && cmd.contains(&format!("/{}{}", runner[..1].to_lowercase(), &runner[2..])));
        let token = text(v, "processToken");
        let mut ok = path && (token.is_empty() || cmd.contains(token));
        if !ok && token.is_empty() {
            ok = cmd.contains("PI_BG_INFO_PATH") && cmd.contains("PI_BG_COMMAND")
        };
        if !ok
            && !token.is_empty()
            && pg == pid
            && v["processGroupId"].as_u64().unwrap_or(pid as u64) == pid as u64
            && matches!(
                cmd.rsplit('/').next().unwrap_or("").to_lowercase().as_str(),
                "sh" | "bash" | "sh.exe" | "bash.exe"
            )
            && let Ok(b) = self
                .store
                .storage()
                .read_file(
                    &Path::new(text(v, "jobDir")).join("runner-heartbeat"),
                    &Default::default(),
                )
                .await
        {
            let s = String::from_utf8_lossy(&b);
            let mut l = s.trim().lines();
            ok = l.next() == Some(text(v, "id"))
                && l.next() == Some(token)
                && l.next() == Some(pid.to_string().as_str())
                && l.next()
                    .and_then(|s| s.parse::<i64>().ok())
                    .is_some_and(|t| (now() / 1000).abs_diff(t) <= 3)
        }
        Ok(ok.then_some(pg))
    }
    async fn alive(&self, pid: u32) -> Result<bool> {
        Ok(self
            .shell(&format!("kill -0 '{pid}' 2>/dev/null"), None, None)
            .await?
            .code
            == 0)
    }
    pub async fn get(&self, id: &str) -> Result<Value> {
        Ok(job(&self.info(id).await?))
    }
    pub(crate) async fn info(&self, id: &str) -> Result<Value> {
        let v = {
            let _l = self.store.lock(id).await;
            self.get_locked(id).await
        };
        self.store.retention.drain(self).await;
        v
    }
    pub async fn inspect(&self, id: &str) -> Result<(Value, bool)> {
        let l = self.store.lock(id).await;
        let v = self.store.read(id).await?;
        if !Launching::pending(&self.store.jobs.join(id))
            && v["status"] == "running"
            && v["executionMode"] == "detached"
            && let Some(p) = pid(&v)
            && self.inspect_process(&v, p).await?.is_some()
        {
            return Ok((job(&v), true));
        }
        drop(l);
        Ok((job(&self.info(id).await?), false))
    }
    pub async fn list(&self, status: &str) -> Result<Vec<Value>> {
        let mut all = vec![];
        for id in self.store.list(&self.store.jobs, true).await? {
            match self.info(&id).await {
                Ok(v)
                    if v.get("foreground").is_none()
                        && (status == "all" || v["status"] == status) =>
                {
                    all.push(v)
                }
                Ok(_) => (),
                Err(e) if e.to_string() == missing(&id).to_string() => (),
                Err(e) => return Err(e),
            }
        }
        all.sort_by_key(|v| {
            (
                v["status"] != "running",
                std::cmp::Reverse(v["startedAt"].as_i64()),
            )
        });
        Ok(all.iter().map(job).collect())
    }
    async fn get_locked(&self, id: &str) -> Result<Value> {
        let v = self.store.read(id).await?;
        if Launching::pending(&self.store.jobs.join(id)) {
            return Ok(v);
        }
        if v["executionMode"] != "attached"
            && let Ok(e) = self.entry(id)
        {
            self.snapshot(id, &e).await?;
            return self.store.read(id).await;
        }
        if terminal(&v) {
            return Ok(v);
        }
        let attached = v["executionMode"] == "attached";
        let start = if attached {
            v["promotedAt"].as_i64()
        } else {
            None
        }
        .or(v["startedAt"].as_i64())
        .unwrap_or_default();
        if now().saturating_sub(start) <= 5000 {
            return Ok(v);
        }
        let error = if attached {
            UNATTACHED
        } else if v["executionMode"] == "pty" {
            "Interactive process is not attached to this root session; its exit status is unavailable."
        } else if let Some(pid) = pid(&v) {
            if self.inspect_process(&v, pid).await?.is_some() {
                return Ok(v);
            }
            "Process is no longer alive and no terminal status was written."
        } else {
            "No process id was recorded and no terminal status was written."
        };
        self.store
            .mark(
                id,
                json!({"status":"unknown","exitCode":null,"signal":null,"error":error}),
            )
            .await
    }
    pub async fn stop(&self, id: &str, sig: &str) -> Result<Value> {
        let v = self.stop_locked(id, sig).await;
        self.store.retention.drain(self).await;
        v
    }
    async fn stop_entry(&self, id: &str, sig: &str, e: &Arc<Entry>) -> Result<Value> {
        e.stop(if sig == "SIGKILL" {
            TerminationSignal::Kill
        } else {
            TerminationSignal::Term
        })
        .await?;
        let _l = self.store.lock(id).await;
        self.snapshot(id, e).await?;
        self.store.read(id).await
    }
    async fn stop_locked(&self, id: &str, sig: &str) -> Result<Value> {
        if !matches!(sig, "SIGTERM" | "SIGKILL") {
            return Err(Error::message("Invalid process signal."));
        }
        if !valid_id(id) {
            return Err(missing(id));
        }
        Launching::wait(&self.store.jobs.join(id)).await;
        let owned = self.entries.lock().unwrap().get(id).cloned();
        if let Some(e) = owned {
            return self.stop_entry(id, sig, &e).await;
        }
        let _l = self.store.lock(id).await;
        let v = self.store.read(id).await?;
        if v["executionMode"] == "attached" {
            return self
                .store
                .mark(
                    id,
                    json!({"status":"unknown","exitCode":null,"signal":null,"error":UNATTACHED}),
                )
                .await;
        }
        if v["executionMode"] == "pty"
            && let Ok(e) = self.entry(id)
        {
            drop(_l);
            return self.stop_entry(id, sig, &e).await;
        }
        let v = self.get_locked(id).await?;
        if terminal(&v) {
            return Ok(v);
        }
        let Some(pid) = pid(&v) else {
            return self.store.mark(id,json!({"status":"unknown","exitCode":null,"signal":null,"error":"No process id was recorded."})).await;
        };
        let end = now() + 5000;
        let pg = loop {
            let v = self.store.read(id).await?;
            if terminal(&v) {
                return Ok(v);
            }
            if let Some(g) = self.inspect_process(&v, pid).await? {
                break g;
            }
            if now() >= end {
                return self.store.mark(id,json!({"status":"unknown","exitCode":null,"signal":null,"error":"Process is no longer alive."})).await;
            }
            sleep(Duration::from_millis(50)).await
        };
        let target = if pg == pid { -(pid as i64) } else { pid as i64 };
        let mut r = self
            .shell(&format!("kill -{} {target}", &sig[3..]), None, None)
            .await?;
        if r.code != 0 && pg == pid {
            r = self
                .shell(&format!("kill -{} {pid}", &sig[3..]), None, None)
                .await?
        }
        if r.code != 0 {
            return Err(Error::message(if r.stderr.is_empty() {
                format!("Unable to send {sig} to background process {id}")
            } else {
                r.stderr
            }));
        }
        let end = now() + 5000;
        while self.alive(pid).await? {
            if now() >= end {
                return Err(Error::message(format!(
                    "Background process {id} did not exit after 5 seconds; it is still running."
                )));
            }
            sleep(Duration::from_millis(50)).await
        }
        self.store
            .mark(
                id,
                json!({"status":"killed","pid":pid,"exitCode":null,"signal":sig}),
            )
            .await
    }
    pub(crate) async fn wait(
        &self,
        id: &str,
        deadline: Option<i64>,
        signal: &CancellationToken,
        foreground: bool,
    ) -> Result<(Value, bool)> {
        let mut polls = 0;
        loop {
            check(signal)?;
            let v = if foreground && polls % 64 != 63 {
                let _l = self.store.lock(id).await;
                self.store.read(id).await?
            } else {
                self.info(id).await?
            };
            if terminal(&v) {
                return Ok((v, false));
            }
            let ms = if foreground && polls < 20 {
                10
            } else if foreground {
                30
            } else {
                500
            };
            polls += 1;
            let remain = deadline.map_or(ms, |end| (end - now()).clamp(0, ms));
            if remain == 0 {
                return Ok((v, true));
            }
            delay(remain as u64, signal).await?
        }
    }
    pub(crate) async fn bytes(&self, path: &str, max: usize) -> Result<Vec<u8>> {
        match self
            .store
            .storage()
            .read_file(
                Path::new(path),
                &FileReadOptions {
                    max_bytes: Some(max),
                },
            )
            .await
        {
            Ok(b) => return Ok(b),
            Err(e) if !e.to_string().contains("exceeds maximum size of") => return Err(e),
            _ => {}
        }
        let r = self
            .shell(
                &format!("tail -c {} -- {}", max + 4, quote(path)),
                Some(5000),
                Some(max + 4),
            )
            .await?;
        if r.killed {
            return Err(Error::message(
                "Reading process log timed out or was terminated",
            ));
        }
        if r.code != 0 {
            return Err(Error::message(if r.stderr.trim().is_empty() {
                format!("Unable to read process log (exit {})", r.code)
            } else {
                r.stderr.trim().into()
            }));
        }
        if r.truncated == Some(true) {
            return Err(Error::message("Process log tail exceeded its read bound"));
        }
        Ok(r.stdout.into_bytes())
    }
    pub async fn tail(&self, id: &str, lines: usize) -> Result<String> {
        let v = self.info(id).await?;
        let path = text(&v, "logPath");
        let bytes = match self.bytes(path, 128 * 1024).await {
            Ok(b) => b,
            Err(e) if matches!(e.code().as_deref(), Some("ENOENT" | "ENOTDIR")) => {
                return Ok("(log file not found)".into());
            }
            Err(e) => return Err(e),
        };
        if bytes.is_empty() {
            return Ok("(log is empty)".into());
        }
        let mut start = bytes.len().saturating_sub(128 * 1024);
        let truncated = start > 0;
        while bytes.get(start).is_some_and(|b| b & 0xc0 == 0x80) {
            start += 1
        }
        let s = String::from_utf8_lossy(&bytes[start..]);
        let s = trim_newline(&s).replace("\r\n", "\n");
        let mut l: Vec<_> = s.split('\n').collect();
        if truncated && l.len() > 1 {
            l.remove(0);
        }
        let lines = lines.max(1);
        let cut = l.len().saturating_sub(lines);
        let tail = l[cut..].join("\n");
        Ok(if truncated || cut > 0 {
            format!("[Showing last {lines} log lines. Full output: {path}]\n{tail}")
        } else {
            tail
        })
    }
}
fn pid(v: &Value) -> Option<u32> {
    v["pid"]
        .as_u64()
        .and_then(|n| u32::try_from(n).ok())
        .filter(|n| *n > 0)
}
pub(crate) fn parse_launch(s: &str) -> Option<(u32, Option<u32>)> {
    let l = s.trim().lines().last()?;
    let mut f = l.split(':');
    let tag = f.next()?;
    let p = f.next()?.parse::<u32>().ok().filter(|x| *x > 0)?;
    let group = match tag {
        "group" => Some(f.next()?.parse::<u32>().ok().filter(|x| *x > 0)?),
        "pid" => None,
        _ => return None,
    };
    f.next().is_none().then_some((p, group))
}
fn inspection(s: &str) -> Option<(u32, String)> {
    let mut l = s.lines().map(str::trim).filter(|s| !s.is_empty());
    let first = l.next()?;
    if let Some((g, c)) = first.split_once(char::is_whitespace)
        && let Ok(g) = g.parse::<u32>()
        && g > 0
    {
        return Some((g, c.trim().into()));
    }
    for line in l {
        let v: Vec<_> = line.split_whitespace().collect();
        if v.len() >= 8
            && v[0].parse::<u32>().is_ok()
            && let Ok(g) = v[2].parse::<u32>()
            && g > 0
        {
            return Some((g, v[7..].join(" ")));
        }
    }
    None
}
pub(crate) fn trim_newline(s: &str) -> &str {
    let s = s.strip_prefix('\u{feff}').unwrap_or(s);
    s.strip_suffix("\r\n")
        .or_else(|| s.strip_suffix('\n'))
        .unwrap_or(s)
}

pub async fn inspect_background_bash_runtime(
    rt: &dyn AgentRuntime,
) -> std::result::Result<(), String> {
    if rt.processes().is_none() {
        return Err("Runtime does not support in-process shell processes".into());
    }
    let script = "missing=\nfor name in sh nohup ps tr kill date cat mv sleep tail; do\n  command -v \"$name\" >/dev/null 2>&1 || missing=\"$missing $name\"\ndone\nif [ -n \"$missing\" ]; then\n  printf 'missing required commands:%s\\n' \"$missing\" >&2\n  exit 1\nfi";
    let reason = match rt
        .shell(
            script,
            &ShellOptions {
                shell_flavor: ShellFlavor::Posix,
                exec: ExecOptions {
                    timeout: Some(5000),
                    cwd: Some(rt.cwd().into()),
                    ..Default::default()
                },
                ..Default::default()
            },
        )
        .await
    {
        Ok(r) if r.killed => return Err("POSIX runtime probe timed out or was terminated".into()),
        Ok(r) if r.code == 0 => return Ok(()),
        Ok(r) if !r.stderr.is_empty() => r.stderr,
        Ok(r) if !r.stdout.is_empty() => r.stdout,
        Ok(r) => format!("POSIX runtime probe exited with code {}", r.code),
        Err(e) => e.to_string(),
    };
    static ANSI: std::sync::LazyLock<regex::Regex> =
        std::sync::LazyLock::new(|| regex::Regex::new(r"\x1b\[[0-?]*[ -/]*[@-~]").unwrap());
    let s = ANSI
        .replace_all(&reason, "")
        .replace(|c: char| c <= '\u{1f}' || c == '\u{7f}', " ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let units = s.encode_utf16().take(500).collect::<Vec<_>>();
    Err(if units.is_empty() {
        "POSIX runtime probe failed".into()
    } else {
        String::from_utf16_lossy(&units)
    })
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    #[tokio::test]
    async fn store_instances_serialize_terminal_updates_and_acknowledgements() {
        let dir = tempfile::Builder::new()
            .prefix("felan-bash-store-")
            .tempdir_in("/tmp")
            .unwrap();
        let rt = Arc::new(
            HostAgentRuntime::new(
                dir.path(),
                HostAgentRuntimeOptions::new(dir.path(), dir.path()),
            )
            .unwrap(),
        );
        let a = BackgroundBashManager::new(rt.clone());
        let b = BackgroundBashManager::new(rt);
        let expected = felan_json::parse(include_str!("../tests/store-outcomes.json")).unwrap();
        for (i, status) in ["completed", "failed", "killed", "unknown"]
            .into_iter()
            .enumerate()
        {
            let v = a.store.prepare("exit 7", true, false, Some("owner"));
            a.store.create(&v).await.unwrap();
            let id = text(&v, "id");
            let (first, second) = tokio::join!(biased;async{let _l=a.store.lock(id).await;a.store.mark(id,json!({"status":status})).await.unwrap()},async{let _l=b.store.lock(id).await;b.store.mark(id,json!({"status":"failed","exitCode":9})).await.unwrap()});
            let bytes = std::fs::read(text(&v, "completionPath")).unwrap();
            let enriched = {
                let _l = b.store.lock(id).await;
                b.persist_pid(id, 1234, Some(1234)).await.unwrap()
            };
            let promoted = a.store.promote(id).await.unwrap();
            let wrong = a.store.settle(id, "foreign").await.unwrap();
            let settled = b.store.settle(id, "owner").await.unwrap();
            let twice = a.store.settle(id, "owner").await.unwrap();
            let actual = json!({"first":first["status"],"second":second["status"],"unchanged":job(&first)["status"]==job(&second)["status"],"pid":enriched["pid"],"group":enriched["processGroupId"],"time":enriched["updatedAt"]==first["updatedAt"]&&enriched["completedAt"]==first["completedAt"],"promoted":promoted.get("promotedAt").is_some(),"completionUnchanged":std::fs::read(text(&v,"completionPath")).unwrap()==bytes,"wrong":wrong,"settled":settled,"twice":twice});
            assert_eq!(actual, expected[i]);
        }
    }
}
