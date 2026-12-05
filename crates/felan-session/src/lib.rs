//! Session transcript files compatible with Pi JSONL: entries, tree, branches and migrations.

mod append;
mod context;
mod files;
mod source;
mod transcript;

pub use append::SummaryOptions;
pub use context::*;
pub use files::{
    SessionInfo, default_session_dir, find_by_id, find_most_recent_session, list_all_sessions,
    list_sessions, load_entries_from_file, parse_session_entries,
};
pub use source::{Sources, SystemSources};
pub use transcript::{
    SessionOptions, SessionTreeNode, Transcript, assert_valid_session_id, migrate_session_entries,
};

pub const CURRENT_SESSION_VERSION: u32 = 3;
pub type SessionManager = Transcript;
/// File entries retain unknown fields and their insertion order, including fields on old headers.
pub type FileEntry = serde_json::Value;
pub type SessionEntry = serde_json::Value;

fn text<'a>(value: &'a serde_json::Value, key: &str) -> &'a str {
    value[key].as_str().unwrap_or("")
}

fn js_trim(s: &str) -> &str {
    s.trim_matches(|c: char| {
        matches!(
            c,
            '\t' | '\n' | '\u{b}' | '\u{c}' | '\r' | ' ' | '\u{a0}' | '\u{1680}' | '\u{2000}'
                ..='\u{200a}'
                    | '\u{2028}'
                    | '\u{2029}'
                    | '\u{202f}'
                    | '\u{205f}'
                    | '\u{3000}'
                    | '\u{feff}'
        )
    })
}
