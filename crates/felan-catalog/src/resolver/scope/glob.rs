use super::{brace, class};
use regex::Regex;
use std::collections::HashMap;
use std::rc::Rc;

pub(super) struct Glob {
    negated: bool,
    empty: bool,
    paths: Vec<Vec<Segment>>,
}

enum Segment {
    Globstar,
    Empty,
    Match(Vec<Atom>),
}

impl Glob {
    pub(super) fn new(pattern: &str) -> Self {
        let mut glob = Self {
            negated: false,
            empty: pattern.is_empty(),
            paths: vec![],
        };
        if glob.empty || pattern.starts_with('#') || pattern.len() > 65_536 {
            return glob;
        }
        let stripped = pattern.trim_start_matches('!');
        let Some(expanded) = brace::expand(stripped) else {
            return glob;
        };
        glob.negated = (pattern.len() - stripped.len()) % 2 == 1;
        for path in expanded {
            let mut parts = Vec::new();
            for part in split_path(&path) {
                let prev = parts.last().copied();
                if part == "**" && prev == Some("**") {
                    continue;
                }
                if part == ".." && prev.is_some_and(|p| !matches!(p, "" | "." | ".." | "**")) {
                    parts.pop();
                } else {
                    parts.push(part);
                }
            }
            if parts.is_empty() {
                parts.push("");
            }
            let segments: Option<Vec<_>> = parts
                .into_iter()
                .map(|p| match p {
                    "" => Some(Segment::Empty),
                    "**" => Some(Segment::Globstar),
                    _ => parse(p).map(Segment::Match),
                })
                .collect();
            let Some(segments) = segments else {
                return Self {
                    negated: false,
                    empty: false,
                    paths: vec![],
                };
            };
            glob.paths.push(segments);
        }
        glob
    }

    pub(super) fn matches(&self, id: &str) -> bool {
        #[cfg(windows)]
        if id.contains('\\') {
            return self.matches_path(&id.replace('\\', "/"));
        }
        self.matches_path(id)
    }

    fn matches_path(&self, id: &str) -> bool {
        if self.empty {
            return id.is_empty();
        }
        let parts = split_path(id);
        self.negated
            ^ self.paths.iter().any(|segments| {
                let mut active = vec![false; parts.len() + 1];
                active[0] = true;
                for (j, seg) in segments.iter().enumerate() {
                    if matches!(seg, Segment::Globstar) {
                        if j + 1 == segments.len() {
                            return parts
                                .iter()
                                .enumerate()
                                .rev()
                                .take_while(|(_, part)| !part.starts_with('.'))
                                .any(|(i, _)| active[i]);
                        }
                        for i in 0..parts.len() {
                            active[i + 1] |= active[i] && !parts[i].starts_with('.');
                        }
                    } else {
                        for i in (0..parts.len()).rev() {
                            active[i + 1] = active[i]
                                && match seg {
                                    Segment::Empty => parts[i].is_empty(),
                                    Segment::Match(atoms) => matches_portion(atoms, parts[i]),
                                    Segment::Globstar => unreachable!(),
                                };
                        }
                        active[0] = false;
                    }
                }
                active[parts.len()] || (parts.last() == Some(&"") && active[parts.len() - 1])
            })
    }
}

fn matches_portion(atoms: &[Atom], part: &str) -> bool {
    if part.is_empty() {
        return false;
    }
    match atoms {
        [Atom::Literal(re)] => re.find(part).is_some_and(|m| m.end() == part.len()),
        [Atom::Star] => !part.starts_with('.'),
        _ => Run::new(part).apply(atoms, 0, true)[part.len()],
    }
}

fn split_path(s: &str) -> Vec<&str> {
    let mut split = s.split('/');
    let first = split.next().unwrap_or_default();
    let mut parts = vec![first];
    parts.extend(split.filter(|p| !p.is_empty()));
    if s.ends_with('/') {
        parts.push("");
    }
    parts
}

enum Token {
    Literal(char),
    Star,
    Any,
    Class(Option<Regex>, Option<char>),
    Open(char),
    Close,
    Bar,
}

enum Atom {
    Literal(Regex),
    Star,
    Any,
    Class(Option<Regex>),
    Group {
        id: usize,
        op: char,
        alternatives: Vec<Vec<Atom>>,
    },
}

fn parse(s: &str) -> Option<Vec<Atom>> {
    let mut tokens = Vec::new();
    let mut tail = s;
    let mut opens = Vec::new();
    let mut pairs = HashMap::new();
    let class_end = s.rfind(']');
    let empty_ext = matches!(s, "?()" | "*()" | "+()" | "@()");
    while let Some(c) = tail.chars().next() {
        if let Some((len, re, literal)) = (c == '['
            && class_end.is_some_and(|end| s.len() - tail.len() < end))
        .then(|| class::parse(tail))
        .flatten()
        {
            tokens.push(Token::Class(re, literal));
            tail = &tail[len..];
            continue;
        }
        tail = &tail[c.len_utf8()..];
        if "@?*+!".contains(c) && tail.starts_with('(') && !empty_ext {
            opens.push(tokens.len());
            tokens.push(Token::Open(c));
            tail = &tail[1..];
            continue;
        }
        tokens.push(match c {
            '\\' => {
                let c = tail.chars().next().unwrap_or('\\');
                tail = tail.get(c.len_utf8()..).unwrap_or_default();
                Token::Literal(c)
            }
            '*' if !empty_ext => Token::Star,
            '?' if !empty_ext => Token::Any,
            ')' => {
                if let Some(open) = opens.pop() {
                    pairs.insert(open, tokens.len());
                }
                Token::Close
            }
            '|' => Token::Bar,
            _ => Token::Literal(c),
        });
    }
    if s.to_uppercase() == s.to_lowercase()
        && tokens
            .iter()
            .all(|t| matches!(t, Token::Class(_, Some(_)) | Token::Literal(_)))
    {
        for token in &mut tokens {
            if let Token::Class(_, Some(c)) = token {
                *token = Token::Literal(*c);
            }
        }
    }
    build(&tokens, &pairs, 0, tokens.len(), 0)?.pop()
}

fn build(
    tokens: &[Token],
    pairs: &HashMap<usize, usize>,
    start: usize,
    end: usize,
    depth: usize,
) -> Option<Vec<Vec<Atom>>> {
    if depth > 64 {
        return None;
    }
    let mut alts = Vec::new();
    let mut atoms = Vec::new();
    let mut literal = String::new();
    let mut i = start;
    while i < end {
        if let Some(c) = match &tokens[i] {
            Token::Literal(c) => Some(*c),
            Token::Close => Some(')'),
            Token::Bar if depth == 0 => Some('|'),
            Token::Open(c) if !pairs.contains_key(&i) => {
                literal.push(*c);
                Some('(')
            }
            _ => None,
        } {
            literal.push(c);
            i += 1;
            continue;
        }
        flush(&mut literal, &mut atoms)?;
        match &tokens[i] {
            Token::Bar => alts.push(std::mem::take(&mut atoms)),
            Token::Star => atoms.push(Atom::Star),
            Token::Any => atoms.push(Atom::Any),
            Token::Class(re, _) => atoms.push(Atom::Class(re.clone())),
            Token::Open(op) => {
                let close = pairs[&i];
                let alternatives = build(tokens, pairs, i + 1, close, depth + 1)?;
                atoms.push(Atom::Group {
                    id: i,
                    op: *op,
                    alternatives,
                });
                i = close;
            }
            Token::Literal(_) | Token::Close => unreachable!(),
        }
        i += 1;
    }
    flush(&mut literal, &mut atoms)?;
    alts.push(atoms);
    Some(alts)
}

fn flush(literal: &mut String, atoms: &mut Vec<Atom>) -> Option<()> {
    if !literal.is_empty() {
        atoms.push(Atom::Literal(
            Regex::new(&format!(r"(?i)\A{}", regex::escape(literal))).ok()?,
        ));
        literal.clear();
    }
    Some(())
}

struct Run<'a> {
    text: &'a str,
    dots: bool,
    cached: HashMap<(usize, usize, bool), Rc<[bool]>>,
}

impl<'a> Run<'a> {
    fn new(text: &'a str) -> Self {
        Self {
            text,
            dots: matches!(text, "." | ".."),
            cached: HashMap::new(),
        }
    }

    fn restricted(&self, i: usize, top: bool) -> bool {
        top && (self.dots || i == 0 && self.text.starts_with('.'))
    }

    // Each bit denotes one possible end offset. A negative group complements
    // its alternatives at each offset, not just at the end of the portion.
    fn apply(&mut self, atoms: &[Atom], start: usize, top: bool) -> Vec<bool> {
        let mut active = vec![false; self.text.len() + 1];
        active[start] = true;
        let mut next = active.clone();
        for atom in atoms {
            if matches!(atom, Atom::Star) {
                for (i, c) in self.text.char_indices().skip_while(|(i, _)| *i < start) {
                    if self.restricted(i, top) {
                        active[i] = false;
                    } else {
                        active[i + c.len_utf8()] |= active[i];
                    }
                }
                if self.restricted(self.text.len(), top) {
                    active[self.text.len()] = false;
                }
                continue;
            }
            next.fill(false);
            for i in (start..active.len()).filter(|&i| active[i]) {
                let remaining = &self.text[i..];
                match atom {
                    Atom::Literal(re) => {
                        if let Some(m) = re.find(remaining) {
                            next[i + m.end()] = true;
                        }
                    }
                    Atom::Any | Atom::Class(_) if self.restricted(i, top) => {}
                    Atom::Any => {
                        if let Some(c) = remaining.chars().next() {
                            next[i + c.len_utf8()] = true;
                        }
                    }
                    Atom::Class(re) => {
                        if let Some(m) = re.as_ref().and_then(|r| r.find(remaining)) {
                            next[i + m.end()] = true;
                        }
                    }
                    Atom::Group {
                        id,
                        op,
                        alternatives,
                    } => {
                        let key = (*id, i, top);
                        let ends = if let Some(v) = self.cached.get(&key) {
                            Rc::clone(v)
                        } else {
                            let v = Rc::from(self.group(*op, alternatives, i, top));
                            self.cached.insert(key, Rc::clone(&v));
                            v
                        };
                        union(&mut next, &ends);
                    }
                    Atom::Star => unreachable!(),
                }
            }
            if !next.contains(&true) {
                return next;
            }
            std::mem::swap(&mut active, &mut next);
        }
        active
    }

    fn group(&mut self, op: char, alts: &[Vec<Atom>], start: usize, top: bool) -> Vec<bool> {
        let mut ends = self.alternatives(alts, start, top && op != '!');
        match op {
            '!' => {
                ends[start] = !ends[start];
                if !self.restricted(start, top) {
                    for (i, c) in self.text[start..].char_indices() {
                        let end = start + i + c.len_utf8();
                        ends[end] = !ends[end];
                    }
                } else {
                    ends[start + 1..].fill(false);
                }
            }
            '?' => ends[start] = true,
            '*' | '+' => {
                for i in start + 1..ends.len() {
                    if ends[i] {
                        union(&mut ends, &self.alternatives(alts, i, top));
                    }
                }
                ends[start] |= op == '*';
            }
            _ => {}
        }
        ends
    }

    fn alternatives(&mut self, alts: &[Vec<Atom>], start: usize, top: bool) -> Vec<bool> {
        let mut ends = vec![false; self.text.len() + 1];
        for alt in alts {
            union(&mut ends, &self.apply(alt, start, top));
        }
        ends
    }
}

fn union(left: &mut [bool], right: &[bool]) {
    for (l, r) in left.iter_mut().zip(right) {
        *l |= r;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn minimatch_matrix() {
        let data = felan_json::parse(include_str!("../../../tests/scope.json")).unwrap();
        let paths: Vec<_> = data["paths"]
            .as_array()
            .unwrap()
            .iter()
            .map(|p| p.as_str().unwrap())
            .collect();
        let cases = data["cases"].as_array().unwrap();
        let mut failures = Vec::new();
        let mut differences = 0;
        for c in cases {
            let spec = &c["pattern"];
            let pattern = spec.as_str().map_or_else(
                || {
                    format!(
                        "{}{}{}",
                        spec["prefix"].as_str().unwrap(),
                        spec["char"]
                            .as_str()
                            .unwrap()
                            .repeat(spec["count"].as_u64().unwrap() as usize),
                        spec["suffix"].as_str().unwrap()
                    )
                },
                str::to_owned,
            );
            let glob = Glob::new(&pattern);
            let bounded =
                matches!(pattern.as_str(), "x{1..4096}*" | "!x{1..4096}*") || spec.is_object();
            let expected = c["matches"].as_array().unwrap();
            for (i, path) in paths.iter().enumerate() {
                let outcome = glob.matches_path(path);
                if bounded {
                    assert!(!outcome, "bounded pattern {spec}");
                }
                if outcome
                    != expected
                        .iter()
                        .any(|value| value.as_u64() == Some(i as u64))
                {
                    if bounded {
                        differences += 1;
                    } else {
                        failures.push(format!(
                            "{pattern:?} with {path:?}: Rust returned {outcome}"
                        ));
                    }
                }
            }
        }
        eprintln!(
            "{} patterns x {} paths, {differences} differences at bounds",
            cases.len(),
            paths.len()
        );
        assert_eq!(differences, 151);
        assert!(failures.is_empty(), "{}\n", failures.join("\n"));
    }
}
