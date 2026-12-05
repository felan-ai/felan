use felan_models::Model;
use serde_json::Value;
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

#[derive(Clone, Copy, Debug)]
pub(crate) struct PromptCacheState {
    pub(crate) refreshed_at: Option<f64>,
    pub(crate) lifetime: Option<(f64, LifetimeSource)>,
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum LifetimeSource {
    Declared,
    Reported,
}

impl PromptCacheState {
    pub(crate) fn expires_at(self) -> Option<f64> {
        Some(self.refreshed_at? + self.lifetime?.0)
    }
}

pub(crate) fn prompt_cache_state<'a>(
    model: Option<&Model>,
    entries: impl IntoIterator<Item = &'a Value>,
) -> PromptCacheState {
    let mut refreshed_at: Option<f64> = None;
    let mut long_write = None;
    for entry in entries {
        match entry["type"].as_str() {
            Some("compaction") => {
                refreshed_at = None;
                long_write = None;
            }
            Some("message") if entry["message"]["role"] == "assistant" => {
                let message = &entry["message"];
                let usage = &message["usage"];
                let (Some(read), Some(write), Some(stop), Some(timestamp)) = (
                    nonnegative(&usage["cacheRead"]),
                    nonnegative(&usage["cacheWrite"]),
                    message["stopReason"].as_str(),
                    message["timestamp"].as_f64().filter(|n| n.is_finite()),
                ) else {
                    continue;
                };
                if let Some(value) = usage.get("cacheWrite1h") {
                    let Some(hours) = nonnegative(value) else {
                        continue;
                    };
                    if write > 0. {
                        long_write = Some(hours > 0.);
                    }
                }
                if !matches!(stop, "error" | "aborted") {
                    refreshed_at = (read + write > 0.).then_some(timestamp);
                }
            }
            Some("usage") if entry["kind"] == "cache_warm" => {
                if let (Some(previous), Some(timestamp)) = (
                    refreshed_at,
                    entry["timestamp"]
                        .as_str()
                        .and_then(|s| OffsetDateTime::parse(s, &Rfc3339).ok()),
                ) {
                    let millis = timestamp.unix_timestamp_nanos().div_euclid(1_000_000);
                    refreshed_at = Some(previous.max(millis as f64));
                }
            }
            _ => {}
        }
    }
    let key = if long_write == Some(true) {
        "long"
    } else {
        "short"
    };
    let declared = model
        .and_then(|m| m.prompt_cache.as_ref())
        .and_then(|c| nonnegative(&c[key]))
        .map(|n| n * 1_000.)
        .filter(|n| n.is_finite());
    let lifetime = declared.map(|n| (n, LifetimeSource::Declared)).or_else(|| {
        long_write.map(|long| {
            (
                if long { 3_600_000. } else { 300_000. },
                LifetimeSource::Reported,
            )
        })
    });
    PromptCacheState {
        refreshed_at,
        lifetime,
    }
}

fn nonnegative(value: &Value) -> Option<f64> {
    value.as_f64().filter(|n| n.is_finite() && *n >= 0.)
}

#[cfg(test)]
#[path = "../tests/cache_replay/mod.rs"]
mod replay;
