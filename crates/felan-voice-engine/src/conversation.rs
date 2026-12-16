use felan_voice_protocol::VoiceAnnouncementKind;
use serde::{Deserialize, Serialize};

use crate::protocol::{js_trim, utf16_prefix};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum UpdateOrigin {
    Voice,
    Ambient,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum ConversationEntry {
    User {
        text: String,
    },
    Felan {
        text: String,
    },
    Action {
        text: String,
    },
    Update {
        update: VoiceAnnouncementKind,
        origin: UpdateOrigin,
        title: String,
        text: String,
    },
}

impl ConversationEntry {
    pub fn text(&self) -> &str {
        match self {
            Self::User { text }
            | Self::Felan { text }
            | Self::Action { text }
            | Self::Update { text, .. } => text,
        }
    }

    fn text_mut(&mut self) -> &mut String {
        match self {
            Self::User { text }
            | Self::Felan { text }
            | Self::Action { text }
            | Self::Update { text, .. } => text,
        }
    }
}

#[derive(Debug, Default)]
pub struct Conversation {
    items: Vec<(Option<String>, ConversationEntry)>,
}

impl Conversation {
    pub fn entries(&self) -> Vec<ConversationEntry> {
        self.items.iter().map(|(_, entry)| entry.clone()).collect()
    }

    pub fn add(&mut self, mut entry: ConversationEntry, key: Option<&str>) {
        let text = utf16_prefix(js_trim(entry.text()), 1_000);
        if text.is_empty() {
            return;
        }
        *entry.text_mut() = text;
        if let Some(position) = key.and_then(|key| {
            self.items
                .iter()
                .position(|(existing, _)| existing.as_deref() == Some(key))
        }) {
            self.items[position].1 = entry;
        } else {
            self.items.push((key.map(str::to_owned), entry));
            if self.items.len() > 80 {
                self.items.remove(0);
            }
        }
    }

    pub fn remove(&mut self, key: &str) {
        self.items
            .retain(|(existing, _)| existing.as_deref() != Some(key));
    }
}
