use felan_ext_session_title::format_session_terminal_title;
use serde_json::Value;

pub struct SessionTitleSync {
    shown: Option<String>,
    fallback_cwd: String,
}

impl SessionTitleSync {
    pub fn new(fallback_cwd: impl Into<String>) -> Self {
        Self {
            shown: None,
            fallback_cwd: fallback_cwd.into(),
        }
    }
    pub fn update(&mut self, snapshot: Option<&Value>) -> Option<&str> {
        let title = format_session_terminal_title(
            snapshot.and_then(|snapshot| snapshot["title"].as_str()),
            snapshot
                .and_then(|snapshot| snapshot["cwd"].as_str())
                .unwrap_or(&self.fallback_cwd),
        );
        if self.shown.as_ref() == Some(&title) {
            return None;
        }
        self.shown = Some(title);
        self.shown.as_deref()
    }
}
