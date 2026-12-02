use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::sync::Arc;
use time::{OffsetDateTime, macros::format_description};

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LoggerLevel {
    Debug,
    #[default]
    Info,
    Warn,
    Error,
    Off,
}
pub const LOG_LEVELS: [LoggerLevel; 4] = [
    LoggerLevel::Debug,
    LoggerLevel::Info,
    LoggerLevel::Warn,
    LoggerLevel::Error,
];
pub fn is_log_level(level: &str) -> bool {
    matches!(level, "debug" | "info" | "warn" | "error")
}
pub fn is_logger_level(level: &str) -> bool {
    level == "off" || is_log_level(level)
}
pub type LoggerFields = Map<String, Value>;
#[derive(Clone, Debug, Serialize)]
pub struct LogRecord {
    pub level: LoggerLevel,
    pub time: String,
    pub fields: LoggerFields,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub msg: Option<String>,
}
pub type LoggerDestination = Arc<dyn Fn(LogRecord) -> crate::Result<()> + Send + Sync>;
pub fn async_logger_destination<F>(
    runtime: tokio::runtime::Handle,
    write: impl Fn(LogRecord) -> F + Send + Sync + 'static,
) -> LoggerDestination
where
    F: std::future::Future<Output = crate::Result<()>> + Send + 'static,
{
    Arc::new(move |record| {
        runtime.spawn(write(record));
        Ok(())
    })
}
pub trait Logger: Send + Sync {
    fn level(&self) -> LoggerLevel;
    fn child(&self, bindings: LoggerFields) -> Arc<dyn Logger>;
    fn emit(&self, level: LoggerLevel, fields: LoggerFields, msg: Option<&str>);
    fn debug(&self, fields: LoggerFields, msg: Option<&str>) {
        self.emit(LoggerLevel::Debug, fields, msg)
    }
    fn info(&self, fields: LoggerFields, msg: Option<&str>) {
        self.emit(LoggerLevel::Info, fields, msg)
    }
    fn warn(&self, fields: LoggerFields, msg: Option<&str>) {
        self.emit(LoggerLevel::Warn, fields, msg)
    }
    fn error(&self, fields: LoggerFields, msg: Option<&str>) {
        self.emit(LoggerLevel::Error, fields, msg)
    }
}
#[derive(Default, Clone)]
pub struct LoggerOptions {
    pub level: LoggerLevel,
    pub destination: Option<LoggerDestination>,
    pub bindings: LoggerFields,
    pub now: Option<Arc<dyn Fn() -> OffsetDateTime + Send + Sync>>,
}
fn safe(value: &mut Value, depth: u8) -> bool {
    match value {
        Value::Object(v) => {
            if depth >= 8 {
                return false;
            }
            v.retain(|_, c| safe(c, depth + 1));
        }
        Value::Array(v) => {
            if depth >= 8 {
                return false;
            }
            v.retain_mut(|c| safe(c, depth + 1));
        }
        _ => (),
    };
    true
}
pub fn create_logger(mut options: LoggerOptions) -> Arc<dyn Logger> {
    options.bindings.retain(|_, v| safe(v, 0));
    Arc::new(options)
}
pub fn create_silent_logger() -> Arc<dyn Logger> {
    create_logger(LoggerOptions {
        level: LoggerLevel::Off,
        ..Default::default()
    })
}
impl Logger for LoggerOptions {
    fn level(&self) -> LoggerLevel {
        self.level
    }
    fn child(&self, mut bindings: LoggerFields) -> Arc<dyn Logger> {
        let mut child = self.clone();
        bindings.retain(|_, v| safe(v, 0));
        child.bindings.extend(bindings);
        create_logger(child)
    }
    fn emit(&self, level: LoggerLevel, mut fields: LoggerFields, msg: Option<&str>) {
        let Some(destination) = &self.destination else {
            return;
        };
        if level < self.level || level == LoggerLevel::Off {
            return;
        }
        fields.retain(|_, v| safe(v, 0));
        let mut merged = self.bindings.clone();
        merged.extend(fields);
        let now = self
            .now
            .as_ref()
            .map_or_else(OffsetDateTime::now_utc, |f| f())
            .to_offset(time::UtcOffset::UTC);
        if let Ok(time) = now.format(format_description!(
            "[year]-[month]-[day]T[hour]:[minute]:[second].[subsecond digits:3]Z"
        )) {
            let record = LogRecord {
                level,
                time,
                fields: merged,
                msg: msg.map(str::to_owned),
            };
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| destination(record)));
        }
    }
}
