//! Remote connector to the Felan platform.

pub mod daemon;
mod error;
pub use error::{Error, Result};
pub mod commands;
pub mod connector;
pub mod content;
pub mod journal;
pub mod outbox;
pub mod pairing;
pub mod platform;
pub mod publication;
pub mod realtime;
pub mod state;
pub mod text;
pub mod token;
