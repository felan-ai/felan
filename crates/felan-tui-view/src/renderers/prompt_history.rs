use std::collections::BTreeMap;

use felan_client::ui::decode_ui_markdown;
use serde_json::{Value, json};

use super::{navigation::ElementNavigation, panel_actions::element_action};
use crate::transcript::{items, string};

#[derive(Default)]
struct Pages {
    total: usize,
    pages: BTreeMap<usize, String>,
    using: bool,
}

#[derive(Default)]
pub struct PromptHistoryPages {
    entries: ElementNavigation<Pages>,
}

pub enum PromptHistoryStep {
    Request(Value),
    Use { text: String, close: Option<Value> },
}

impl PromptHistoryPages {
    pub fn detail_requested(&mut self, item_id: &str) {
        self.entries.set(
            item_id.into(),
            Pages {
                using: true,
                ..Default::default()
            },
        );
    }

    pub fn document(
        &mut self,
        source: &Value,
        use_prompt: bool,
    ) -> Result<Option<PromptHistoryStep>, &'static str> {
        if source["kind"] != "document" {
            return Ok(None);
        }
        let data = &source["data"];
        let (Some(page), Some(total)) = (integer(&data["pageIndex"]), integer(&data["pageCount"]))
        else {
            return Ok(None);
        };
        if total <= page || total > 65_536 {
            return Ok(None);
        }
        let id = data["itemId"].as_str();
        let mut temporary = Pages::default();
        let pages = if let Some(id) = id {
            if !self.entries.has(id) {
                self.entries.set(id.into(), Pages::default());
            }
            self.entries.get_mut(id).expect("prompt history page state")
        } else {
            &mut temporary
        };
        pages.total = total;
        pages
            .pages
            .insert(page, decode_ui_markdown(string(&source["markdown"]), true));
        pages.using |= use_prompt;
        if !pages.using {
            Ok(None)
        } else if pages.pages.len() == total {
            let text = (0..total)
                .filter_map(|index| pages.pages.get(&index).map(String::as_str))
                .collect::<String>();
            let close = element_action(source, "close", None, json!({}));
            if let Some(id) = id {
                self.entries.delete(id);
            }
            Ok(Some(PromptHistoryStep::Use { text, close }))
        } else {
            let missing = (0..total)
                .find(|index| !pages.pages.contains_key(index))
                .unwrap_or_default();
            let action = element_action(
                source,
                if missing < page { "previous" } else { "next" },
                None,
                json!({}),
            );
            action
                .map(|action| Some(PromptHistoryStep::Request(action)))
                .ok_or("Full prompt navigation is unavailable.")
        }
    }

    pub fn close(&mut self, source: &Value) {
        if let Some(id) = source["data"]["itemId"].as_str() {
            self.entries.delete(id);
        }
        for item in items(&source["items"]) {
            self.entries.delete(string(&item["id"]));
        }
    }
}

fn integer(value: &Value) -> Option<usize> {
    value
        .as_f64()
        .filter(|n| n.trunc() == *n && (0. ..=65_536.).contains(n))
        .map(|n| n as usize)
}
