//! Pi chat messages, custom model providers and the OpenAI completions stream.
pub mod arguments;
mod compat;
mod history;
pub mod http;
mod json_request;
pub mod pricing;
mod registry;
mod request;
mod response;
pub mod schema;
mod snapshot;
mod stream;
mod tools;
pub mod transcript;
mod transport;
mod types;

pub use json_request::*;
pub use registry::*;
pub use request::{build_request, clamp_thinking_level};
pub use snapshot::{AssistantMessageSnapshot, SnapshotText};
pub use stream::*;
pub use tokio_util::sync::CancellationToken;
pub use transport::OpenAiCompletions;
pub use types::*;

pub const PI_AI_VERSION: &str = "1.10.0";
