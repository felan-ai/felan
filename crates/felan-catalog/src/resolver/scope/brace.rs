use std::borrow::Cow;

const MAX_BYTES: usize = 1_048_576;
const MAX_RESULTS: usize = 1024;

pub(super) fn expand(pattern: &str) -> Option<Vec<String>> {
    if !pattern.split('{').skip(1).any(|s| s.contains('}')) {
        return Some(vec![pattern.to_owned()]);
    }
    let mut budget = MAX_BYTES;
    let mut results = expand_inner(pattern, &mut budget, 0)?;
    for value in &mut results {
        *value = unescape(value);
    }
    Some(results)
}

fn expand_inner(s: &str, budget: &mut usize, depth: usize) -> Option<Vec<String>> {
    if depth > 64 {
        return None;
    }
    let mut acc = vec![String::new()];
    let mut input = Cow::Borrowed(s);
    let mut offset = 0;
    let mut rewrites = 0;
    let mut first_group = true;
    let mut drop_empty = false;
    loop {
        let s = &input[offset..];
        let Some((start, end)) = balanced(s) else {
            break;
        };
        let prefix = &s[..start];
        let body = &s[start + 1..end];
        let tail = &s[end + 1..];
        let values = if prefix.ends_with('$')
            || (depth == 0 && offset == 0 && start == 0 && body.is_empty())
        {
            vec![s[start..=end].to_owned()]
        } else if let Some(range) = sequence(body) {
            range?
        } else if unescaped_comma(body) {
            drop_empty |= first_group && depth == 0;
            let parts = split_commas(body);
            let wrap = parts.len() == 1;
            let mut values = Vec::new();
            for part in parts {
                for value in expand_inner(part, budget, depth + 1)? {
                    if values.len() == MAX_RESULTS {
                        return None;
                    }
                    values.push(if wrap { format!("{{{value}}}") } else { value });
                }
            }
            values
        } else if tail
            .split_once(',')
            .is_some_and(|(_, rest)| !rest.starts_with(',') && rest.contains('}'))
        {
            rewrites += 1;
            if rewrites > 64 {
                return None;
            }
            *budget = budget.checked_sub(s.len() + 1)?;
            input = Cow::Owned(format!("{}\\{}", &s[..end], &s[end..]));
            offset = 0;
            continue;
        } else {
            break;
        };
        first_group = false;
        if values.len() == 1 {
            *budget = budget.checked_sub((prefix.len() + values[0].len()) * acc.len())?;
            for a in &mut acc {
                a.push_str(prefix);
                a.push_str(&values[0]);
            }
        } else {
            let size = acc.len().checked_mul(values.len())?;
            if size > MAX_RESULTS {
                return None;
            }
            let mut next = Vec::with_capacity(size);
            for a in &acc {
                for v in &values {
                    *budget = budget.checked_sub(a.len() + prefix.len() + v.len())?;
                    next.push(format!("{a}{prefix}{v}"));
                }
            }
            acc = next;
        }
        offset += end + 1;
    }
    let s = &input[offset..];
    for a in &mut acc {
        *budget = budget.checked_sub(s.len())?;
        a.push_str(s);
    }
    if drop_empty {
        acc.retain(|s| !s.is_empty());
    }
    Some(acc)
}

fn balanced(s: &str) -> Option<(usize, usize)> {
    let mut stack = Vec::new();
    let mut found = None;
    let mut chars = s.char_indices();
    while let Some((i, c)) = chars.next() {
        match c {
            '\\' => {
                chars.next();
            }
            '{' => stack.push(i),
            '}' => {
                if let Some(start) = stack.pop() {
                    if stack.is_empty() {
                        return Some((start, i));
                    }
                    if found.is_none_or(|(earlier, _)| start < earlier) {
                        found = Some((start, i));
                    }
                }
            }
            _ => {}
        }
    }
    found
}

fn unescaped_comma(s: &str) -> bool {
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            chars.next();
        } else if c == ',' {
            return true;
        }
    }
    false
}

fn split_commas(s: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut start = 0;
    let mut rest = s;
    while let Some((open, close)) = balanced(rest) {
        let end = s.len() - rest.len();
        split_at_commas(s, &mut parts, &mut start, end, end + open);
        rest = &rest[close + 1..];
    }
    split_at_commas(s, &mut parts, &mut start, s.len() - rest.len(), s.len());
    parts.push(&s[start..]);
    parts
}

fn split_at_commas<'a>(
    s: &'a str,
    parts: &mut Vec<&'a str>,
    start: &mut usize,
    begin: usize,
    end: usize,
) {
    let mut chars = s[begin..end].char_indices();
    while let Some((i, c)) = chars.next() {
        if c == '\\' {
            chars.next();
        } else if c == ',' {
            parts.push(&s[*start..begin + i]);
            *start = begin + i + 1;
        }
    }
}

fn unescape(s: &str) -> String {
    let mut out = String::new();
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\\' && chars.peek().is_some_and(|c| "\\{},.".contains(*c)) {
            out.extend(chars.next());
        } else {
            out.push(c);
        }
    }
    out
}

fn sequence(body: &str) -> Option<Option<Vec<String>>> {
    let mut parts = body.split("..");
    let lo = parts.next()?;
    let hi = parts.next()?;
    let step = parts.next().unwrap_or("1");
    let digits = |s: &str| {
        let s = s.strip_prefix('-').unwrap_or(s);
        !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())
    };
    let alpha = |s: &str| s.len() == 1 && s.as_bytes()[0].is_ascii_alphabetic();
    let letters = alpha(lo) && alpha(hi);
    if parts.next().is_some() || !digits(step) || !(letters || digits(lo) && digits(hi)) {
        return None;
    }
    Some((|| {
        let number = |s: &str| {
            if letters {
                Some(i128::from(s.as_bytes()[0]))
            } else {
                s.parse::<i128>().ok()
            }
        };
        let (start, end) = (number(lo)?, number(hi)?);
        let step_size = step.parse::<i128>().ok()?.checked_abs()?.max(1);
        let distance = end.checked_sub(start)?.checked_abs()?;
        let count = usize::try_from(distance / step_size).ok()?.checked_add(1)?;
        if count > MAX_RESULTS {
            return None;
        }
        let step_size = if end < start { -step_size } else { step_size };
        let pad = [lo, hi, step].iter().any(|s| {
            let s = s.strip_prefix('-').unwrap_or(s);
            s.len() > 1 && s.starts_with('0')
        });
        let width = if pad { lo.len().max(hi.len()) } else { 0 };
        if count.checked_mul(width)? > MAX_BYTES {
            return None;
        }
        Some(
            (0..count)
                .map(|i| {
                    let n = start + i as i128 * step_size;
                    if letters {
                        let c = char::from(n as u8);
                        if c == '\\' {
                            String::new()
                        } else {
                            c.to_string()
                        }
                    } else {
                        format!("{n:0width$}")
                    }
                })
                .collect(),
        )
    })())
}
