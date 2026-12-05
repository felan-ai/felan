use crate::{Result, content::redact};
use indexmap::IndexMap;
use regex::Regex;
use serde_json::{Value, json};
use std::sync::LazyLock;

const PREFIXES: &[(&str, usize)] = &[
    ("fln_pat_", 1),
    ("bzy_team_", 1),
    ("AIza", 20),
    ("sk-", 8),
    ("pk-", 8),
    ("rk-", 8),
    ("ghp_", 8),
    ("gho_", 8),
    ("ghu_", 8),
    ("ghs_", 8),
    ("ghr_", 8),
    ("github_pat_", 8),
    ("xoxb-", 8),
    ("xoxa-", 8),
    ("xoxp-", 8),
    ("xoxr-", 8),
    ("AKIA", 8),
    ("dtn_", 8),
];
static JWT: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^eyJ[A-Za-z0-9_-]{8,}\.[A-Za-z0-9_-]+\.[A-Za-z0-9_-]+").unwrap());
static PARTIAL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^eyJ(?:[A-Za-z0-9_-]*|[A-Za-z0-9_-]{8,}\.[A-Za-z0-9_-]*|[A-Za-z0-9_-]{8,}\.[A-Za-z0-9_-]+\.)$").unwrap()
});
fn word(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}
fn alphabet(c: char) -> bool {
    word(c) || c == '-'
}
#[derive(Default)]
struct Assignment {
    key: String,
    sensitive: bool,
    separated: bool,
    query: bool,
    authorization: bool,
    value: Option<Mask>,
}
#[derive(Clone, Copy)]
enum Mask {
    Waiting,
    Header,
    Unquoted,
    Quoted(char),
    Bearer,
    Alphabet,
}
impl Mask {
    fn matches(self, c: char) -> bool {
        match self {
            Self::Header => !"\r\n,;}&".contains(c),
            Self::Unquoted => !c.is_whitespace() && !",;}&".contains(c),
            Self::Quoted(q) => q != c,
            Self::Bearer => !c.is_whitespace() && !",;".contains(c),
            Self::Alphabet => alphabet(c),
            Self::Waiting => false,
        }
    }
}
impl Assignment {
    fn mask(&mut self, c: char) -> char {
        if matches!(self.value, Some(Mask::Waiting)) {
            if c.is_whitespace() {
                return c;
            }
            if matches!(c, '\'' | '"') {
                self.value = Some(Mask::Quoted(c));
                return c;
            }
            self.value = Some(if self.authorization {
                Mask::Header
            } else {
                Mask::Unquoted
            });
        }
        if let Some(mode) = self.value {
            if mode.matches(c) {
                return '*';
            }
            *self = Default::default();
            if matches!(mode, Mask::Quoted(_)) {
                return c;
            }
        }
        if alphabet(c) {
            if self.separated {
                self.key.clear();
                self.sensitive = false;
                self.query = false;
            }
            self.separated = false;
            if self.key.len() == 32 {
                self.key.remove(0);
            }
            self.key.push(c.to_ascii_lowercase());
            self.sensitive |= [
                "apikey",
                "api-key",
                "api_key",
                "token",
                "secret",
                "password",
                "authorization",
                "credential",
            ]
            .iter()
            .any(|k| self.key.contains(k));
        } else if c.is_whitespace() || c == '"' || c == '\'' {
            self.separated = true;
        } else {
            if matches!(c, ':' | '=')
                && (self.sensitive
                    || self.query && matches!(self.key.as_str(), "code" | "state" | "key"))
            {
                self.value = Some(Mask::Waiting);
                self.authorization = self.key.contains("authorization");
            }
            self.key.clear();
            self.sensitive = false;
            self.separated = false;
            self.query = matches!(c, '?' | '&');
        }
        c
    }
}
struct Stream {
    event: Value,
    pending: String,
    source_offset: u64,
    previous: Option<char>,
    mask: Option<Mask>,
    bearer: bool,
    dropped: bool,
    assignment: Assignment,
}
impl Stream {
    fn drain(&mut self, input: &str, final_chunk: bool) -> Option<Value> {
        let mut i = 0;
        let previous = self.previous;
        let mut output = String::new();
        while i < input.len() {
            let rest = &input[i..];
            let c = rest.chars().next()?;
            if self.bearer && c.is_whitespace() {
                output.push(c);
                i += c.len_utf8();
                continue;
            }
            if self.bearer {
                self.bearer = false;
                self.mask = Some(Mask::Bearer);
            }
            if self.mask.is_some_and(|m| m.matches(c)) {
                output.push('*');
                i += c.len_utf8();
                continue;
            }
            self.mask = None;
            let boundary = if i == 0 {
                !previous.is_some_and(word)
            } else {
                !input[..i].chars().next_back().is_some_and(word)
            };
            if boundary {
                if rest
                    .get(..6)
                    .is_some_and(|s| s.eq_ignore_ascii_case("bearer"))
                    && let Some(space) = rest[6..].chars().next().filter(|c| c.is_whitespace())
                {
                    let n = 6 + space.len_utf8();
                    output.push_str(&rest[..n]);
                    i += n;
                    self.bearer = true;
                    continue;
                }
                if let Some(&(prefix, min)) = PREFIXES.iter().find(|(p, _)| rest.starts_with(p)) {
                    let n = rest[prefix.len()..]
                        .chars()
                        .take(min)
                        .take_while(|c| alphabet(*c))
                        .count();
                    let end = prefix.len() + n;
                    if n == min {
                        output.extend(std::iter::repeat_n('*', end));
                        i += end;
                        self.mask = Some(Mask::Alphabet);
                        continue;
                    }
                    if end == rest.len() && !final_chunk {
                        break;
                    }
                    output.push_str(&rest[..end]);
                    i += end;
                    continue;
                }
                if rest.starts_with("eyJ")
                    && let Some(m) = JWT.find(rest)
                {
                    output.extend(std::iter::repeat_n('*', m.end()));
                    i += m.end();
                    self.mask = Some(Mask::Alphabet);
                    continue;
                }
                if !final_chunk
                    && ("eyJ".starts_with(rest)
                        || rest.starts_with("eyJ") && PARTIAL.is_match(rest)
                        || PREFIXES.iter().any(|(p, _)| p.starts_with(rest))
                        || rest.len() <= 6 && "bearer".starts_with(&rest.to_ascii_lowercase()))
                {
                    break;
                }
            }
            output.push(c);
            i += c.len_utf8();
        }
        self.pending = input[i..].into();
        if self.pending.len() > 128 * 1024 {
            self.dropped = true;
            self.pending.clear();
            return None;
        }
        if i > 0 {
            self.previous = input[..i].chars().next_back();
        }
        if output.is_empty() {
            return None;
        }
        let n = output.chars().count();
        let mut contextual = String::new();
        if let Some(c) = previous {
            if word(c) {
                contextual.push('_');
            }
            contextual.push(c);
        }
        contextual.push_str(&output);
        let mut event = self.event.clone();
        event["text"] = json!(if redact(&contextual) == contextual {
            output
        } else {
            "*".repeat(n)
        });
        self.event["stream"]["offset"] = json!(event["stream"]["offset"].as_u64()? + n as u64);
        Some(event)
    }
}
#[derive(Default)]
pub struct TextSanitizer {
    streams: IndexMap<String, Stream>,
}
impl TextSanitizer {
    pub fn push(&mut self, v: &Value) -> Result<Option<Value>> {
        let mut event = felan_protocol::parse_named("TextStreamEventSchema", v)?;
        let stream = &event["stream"];
        let key = felan_json::to_string(&json!([
            event["session"],
            stream["id"],
            stream["message"],
            stream["kind"]
        ]));
        let offset = stream["offset"].as_u64().unwrap_or_default();
        let text = event["text"].take();
        event["text"] = json!("");
        if !self.streams.contains_key(&key) && (offset != 0 || self.streams.len() >= 64) {
            return Ok(None);
        }
        let state = self.streams.entry(key).or_insert_with(|| Stream {
            event,
            pending: String::new(),
            source_offset: 0,
            previous: None,
            mask: None,
            bearer: false,
            dropped: false,
            assignment: Assignment::default(),
        });
        if offset != state.source_offset {
            state.dropped = true;
            state.pending.clear();
        }
        if state.dropped {
            return Ok(None);
        }
        let text = text.as_str().unwrap_or_default();
        let mut input = std::mem::take(&mut state.pending);
        for c in text.chars() {
            input.push(state.assignment.mask(c));
            state.source_offset += 1;
        }
        Ok(state.drain(&input, false))
    }
    pub fn finish(&mut self, session: &str, message: &str) -> Vec<Value> {
        let mut events = vec![];
        self.streams.retain(|_, s| {
            if s.event["session"] != session || s.event["stream"]["message"] != message {
                return true;
            }
            let pending = std::mem::take(&mut s.pending);
            if !s.dropped
                && let Some(event) = s.drain(&pending, true)
            {
                events.push(event);
            }
            false
        });
        events
    }
    pub fn discard(&mut self, session: &str) {
        self.streams.retain(|_, s| s.event["session"] != session);
    }
    pub fn clear(&mut self) {
        self.streams.clear();
    }
}
