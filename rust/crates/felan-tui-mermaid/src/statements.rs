use crate::{
    Properties,
    labels::{src_lines, trim, whitespace, words},
};

pub(crate) fn split_statements(line: &str) -> impl Iterator<Item = &str> {
    let mut chars = line.char_indices();
    let mut quoted = false;
    let mut start = 0;
    let mut finished = false;
    std::iter::from_fn(move || {
        if finished {
            return None;
        }
        for (i, c) in chars.by_ref() {
            if c == '"' {
                quoted = !quoted;
            } else if !quoted && c == ';' {
                let out = trim(&line[start..i]);
                start = i + 1;
                if !out.is_empty() {
                    return Some(out);
                }
            } else if !quoted && c == '%' && line[i..].starts_with("%%") {
                finished = true;
                let out = trim(&line[start..i]);
                return (!out.is_empty()).then_some(out);
            }
        }
        finished = true;
        let out = trim(&line[start..]);
        (!out.is_empty()).then_some(out)
    })
}

pub(crate) fn frontmatter_end(lines: &[&str]) -> usize {
    let first = lines.iter().position(|line| !trim(line).is_empty());
    match first {
        Some(i) if trim(lines[i]) == "---" => lines[i + 1..]
            .iter()
            .position(|line| trim(line) == "---")
            .map_or(lines.len(), |j| i + j + 2),
        _ => 0,
    }
}

pub(crate) fn statements_of(src: &str) -> Vec<&str> {
    let lines: Vec<_> = src_lines(src).collect();
    lines[frontmatter_end(&lines)..]
        .iter()
        .flat_map(|line| split_statements(line))
        .collect()
}

pub(crate) fn frontmatter_title(src: &str) -> Option<&str> {
    let lines: Vec<_> = src_lines(src).collect();
    let end = frontmatter_end(&lines);
    let (_, title) = lines[..end]
        .iter()
        .filter_map(|line| line.split_once(':'))
        .find(|(key, _)| key.trim_end_matches(whitespace) == "title")?;
    let title = trim(title);
    let title = trim(
        crate::labels::unwrap(title, "\"", "\"")
            .or_else(|| crate::labels::unwrap(title, "'", "'"))
            .unwrap_or(title),
    );
    (!title.is_empty()).then_some(title)
}

pub(crate) fn split_top(s: &str, is_sep: impl Fn(char) -> bool) -> Vec<&str> {
    let mut out = Vec::new();
    let mut quoted = false;
    let mut depth = 0usize;
    let mut start = 0;
    for (i, c) in s.char_indices() {
        if c == '"' {
            quoted = !quoted;
        } else if !quoted && c == '(' {
            depth += 1;
        } else if !quoted && c == ')' {
            depth = depth.saturating_sub(1);
        }
        if !quoted && depth == 0 && is_sep(c) {
            if i > start {
                out.push(&s[start..i]);
            }
            start = i + c.len_utf8();
        }
    }
    if start < s.len() {
        out.push(&s[start..]);
    }
    out
}

pub(crate) fn first_word(s: &str) -> &str {
    words(s).next().unwrap_or_default()
}

fn comma_words(s: &str) -> Vec<&str> {
    s.split(',').map(trim).filter(|s| !s.is_empty()).collect()
}

pub(crate) fn parse_class_assign(rest: &str) -> Option<(Vec<&str>, Vec<&str>)> {
    let (ids, classes) = trim(rest).rsplit_once(whitespace)?;
    Some((comma_words(ids), comma_words(classes)))
}

pub(crate) fn parse_class_def(rest: &str) -> Option<(Vec<&str>, Properties)> {
    let (names, body) = trim(rest).split_once(whitespace)?;
    let names = comma_words(names);
    let props = split_top(trim(body), |c| c == ',')
        .into_iter()
        .filter_map(|s| s.split_once(':'))
        .map(|(k, v)| (trim(k), trim(v)))
        .filter(|(k, v)| !k.is_empty() && !v.is_empty())
        .map(|(k, v)| (k.to_owned(), v.to_owned()))
        .collect();
    (!names.is_empty()).then_some((names, props))
}

pub(crate) fn parse_href(rest: &str) -> Option<(&str, &str)> {
    let mut w = words(rest);
    let id = w.next()?;
    if matches!(w.next(), Some("call" | "callback")) {
        return None;
    }
    let mut rest = rest;
    while let Some((_, tail)) = rest.split_once('"') {
        let (url, end) = tail.split_once('"')?;
        if !url.is_empty() {
            return Some((id, url));
        }
        rest = end;
    }
    None
}

pub(crate) fn split_colon(s: &str) -> Option<(&str, &str)> {
    let mut start = 0;
    while let Some(i) = s[start..].find(':') {
        let i = start + i;
        let run = s[i..].bytes().take_while(|&b| b == b':').count();
        if run < 3 {
            return Some((&s[..i], &s[i + 1..]));
        }
        start = i + run;
    }
    None
}

pub(crate) fn take_tags(token: &str) -> (&str, impl Iterator<Item = &str>) {
    let split = token.split_once(":::").filter(|(id, _)| !id.is_empty());
    let (id, tags) = split.unwrap_or((token, ""));
    (id, tags.split(":::").filter(|s| !s.is_empty()))
}
