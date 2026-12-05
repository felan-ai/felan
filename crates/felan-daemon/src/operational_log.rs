use crate::{
    Result,
    admission::diagnostic_message,
    commands::reject,
    supervisor::{BoundedDaemonLogs, LogStream},
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

pub(crate) fn event(event: &str) -> Option<(&'static str, &'static str)> {
    Some(match event {
        "started" => ("info", "Daemon is ready."),
        "stop_requested" => ("info", "Explicit daemon stop requested."),
        "restart_requested" => ("info", "Explicit daemon restart requested."),
        "drain_blocked" => (
            "error",
            "Daemon shutdown is blocked; ownership remains held.",
        ),
        "drain_cancelled" => (
            "warning",
            "Daemon drain did not finish because work is still active; the daemon keeps running. Use force to interrupt it.",
        ),
        "releasing" => ("info", "Owned work settled; releasing daemon ownership."),
        "hold_started" => (
            "info",
            "Daemon is idle and holds admission closed until a stop or restart arrives.",
        ),
        "hold_expired" => (
            "info",
            "No stop or restart arrived while the daemon held admission; admission reopened.",
        ),
        "legacy_warmup_failed" => (
            "warning",
            "Pre-daemon session titles could not be read in the background; listings read them on request.",
        ),
        "ownership_lost" => ("error", "Daemon ownership was lost; admission is fenced."),
        "startup_failed" => ("error", "Daemon startup could not complete."),
        _ => return None,
    })
}

pub(crate) fn page(sink: &mut BoundedDaemonLogs, params: &Value) -> Result<Value> {
    let mut entries = Vec::new();
    for line in sink.read(LogStream::Stdout)?.lines() {
        let Ok(row) = felan_json::parse(line) else {
            continue;
        };
        let (Some(timestamp), Some(level), Some(message)) = (
            row["timestamp"].as_u64(),
            row["level"].as_str(),
            row["message"].as_str(),
        ) else {
            continue;
        };
        if timestamp > 9_007_199_254_740_991 || !matches!(level, "error" | "warning" | "info") {
            continue;
        }
        let known = [
            "started",
            "stop_requested",
            "restart_requested",
            "drain_blocked",
            "drain_cancelled",
            "releasing",
            "hold_started",
            "hold_expired",
            "ownership_lost",
            "startup_failed",
            "legacy_warmup_failed",
        ]
        .iter()
        .any(|name| event(name).is_some_and(|(_, text)| text == message));
        if !known
            && !(level == "error"
                && (message.starts_with("Daemon shutdown failed at ")
                    || message.starts_with("Daemon failure in "))
                && message.len() <= 2000
                && diagnostic_message(message) == message
                && felan_protocol::parse_named("DiagnosticTextSchema", &row["message"]).is_ok())
        {
            continue;
        }
        entries.push(json!({"timestamp":timestamp,"level":level,"message":message}));
    }
    let generation = hex::encode(Sha256::digest(felan_json::to_string(&json!(entries))));
    let offset = if let Some(cursor) = params["cursor"].as_str() {
        cursor
            .split_once(':')
            .filter(|(hash, n)| {
                *hash == generation && n.len() <= 6 && n.bytes().all(|b| b.is_ascii_digit())
            })
            .and_then(|(_, n)| n.parse::<usize>().ok())
            .filter(|n| *n <= entries.len())
            .ok_or_else(|| reject("resync_required"))?
    } else {
        0
    };
    let end = entries
        .len()
        .min(offset + params["limit"].as_u64().unwrap_or(64) as usize);
    let mut result = json!({"entries":entries[offset..end]});
    if end < entries.len() {
        result["cursor"] = format!("{generation}:{end}").into();
    }
    Ok(result)
}
