use std::sync::LazyLock;

use regex::Regex;

use crate::text::{trim, whitespace};

fn reads(name: &str) -> bool {
    matches!(
        name,
        "cat" | "find" | "grep" | "head" | "ls" | "rg" | "sed" | "stat" | "tail" | "wc"
    )
}

fn auxiliary(name: &str) -> bool {
    matches!(
        name,
        ":" | "["
            | "cd"
            | "echo"
            | "export"
            | "false"
            | "printf"
            | "pwd"
            | "set"
            | "test"
            | "true"
            | "unset"
    )
}

const WS: &str = r"[\x09-\x0d\x20\u{a0}\u{1680}\u{2000}-\u{200a}\u{2028}\u{2029}\u{202f}\u{205f}\u{3000}\u{feff}]";

pub(super) fn read_only_path(command: &str, is_path: impl Fn(&str) -> bool) -> Option<String> {
    static DYNAMIC: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"`|\$\(|\$\{|\$[A-Za-z_]|[<>]\(").expect("valid shell substitution pattern")
    });
    static NULL_REDIRECT: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(&format!(r"(?i)(?:[0-9]+|&)?{WS}*>{WS}*/dev/null(?-u:\b)"))
            .expect("valid shell redirection pattern")
    });
    static FIND_ACTION: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r"(?i)(?-u:\bfind\b)[^;&|\n]*(?:-delete|-exec(?:dir)?|-f(?:print0?|ls)|-ok(?:dir)?)",
        )
        .expect("valid find action pattern")
    });
    static SED_IN_PLACE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(&format!(
            r"(?i)(?-u:\bsed\b)[^;&|\n]*(?:{WS}-(?:[a-z]*i|i[a-z]*)(?-u:\b)|{WS}--in-place(?-u:\b))"
        ))
        .expect("valid sed option pattern")
    });
    if DYNAMIC.is_match(command) {
        return None;
    }
    let without_null = NULL_REDIRECT.replace_all(command, "");
    if without_null.contains('>') || FIND_ACTION.is_match(command) || SED_IN_PLACE.is_match(command)
    {
        return None;
    }
    let mut first = None;
    for segment in segments(&without_null)? {
        let Some((name, args)) = parse_command(segment) else {
            continue;
        };
        if reads(&name) {
            let path = operand(&name, &args, &is_path)?;
            if first.is_none() {
                first = Some(path.to_owned());
            }
        } else if !auxiliary(&name) {
            return None;
        }
    }
    first
}

fn segments(command: &str) -> Option<Vec<&str>> {
    let mut parts = Vec::new();
    let mut start = 0;
    let mut quote = None;
    let mut escaped = false;
    let mut comment = false;
    for (index, c) in command.char_indices() {
        if comment {
            if c == '\n' {
                comment = false;
                start = index + 1;
            }
        } else if escaped {
            escaped = false;
        } else if c == '\\' && quote != Some('\'') {
            escaped = true;
        } else if let Some(q) = quote {
            if c == q {
                quote = None;
            }
        } else if matches!(c, '\'' | '"') {
            quote = Some(c);
        } else if c == '#' && (start == index || command[start..index].ends_with(whitespace)) {
            if !trim(&command[start..index]).is_empty() {
                parts.push(&command[start..index]);
            }
            comment = true;
        } else if ";&|()\n".contains(c) {
            if !trim(&command[start..index]).is_empty() {
                parts.push(&command[start..index]);
            }
            start = index + 1;
        }
    }
    if quote.is_some() || escaped {
        return None;
    }
    if !comment && !trim(&command[start..]).is_empty() {
        parts.push(&command[start..]);
    }
    Some(parts)
}

fn words(segment: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut current = String::new();
    let mut started = false;
    let mut quote = None;
    let mut escaped = false;
    for c in segment.chars() {
        if escaped {
            current.push(c);
            escaped = false;
        } else if c == '\\' && quote != Some('\'') {
            escaped = true;
        } else if let Some(q) = quote {
            if c == q {
                quote = None;
            } else {
                current.push(c);
            }
        } else if matches!(c, '\'' | '"') {
            quote = Some(c);
        } else if whitespace(c) {
            if started {
                words.push(std::mem::take(&mut current));
            }
            started = false;
            continue;
        } else {
            current.push(c);
        }
        started = true;
    }
    if started {
        words.push(current);
    }
    words
}

fn parse_command(segment: &str) -> Option<(String, Vec<String>)> {
    let mut words = words(segment).into_iter();
    while let Some(token) = words.next() {
        if let Some((name, _)) = token.split_once('=') {
            let mut chars = name.bytes();
            if chars
                .next()
                .is_some_and(|c| c.is_ascii_alphabetic() || c == b'_')
                && chars.all(|c| c.is_ascii_alphanumeric() || c == b'_')
            {
                continue;
            }
        }
        let name = token
            .rsplit(['/', '\\'])
            .next()
            .unwrap_or_default()
            .to_lowercase();
        if matches!(
            name.as_str(),
            "!" | "builtin" | "command" | "do" | "elif" | "else" | "if" | "then"
        ) {
            continue;
        }
        if matches!(name.as_str(), "done" | "fi") {
            return Some(("true".into(), Vec::new()));
        }
        return Some((name, words.collect()));
    }
    None
}

fn operand<'a>(name: &str, args: &'a [String], is_path: &impl Fn(&str) -> bool) -> Option<&'a str> {
    let positionals = || {
        args.iter()
            .map(String::as_str)
            .filter(|arg| !arg.starts_with('-'))
    };
    let paths: Vec<_> = match name {
        "grep" | "rg" => {
            if args.iter().any(|arg| {
                arg.strip_prefix('-').is_some_and(|flags| {
                    flags.is_empty() || !flags.chars().all(|c| "FHiLlnsvwx".contains(c))
                })
            }) {
                return None;
            }
            positionals().skip(1).collect()
        }
        "sed" => {
            static SED_PROGRAM: LazyLock<Regex> = LazyLock::new(|| {
                Regex::new(r"^(?:(?:[0-9]+|\$)(?:,(?:[0-9]+|\$))?)?p$")
                    .expect("valid sed program pattern")
            });
            if args.iter().any(|arg| {
                arg.starts_with('-') && !matches!(arg.as_str(), "-n" | "--quiet" | "--silent")
            }) {
                return None;
            }
            let mut positionals = positionals();
            if !SED_PROGRAM.is_match(positionals.next()?) {
                return None;
            }
            positionals.collect()
        }
        "find" => args
            .iter()
            .map(String::as_str)
            .take_while(|arg| !arg.starts_with('-') && !matches!(*arg, "!" | "("))
            .collect(),
        "head" | "tail" => args
            .iter()
            .enumerate()
            .filter(|(index, arg)| {
                !arg.starts_with('-')
                    && !index
                        .checked_sub(1)
                        .is_some_and(|previous| matches!(args[previous].as_str(), "-n" | "-c"))
            })
            .map(|(_, arg)| arg.as_str())
            .collect(),
        _ => positionals().collect(),
    };
    paths
        .iter()
        .all(|path| is_path(path))
        .then(|| paths.first().copied())
        .flatten()
}
