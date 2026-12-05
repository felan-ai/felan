use std::collections::{BTreeSet, HashMap};
use std::sync::LazyLock;

use regex::Regex;

const CONTEXT_CHARACTERS: usize = 160;
const MAX_MATCHES_PER_QUERY: usize = 100;
const MAX_IDENTIFIER_QUERY_CHARACTERS: usize = 500;
const MAX_IDENTIFIER_TOKENS: usize = 32;
const MAX_MERGED_SNIPPET_BYTES: usize = 4_000;

static LETTER_OR_NUMBER: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[\p{L}\p{N}]+$").expect("valid Unicode character class"));
static FOLDED_LETTER_OR_NUMBER: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)^[\p{L}\p{N}]$").expect("valid Unicode character class"));

#[derive(Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Passage {
    pub(crate) query_indexes: Vec<usize>,
    pub(crate) match_count: usize,
    pub(crate) snippet: String,
}

pub(crate) fn passages(content: &str, queries: &[String]) -> (usize, bool, Vec<Passage>) {
    let mut matches = Vec::new();
    let mut truncated = false;
    for (query_index, query) in queries
        .iter()
        .enumerate()
        .filter(|(_, query)| !query.is_empty())
    {
        let variant = separator_aware_pattern(query);
        let literal = regex::escape(query);
        let mut located = BTreeSet::new();
        for pattern in std::iter::once(literal).chain(variant.iter().cloned()) {
            truncated |= scan(content, &pattern, variant.is_some(), &mut located);
        }
        truncated |= located.len() > MAX_MATCHES_PER_QUERY;
        matches.extend(
            located
                .into_iter()
                .take(MAX_MATCHES_PER_QUERY)
                .map(|(start, end)| (start, end, query_index)),
        );
    }
    let match_count = matches.len();
    if matches.is_empty() {
        return (0, truncated, Vec::new());
    }

    matches.sort_unstable();
    let units: Vec<_> = content.encode_utf16().collect();
    let mut previous_byte = 0;
    let mut start_units = 0;
    let mut contexts: Vec<_> = matches
        .into_iter()
        .map(|(start, end, query)| {
            start_units += content[previous_byte..start].encode_utf16().count();
            previous_byte = start;
            let end_units = start_units + content[start..end].encode_utf16().count();
            (
                start_units.saturating_sub(CONTEXT_CHARACTERS),
                (end_units + CONTEXT_CHARACTERS).min(units.len()),
                query,
            )
        })
        .collect();
    contexts.sort_unstable();
    (match_count, truncated, merge(&units, contexts))
}

fn identifier_separator(c: char) -> bool {
    matches!(c, '_' | '.' | '/' | '-' | ':')
}

fn separator_aware_pattern(query: &str) -> Option<String> {
    if query.encode_utf16().count() > MAX_IDENTIFIER_QUERY_CHARACTERS
        || !query.contains(identifier_separator)
    {
        return None;
    }
    let tokens: Vec<_> = query
        .split(identifier_separator)
        .filter(|token| !token.is_empty())
        .collect();
    if !(2..=MAX_IDENTIFIER_TOKENS).contains(&tokens.len())
        || query.starts_with(identifier_separator)
        || query.ends_with(identifier_separator)
        || tokens.iter().any(|token| !LETTER_OR_NUMBER.is_match(token))
    {
        return None;
    }
    Some(
        tokens
            .into_iter()
            .map(regex::escape)
            .collect::<Vec<_>>()
            .join(r"[ _./:\-]{1,8}"),
    )
}

fn scan(
    text: &str,
    pattern: &str,
    identifier: bool,
    located: &mut BTreeSet<(usize, usize)>,
) -> bool {
    let Ok(regex) = Regex::new(&format!("(?i){pattern}")) else {
        return false;
    };
    let mut offset = 0;
    let mut count = 0;
    while let Some(found) = regex.find_at(text, offset) {
        if identifier
            && (extends_identifier(text[..found.start()].chars().rev())
                || extends_identifier(text[found.end()..].chars()))
        {
            // A rejected boundary must not hide a later match that overlaps this candidate.
            offset = found.start()
                + text[found.start()..]
                    .chars()
                    .next()
                    .map_or(1, char::len_utf8);
            continue;
        }
        offset = found.end();
        located.insert((found.start(), found.end()));
        count += 1;
        if count > MAX_MATCHES_PER_QUERY {
            return true;
        }
    }
    false
}

fn extends_identifier(mut chars: impl Iterator<Item = char>) -> bool {
    let Some(c) = chars.next() else { return false };
    let c = if identifier_separator(c) {
        let Some(next) = chars.next() else {
            return false;
        };
        next
    } else {
        c
    };
    FOLDED_LETTER_OR_NUMBER.is_match(c.encode_utf8(&mut [0; 4]))
}

struct Range {
    start: usize,
    end: usize,
    queries: BTreeSet<usize>,
    count: usize,
}

fn merge(units: &[u16], contexts: Vec<(usize, usize, usize)>) -> Vec<Passage> {
    let mut ranges: Vec<Range> = Vec::new();
    for (start, end, query) in contexts {
        if let Some(current) = ranges.last_mut().filter(|current| start <= current.end) {
            let end = current.end.max(end);
            if snippet(units, current.start, end).len() <= MAX_MERGED_SNIPPET_BYTES {
                current.end = end;
                current.queries.insert(query);
                current.count += 1;
                continue;
            }
        }
        ranges.push(Range {
            start,
            end,
            queries: BTreeSet::from([query]),
            count: 1,
        });
    }

    let mut indexes = HashMap::new();
    let mut unique: Vec<Passage> = Vec::new();
    for range in ranges {
        let snippet = snippet(units, range.start, range.end);
        if let Some(&index) = indexes.get(&snippet) {
            let existing: &mut Passage = &mut unique[index];
            existing.query_indexes.extend(range.queries);
            existing.query_indexes.sort_unstable();
            existing.query_indexes.dedup();
            existing.match_count += range.count;
        } else {
            indexes.insert(snippet.clone(), unique.len());
            unique.push(Passage {
                query_indexes: range.queries.into_iter().collect(),
                match_count: range.count,
                snippet,
            });
        }
    }
    unique
}

fn snippet(units: &[u16], start: usize, end: usize) -> String {
    let mut text = String::new();
    if start > 0 {
        text.push('…');
    }
    let mut seen_text = false;
    let mut space = false;
    for c in char::decode_utf16(units[start..end].iter().copied()) {
        let c = c.unwrap_or(char::REPLACEMENT_CHARACTER);
        if crate::js_space(c) {
            space = seen_text;
        } else {
            if space {
                text.push(' ');
            }
            text.push(c);
            space = false;
            seen_text = true;
        }
    }
    if end < units.len() {
        text.push('…');
    }
    text
}
