use serde_json::Value;

#[derive(Default)]
pub(crate) struct Decoder {
    line: Vec<u8>,
    data: String,
    has_data: bool,
    after_cr: bool,
    started: bool,
}

impl Decoder {
    pub(crate) fn push(&mut self, bytes: &[u8], mut emit: impl FnMut(Value)) {
        let mut start = 0;
        for (i, &byte) in bytes.iter().enumerate() {
            if std::mem::take(&mut self.after_cr) && byte == b'\n' {
                start = i + 1;
                continue;
            }
            if matches!(byte, b'\r' | b'\n') {
                self.line.extend_from_slice(&bytes[start..i]);
                self.end_line(&mut emit);
                self.after_cr = byte == b'\r';
                start = i + 1;
            }
        }
        self.line.extend_from_slice(&bytes[start..]);
    }

    fn end_line(&mut self, emit: &mut impl FnMut(Value)) {
        let text = String::from_utf8_lossy(&self.line);
        let text = if std::mem::replace(&mut self.started, true) {
            &text
        } else {
            text.strip_prefix('\u{feff}').unwrap_or(&text)
        };
        if text.is_empty() {
            if self.has_data
                && let Ok(event) = felan_json::parse(&self.data)
                && event["model"].is_string()
                && event["event"].is_string()
            {
                emit(event);
            }
            self.data.clear();
            self.has_data = false;
        } else {
            let (field, value) = text.split_once(':').unwrap_or((text, ""));
            if field == "data" {
                if std::mem::replace(&mut self.has_data, true) {
                    self.data.push('\n');
                }
                self.data.push_str(value.strip_prefix(' ').unwrap_or(value));
            }
        }
        self.line.clear();
    }
}
