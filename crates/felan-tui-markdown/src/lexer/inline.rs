use std::{borrow::Cow, sync::LazyLock};

use felan_tui_core::utils::cjk_punctuation;

use super::{
    Inline, InlineKind, Lexer, MAX_NESTING, block::normalize_label, math, rules::*, trim, unescape,
};

static STRICT_DELETE: LazyLock<Rule> = LazyLock::new(|| {
    Rule::new(
        r"^(~~)(?=[^\x09-\x0D\x20\xA0\x{1680}\x{2000}-\x{200A}\x{2028}\x{2029}\x{202F}\x{205F}\x{3000}\x{FEFF}~])((?:\\[^\n\r\x{2028}\x{2029}]|[^\\])*?(?:\\[^\n\r\x{2028}\x{2029}]|[^\x09-\x0D\x20\xA0\x{1680}\x{2000}-\x{200A}\x{2028}\x{2029}\x{202F}\x{205F}\x{3000}\x{FEFF}~\\]))\1(?=[^~]|$)",
    )
});

impl Lexer {
    pub(super) fn inline(&mut self, source: &str) -> Vec<Inline> {
        if self.depth >= MAX_NESTING {
            return vec![Inline::new(source, InlineKind::Text)];
        }
        self.depth += 1;
        let tokens = self.inline_inner(source);
        self.depth -= 1;
        tokens
    }

    fn inline_inner(&mut self, source: &str) -> Vec<Inline> {
        let extensions = self.extensions;
        let math_starts: Vec<_> = if extensions && source.contains(['$', '\\']) {
            source
                .bytes()
                .enumerate()
                .filter_map(|(i, b)| {
                    (b == b'$'
                        || (b == b'\\'
                            && source
                                .as_bytes()
                                .get(i + 1)
                                .is_some_and(|b| matches!(b, b'(' | b'['))))
                    .then_some(i)
                })
                .collect()
        } else {
            Vec::new()
        };
        let mut masked = None;
        let mut tokens = Vec::new();
        let mut prev = "";
        let mut rest = source;
        while !rest.is_empty() {
            let first = rest.as_bytes()[0];
            let prior = std::mem::take(&mut prev);
            let mut next = None;
            if extensions
                && matches!(first, b'$' | b'\\')
                && let Some((raw, text, pending)) = math::inline(rest)
            {
                next = Some(Inline::new(
                    raw,
                    InlineKind::Math {
                        text: text.into(),
                        pending,
                    },
                ));
            }
            if next.is_none() {
                next = match first {
                    b'\\' => INLINE_ESCAPE
                        .captures(rest)
                        .map(|c| Inline::new(c.at(0), InlineKind::Escape)),
                    b'<' => self.tag(rest),
                    b'[' | b'!' => self.link(rest).or_else(|| self.reference(rest)),
                    b'*' | b'_' => {
                        let mask =
                            masked.get_or_insert_with(|| Masked::new(source, self.masked(source)));
                        self.emphasis(source, rest, mask, prior)
                    }
                    b'`' => INLINE_CODE.captures(rest).map(|c| {
                        let mut text = c.at(2).replace('\n', " ");
                        if text.starts_with(' ')
                            && text.ends_with(' ')
                            && text.bytes().any(|b| b != b' ')
                        {
                            text.remove(0);
                            text.pop();
                        }
                        Inline::new(c.at(0), InlineKind::Code(text))
                    }),
                    _ => None,
                };
            }
            if next.is_none() && matches!(first, b' ' | b'\\') {
                next = INLINE_BR
                    .captures(rest)
                    .map(|c| Inline::new(c.at(0), InlineKind::Break));
            }
            if next.is_none()
                && rest.starts_with("~~")
                && let Some(c) = STRICT_DELETE.captures(rest)
            {
                next = Some(Inline::new(
                    c.at(0),
                    InlineKind::Delete(self.inline(c.at(2))),
                ));
            }
            if next.is_none()
                && first == b'<'
                && let Some(c) = INLINE_AUTOLINK.captures(rest)
            {
                let text = c.at(1);
                let href = if c.at(2) == "@" {
                    format!("mailto:{text}")
                } else {
                    text.to_string()
                };
                next = Some(link_token(c.at(0), text, href));
            }
            if next.is_none()
                && !self.in_link
                && (first.is_ascii_alphanumeric() || matches!(first, b'.' | b'_' | b'+' | b'-'))
            {
                next = url(rest, extensions);
            }
            if let Some(token) = next.filter(|t| !t.raw.is_empty()) {
                rest = &rest[token.raw.len()..];
                push_token(&mut tokens, token);
                continue;
            }
            let offset = source.len() - rest.len();
            let end = math_starts
                .get(math_starts.partition_point(|i| *i <= offset))
                .map_or(rest.len(), |i| i - offset);
            let text = INLINE_TEXT.captures(&rest[..end]).map_or_else(
                || {
                    let len = rest
                        .chars()
                        .next()
                        .expect("Nonempty inline source")
                        .len_utf8();
                    &rest[..len]
                },
                |m| m.at(0),
            );
            rest = &rest[text.len()..];
            let last = text
                .char_indices()
                .next_back()
                .map_or("", |(at, _)| &text[at..]);
            prev = if last != "_" { last } else { prior };
            push_text(&mut tokens, text);
        }
        tokens
    }

    fn tag(&mut self, source: &str) -> Option<Inline> {
        let c = INLINE_TAG.captures(source)?;
        let raw = c.at(0);
        if !self.in_link && OTHER_START_ATAG.matches(raw) {
            self.in_link = true;
        } else if self.in_link && OTHER_END_ATAG.matches(raw) {
            self.in_link = false;
        }
        if !self.in_raw_block && OTHER_START_PRE_SCRIPT_TAG.matches(raw) {
            self.in_raw_block = true;
        } else if self.in_raw_block && OTHER_END_PRE_SCRIPT_TAG.matches(raw) {
            self.in_raw_block = false;
        }
        Some(Inline::new(raw, InlineKind::Html))
    }

    fn link(&mut self, source: &str) -> Option<Inline> {
        let cap = INLINE_LINK.captures(source)?;
        let mut raw = cap.at(0);
        let label = cap.at(1);
        let mut href = cap.at(2);
        let url = trim(href);
        if let Some(rest) = url.strip_prefix('<') {
            let content = rest.strip_suffix('>')?;
            if content.bytes().rev().take_while(|b| *b == b'\\').count() % 2 != 0 {
                return None;
            }
        } else {
            let mut depth = 0;
            let mut escaped = false;
            for (i, c) in href.char_indices() {
                if escaped {
                    escaped = false;
                    continue;
                }
                match c {
                    '\\' => escaped = true,
                    '(' => depth += 1,
                    ')' if depth == 0 => {
                        let len = usize::from(raw.starts_with('!')) + 4 + label.len() + i;
                        raw = trim(raw.get(..len).unwrap_or(raw));
                        href = &href[..i];
                        break;
                    }
                    ')' => depth -= 1,
                    _ => {}
                }
            }
            if depth != 0 && href.contains(')') {
                return None;
            }
        }
        let href = trim(href);
        let href = href
            .strip_prefix('<')
            .and_then(|s| s.strip_suffix('>'))
            .unwrap_or(href);
        self.output_link(raw, label, unescape(href).into_owned())
    }

    fn reference(&mut self, source: &str) -> Option<Inline> {
        let cap = INLINE_REFLINK
            .captures(source)
            .or_else(|| INLINE_NOLINK.captures(source))?;
        let label = cap.at(1);
        let reference = cap.group(2).unwrap_or(label);
        if let Some(href) = self.definitions.get(&normalize_label(reference)) {
            self.output_link(cap.at(0), label, href.clone())
        } else {
            Some(Inline::new(&source[..1], InlineKind::Text))
        }
    }

    fn output_link(&mut self, raw: &str, label: &str, href: String) -> Option<Inline> {
        let text = OTHER_OUTPUT_LINK_REPLACE.replace(label, |c, s| s.push_str(c.at(1)));
        let image = raw.starts_with('!');
        self.in_link = true;
        let outer_link = std::mem::take(&mut self.link_emitted);
        let outer_raw_block = self.in_raw_block;
        let content = self.inline(&text);
        let has_link = std::mem::replace(&mut self.link_emitted, outer_link);
        self.in_link = false;
        let kind = if image {
            InlineKind::Image(text.into_owned())
        } else {
            if has_link {
                self.in_raw_block = outer_raw_block;
                return None;
            }
            self.link_emitted = true;
            InlineKind::Link {
                text: text.into_owned(),
                href,
                content,
            }
        };
        Some(Inline::new(raw, kind))
    }

    fn masked<'a>(&self, source: &'a str) -> Cow<'a, str> {
        let mut masked = Cow::Borrowed(source);
        if !self.definitions.is_empty()
            && source.contains('[')
            && let Cow::Owned(replacement) =
                INLINE_REFLINK_SEARCH.replace(source, |m, s| self.mask_reference(m.at(0), s))
        {
            masked = Cow::Owned(replacement);
        }
        if masked.contains('\\')
            && let Cow::Owned(replacement) = INLINE_ANY_PUNCTUATION.replace(&masked, |m, s| {
                s.extend(std::iter::repeat_n('+', m.at(0).encode_utf16().count()));
            })
        {
            masked = Cow::Owned(replacement);
        }
        if masked.contains(['[', '`', '<'])
            && let Cow::Owned(replacement) = INLINE_BLOCK_SKIP.replace(&masked, |m, s| {
                let context = m.at(2);
                let len = m.at(0).encode_utf16().count() - context.encode_utf16().count();
                s.push_str(context);
                push_mask(s, len);
            })
        {
            masked = Cow::Owned(replacement);
        }
        masked
    }

    fn mask_reference(&self, raw: &str, out: &mut String) {
        let Some(start) = self.reference_start(raw) else {
            out.push_str(raw);
            return;
        };
        if start > 1 && !raw.starts_with('!') {
            let label = &raw[1..start - 1];
            if self.link_in_text(label) {
                out.push('[');
                out.push_str(
                    &INLINE_REFLINK_SEARCH.replace(label, |m, s| self.mask_reference(m.at(0), s)),
                );
                out.push(']');
                push_mask(out, raw[start..].encode_utf16().count());
                return;
            }
        }
        push_mask(out, raw.encode_utf16().count());
    }

    fn reference_start(&self, raw: &str) -> Option<usize> {
        let start = raw.rfind('[')?;
        self.definitions
            .contains_key(&raw[start + 1..raw.len() - 1])
            .then_some(start)
    }

    fn link_in_text(&self, text: &str) -> bool {
        if !text.contains('[') {
            return false;
        }
        for m in INLINE_BLOCK_SKIP.all(text) {
            let start = m.range(0).expect("Match has a whole range").start;
            if INLINE_LINK.matches(m.at(0)) && !text[..start].ends_with('!') {
                return true;
            }
        }
        for m in INLINE_REFLINK_SEARCH.all(text) {
            let raw = m.at(0);
            if !raw.starts_with('!')
                && let Some(start) = self.reference_start(raw)
                && (start <= 1 || !self.link_in_text(&raw[1..start - 1]))
            {
                return true;
            }
        }
        false
    }

    fn emphasis(
        &mut self,
        source: &str,
        rest: &str,
        mask: &Masked<'_>,
        prev: &str,
    ) -> Option<Inline> {
        let opening = INLINE_EM_STRONG_LDELIM.captures(rest)?;
        let lead = (1..=4).find_map(|i| opening.group(i))?;
        let lead_punctuation = opening.group(1).or_else(|| opening.group(3));
        let prev_is_astral = prev.chars().next().is_some_and(|c| c.len_utf16() == 2);
        let prev_js = if prev_is_astral { "" } else { prev };
        if opening.group(4).is_some() && OTHER_UNICODE_ALPHA_NUMERIC.matches(prev_js) {
            return None;
        }
        let prefix_len = source.len() - rest.len();
        let mask_offset = mask.mask_offset(prefix_len)?;
        let before = &mask.text[..mask_offset];
        let cjk_prev = !prev.is_empty() && previous_is_cjk(before);
        if lead_punctuation.is_some()
            && !prev.is_empty()
            && !INLINE_PUNCTUATION.matches(prev_js)
            && !cjk_prev
            && !CJK.matches(lead)
        {
            return None;
        }
        let open = opening.at(0).len() - lead.len();
        let right = &mask.text[mask_offset + open..];
        let rule = if rest.starts_with('*') {
            &*CJK_AST
        } else {
            &*CJK_UND
        };
        let prev_same = prev.as_bytes().first() == rest.as_bytes().first();
        let mut total = open as isize;
        let mut middle = 0;
        for m in rule.all(right) {
            let Some((group, delim)) = (1..=6).find_map(|i| m.group(i).map(|d| (i, d))) else {
                continue;
            };
            let range = m.range(0).expect("Match has a whole range");
            let char_before = first_char(m.at(0));
            let char_after = first_char(&right[range.end..]);
            let adjacent = group <= 4 && (CJK.matches(char_before) || CJK.matches(char_after));
            let len = delim.len();
            if matches!(group, 3 | 4) && !adjacent {
                total += len as isize;
                continue;
            }
            if group >= 5 || adjacent {
                if open % 3 != 0 && (open + len) % 3 == 0 {
                    middle += len as isize;
                    continue;
                }
                if prev_same && group >= 5 {
                    break;
                }
            }
            total -= len as isize;
            if total > 0 {
                continue;
            }
            let len = len.min((len as isize + total + middle).max(0) as usize);
            let close = range.start + char_before.len() + len;
            let end = mask
                .source_offset(mask_offset + open + close)?
                .checked_sub(prefix_len)?;
            let raw = rest.get(..end)?;
            let delimiters = if open.min(len) % 2 == 1 { 1 } else { 2 };
            let content = self.inline(raw.get(delimiters..end.checked_sub(delimiters)?)?);
            return Some(Inline::new(
                raw,
                if delimiters == 1 {
                    InlineKind::Emphasis(content)
                } else {
                    InlineKind::Strong(content)
                },
            ));
        }
        None
    }
}

fn push_mask(out: &mut String, length: usize) {
    if length >= 2 {
        out.push('[');
        out.extend(std::iter::repeat_n('a', length - 2));
        out.push(']');
    }
}

fn push_token(tokens: &mut Vec<Inline>, token: Inline) {
    if matches!(token.kind, InlineKind::Text)
        && let Some(last) = tokens.last_mut()
        && matches!(last.kind, InlineKind::Text)
    {
        last.raw.push_str(&token.raw);
    } else {
        tokens.push(token);
    }
}

fn push_text(tokens: &mut Vec<Inline>, text: &str) {
    if let Some(last) = tokens.last_mut()
        && matches!(last.kind, InlineKind::Text)
    {
        last.raw.push_str(text);
    } else {
        tokens.push(Inline::new(text, InlineKind::Text));
    }
}

fn link_token(raw: &str, text: &str, href: String) -> Inline {
    Inline::new(
        raw,
        InlineKind::Link {
            text: text.into(),
            href,
            content: vec![Inline::new(text, InlineKind::Text)],
        },
    )
}

fn url(source: &str, cjk: bool) -> Option<Inline> {
    let (raw, mut href) = bare_url(source)?;
    if cjk
        && let Some(at) = raw
            .char_indices()
            .find_map(|(i, c)| cjk_punctuation(c.encode_utf8(&mut [0; 4])).then_some(i))
    {
        let (raw, shortened) = bare_url(&raw[..at])?;
        href = shortened;
        return Some(link_token(raw, raw, href));
    }
    Some(link_token(raw, raw, href))
}

fn bare_url(source: &str) -> Option<(&str, String)> {
    let cap = INLINE_URL.captures(source)?;
    let mut raw = cap.at(0);
    if cap.at(2) == "@" {
        return Some((raw, format!("mailto:{raw}")));
    }
    loop {
        let shortened = INLINE_BACKPEDAL.captures(raw).map_or("", |c| c.at(0));
        if shortened.len() == raw.len() {
            break;
        }
        raw = shortened;
    }
    if raw.is_empty() {
        return None;
    }
    Some((
        raw,
        if cap.at(1) == "www." {
            format!("http://{raw}")
        } else {
            raw.to_string()
        },
    ))
}

fn first_char(s: &str) -> &str {
    &s[..s.chars().next().map_or(0, char::len_utf8)]
}

fn previous_is_cjk(s: &str) -> bool {
    let mut chars = s.char_indices().rev();
    let Some((mut i, mut c)) = chars.next() else {
        return false;
    };
    if matches!(c, '\u{fe00}'..='\u{fe0e}')
        && let Some((index, prior)) = chars.next()
    {
        i = index;
        c = prior;
    }
    matches!(c, '\u{e0100}'..='\u{e01ef}') || CJK.matches(&s[i..i + c.len_utf8()])
}

struct Masked<'a> {
    text: Cow<'a, str>,
    original: Offsets,
    masked: Offsets,
}

impl<'a> Masked<'a> {
    fn new(source: &str, text: Cow<'a, str>) -> Self {
        let (original, masked) = if matches!(text, Cow::Borrowed(_)) {
            (Offsets::default(), Offsets::default())
        } else {
            (Offsets::new(source), Offsets::new(&text))
        };
        Self {
            text,
            original,
            masked,
        }
    }

    fn mask_offset(&self, byte: usize) -> Option<usize> {
        self.masked.byte(self.original.units(byte))
    }

    fn source_offset(&self, byte: usize) -> Option<usize> {
        self.original.byte(self.masked.units(byte))
    }
}

#[derive(Default)]
struct Offsets(Vec<Offset>);

struct Offset {
    byte_end: usize,
    unit_start: usize,
    unit_end: usize,
}

impl Offsets {
    fn new(text: &str) -> Self {
        let mut extra = 0;
        let offsets = text
            .char_indices()
            .filter_map(|(i, c)| {
                if c.is_ascii() {
                    return None;
                }
                let unit_start = i - extra;
                let unit_end = unit_start + c.len_utf16();
                extra += c.len_utf8() - c.len_utf16();
                Some(Offset {
                    byte_end: i + c.len_utf8(),
                    unit_start,
                    unit_end,
                })
            })
            .collect();
        Self(offsets)
    }

    fn units(&self, byte: usize) -> usize {
        let i = self.0.partition_point(|p| p.byte_end <= byte);
        self.0[..i]
            .last()
            .map_or(byte, |p| byte - (p.byte_end - p.unit_end))
    }

    fn byte(&self, units: usize) -> Option<usize> {
        let i = self.0.partition_point(|p| p.unit_end <= units);
        if self.0.get(i).is_some_and(|p| p.unit_start < units) {
            return None;
        }
        Some(
            self.0[..i]
                .last()
                .map_or(units, |p| units + (p.byte_end - p.unit_end)),
        )
    }
}
