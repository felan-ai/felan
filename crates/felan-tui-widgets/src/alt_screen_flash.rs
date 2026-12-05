use std::rc::Rc;

use felan_tui_core::{Component, Lines, lines, utils::truncate_to_width};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FlashTimer {
    pub id: u64,
    pub delay_ms: u64,
}

pub struct AltScreenFlashContainer {
    entries: Vec<(u64, String)>,
    next_id: u64,
    request_render: Rc<dyn Fn()>,
}

impl AltScreenFlashContainer {
    pub fn new(request_render: Rc<dyn Fn()>) -> Self {
        Self {
            entries: Vec::new(),
            next_id: 0,
            request_render,
        }
    }

    pub fn flash(&mut self, message: &str, duration_ms: Option<i64>) -> FlashTimer {
        let id = self.next_id;
        self.next_id = self.next_id.wrapping_add(1);
        self.entries.push((id, format!(" {message} ")));
        (self.request_render)();
        FlashTimer {
            id,
            delay_ms: duration_ms.unwrap_or(1000).max(0) as u64,
        }
    }

    pub fn expire(&mut self, id: u64) {
        if let Some(index) = self.entries.iter().position(|&(entry, _)| entry == id) {
            self.entries.remove(index);
            (self.request_render)();
        }
    }

    pub fn dispose(&mut self) {
        self.entries.clear();
    }
}

impl Component for AltScreenFlashContainer {
    fn render(&mut self, width: usize) -> Lines {
        lines(self.entries.iter().map(|(_, message)| {
            format!(
                "\x1b[7m{}\x1b[27m",
                truncate_to_width(message, width, "", false)
            )
        }))
    }
}
