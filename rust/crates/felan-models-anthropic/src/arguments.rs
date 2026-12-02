use serde_json::{Value, json};

pub(crate) fn repair(raw: &str, partial: bool) -> String {
    let mut out = String::new();
    let mut quoted = false;
    let mut it = raw.chars().peekable();
    while let Some(ch) = it.next() {
        if ch == '"' {
            quoted = !quoted;
            out.push(ch);
        } else if quoted && ch == '\\' {
            match it.peek().copied() {
                Some(c) if "\"\\/bfnrt".contains(c) => {
                    out.push('\\');
                    out.push(c);
                    it.next();
                }
                Some('u') => {
                    let digits = it.clone().skip(1).take(4).collect::<String>();
                    if digits.len() == 4 && digits.bytes().all(|c| c.is_ascii_hexdigit()) {
                        out.push('\\');
                    } else if partial
                        && digits.len() < 4
                        && digits.bytes().all(|c| c.is_ascii_hexdigit())
                    {
                        break;
                    } else {
                        out.push_str("\\\\");
                    }
                }
                None if partial => break,
                _ => out.push_str("\\\\"),
            }
        } else if quoted && ch < ' ' {
            let encoded = felan_json::to_string(&json!(ch));
            out.push_str(&encoded[1..encoded.len() - 1]);
        } else {
            out.push(ch)
        }
    }
    if partial && quoted {
        out.push('"');
    }
    out
}
#[derive(Default)]
pub(crate) struct Arguments {
    raw: String,
    stack: Vec<Frame>,
    root: Option<Value>,
    token: String,
    quoted: bool,
    escaped: bool,
    credit: usize,
    last: Value,
}
struct Frame {
    container: Value,
    key: Option<String>,
    waiting_key: bool,
}
impl Frame {
    fn put(&mut self, v: Value) {
        if let Some(a) = self.container.as_array_mut() {
            a.push(v);
        } else if let Some(k) = self.key.take() {
            self.container[k] = v;
            self.waiting_key = true;
        }
    }
}
impl Arguments {
    fn put(&mut self, v: Value) {
        if let Some(f) = self.stack.last_mut() {
            f.put(v);
        } else if self.root.is_none() {
            self.root = Some(v)
        }
    }
    fn scalar(&mut self) {
        if !self.token.is_empty() {
            if let Ok(v) = felan_json::parse(&self.token) {
                self.put(v)
            }
            self.token.clear();
        }
    }
    fn token_value(&self, partial: bool) -> Option<Value> {
        if self.quoted {
            return felan_json::parse(&repair(&self.token, partial)).ok();
        }
        if self.token.is_empty() || self.token.len() > 64 {
            return None;
        }
        for (l, v) in [
            ("true", json!(true)),
            ("false", json!(false)),
            ("null", Value::Null),
        ] {
            if l.starts_with(&self.token) {
                return Some(v);
            }
        }
        let tok = self
            .token
            .trim_end_matches(['-', '+'])
            .trim_end_matches(['E', 'e']);
        felan_json::parse(tok).ok()
    }
    pub fn append(&mut self, delta: &str) -> Value {
        self.raw.push_str(delta);
        self.credit = self
            .credit
            .saturating_add(256 + 8 * delta.encode_utf16().count());
        for ch in delta.chars() {
            if self.root.is_some() && self.stack.is_empty() {
                break;
            }
            if self.quoted {
                self.token.push(ch);
                if self.escaped {
                    self.escaped = false;
                } else if ch == '\\' {
                    self.escaped = true;
                } else if ch == '"' {
                    if let Some(v) = self.token_value(false) {
                        if let Some(f) = self.stack.last_mut().filter(|f| f.waiting_key) {
                            f.key = v.as_str().map(str::to_owned);
                            f.waiting_key = false;
                        } else {
                            self.put(v);
                        }
                    }
                    self.quoted = false;
                    self.token.clear();
                }
                continue;
            }
            if !ch.is_ascii_whitespace() && !"{}[],\": ".contains(ch) {
                self.token.push(ch);
                continue;
            }
            self.scalar();
            match ch {
                '"' => {
                    self.quoted = true;
                    self.token.push(ch);
                }
                '{' | '[' => self.stack.push(Frame {
                    container: if ch == '{' { json!({}) } else { json!([]) },
                    key: None,
                    waiting_key: ch == '{',
                }),
                '}' | ']' => {
                    if let Some(f) = self.stack.pop() {
                        self.put(f.container)
                    }
                }
                _ => {}
            }
        }
        let cost: usize = self
            .stack
            .iter()
            .map(|f| {
                1 + f
                    .container
                    .as_array()
                    .map(Vec::len)
                    .or_else(|| f.container.as_object().map(|m| m.len()))
                    .unwrap_or(0)
            })
            .sum();
        if cost <= self.credit {
            self.credit -= cost;
            let mut child = self.token_value(true);
            for f in self.stack.iter().rev() {
                let mut v = f.container.clone();
                if let Some(c) = child {
                    if let Some(a) = v.as_array_mut() {
                        a.push(c);
                    } else if let Some(k) = &f.key {
                        v[k] = c;
                    }
                }
                child = Some(v);
            }
            self.last = child
                .or_else(|| self.root.clone())
                .filter(Value::is_object)
                .unwrap_or_else(|| json!({}));
        }
        self.last.clone()
    }
    pub fn finish(&self) -> (Value, Option<String>) {
        if self.raw.trim().is_empty() {
            return (json!({}), None);
        }
        let fixed = repair(&self.raw, false);
        let msg = match felan_json::parse(&fixed) {
            Ok(v) if v.is_object() => return (v, None),
            Ok(_) => "Tool arguments must be a JSON object".into(),
            Err(e) => format_syntax_error(&fixed, &e),
        };
        (
            json!({}),
            Some(format!("{msg}\n\nReceived arguments:\n{}", self.raw)),
        )
    }
}
pub(crate) fn format_syntax_error(text: &str, e: &serde_json::Error) -> String {
    let line = e.line();
    let col = e.column();
    let prefix = text
        .split_inclusive('\n')
        .take(line.saturating_sub(1))
        .collect::<String>();
    let rest = &text[prefix.len()..];
    let bytes = if e.is_eof() {
        rest.len()
    } else {
        col.saturating_sub(1).min(rest.len())
    };
    let bytes = rest.floor_char_boundary(bytes);
    let local = rest[..bytes].encode_utf16().count();
    let pos = prefix.encode_utf16().count() + local;
    let code = e.to_string();
    let what = if code.starts_with("key must be a string") {
        if text[..prefix.len() + bytes].trim_end().ends_with(',') {
            "Expected double-quoted property name in JSON"
        } else {
            "Expected property name or '}' in JSON"
        }
    } else if code.contains("parsing a string") {
        "Unterminated string in JSON"
    } else if code.starts_with("trailing characters") {
        "Unexpected non-whitespace character after JSON"
    } else if code.contains("parsing an object") && text.trim_end().ends_with('{') {
        "Expected property name or '}' in JSON"
    } else if code.contains("parsing an object") || code.starts_with("expected `,` or `}`") {
        "Expected ',' or '}' after property value in JSON"
    } else if code.contains("parsing a list") || code.starts_with("expected `,` or `]`") {
        "Expected ',' or ']' after array element in JSON"
    } else if code.starts_with("expected `:`") {
        "Expected ':' after property name in JSON"
    } else if e.is_eof() {
        return "Unexpected end of JSON input".into();
    } else if code.starts_with("expected ident")
        || code.starts_with("expected value")
        || code.starts_with("trailing comma")
    {
        if matches!(text, "undefined" | "NaN" | "Infinity" | "[object Object]") {
            return format!("\"{text}\" is not valid JSON");
        }
        let units = text.encode_utf16().collect::<Vec<_>>();
        let len = units.len();
        let (from, to) = if len <= 20 {
            (0, len)
        } else {
            (pos.saturating_sub(10), len.min(pos + 10))
        };
        let snippet = String::from_utf16_lossy(&units[from..to]);
        let token = rest[bytes..].chars().next().unwrap_or_default();
        return format!(
            "Unexpected token '{token}', {}\"{snippet}\"{} is not valid JSON",
            if from == 0 { "" } else { "..." },
            if to == len { "" } else { "..." }
        );
    } else {
        return code;
    };
    format!(
        "{what} at position {pos} (line {line} column {})",
        local + 1
    )
}
