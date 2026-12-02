use super::{
    ReferenceRequest, ReferenceResult, ThinkingSuffix, compare, resolve_reference, split_suffix,
};
use crate::Model;
use regex::Regex;
use serde::Serialize;
use std::collections::HashSet;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScopedModel<'a> {
    pub model: &'a Model,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub thinking_level: Option<String>,
}
#[derive(Serialize)]
pub struct ScopeDiagnostic {
    #[serde(rename = "type")]
    pub kind: &'static str,
    pub code: &'static str,
    pub message: String,
    pub pattern: String,
}
#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Scope<'a> {
    pub scoped_models: Vec<ScopedModel<'a>>,
    pub diagnostics: Vec<ScopeDiagnostic>,
}

pub fn resolve_scope<'a, S: AsRef<str>>(
    patterns: &[S],
    models: impl IntoIterator<Item = &'a Model>,
) -> Scope<'a> {
    let mut result = Scope::default();
    let mut seen = HashSet::new();
    let models: Vec<_> = models.into_iter().collect();
    for pattern in patterns {
        let pattern = pattern.as_ref();
        let glob = pattern.contains(['*', '?', '[']);
        let (text, level) = if glob {
            split_suffix(pattern).map_or((pattern, None), |(p, l)| (p, Some(l.to_owned())))
        } else {
            (pattern, None)
        };
        let req = ReferenceRequest {
            text,
            provider: None,
            thinking_suffix: if glob {
                ThinkingSuffix::None
            } else {
                ThinkingSuffix::Lenient
            },
            fuzzy: !glob,
        };
        let mut warn = |code, message| {
            result.diagnostics.push(ScopeDiagnostic {
                kind: "warning",
                code,
                message,
                pattern: pattern.into(),
            })
        };
        let (matches, level, ambiguous) =
            match resolve_reference(&req, models.iter().copied(), |_| true) {
                ReferenceResult::Resolved {
                    model,
                    warning,
                    thinking_level,
                } => {
                    if let Some(w) = warning {
                        warn("invalid-thinking-level", w);
                    }
                    (vec![model], level.or(thinking_level), false)
                }
                ReferenceResult::Ambiguous {
                    candidates,
                    warning,
                    thinking_level,
                    ..
                } => {
                    if let Some(w) = warning {
                        warn("invalid-thinking-level", w);
                    }
                    (candidates, level.or(thinking_level), true)
                }
                ReferenceResult::NotFound { .. } if glob => {
                    let matcher = Glob::new(text);
                    let selected = models
                        .iter()
                        .copied()
                        .filter(|m| {
                            matcher.matches(&format!("{}/{}", m.provider, m.id))
                                || matcher.matches(&m.id)
                        })
                        .collect();
                    (selected, level, false)
                }
                ReferenceResult::NotFound { .. } => (vec![], level, false),
            };
        if matches.is_empty() {
            warn("no-match", format!("No models match pattern \"{pattern}\""));
        }
        if ambiguous {
            let mut providers: Vec<_> = matches.iter().map(|m| m.provider.as_str()).collect();
            providers.sort_by(|a, b| compare(a, b));
            providers.dedup();
            warn(
                "ambiguous",
                format!(
                    "Pattern \"{pattern}\" matches several providers: {}. Use provider/id to choose one.",
                    providers.join(", ")
                ),
            );
        }
        for model in matches {
            if seen.insert((
                &model.provider,
                &model.id,
                model.r#type.as_deref().unwrap_or("chat"),
            )) {
                result.scoped_models.push(ScopedModel {
                    model,
                    thinking_level: level.clone(),
                });
            }
        }
    }
    result
}

enum Segment {
    Globstar,
    Pattern { dot: bool, re: Option<Regex> },
}
struct Glob {
    negated: bool,
    comment: bool,
    paths: Vec<Vec<Segment>>,
}
impl Glob {
    fn new(pattern: &str) -> Self {
        let stripped = pattern.trim_start_matches('!');
        let negated = (pattern.len() - stripped.len()) % 2 == 1;
        let Some(patterns) = expand_braces(stripped) else {
            return Self {
                negated: false,
                comment: false,
                paths: vec![],
            };
        };
        let paths = patterns
            .iter()
            .map(|p| {
                p.split('/')
                    .filter(|s| !s.is_empty())
                    .map(|s| {
                        if s == "**" {
                            Segment::Globstar
                        } else {
                            Segment::Pattern {
                                dot: s.starts_with('.') || s.starts_with("\\."),
                                re: Regex::new(&format!("(?is)^(?:{})$", segment_regex(s))).ok(),
                            }
                        }
                    })
                    .collect()
            })
            .collect();
        Self {
            negated,
            comment: pattern.starts_with('#'),
            paths,
        }
    }
    fn matches(&self, id: &str) -> bool {
        if self.comment {
            return false;
        }
        let parts: Vec<_> = id.split('/').filter(|s| !s.is_empty()).collect();
        self.negated
            ^ self.paths.iter().any(|segments| {
                let mut active = vec![false; parts.len() + 1];
                active[0] = true;
                for seg in segments {
                    match seg {
                        Segment::Globstar => {
                            for i in 0..parts.len() {
                                active[i + 1] |= active[i] && !parts[i].starts_with('.');
                            }
                        }
                        Segment::Pattern { dot, re } => {
                            for i in (0..parts.len()).rev() {
                                active[i + 1] = active[i]
                                    && (*dot || !parts[i].starts_with('.'))
                                    && re.as_ref().is_some_and(|r| r.is_match(parts[i]));
                            }
                            active[0] = false;
                        }
                    }
                }
                active[parts.len()]
            })
    }
}
fn expand_braces(pattern: &str) -> Option<Vec<String>> {
    if pattern.len() > 65_536 {
        return None;
    }
    let mut pending = vec![pattern.to_owned()];
    let mut expanded = vec![];
    let mut budget = 1_048_576usize;
    while let Some(pattern) = pending.pop() {
        if let Some((prefix, alternatives, tail)) = brace(&pattern) {
            for alt in alternatives.split(',') {
                if pending.len() + expanded.len() >= 1024 {
                    return None;
                }
                budget = budget.checked_sub(prefix.len() + alt.len() + tail.len())?;
                pending.push(format!("{prefix}{alt}{tail}"));
            }
        } else {
            expanded.push(pattern);
        }
    }
    Some(expanded)
}

fn brace(s: &str) -> Option<(&str, &str, &str)> {
    let mut start = None;
    let mut escape = false;
    for (i, c) in s.char_indices() {
        if escape {
            escape = false;
            continue;
        }
        match c {
            '\\' => escape = true,
            '{' => start = Some(i),
            '}' => {
                if let Some(j) = start.take() {
                    let inner = &s[j + 1..i];
                    if inner.contains(',') {
                        return Some((&s[..j], inner, &s[i + 1..]));
                    }
                }
            }
            _ => (),
        }
    }
    None
}
fn segment_regex(s: &str) -> String {
    let mut out = String::new();
    let mut chars = s.chars().peekable();
    let mut groups = Vec::new();
    while let Some(c) = chars.next() {
        match c {
            '@' | '?' | '*' | '+' if chars.peek() == Some(&'(') => {
                chars.next();
                out.push_str("(?:");
                groups.push(c);
            }
            ')' if !groups.is_empty() => {
                out.push(')');
                let op = groups.pop().unwrap();
                if op != '@' {
                    out.push(op);
                }
            }
            '|' if !groups.is_empty() => out.push('|'),
            '*' => out.push_str(".*"),
            '?' => out.push('.'),
            '\\' => {
                if let Some(next) = chars.next() {
                    out.push_str(&regex::escape(&next.to_string()));
                } else {
                    out.push_str("\\\\");
                }
            }
            '[' => {
                let mut rest = chars.clone();
                let mut class = String::new();
                let mut closed = false;
                while let Some(v) = rest.next() {
                    if v == ']' && !class.is_empty() {
                        closed = true;
                        break;
                    }
                    if class.is_empty() && v == '!' {
                        class.push('^');
                    } else if v == '\\' {
                        if let Some(x) = rest.next() {
                            class.push_str(&regex::escape(&x.to_string()));
                        }
                    } else {
                        if matches!(v, '[' | '&' | '~') {
                            class.push('\\');
                        }
                        class.push(v);
                    }
                }
                if closed {
                    out.push('[');
                    out.push_str(&class);
                    out.push(']');
                    chars = rest;
                } else {
                    out.push_str("\\[");
                }
            }
            _ => out.push_str(&regex::escape(&c.to_string())),
        }
    }
    out
}
