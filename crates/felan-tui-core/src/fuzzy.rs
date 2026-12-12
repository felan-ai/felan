use crate::utils::js_whitespace;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct FuzzyMatch {
    pub matches: bool,
    pub score: f64,
}

fn score_positions(text: &[u16], positions: impl Iterator<Item = usize>) -> f64 {
    let mut score = 0.0;
    let mut last = None;
    let mut consecutive = 0;
    for i in positions {
        if last == i.checked_sub(1) {
            consecutive += 1;
            score -= f64::from(consecutive * 5);
        } else {
            consecutive = 0;
            if let Some(last) = last {
                score += ((i - last - 1) * 2) as f64;
            }
        }
        if i == 0
            || char::from_u32(u32::from(text[i - 1]))
                .is_some_and(|c| js_whitespace(c) || matches!(c, '-' | '_' | '.' | '/' | ':'))
        {
            score -= 10.0;
        }
        score += i as f64 * 0.1;
        last = Some(i);
    }
    score
}

fn match_query(query: &[u16], text: &[u16]) -> FuzzyMatch {
    if query.is_empty() {
        return FuzzyMatch {
            matches: true,
            score: 0.0,
        };
    }
    if query.len() > text.len() {
        return FuzzyMatch::default();
    }
    let mut last = 0;
    let positions = query
        .iter()
        .map_while(|key| {
            let i = last + text[last..].iter().position(|c| c == key)?;
            last = i + 1;
            Some(i)
        })
        .collect::<Vec<_>>();
    if positions.len() != query.len() {
        return FuzzyMatch::default();
    }
    let mut score = score_positions(text, positions.into_iter());
    for (i, part) in text.windows(query.len()).enumerate() {
        if part == query {
            score = score.min(score_positions(text, i..i + query.len()));
        }
    }
    if query == text {
        score -= 100.0;
    }
    FuzzyMatch {
        matches: true,
        score,
    }
}

struct Query {
    primary: Vec<u16>,
    swapped: Vec<u16>,
}

impl Query {
    fn new(query: &str) -> Self {
        let query = query.to_lowercase();
        let split = |first: fn(&u8) -> bool, second: fn(&u8) -> bool| {
            let i = query.as_bytes().iter().take_while(|b| first(b)).count();
            (i > 0 && i < query.len() && query.as_bytes()[i..].iter().all(second)).then_some(i)
        };
        let swapped = split(u8::is_ascii_lowercase, u8::is_ascii_digit)
            .or_else(|| split(u8::is_ascii_digit, u8::is_ascii_lowercase))
            .map_or_else(Vec::new, |i| {
                query[i..]
                    .bytes()
                    .chain(query[..i].bytes())
                    .map(u16::from)
                    .collect()
            });
        Self {
            primary: query.encode_utf16().collect(),
            swapped,
        }
    }

    fn find(&self, text: &[u16]) -> FuzzyMatch {
        let result = match_query(&self.primary, text);
        if result.matches || self.swapped.is_empty() {
            return result;
        }
        let mut swapped = match_query(&self.swapped, text);
        if swapped.matches {
            swapped.score += 5.0;
        }
        swapped
    }
}

pub fn fuzzy_match(query: &str, text: &str) -> FuzzyMatch {
    let text: Vec<_> = text.to_lowercase().encode_utf16().collect();
    Query::new(query).find(&text)
}

pub fn fuzzy_filter<'a, T>(
    items: &'a [T],
    query: &str,
    get_text: impl Fn(&T) -> &str,
) -> Vec<&'a T> {
    fuzzy_filter_with_penalty(items, query, get_text, |_| 0.0)
}

/// Adds a penalty once per item that matches every query token. Higher totals rank later.
/// Equal totals keep input order, NaN totals sort last, and tokenless queries skip the callback.
pub fn fuzzy_filter_with_penalty<'a, T>(
    items: &'a [T],
    query: &str,
    get_text: impl Fn(&T) -> &str,
    mut get_penalty: impl FnMut(&T) -> f64,
) -> Vec<&'a T> {
    let tokens: Vec<_> = query
        .split(|c| c == '/' || js_whitespace(c))
        .filter(|s| !s.is_empty())
        .map(Query::new)
        .collect();
    if tokens.is_empty() {
        return items.iter().collect();
    }
    let mut results: Vec<_> = items
        .iter()
        .filter_map(|item| {
            let text: Vec<_> = get_text(item).to_lowercase().encode_utf16().collect();
            let score = tokens.iter().try_fold(0.0, |score, token| {
                let found = token.find(&text);
                found.matches.then_some(score + found.score)
            })?;
            let total = score + get_penalty(item);
            let total = if total.is_nan() {
                f64::NAN.abs()
            } else {
                total
            };
            Some((total, item))
        })
        .collect();
    results.sort_by(|(a, _), (b, _)| a.total_cmp(b));
    results.into_iter().map(|(_, item)| item).collect()
}
