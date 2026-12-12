use std::sync::LazyLock;

use regex::Regex;

use super::{trim, whitespace};

static DOLLAR: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^ {0,3}\$\$[ \t]*\n?(?s:(.*?))\$\$[ \t]*(?:\n|$)").expect("Valid math rule")
});
static BRACKET: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^ {0,3}\\\[[ \t]*\n?(?s:(.*?))\\\][ \t]*(?:\n|$)").expect("Valid math rule")
});
static DELIMITER: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^ {0,3}\|?[ \t]*:?-+:?[ \t]*(?:\|[ \t]*:?-+:?[ \t]*)*\|?[ \t]*$")
        .expect("Valid table delimiter rule")
});
static PENDING: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\\[A-Za-z]+|[_^=+*/<>()\[\]|±≤≥≠≈∈→⇒∞∫∑√-]").expect("Valid pending math rule")
});

fn prefix(source: &str, delimiter: &str) -> Option<usize> {
    let body = source.trim_start_matches(' ');
    (source.len() - body.len() <= 3 && body.starts_with(delimiter))
        .then_some(source.len() - body.len())
}

fn starts_block(line: &str) -> bool {
    prefix(line, "$$").is_some() || prefix(line, "\\[").is_some()
}

#[derive(Default)]
pub(super) struct BlockStarts(Vec<(usize, Option<usize>)>);

impl BlockStarts {
    pub(super) fn new(source: &str) -> Self {
        let mut starts = Vec::new();
        if source.contains(['$', '\\']) {
            let mut offset: usize = 0;
            let mut blank = None;
            for line in source.split_inclusive('\n') {
                if line.trim_start_matches([' ', '\t']) == "\n" {
                    blank = offset.checked_sub(1);
                } else if starts_block(line) {
                    starts.push((offset, blank));
                }
                offset += line.len();
            }
        }
        Self(starts)
    }

    pub(super) fn after_first(&self, source: &str, offset: usize) -> Option<usize> {
        let first = source.chars().next()?;
        let skipped = first.len_utf8();
        if first.len_utf16() == 1 && starts_block(&source[skipped..]) {
            return Some(skipped);
        }
        let &(start, blank) = self
            .0
            .get(self.0.partition_point(|(start, _)| *start <= offset))?;
        // A blank line only counts if both of its newlines are in Marked's sliced source.
        if blank.is_some_and(|blank| blank >= offset + skipped) {
            return None;
        }
        Some(start - offset)
    }
}

fn table_start(source: &str) -> bool {
    let mut prior = "";
    for line in source.split('\n') {
        if (prior.contains('|') || line.contains('|')) && DELIMITER.is_match(line) {
            return true;
        }
        prior = line;
    }
    false
}

pub(super) fn block(source: &str) -> Option<(&str, &str, bool)> {
    let (offset, marker, rule) = if let Some(offset) = prefix(source, "$$") {
        (offset, "$$", &*DOLLAR)
    } else {
        (prefix(source, "\\[")?, "\\[", &*BRACKET)
    };
    if let Some(c) = rule.captures(source) {
        let text = c.get(1)?.as_str();
        if !text.is_empty() && !table_start(text) {
            return Some((c.get(0)?.as_str(), trim(text), false));
        }
    }
    let text = source[offset + 2..].trim_start_matches([' ', '\t']);
    let text = text.strip_prefix('\n').unwrap_or(text);
    if !text.is_empty() && (marker == "\\[" || PENDING.is_match(text)) && !table_start(text) {
        Some((source, text, true))
    } else {
        None
    }
}

pub(super) fn inline(source: &str) -> Option<(&str, &str, bool)> {
    let (opening, closing) = if source.starts_with("$$") {
        ("$$", "$$")
    } else if source.starts_with("\\(") {
        ("\\(", "\\)")
    } else if source.starts_with("\\[") {
        ("\\[", "\\]")
    } else if source.starts_with('$') && !source[1..].starts_with(whitespace) {
        ("$", "$")
    } else {
        return None;
    };
    let rest = &source[opening.len()..];
    let mut offset = opening.len();
    let mut end = None;
    while let Some(found) = source[offset..].find(closing) {
        let index = offset + found;
        if source[..index]
            .bytes()
            .rev()
            .take_while(|b| *b == b'\\')
            .count()
            % 2
            == 0
        {
            end = Some(index);
            break;
        }
        offset = index + closing.len();
    }
    let Some(end) = end else {
        return (opening.starts_with('\\')
            || (!rest.starts_with(|c: char| c.is_ascii_digit())
                && !rest.contains('\n')
                && PENDING.is_match(rest)))
        .then_some((source, rest, true));
    };
    let text = &source[opening.len()..end];
    let after = &source[end + closing.len()..];
    if text.is_empty() || text.contains('\n') {
        return None;
    }
    if opening == "$"
        && (text.ends_with(whitespace)
            || after.starts_with(|c: char| c.is_ascii_digit())
            || (environment_variable(text)
                && after.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_'))
            || text.contains('`'))
    {
        return None;
    }
    Some((&source[..end + closing.len()], text, false))
}

fn environment_variable(text: &str) -> bool {
    let mut chars = text.chars();
    if !chars
        .next()
        .is_some_and(|c| c.is_ascii_uppercase() || c == '_')
    {
        return false;
    }
    match chars.find(|c| !(c.is_ascii_uppercase() || c.is_ascii_digit() || *c == '_')) {
        None => true,
        Some(c) => !c.is_ascii_alphanumeric() && !whitespace(c) && chars.next().is_none(),
    }
}
