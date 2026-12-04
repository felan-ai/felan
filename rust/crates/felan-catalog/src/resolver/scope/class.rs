use regex::Regex;

const POSIX: &[(&str, &str, bool)] = &[
    ("[:alnum:]", r"\pL\p{Nl}\p{Nd}", false),
    ("[:alpha:]", r"\pL\p{Nl}", false),
    ("[:ascii:]", r"\x00-\x7f", false),
    ("[:blank:]", r"\p{Zs}\t", false),
    ("[:cntrl:]", r"\p{Cc}", false),
    ("[:digit:]", r"\p{Nd}", false),
    ("[:graph:]", r"\pZ\pC", true),
    ("[:lower:]", r"\p{Ll}", false),
    ("[:print:]", r"\pC", true),
    ("[:punct:]", r"\pP\pS", false),
    ("[:space:]", r"\pZ\t\r\n\x0b\x0c", false),
    ("[:upper:]", r"\p{Lu}", false),
    ("[:word:]", r"\pL\p{Nl}\p{Nd}\p{Pc}", false),
    ("[:xdigit:]", "A-Fa-f0-9", false),
];

pub(super) fn parse(s: &str) -> Option<(usize, Option<Regex>, Option<char>)> {
    let mut tail = &s[1..];
    let inverted = tail.starts_with(['!', '^']);
    if inverted {
        tail = &tail[1..];
    }
    let mut ranges = String::new();
    let mut negs = String::new();
    let mut open_range = None;
    let mut atom = None;
    let mut first = true;
    while let Some(mut c) = tail.chars().next() {
        if c == ']' && !first {
            let normal = if inverted { "^" } else { "" };
            let opposite = if inverted { "" } else { "^" };
            let re = match (ranges.is_empty(), negs.is_empty()) {
                (false, false) => format!(r"(?i)\A(?:[{normal}{ranges}]|[{opposite}{negs}])"),
                (false, true) => format!(r"(?i)\A[{normal}{ranges}]"),
                (true, false) => format!(r"(?i)\A[{opposite}{negs}]"),
                (true, true) => return Some((s.len(), None, None)),
            };
            return Some((s.len() - tail.len() + 1, Regex::new(&re).ok(), atom));
        }
        if let Some((name, expression, complement)) =
            POSIX.iter().find(|(n, _, _)| tail.starts_with(n))
        {
            if open_range.is_some() {
                return Some((s.len(), None, None));
            }
            if *complement {
                negs.push_str(expression);
            } else {
                ranges.push_str(expression);
            }
            first = false;
            atom = None;
            tail = &tail[name.len()..];
            continue;
        }
        tail = &tail[c.len_utf8()..];
        if c == '\\' {
            c = tail.chars().next()?;
            tail = &tail[c.len_utf8()..];
        }
        atom = (first && !inverted && tail.starts_with(']')).then_some(c);
        first = false;
        if let Some(start) = open_range.take() {
            if start < c {
                ranges.push_str(&format!(
                    r"\x{{{:x}}}-\x{{{:x}}}",
                    u32::from(start),
                    u32::from(c)
                ));
            } else if start == c {
                ranges.push_str(&format!(r"\x{{{:x}}}", u32::from(c)));
            }
        } else if tail.starts_with('-') && !tail.starts_with("-]") {
            open_range = Some(c);
            tail = &tail[1..];
        } else {
            ranges.push_str(&format!(r"\x{{{:x}}}", u32::from(c)));
            if tail.starts_with("-]") {
                ranges.push_str(r"\x{2d}");
                tail = &tail[1..];
            }
        }
    }
    None
}
