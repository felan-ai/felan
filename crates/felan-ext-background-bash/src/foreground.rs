use crate::{
    manager::{BackgroundBashManager, check, delay, parse_launch, quote},
    store::*,
};
use felan_runtime::*;
use serde_json::{Value, json};
use std::time::Duration;

fn literal(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}
pub(crate) fn runner(v: &Value) -> String {
    let q = |k| quote(text(v, k));
    format!(
        "#!/bin/sh\nset +e\njob_id={}\nprocess_token={}\ncommand_path={}\ncompletion_path={}\noutput_path={}\nmarker_path={}\nstarted_at={}\n{}",
        q("id"),
        q("processToken"),
        q("commandPath"),
        q("completionPath"),
        q("logPath"),
        quote(&format!("{}/runner-heartbeat", text(v, "jobDir"))),
        v["startedAt"],
        include_str!("scripts/runner.sh")
    )
}
pub(crate) fn launch(v: &Value) -> String {
    format!(
        "runner={}\ntoken={}\n{}",
        quote(text(v, "runnerPath")),
        quote(text(v, "processToken")),
        include_str!("scripts/launch.sh")
    )
}
pub(crate) enum Launch {
    Started(Value),
    Retry,
    Fallback,
}
pub(crate) struct Exit {
    pub info: Value,
    pub bytes: Option<Vec<u8>>,
    pub removed: bool,
}
impl Exit {
    fn new(info: Value) -> Self {
        Self {
            info,
            bytes: None,
            removed: false,
        }
    }
}
impl BackgroundBashManager {
    pub(crate) async fn fast_launch(&self, v: &Value) -> Result<Launch> {
        if self.git_bash() || text(v, "command").contains('\0') {
            return Ok(Launch::Fallback);
        }
        let id = text(v, "id");
        let dir = quote(text(v, "jobDir"));
        let notice = quote(&self.store.notices.join(id).to_string_lossy());
        let info = quote(text(v, "infoPath"));
        let record = felan_json::to_string_pretty(v);
        let prefix = format!(
            "{},\n  \"pid\": ",
            record.strip_suffix("\n}").expect("job object")
        );
        let script = format!(
            "command -v mkdir >/dev/null 2>&1 || exit 64\nmkdir -p {} || exit 1\nmkdir {dir} 2>/dev/null || {{ [ -e {dir} ] && exit 17; mkdir {dir} || exit 1; }}\nmkdir -p {} && : > {notice} || exit 1\nprintf '%s\\n' {} > {info} || exit 1\n: > {} || exit 1\nprintf '%s\\n' {} > {} || exit 1\nprintf '%s' {} > {} || exit 1\n{}\nrecord_tmp={}\nprintf '%s%s%s%s%s' {} \"$pid\" ',\n  \"processGroupId\": ' \"$process_group\" '\n}}\n' > \"$record_tmp\" && mv \"$record_tmp\" {info}",
            quote(&self.store.jobs.to_string_lossy()),
            quote(&self.store.notices.to_string_lossy()),
            literal(&record),
            quote(text(v, "logPath")),
            literal(text(v, "command")),
            quote(text(v, "commandPath")),
            literal(&runner(v)),
            quote(text(v, "runnerPath")),
            launch(v),
            quote(&format!("{}.launch.tmp", text(v, "infoPath"))),
            literal(&prefix)
        );
        if script.len() > 64 * 1024 {
            return Ok(Launch::Fallback);
        }
        let r = match self.shell(&script, Some(10000), None).await {
            Ok(r) => r,
            Err(e) => return Err(self.failed_detached(v, None, e).await),
        };
        let p = (!r.killed).then(|| parse_launch(&r.stdout)).flatten();
        if !r.killed && p.is_none() {
            match r.code {
                17 => return Ok(Launch::Retry),
                64 => return Ok(Launch::Fallback),
                _ => (),
            }
        }
        if r.killed || r.code != 0 || p.is_none() {
            let msg = if r.code == 0 && !r.killed {
                "Background runner did not report a process id"
            } else if !r.stderr.is_empty() {
                &r.stderr
            } else if !r.stdout.is_empty() {
                &r.stdout
            } else {
                "Background runner failed to launch"
            };
            return Err(self.failed_detached(v, p, Error::message(msg)).await);
        }
        let (pid, g) = p.unwrap();
        let mut info = v.clone();
        info["pid"] = json!(pid);
        info["processGroupId"] = json!(g.unwrap_or(pid));
        self.store.retention.mutation();
        Ok(Launch::Started(info))
    }
    fn git_bash(&self) -> bool {
        cfg!(windows) && self.store.rt.kind() == RuntimeKind::Host
    }
    pub(crate) async fn wait_foreground(
        &self,
        v: &Value,
        end: i64,
        signal: &CancellationToken,
    ) -> Result<Option<Exit>> {
        let id = text(v, "id");
        if self.git_bash() {
            let (v, t) = self.wait(id, Some(end), signal, true).await?;
            return Ok((!t).then(|| Exit::new(v)));
        }
        let mut failures = 0;
        loop {
            check(signal)?;
            let ms = (end - now()).clamp(0, 25000) as u64;
            if ms == 0 {
                return Ok(None);
            }
            let boundary = token();
            let limit = 20 + ((ms.div_ceil(1000) + 1) * 1000 - 200).div_ceil(30);
            let script = format!(
                "pid={}\nlimit={limit}\nboundary={boundary}\ndir={}\ncompletion={}\noutput={}\nnotice={}\n{}",
                v["pid"].as_u64().unwrap_or_default(),
                quote(text(v, "jobDir")),
                quote(text(v, "completionPath")),
                quote(text(v, "logPath")),
                quote(&self.store.notices.join(id).to_string_lossy()),
                include_str!("scripts/wait.sh")
            );
            let slice = signal.child_token();
            let opts = ShellOptions {
                shell_flavor: ShellFlavor::Posix,
                exec: ExecOptions {
                    cwd: Some(self.store.rt.cwd().into()),
                    signal: Some(slice.clone()),
                    timeout: Some(ms + 10000),
                    max_output_bytes: Some(256 * 1024),
                    ..Default::default()
                },
                ..Default::default()
            };
            let f = self.store.rt.shell(&script, &opts);
            tokio::pin!(f);
            let r = tokio::select! {r=&mut f=>r,_=tokio::time::sleep(Duration::from_millis(ms))=>{slice.cancel();f.await}};
            check(signal)?;
            let out = r
                .as_ref()
                .ok()
                .filter(|r| r.truncated != Some(true) && (r.code == 0 || r.killed))
                .map_or("", |r| r.stdout.as_str());
            if let Some(rest) = out.strip_prefix("done\n")
                && let Some((raw, log)) = rest.split_once(&format!("\n{boundary}\n"))
                && let Ok(status) = felan_json::parse(raw)
                && status["id"] == id
                && terminal(&status)
            {
                let mut info = v.clone();
                merge_status(&mut info, &status);
                for flag in ["removed", "kept", "large"] {
                    if let Some(log) = log.strip_suffix(&format!("\n{boundary}:{flag}\n")) {
                        return Ok(Some(Exit {
                            info,
                            bytes: (flag != "large").then(|| log.as_bytes().to_vec()),
                            removed: flag == "removed",
                        }));
                    }
                }
                let _l = self.store.lock(id).await;
                if self.store.read(id).await.is_err() {
                    return Ok(Some(Exit {
                        info,
                        bytes: Some(log.as_bytes().to_vec()),
                        removed: true,
                    }));
                }
            }
            if slice.is_cancelled() {
                continue;
            }
            match out {
                "running\n" => {
                    failures = 0;
                    continue;
                }
                "gone\n" => return Err(missing(id)),
                _ if out == "dead\n" || out.starts_with("done\n") => {
                    let v = self.info(id).await?;
                    if terminal(&v) {
                        return Ok(Some(Exit::new(v)));
                    }
                    failures = 0;
                    delay((end - now()).clamp(0, 500) as u64, signal).await?
                }
                _ => {
                    failures += 1;
                    if failures >= 10 {
                        return Err(Error::message(format!(
                            "Unable to wait for background process {id}"
                        )));
                    }
                    delay((end - now()).clamp(0, 100 * failures) as u64, signal).await?
                }
            }
        }
    }
}
