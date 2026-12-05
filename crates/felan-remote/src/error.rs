use std::fmt;

#[derive(Debug, Clone)]
pub struct Error {
    pub code: String,
    pub message: String,
    pub last_seq: Option<i64>,
    pub http_status: Option<u16>,
    pub supported: Option<Box<serde_json::Value>>,
    pub rate_limited: bool,
}

impl Error {
    pub fn new(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
            last_seq: None,
            http_status: None,
            supported: None,
            rate_limited: false,
        }
    }
    pub fn msg(message: impl Into<String>) -> Self {
        Self::new("unavailable", message)
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}
impl std::error::Error for Error {}
impl From<felan_protocol::ProtocolValidationError> for Error {
    fn from(e: felan_protocol::ProtocolValidationError) -> Self {
        Self::new(
            e.code
                .as_ref()
                .and_then(|v| v.as_str())
                .unwrap_or("invalid_request"),
            e.message,
        )
    }
}
impl From<felan_store::StoreError> for Error {
    fn from(e: felan_store::StoreError) -> Self {
        Self::new(e.code, e.message)
    }
}
impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        Self::msg(e.to_string())
    }
}
impl From<serde_json::Error> for Error {
    fn from(e: serde_json::Error) -> Self {
        Self::new("invalid_request", e.to_string())
    }
}
impl From<reqwest::Error> for Error {
    fn from(_: reqwest::Error) -> Self {
        Self::msg("Platform is temporarily unavailable.")
    }
}

pub type Result<T> = std::result::Result<T, Error>;
