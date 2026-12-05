use crate::{
    manager::{BackgroundBashManager, trim_newline},
    store::*,
};
use felan_runtime::{CancellationToken, Error, Result};
use regex::Regex;
use serde_json::{Value, json};
use std::sync::LazyLock;
use time::{OffsetDateTime, macros::format_description};

const SPACE: &str =
    r"\u0009-\u000d\u0020\u00a0\u1680\u2000-\u200a\u2028\u2029\u202f\u205f\u3000\ufeff";
pub(crate) fn js_trim(s: &str) -> &str {
    s.trim_matches(|c: char| c == '\u{feff}' || (c.is_whitespace() && c != '\u{85}'))
}
pub fn normalize_background_command(command: &str) -> Option<String> {
    static PATTERNS: LazyLock<(Regex, Regex)> = LazyLock::new(|| {
        let value =
            format!(r#"(?:"(?:\\[^\r\n\u2028\u2029]|[^"])*"|'(?:'\\''|[^'])*'|[^{SPACE};]+)"#);
        let export = Regex::new(&format!(
            r"^[{SPACE}]*export[{SPACE}]+RTK_DB_PATH={value}[{SPACE}]*;[{SPACE}]*((?s:.+))$"
        ))
        .unwrap();
        let rtk = Regex::new(&format!(
            r"^((?:[A-Za-z_][A-Za-z0-9_]*={value}[{SPACE}]+)*)rtk[{SPACE}]+((?s:.+))$"
        ))
        .unwrap();
        (export, rtk)
    });
    let export = PATTERNS.0.captures(command)?;
    let c = PATTERNS.1.captures(&export[1])?;
    let s = format!("{}{}", &c[1], &c[2]);
    let s = js_trim(&s);
    (!s.is_empty()).then(|| s.to_owned())
}
pub(crate) fn result(text: impl Into<String>, details: Value) -> Value {
    json!({"content":[{"type":"text","text":text.into()}],"details":details})
}
fn display(v: &Value) -> String {
    match v {
        Value::Null => "-".into(),
        Value::String(s) => s.clone(),
        _ => felan_json::to_string(v),
    }
}
fn date(v: &Value) -> String {
    v.as_i64()
        .filter(|n| *n != 0)
        .and_then(|n| OffsetDateTime::from_unix_timestamp_nanos(n as i128 * 1_000_000).ok())
        .and_then(|d| {
            d.format(format_description!(
                "[year]-[month]-[day]T[hour]:[minute]:[second].[subsecond digits:3]Z"
            ))
            .ok()
        })
        .unwrap_or_else(|| "-".into())
}
pub(crate) fn details(v: &Value) -> String {
    let t = v["completedAt"].as_i64().unwrap_or_else(now);
    let secs = (t
        .saturating_sub(v["startedAt"].as_i64().unwrap_or(0))
        .saturating_add(500)
        / 1000)
        .max(0);
    let dur = if secs < 60 {
        format!("{secs}s")
    } else {
        format!("{}m{}s", secs / 60, secs % 60)
    };
    format!(
        "ID: {}\nStatus: {}\nPID: {}\nExit code: {}\nSignal: {}\nError: {}\nStarted: {}\nCompleted: {}\nDuration: {dur}\nLog: {}\nInfo: {}\nProcess dir: {}\nCommand: {}",
        text(v, "id"),
        text(v, "status"),
        display(&v["pid"]),
        display(&v["exitCode"]),
        display(&v["signal"]),
        display(&v["error"]),
        date(&v["startedAt"]),
        date(&v["completedAt"]),
        text(v, "logPath"),
        text(v, "infoPath"),
        text(v, "jobDir"),
        text(v, "command")
    )
}
pub(crate) fn started(v: &Value, original: Option<&str>, pty: bool) -> Value {
    let id = text(v, "id");
    let info = details(v);
    let notice = if original.is_some() {
        "\n\nRTK rewrite was removed for this background process so output streams directly to the log file."
    } else {
        ""
    };
    let mut d = json!({"background":true});
    copy(
        &mut d,
        v,
        &[
            "id",
            "status",
            "logPath",
            "infoPath",
            "jobDir",
            "command",
            "cwd",
            "startedAt",
            "pid",
        ],
    );
    if let Some(cmd) = original {
        d["originalCommand"] = json!(cmd);
        d["rtkRewriteRemoved"] = json!(true)
    }
    if pty {
        d["tty"] = json!(true)
    }
    result(
        format!(
            "Started background process.\n\n{info}\n\nCompletion will be delivered automatically. Use list_background_bash to see processes, read_background_bash with id \"{id}\" to inspect output, wait_background_bash when the current task must block, or stop_background_bash to stop it.{notice}"
        ),
        d,
    )
}
pub(crate) fn wait_result(v: &Value, timed: bool) -> Value {
    result(
        format!(
            "{}\n\n{}\n\nUse read_background_bash with id \"{}\" to inspect output.",
            if timed {
                "Background process is still running."
            } else {
                "Background process finished."
            },
            details(v),
            text(v, "id")
        ),
        json!({"job":job(v),"timedOut":timed}),
    )
}
pub(crate) fn fg_text(v: &Value, output: &str) -> String {
    let exit = if !v["exitCode"].is_null() {
        display(&v["exitCode"])
    } else {
        display(&v["signal"])
    };
    format!(
        "Exit: {exit}\n\n{}",
        if output.is_empty() {
            "(no output)"
        } else {
            output
        }
    )
}
fn decode_tail(bytes: &[u8]) -> (String, bool) {
    let mut begin = 0;
    while begin < 4 && bytes.get(begin).is_some_and(|b| b & 0xc0 == 0x80) {
        begin += 1
    }
    let s = String::from_utf8_lossy(&bytes[begin..]);
    let s = trim_newline(&s);
    let lines: Vec<_> = s.rsplitn(2001, '\n').collect();
    let cut = lines.len() > 2000;
    let tail = lines[..lines.len().min(2000)]
        .iter()
        .rev()
        .copied()
        .collect::<Vec<_>>()
        .join("\n");
    let start = tail.ceil_char_boundary(tail.len().saturating_sub(50 * 1024));
    (
        tail[start..].into(),
        cut || start > 0 || bytes.len() > 100 * 1024,
    )
}
pub(crate) enum Foreground {
    Done(Value),
    Promoted(Value),
}
impl BackgroundBashManager {
    pub(crate) async fn foreground(
        &self,
        cmd: &str,
        timeout: f64,
        session: &str,
        signal: &CancellationToken,
    ) -> Result<Foreground> {
        let v = self.start(cmd, false, true, session).await?;
        let id = text(&v, "id");
        let run = async {
            let (v, bytes, removed) =
                match self.wait_foreground(&v, deadline(timeout), signal).await? {
                    Some(exit) => (exit.info, exit.bytes, exit.removed),
                    None => {
                        let v = self.store.promote(id).await?;
                        if !terminal(&v) {
                            return Ok(Foreground::Promoted(v));
                        }
                        (v, None, false)
                    }
                };
            let path = text(&v, "logPath");
            let bytes = match bytes {
                Some(b) => b,
                None => self.bytes(path, 100 * 1024).await?,
            };
            let (out, truncated) = decode_tail(&bytes);
            let mut message = fg_text(&v, &out);
            let mut d = json!({"background":false});
            for k in ["exitCode", "signal"] {
                if !v[k].is_null() {
                    d[k] = v[k].clone()
                }
            }
            d["truncated"] = json!(truncated);
            if truncated {
                self.store.settle(id, session).await?;
                d["fullOutputPath"] = json!(path);
                message.push_str(&format!(
                    "\n\n[Output truncated to the last 2000 lines / 50 KB. Full output: {path}]"
                ))
            } else if !removed {
                self.store.remove(id).await?
            }
            Ok(Foreground::Done(result(message, d)))
        }
        .await;
        if run.is_err() {
            let clean = async {
                if self.stop(id, "SIGTERM").await.is_err()
                    && self.stop(id, "SIGKILL").await.is_err()
                {
                    self.store.promote(id).await?;
                    return Err(Error::message("Command and process cleanup failed"));
                }
                self.store.remove(id).await
            }
            .await;
            if signal.is_cancelled() {
                return Err(Error::message("Command cancelled"));
            }
            clean.map_err(|_| Error::message("Command and process cleanup failed"))?
        }
        run
    }
    pub(crate) async fn query(&self, args: &Value) -> Result<Page> {
        let limit = args
            .get("limit")
            .map_or(Some(10), Value::as_u64)
            .filter(|n| (1..=100).contains(n))
            .ok_or_else(|| Error::message("Process query limit must be between 1 and 100."))?
            as usize;
        let cursor = args["cursor"].as_str();
        if args.get("cursor").is_some() && !cursor.is_some_and(valid_id) {
            return Err(Error::message("Invalid process query cursor."));
        }
        let status = text(args, "status");
        if args.get("status").is_some()
            && !matches!(
                status,
                "all" | "running" | "completed" | "failed" | "killed" | "unknown"
            )
        {
            return Err(Error::message("Invalid process query status."));
        }
        if args.get("search").is_some()
            && !args["search"]
                .as_str()
                .is_some_and(|s| s.encode_utf16().count() <= 256)
        {
            return Err(Error::message(
                "Process search must be at most 256 characters.",
            ));
        }
        let search = js_trim(text(args, "search")).to_lowercase();
        let ids = self.store.list(&self.store.jobs, true).await?;
        let candidates: Vec<_> = ids
            .iter()
            .filter(|id| cursor.is_none_or(|c| id.as_str() < c))
            .collect();
        let mut jobs = vec![];
        let mut scanned = 0;
        for id in candidates.iter().take(100) {
            scanned += 1;
            match self.info(id).await {
                Ok(v)
                    if v.get("foreground").is_none()
                        && (status.is_empty() || status == "all" || v["status"] == status)
                        && (search.is_empty()
                            || format!("{id}\n{}", text(&v, "command"))
                                .to_lowercase()
                                .contains(&search)) =>
                {
                    jobs.push(v)
                }
                Ok(_) => (),
                Err(e) if e.to_string() == missing(id).to_string() => (),
                Err(e) => return Err(e),
            }
            if jobs.len() == limit {
                break;
            }
        }
        let cursor = (scanned < candidates.len()).then(|| candidates[scanned - 1].to_string());
        Ok(Page {
            jobs,
            scanned,
            cursor,
        })
    }
}
pub(crate) fn deadline(seconds: f64) -> i64 {
    now().saturating_add((seconds.max(0.) * 1000.).ceil() as i64)
}
pub(crate) struct Page {
    pub jobs: Vec<Value>,
    pub scanned: usize,
    pub cursor: Option<String>,
}
pub(crate) fn clip(s: &str, maximum: usize) -> &str {
    let mut n = 2;
    for (i, c) in s.char_indices() {
        n += match c {
            '"' | '\\' | '\u{8}' | '\t' | '\n' | '\u{c}' | '\r' => 2,
            c if c < ' ' => 6,
            c => c.len_utf8(),
        };
        if n > maximum {
            return &s[..i];
        }
    }
    s
}
impl Page {
    pub fn result(&self) -> Result<Value> {
        let budget = 512.min(8000 / self.jobs.len().max(1));
        let mut clipped = false;
        let mut jobs = vec![];
        let mut rows = vec![];
        static WS: LazyLock<Regex> = LazyLock::new(|| Regex::new(&format!("[{SPACE}]+")).unwrap());
        for v in &self.jobs {
            let cmd = text(v, "command");
            let command = clip(cmd, budget);
            let c = cmd != command;
            clipped |= c;
            let id = text(v, "id");
            let state = text(v, "status");
            let mut s = select(
                v,
                &[
                    "status",
                    "updatedAt",
                    "pid",
                    "exitCode",
                    "signal",
                    "completedAt",
                ],
            );
            if let Some(sig) = s["signal"].as_str() {
                s["signal"] = json!(clip(sig, 34))
            }
            rows.push(format!(
                "{id}  {state}  pid={}  exit={}\n  {}{}",
                display(&s["pid"]),
                if s["exitCode"].is_null() {
                    display(&s["signal"])
                } else {
                    display(&s["exitCode"])
                },
                WS.replace_all(command, " "),
                if c { "… [command clipped]" } else { "" }
            ));
            jobs.push(json!({"meta":{"id":id,"command":command,"startedAt":v["startedAt"]},"status":s,"commandTruncated":c}))
        }
        let rows = rows.join("\n\n");
        let summary = clip(&rows, 16 * 1024);
        clipped |= rows != summary;
        let mut msg = format!(
            "{}\n\nShowing {} processes; scanned {} records.",
            if summary.is_empty() {
                "No matching background processes in this page."
            } else {
                summary
            },
            jobs.len(),
            self.scanned
        );
        let mut d = json!({"jobs":jobs,"hasMore":self.cursor.is_some()});
        if let Some(c) = &self.cursor {
            msg.push_str(&format!(
                "\nMore history available. Continue with cursor: {c}"
            ));
            d["nextCursor"] = json!(c)
        }
        if clipped {
            msg.push_str("\nOutput clipped. Use read_background_bash with an ID for logs; full commands remain in stored job records.")
        }
        d["scanned"] = json!(self.scanned);
        d["truncated"] = json!(clipped);
        let out = result(msg, d);
        if felan_json::to_string(&out).len() > 64 * 1024 {
            return Err(Error::message("Process list exceeded its response budget."));
        }
        Ok(out)
    }
}
