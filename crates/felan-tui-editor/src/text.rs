use felan_tui_core::utils::get_grapheme_segmenter;

pub(crate) fn units(s: &str) -> usize {
    if s.is_ascii() {
        s.len()
    } else {
        s.encode_utf16().count()
    }
}

pub(crate) fn byte(s: &str, units: usize) -> usize {
    let mut remaining = units;
    for (i, ch) in s.char_indices() {
        let Some(next) = remaining.checked_sub(ch.len_utf16()) else {
            return i;
        };
        remaining = next;
    }
    s.len()
}

pub(crate) fn trim(s: &str) -> &str {
    s.trim_matches(js_space)
}

pub(crate) fn js_space(c: char) -> bool {
    matches!(c, '\t'..='\r' | ' ' | '\u{a0}' | '\u{1680}' | '\u{2000}'..='\u{200a}' | '\u{2028}' | '\u{2029}' | '\u{202f}' | '\u{205f}' | '\u{3000}' | '\u{feff}')
}

pub(crate) fn grapheme_after(s: &str) -> &str {
    get_grapheme_segmenter(s).next().unwrap_or("")
}

pub(crate) fn grapheme_before(s: &str) -> &str {
    get_grapheme_segmenter(s).next_back().unwrap_or("")
}

#[derive(Default)]
pub(crate) struct PasteBuffer(Option<String>);

pub(crate) enum Paste {
    Key,
    Incomplete,
    Complete { text: String, remaining: String },
}

impl PasteBuffer {
    pub(crate) fn feed(&mut self, data: &str) -> Paste {
        use felan_tui_input::{BRACKETED_PASTE_END, BRACKETED_PASTE_START};
        let scan_from = if data.contains(BRACKETED_PASTE_START) {
            self.0 = Some(data.replacen(BRACKETED_PASTE_START, "", 1));
            0
        } else if let Some(buf) = &mut self.0 {
            let start = buf.len().saturating_sub(BRACKETED_PASTE_END.len() - 1);
            let start = buf.floor_char_boundary(start);
            buf.push_str(data);
            start
        } else {
            return Paste::Key;
        };
        if let Some(end) = self
            .0
            .as_ref()
            .and_then(|b| b[scan_from..].find(BRACKETED_PASTE_END))
            .map(|end| end + scan_from)
        {
            let mut text = self.0.take().unwrap_or_default();
            let remaining = text.split_off(end + BRACKETED_PASTE_END.len());
            text.truncate(end);
            Paste::Complete { text, remaining }
        } else {
            Paste::Incomplete
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Action {
    None,
    TypeWord,
    Kill,
    Yank,
}

pub type TextCallback = Box<dyn FnMut(&str)>;
