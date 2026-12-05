use crate::{admission::diagnostic_message, ownership::DaemonOwnership};
use felan_runtime::{
    AgentRuntime, Logger, LoggerLevel, LoggerOptions, StorageScope, create_logger,
};
use serde_json::{Value, json};
use std::{
    path::Path,
    sync::{Arc, Mutex},
};
use tokio::task::JoinSet;

pub(crate) struct AgentLogs {
    owner: DaemonOwnership,
    level: LoggerLevel,
    writes: Mutex<Option<JoinSet<()>>>,
}

impl AgentLogs {
    pub(crate) fn new(owner: DaemonOwnership) -> Arc<Self> {
        let level = match std::env::var("FELAN_LOG_LEVEL")
            .unwrap_or_default()
            .trim()
            .to_ascii_lowercase()
            .as_str()
        {
            "info" => LoggerLevel::Info,
            "warn" => LoggerLevel::Warn,
            "error" => LoggerLevel::Error,
            "off" => LoggerLevel::Off,
            _ => LoggerLevel::Debug,
        };
        Arc::new(Self {
            owner,
            level,
            writes: Mutex::new(Some(JoinSet::new())),
        })
    }

    pub(crate) fn logger(
        self: &Arc<Self>,
        runtime: Arc<dyn AgentRuntime>,
    ) -> Option<Arc<dyn Logger>> {
        self.owner
            .assert_owns_path(runtime.storage(StorageScope::Agent).root())
            .ok()?;
        let logs = Arc::clone(self);
        Some(create_logger(LoggerOptions {
            level: self.level,
            destination: Some(Arc::new(move |record| {
                let mut writes = logs.writes.lock().unwrap();
                if let Some(writes) = writes.as_mut()
                    && logs.owner.assert_current().is_ok()
                {
                    while writes.try_join_next().is_some() {}
                    let mut payload = json!({"time": record.time, "level": record.level});
                    payload.as_object_mut().unwrap().extend(record.fields);
                    if let Some(msg) = record.msg {
                        payload["msg"] = msg.into();
                    }
                    redact(&mut payload);
                    let mut line = felan_json::to_string(&payload);
                    line.push('\n');
                    let runtime = Arc::clone(&runtime);
                    writes.spawn(async move {
                        let storage = runtime.storage(StorageScope::Agent);
                        if storage.mkdir(Path::new("logs"), true).await.is_ok() {
                            let _ = storage
                                .append_file(Path::new("logs/felan.jsonl"), line.as_bytes())
                                .await;
                        }
                    });
                }
                Ok(())
            })),
            ..Default::default()
        }))
    }

    pub(crate) async fn close(&self) {
        let writes = self.writes.lock().unwrap().take();
        if let Some(mut writes) = writes {
            while writes.join_next().await.is_some() {}
        }
    }
}

fn redact(value: &mut Value) {
    match value {
        Value::Object(fields) => {
            for (key, value) in fields {
                let key = key.to_ascii_lowercase();
                if key.ends_with("token")
                    || [
                        "apikey",
                        "api_key",
                        "secret",
                        "password",
                        "authorization",
                        "credential",
                    ]
                    .iter()
                    .any(|name| key.contains(name))
                {
                    *value = "[redacted]".into();
                } else {
                    redact(value);
                }
            }
        }
        Value::Array(values) => values.iter_mut().for_each(redact),
        Value::String(value) if !value.is_empty() => *value = diagnostic_message(value),
        _ => (),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redacts_nested_log_credentials_without_removing_token_counts() {
        let mut payload = json!({
            "response": {"authorization": ["test-value"], "contextTokens": 200000},
            "msg": "Provider sent Bearer fixture-value"
        });
        redact(&mut payload);
        assert_eq!(payload["response"]["authorization"], "[redacted]");
        assert_eq!(payload["response"]["contextTokens"], 200000);
        assert_eq!(payload["msg"], "Provider sent Bearer [redacted]");
    }
}
