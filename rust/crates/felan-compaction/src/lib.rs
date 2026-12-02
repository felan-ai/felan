//! Pi transcript compaction and branch summarization, independent of the agent loop.
mod branch;
mod conversation;
mod decision;
mod events;
mod patterns;
mod prepare;
mod prompts;
mod settings;
mod summarize;
mod tokens;

pub use branch::*;
pub use conversation::FileLists;
pub use decision::*;
pub use events::*;
pub use prepare::*;
pub use summarize::*;
pub use tokens::*;

use serde_json::Value;
pub use settings::CompactionSettings;

fn text<'a>(v: &'a Value, key: &str) -> &'a str {
    v[key].as_str().unwrap_or_default()
}
fn array(v: &Value) -> &[Value] {
    v.as_array().map(Vec::as_slice).unwrap_or_default()
}
fn units(s: &str) -> usize {
    s.encode_utf16().count()
}
