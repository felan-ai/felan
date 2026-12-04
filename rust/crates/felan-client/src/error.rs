#[derive(Clone, Debug, Eq, PartialEq, thiserror::Error)]
#[error("{message}")]
pub struct Error {
    pub code: String,
    pub message: String,
}

pub type Result<T> = std::result::Result<T, Error>;

impl Error {
    pub fn new(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
        }
    }

    pub(crate) fn absent(&self) -> bool {
        matches!(
            self.code.as_str(),
            "ENOENT" | "stale_endpoint" | "unavailable"
        )
    }
}

impl From<felan_protocol::ProtocolValidationError> for Error {
    fn from(error: felan_protocol::ProtocolValidationError) -> Self {
        Self::new(
            error
                .code
                .as_ref()
                .and_then(serde_json::Value::as_str)
                .unwrap_or("invalid_request"),
            error.message,
        )
    }
}

impl From<serde_json::Error> for Error {
    fn from(error: serde_json::Error) -> Self {
        Self::new("invalid_request", error.to_string())
    }
}

impl From<std::io::Error> for Error {
    fn from(error: std::io::Error) -> Self {
        let code = match error.kind() {
            std::io::ErrorKind::NotFound => "ENOENT",
            std::io::ErrorKind::PermissionDenied => "EACCES",
            _ => "io_error",
        };
        Self::new(code, error.to_string())
    }
}

#[cfg(unix)]
impl From<nix::errno::Errno> for Error {
    fn from(error: nix::errno::Errno) -> Self {
        Self::from(std::io::Error::from_raw_os_error(error as i32))
    }
}

pub(crate) fn platform_blocked() -> Error {
    Error::new(
        "platform_blocked",
        if cfg!(windows) {
            "Unix socket operations are unavailable on Windows."
        } else {
            "Daemon ownership is not available on this platform; other native ABIs require verification. No fallback is permitted."
        },
    )
}
