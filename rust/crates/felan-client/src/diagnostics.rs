use std::sync::LazyLock;

use felan_protocol::Operation;
use regex::Regex;

use crate::reducer::RecoveryCause;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AttachTrigger {
    Attach,
    Retry,
    Recovery,
    Reconnect,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum BlockedReason {
    RecoveryLimit {
        cause: Option<RecoveryCause>,
    },
    AttachFailed {
        outcome: String,
        code: Option<String>,
        message: Option<String>,
    },
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ClientDiagnostic {
    ConnectionReady {
        daemon_version: String,
        instance_id: String,
    },
    ConnectionFailed {
        error: String,
    },
    ConnectionLost {
        reason: String,
        error: Option<String>,
    },
    Attached {
        session: String,
        trigger: AttachTrigger,
        duration_ms: u64,
        result: AttachDiagnostic,
    },
    Recovering {
        session: String,
        cause: RecoveryCause,
        attempts: u8,
        op: Option<Operation>,
        error: Option<String>,
    },
    Blocked {
        session: String,
        attempts: u8,
        reason: BlockedReason,
        error: Option<String>,
    },
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum AttachDiagnostic {
    Accepted {
        revision: u64,
        snapshot_bytes: usize,
        counts: [usize; 7],
    },
    Failed(BlockedReason),
}

pub fn describe_blocked(reason: &BlockedReason) -> String {
    match reason {
        BlockedReason::RecoveryLimit { cause } => {
            let description = match cause {
                Some(RecoveryCause::RevisionGap) => "missed session updates",
                Some(RecoveryCause::StreamMismatch) => {
                    "streamed text arrived for an unexpected message"
                }
                Some(RecoveryCause::StreamGap) => "a gap in streamed text",
                Some(RecoveryCause::StreamLimit) => "streamed text exceeded client limits",
                Some(RecoveryCause::PresentationConflict) => "an out-of-order presentation update",
                Some(RecoveryCause::StateSizeLimit) => "session state larger than 12 MiB",
                Some(RecoveryCause::BufferOverflow) => "too many updates arrived during recovery",
                Some(RecoveryCause::StaleSnapshot) => {
                    "the snapshot was older than updates already received"
                }
                Some(RecoveryCause::DaemonResync) => "the daemon asked the client to resynchronize",
                Some(RecoveryCause::InvalidUpdate) => "an invalid session update",
                None => return "resynchronized 3 times in a row".into(),
            };
            format!("resynchronized 3 times in a row; last cause: {description}")
        }
        BlockedReason::AttachFailed {
            outcome,
            code,
            message,
        } => {
            let prefix = match outcome.as_str() {
                "rejected" => "re-attach rejected",
                "indeterminate" => "re-attach got no answer",
                _ => "re-attach failed",
            };
            let detail = code
                .iter()
                .chain(message)
                .filter(|s| !s.is_empty())
                .map(String::as_str)
                .collect::<Vec<_>>()
                .join(": ");
            if detail.is_empty() {
                prefix.into()
            } else {
                format!("{prefix}: {detail}")
            }
        }
    }
}

pub fn diagnostic_text(text: &str) -> String {
    let mut remaining: usize = 500;
    redact_tokens(text)
        .chars()
        .map_while(|c| {
            remaining = remaining.checked_sub(c.len_utf16())?;
            Some(if c.is_control() { ' ' } else { c })
        })
        .collect()
}

pub(crate) fn redact_tokens(text: &str) -> std::borrow::Cow<'_, str> {
    static TOKEN: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new("fln_pat_[A-Za-z0-9_-]+").expect("The static pattern is valid.")
    });
    TOKEN.replace_all(text, "[redacted]")
}

pub struct ClientDiagnosticsLog {
    directory: std::path::PathBuf,
    max_bytes: u64,
    serial: std::sync::Arc<tokio::sync::Mutex<()>>,
}

impl ClientDiagnosticsLog {
    pub fn new(directory: impl Into<std::path::PathBuf>, max_bytes: Option<u64>) -> Self {
        Self {
            directory: directory.into(),
            max_bytes: max_bytes.unwrap_or(1_048_576),
            serial: std::sync::Arc::new(tokio::sync::Mutex::new(())),
        }
    }

    pub async fn write(&self, event: ClientDiagnostic) {
        let lock = self.serial.clone().lock_owned().await;
        let directory = self.directory.clone();
        let max_bytes = self.max_bytes;
        let _ = tokio::task::spawn_blocking(move || {
            let _guard = lock;
            append_diagnostic(&directory, max_bytes, &event)
        })
        .await;
    }

    pub async fn flush(&self) {
        drop(self.serial.lock().await);
    }
}

fn append_diagnostic(
    directory: &std::path::Path,
    max_bytes: u64,
    event: &ClientDiagnostic,
) -> std::io::Result<()> {
    use serde_json::json;
    use std::{fs, io::Write};
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(directory)?;
    let time = time::OffsetDateTime::now_utc()
        .format(time::macros::format_description!(
            "[year]-[month]-[day]T[hour]:[minute]:[second].[subsecond digits:3]Z"
        ))
        .map_err(std::io::Error::other)?;
    let mut row = json!({"time": time, "pid": std::process::id()});
    let event = event.json();
    if let Some(fields) = event.as_object() {
        for (key, value) in fields {
            row[key] = value.clone();
        }
    }
    let mut line = felan_json::to_string(&row);
    line.push('\n');
    let path = directory.join("client.jsonl");
    if let Ok(metadata) = path.symlink_metadata() {
        if !metadata.is_file() {
            return Err(std::io::Error::other("Client log is not a regular file"));
        }
        if metadata.len() > 0 && metadata.len().saturating_add(line.len() as u64) > max_bytes {
            fs::rename(&path, directory.join("client.previous.jsonl"))?;
        }
    }
    let mut options = fs::OpenOptions::new();
    options.append(true).create(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600).custom_flags(nix::libc::O_NOFOLLOW);
    }
    options.open(path)?.write_all(line.as_bytes())
}

impl ClientDiagnostic {
    pub fn json(&self) -> serde_json::Value {
        use serde_json::{Value, json};
        fn optional(row: &mut Value, key: &str, value: &Option<String>) {
            if let Some(value) = value {
                row[key] = json!(diagnostic_text(value));
            }
        }
        fn blocked(reason: &BlockedReason) -> Value {
            match reason {
                BlockedReason::RecoveryLimit { cause } => {
                    let mut row = json!({"kind": "recovery_limit"});
                    if let Some(cause) = cause {
                        row["cause"] = json!(cause);
                    }
                    row
                }
                BlockedReason::AttachFailed {
                    outcome,
                    code,
                    message,
                } => {
                    let mut row = json!({"kind": "attach_failed", "outcome": outcome});
                    optional(&mut row, "code", code);
                    optional(&mut row, "message", message);
                    row
                }
            }
        }
        match self {
            Self::ConnectionReady {
                daemon_version,
                instance_id,
            } => {
                json!({"event": "connection.ready", "daemonVersion": daemon_version, "instanceId": instance_id})
            }
            Self::ConnectionFailed { error } => {
                json!({"event": "connection.failed", "error": diagnostic_text(error)})
            }
            Self::ConnectionLost { reason, error } => {
                let mut row = json!({"event": "connection.lost", "reason": reason});
                optional(&mut row, "error", error);
                row
            }
            Self::Attached {
                session,
                trigger,
                duration_ms,
                result,
            } => {
                let trigger = match trigger {
                    AttachTrigger::Attach => "attach",
                    AttachTrigger::Retry => "retry",
                    AttachTrigger::Recovery => "recovery",
                    AttachTrigger::Reconnect => "reconnect",
                };
                let mut row =
                    json!({"event": "attachment.attached", "session": session, "trigger": trigger});
                match result {
                    AttachDiagnostic::Accepted {
                        revision,
                        snapshot_bytes,
                        counts,
                    } => {
                        row["outcome"] = json!("accepted");
                        row["durationMs"] = json!(duration_ms);
                        row["revision"] = json!(revision);
                        row["snapshotBytes"] = json!(snapshot_bytes);
                        let counts: serde_json::Map<String, Value> = [
                            "history",
                            "tools",
                            "processes",
                            "children",
                            "interactions",
                            "presentation",
                            "activeStreams",
                        ]
                        .into_iter()
                        .zip(counts)
                        .map(|(key, value)| (key.into(), json!(value)))
                        .collect();
                        row["counts"] = Value::Object(counts);
                    }
                    AttachDiagnostic::Failed(BlockedReason::AttachFailed {
                        outcome,
                        code,
                        message,
                    }) => {
                        row["outcome"] = json!(outcome);
                        row["durationMs"] = json!(duration_ms);
                        optional(&mut row, "code", code);
                        optional(&mut row, "message", message);
                    }
                    AttachDiagnostic::Failed(reason) => {
                        row["reason"] = blocked(reason);
                    }
                }
                row
            }
            Self::Recovering {
                session,
                cause,
                attempts,
                op,
                error,
            } => {
                let mut row = json!({"event": "attachment.recovering", "session": session, "cause": cause, "attempts": attempts});
                if let Some(op) = op {
                    row["op"] = json!(op);
                }
                optional(&mut row, "error", error);
                row
            }
            Self::Blocked {
                session,
                attempts,
                reason,
                error,
            } => {
                let mut row = json!({"event": "attachment.blocked", "session": session, "attempts": attempts, "reason": blocked(reason)});
                optional(&mut row, "error", error);
                row
            }
        }
    }
}
