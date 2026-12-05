use std::sync::LazyLock;

use felan_tui_core::utils::visible_width;
use regex::Regex;

use crate::lexer::{trim, whitespace};

mod data;
mod layout;
use data::*;
use layout::{Layout, Node, PROTECTED, START, marker, render_layout, trailing_marker};

const NAMED_START: char = '\u{f0004}';
const NAMED_END: char = '\u{f0005}';

static LETTER_NUMBER: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[\p{L}\p{N}]$").expect("Valid Unicode class"));
static SIMPLE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[\p{L}\p{N}.]+$").expect("Valid Unicode class"));
static DENOMINATOR: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[\p{N}.]+$").expect("Valid Unicode class"));
static ROWS: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\\\\(?:\[[^\]\n]*\])?").expect("Valid row separator"));
static CONDITION: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^(?i-u:if|when|for|otherwise)(?-u:\b)").expect("Valid condition keyword")
});

pub fn render_latex(source: &str, display: bool) -> Option<String> {
    let mut nodes = Vec::new();
    let rendered = Parser::new(source, &mut nodes, display, 0).render()?;
    if nodes.is_empty() {
        return Some(rendered.replace(PROTECTED, " "));
    }
    let Layout { lines, .. } = render_layout(&rendered, &nodes, 0)?;
    let indent = lines
        .iter()
        .filter(|l| !trim(l).is_empty())
        .map(|l| l.len() - l.trim_start_matches(whitespace).len())
        .min()
        .unwrap_or_default();
    let output = lines
        .iter()
        .map(|line| {
            let cut = line
                .char_indices()
                .map(|(i, _)| i)
                .find(|i| *i >= indent)
                .unwrap_or(line.len());
            line[cut..].trim_end_matches(whitespace)
        })
        .collect::<Vec<_>>()
        .join("\n");
    Some(output.trim_end_matches(whitespace).replace(PROTECTED, " "))
}

struct Parser<'s, 'n> {
    rest: &'s str,
    nodes: &'n mut Vec<Node>,
    display: bool,
    stack: bool,
    script_depth: usize,
    depth: usize,
}

impl<'s, 'n> Parser<'s, 'n> {
    fn new(rest: &'s str, nodes: &'n mut Vec<Node>, display: bool, depth: usize) -> Self {
        Self {
            rest,
            nodes,
            display,
            stack: true,
            script_depth: 0,
            depth,
        }
    }

    fn render(&mut self) -> Option<String> {
        let rendered = self.sequence(false)?;
        self.rest.is_empty().then(|| normalize(&rendered))
    }

    fn sequence(&mut self, group: bool) -> Option<String> {
        if self.depth >= 128 {
            return None;
        }
        self.depth += 1;
        let result = self.sequence_inner(group);
        self.depth -= 1;
        result
    }

    fn sequence_inner(&mut self, group: bool) -> Option<String> {
        let mut out = String::new();
        while let Some(c) = self.next() {
            match c {
                '}' => return group.then_some(out),
                '{' => out.push_str(&self.sequence(true)?),
                '\\' => {
                    let command = self.command()?;
                    if command == "\0" {
                        trim_end(&mut out);
                        if out.ends_with(NAMED_END) {
                            out.pop();
                        }
                    } else {
                        out.push_str(&command);
                    }
                }
                '^' | '_' => {
                    trim_end(&mut out);
                    let script = self.scripts(c)?;
                    let named = out.ends_with(NAMED_END);
                    if named {
                        out.pop();
                    }
                    out.push_str(&script);
                    if named {
                        out.push(NAMED_END);
                    }
                }
                c if whitespace(c) => {
                    self.skip_whitespace();
                    out.push(' ');
                }
                '=' | '<' | '>' => {
                    trim_end(&mut out);
                    out.extend([' ', c, ' ']);
                }
                '&' => {}
                '~' => out.push(' '),
                '.' => {
                    if let Some(Node::Matrix { lines, .. }) =
                        trailing_marker(&out).and_then(|i| self.nodes.get_mut(i))
                        && let Some(last) = lines.last_mut()
                    {
                        last.push('.');
                    } else {
                        out.push('.');
                    }
                }
                c => out.push(c),
            }
        }
        (!group).then_some(out)
    }

    fn next(&mut self) -> Option<char> {
        let c = self.rest.chars().next()?;
        self.rest = &self.rest[c.len_utf8()..];
        Some(c)
    }

    fn skip_whitespace(&mut self) {
        self.rest = self.rest.trim_start_matches(whitespace);
    }

    fn emit(&mut self, node: Node) -> String {
        let index = self.nodes.len();
        self.nodes.push(node);
        marker(index)
    }

    fn scripts(&mut self, first: char) -> Option<String> {
        self.script_depth += 1;
        let value = self.argument(false)?;
        let upcoming = self.rest.trim_start_matches(whitespace);
        let other = if first == '_' { '^' } else { '_' };
        let second = if let Some(next) = upcoming.strip_prefix(other) {
            self.rest = next;
            Some(self.argument(false)?)
        } else {
            None
        };
        self.script_depth -= 1;
        let (sub, sup) = if first == '_' {
            (Some(value.as_str()), second.as_deref())
        } else {
            (second.as_deref(), Some(value.as_str()))
        };
        let sub_unicode = sub.and_then(|s| unicode_script(s, true));
        let sup_unicode = sup.and_then(|s| unicode_script(s, false));
        let can_layout = [sub, sup].into_iter().flatten().all(|s| {
            !s.contains('/')
                && (s.contains(START)
                    || s.chars().count() <= 1
                    || s.contains(|c: char| c.is_ascii_uppercase() || matches!(c, '*' | '∗')))
        });
        if self.display
            && can_layout
            && (self.script_depth > 0
                || (sub.is_some() && sub_unicode.is_none())
                || (sup.is_some() && sup_unicode.is_none()))
        {
            return Some(self.emit(Node::Script {
                lower: sub.map(normalize),
                upper: sup.map(normalize),
            }));
        }
        let sub = sub.map(|s| sub_unicode.unwrap_or_else(|| format_script(s, true)));
        let sup = sup.map(|s| sup_unicode.unwrap_or_else(|| format_script(s, false)));
        let mut out = String::new();
        let order = if first == '_' { [sub, sup] } else { [sup, sub] };
        for script in order.into_iter().flatten() {
            out.push_str(&script);
        }
        Some(out)
    }

    fn command(&mut self) -> Option<String> {
        if self.depth >= 128 {
            return None;
        }
        self.depth += 1;
        let result = self.command_inner();
        self.depth -= 1;
        result
    }

    fn command_inner(&mut self) -> Option<String> {
        let before = self.rest;
        let first = self.next()?;
        if matches!(first, '\r' | '\n') {
            if first == '\r' && self.rest.starts_with('\n') {
                self.next();
            }
            return Some(" ".into());
        }
        if first.is_ascii_alphabetic() {
            self.rest = self
                .rest
                .trim_start_matches(|c: char| c.is_ascii_alphabetic());
        }
        let command = &before[..before.len() - self.rest.len()];
        if spacing_commands(command) {
            return Some(" ".into());
        }
        if negative_spacing_commands(command) {
            return Some("\0".into());
        }
        if font_switch_commands(command) {
            self.skip_whitespace();
            return Some(String::new());
        }
        if ignored_commands(command) {
            return Some(String::new());
        }
        if limit_operators(command) {
            return self.operator(command, true, true, true);
        }
        if let Some(symbol) = symbols(command) {
            if display_limit_symbols(command) {
                return self.operator(symbol, false, true, false);
            }
            return Some(
                if matches!(command, "cdot" | "times") || relation_commands(command) {
                    format!(" {symbol} ")
                } else {
                    symbol.into()
                },
            );
        }
        if named_operators(command) {
            return Some(format!("{NAMED_START}{command}{NAMED_END}"));
        }
        if size_commands(command) {
            return Some(String::new());
        }
        if let Some(accent) = accents(command) {
            let arg = self.argument(true)?;
            return Some(if arg.chars().count() == 1 {
                format!("{arg}{accent}")
            } else {
                format!("{command}({arg})")
            });
        }
        if plain_wrappers(command) {
            let arg = self.argument(true)?;
            return Some(if command.starts_with("text") || command == "mbox" {
                arg
            } else {
                trim(&arg).into()
            });
        }
        Some(match command {
            "\\" => "\n".into(),
            "{" | "}" | "$" | "%" | "#" | "_" | "&" => command.into(),
            "|" => "‖".into(),
            "not" => {
                let arg = self.argument(false)?;
                let value = trim(&arg);
                if let Some(negated) = negated_symbols(value) {
                    format!(" {negated} ")
                } else {
                    let first = value.chars().next()?;
                    format!(" {first}\u{338}{} ", &value[first.len_utf8()..])
                }
            }
            "left" | "middle" | "right" => {
                if let Some(rest) = self.rest.strip_prefix('.') {
                    self.rest = rest;
                }
                String::new()
            }
            "frac" | "dfrac" | "tfrac" => {
                let stack = self.display && self.stack && command != "tfrac";
                let num = self.argument(!stack)?;
                let den = self.argument(!stack)?;
                if stack {
                    self.emit(Node::Fraction {
                        numerator: normalize(&num),
                        denominator: normalize(&den),
                    })
                } else {
                    fraction(&num, &den)
                }
            }
            "sqrt" => {
                let degree = self.optional_argument()?;
                let value = self.argument(true)?;
                match degree.as_deref().map(trim) {
                    None | Some("2") => root(&value, '√'),
                    Some("3") => root(&value, '∛'),
                    Some("4") => root(&value, '∜'),
                    Some(n) => format!("{}{}", format_script(n, false), root(&value, '√')),
                }
            }
            "boxed" | "fbox" => format!("[{}]", trim(&self.argument(true)?)),
            "binom" | "dbinom" | "tbinom" => {
                format!("({} choose {})", self.argument(true)?, self.argument(true)?)
            }
            "mathbb" => {
                let arg = self.argument(true)?;
                let mut out = String::new();
                for c in arg.chars() {
                    if let Some(replacement) = blackboard(c.encode_utf8(&mut [0; 4])) {
                        out.push_str(replacement);
                    } else {
                        out.push(c);
                    }
                }
                out
            }
            "operatorname" => {
                let starred = self.rest.starts_with('*');
                if starred {
                    self.next();
                }
                let operator = normalize(&self.argument(true)?);
                return self.operator(trim(&operator), true, starred, true);
            }
            "mod" | "bmod" => " mod ".into(),
            "pmod" | "pod" => {
                let value = self.argument(true)?;
                let keyword = if command == "pmod" { "mod " } else { "" };
                format!(" ({keyword}{})", trim(&value))
            }
            "overset" | "stackrel" | "underset" => {
                let script = self.argument(true)?;
                let arg = self.argument(true)?;
                format!(
                    "{}{}",
                    trim(&arg),
                    format_script(&script, command == "underset")
                )
            }
            "begin" => return self.environment(),
            _ => return None,
        })
    }

    fn operator(
        &mut self,
        name: &str,
        bracket: bool,
        mut limits: bool,
        spaced: bool,
    ) -> Option<String> {
        let rest = self.rest.trim_start_matches([' ', '\t']);
        for (marker, enable) in [("\\limits", true), ("\\nolimits", false)] {
            if let Some(until) = rest.strip_prefix(marker)
                && !until.starts_with(|c: char| c.is_ascii_alphabetic())
            {
                self.rest = until;
                limits = enable;
                break;
            }
        }
        let (mut lower, mut upper) = (None, None);
        while let Some(c @ ('_' | '^')) = self.rest.trim_start_matches([' ', '\t']).chars().next() {
            self.rest = &self.rest.trim_start_matches([' ', '\t'])[1..];
            let value = normalize(&self.argument(false)?).replace(' ', "");
            let dest = if c == '_' { &mut lower } else { &mut upper };
            if dest.replace(value).is_some() {
                return None;
            }
        }
        if self.display && limits && (lower.is_some() || upper.is_some()) {
            return Some(self.emit(Node::Operator {
                operator: name.into(),
                lower,
                upper,
            }));
        }
        let mut rendered = name.to_string();
        if let Some(s) = lower {
            if bracket {
                rendered.push('[');
                rendered.push_str(&s);
                rendered.push(']');
            } else {
                rendered.push_str(&format_script(&s, true));
            }
        }
        if let Some(s) = upper {
            rendered.push_str(&format_script(&s, false));
        }
        Some(if spaced {
            format!(" {rendered} ")
        } else {
            rendered
        })
    }

    fn argument(&mut self, stack: bool) -> Option<String> {
        let prior = self.stack;
        self.stack = prior && stack;
        self.skip_whitespace();
        let result = match self.next() {
            Some('{') => self.sequence(true),
            Some('\\') => self.command(),
            Some(c) => Some(c.to_string()),
            None => None,
        };
        self.stack = prior;
        result
    }

    fn optional_argument(&mut self) -> Option<Option<String>> {
        self.rest = self.rest.trim_start_matches([' ', '\t']);
        let Some(after) = self.rest.strip_prefix('[') else {
            return Some(None);
        };
        let (value, rest) = after.split_once(']')?;
        self.rest = rest;
        self.nested(value, true).map(Some)
    }

    fn raw_group(&mut self) -> Option<&'s str> {
        let start = self
            .rest
            .trim_start_matches([' ', '\t'])
            .strip_prefix('{')?;
        let mut depth = 1;
        let mut chars = start.char_indices();
        while let Some((i, c)) = chars.next() {
            match c {
                '\\' => {
                    chars.next();
                }
                '{' => depth += 1,
                '}' => {
                    depth -= 1;
                    if depth == 0 {
                        self.rest = &start[i + 1..];
                        return Some(&start[..i]);
                    }
                }
                _ => {}
            }
        }
        None
    }

    fn nested(&mut self, source: &str, display: bool) -> Option<String> {
        Parser::new(source, self.nodes, self.display && display, self.depth).render()
    }

    fn environment(&mut self) -> Option<String> {
        let name = self.raw_group()?;
        if name.is_empty() {
            return Some(String::new());
        }
        let marker = format!("\\end{{{name}}}");
        let (body, rest) = self.rest.split_once(&marker)?;
        self.rest = rest;
        match name {
            "equation" | "equation*" | "displaymath" => {
                self.nested(body, true).map(|s| trim(&s).into())
            }
            "aligned" | "align" | "align*" | "alignedat" | "alignat" | "alignat*" | "gather"
            | "gathered" | "multline" | "multline*" | "split" => {
                let aligned_at = matches!(name, "alignedat" | "alignat" | "alignat*");
                let body = if aligned_at { skip_columns(body) } else { body };
                let mut lines = Vec::new();
                for row in ROWS.split(body) {
                    let text = if aligned_at {
                        row.split('&')
                            .collect::<Vec<_>>()
                            .chunks(2)
                            .map(|c| c.concat())
                            .collect::<Vec<_>>()
                            .join(" ")
                    } else {
                        row.replace('&', "")
                    };
                    let rendered = self.nested(&text, true)?;
                    let trimmed = trim(&rendered);
                    if !trimmed.is_empty() {
                        lines.push(trimmed.to_string());
                    }
                }
                Some(lines.join("\n"))
            }
            "cases" | "cases*" => self.cases(body),
            "array" | "matrix" | "smallmatrix" | "pmatrix" | "bmatrix" | "Bmatrix" | "vmatrix"
            | "Vmatrix" => self.matrix(
                name,
                if name == "array" {
                    skip_columns(body)
                } else {
                    body
                },
            ),
            _ => None,
        }
    }

    fn cells(&mut self, body: &str) -> Option<Vec<Vec<String>>> {
        let mut rows = Vec::new();
        for row in ROWS.split(body) {
            let cells = row
                .split('&')
                .map(|cell| self.nested(cell, false).map(|s| trim(&s).to_string()))
                .collect::<Option<Vec<_>>>()?;
            if cells.iter().any(|cell| !cell.is_empty()) {
                rows.push(cells);
            }
        }
        Some(rows)
    }

    fn cases(&mut self, body: &str) -> Option<String> {
        let rows = self.cells(body)?;
        let value = |s: &str| {
            s.trim_end_matches(whitespace)
                .strip_suffix(',')
                .unwrap_or(s)
                .to_string()
        };
        let width = rows
            .iter()
            .map(|row| visible_width(&value(&row[0])))
            .max()
            .unwrap_or_default();
        let mut contents: Vec<_> = rows
            .into_iter()
            .map(|row| {
                let value = value(&row[0]);
                if let Some(condition) = row.get(1).filter(|s| !s.is_empty()) {
                    let prefix = if CONDITION.is_match(condition) {
                        " "
                    } else {
                        " if "
                    };
                    format!(
                        "{value}{}{prefix}{condition}",
                        PROTECTED.to_string().repeat(width - visible_width(&value))
                    )
                } else {
                    value
                }
            })
            .map(Some)
            .collect();
        if contents.len() <= 1 {
            return Some(
                contents
                    .pop()
                    .flatten()
                    .map_or_else(String::new, |s| format!("⎧ {s}")),
            );
        }
        let middle = contents.len() / 2;
        if contents.len() % 2 == 0 {
            contents.insert(middle, None);
        }
        let last = contents.len() - 1;
        let lines = contents
            .into_iter()
            .enumerate()
            .map(|(i, line)| {
                let delim = if i == 0 {
                    '⎧'
                } else if i == last {
                    '⎩'
                } else {
                    '⎨'
                };
                line.map_or_else(|| delim.to_string(), |s| format!("{delim} {s}"))
            })
            .collect();
        Some(self.emit(Node::Matrix {
            lines,
            baseline: middle,
        }))
    }

    fn matrix(&mut self, name: &str, body: &str) -> Option<String> {
        let matrix = self.cells(body)?;
        let columns = matrix.iter().map(Vec::len).max().unwrap_or_default();
        let mut widths = vec![0; columns];
        for row in &matrix {
            for (width, cell) in widths.iter_mut().zip(row) {
                *width = (*width).max(visible_width(cell));
            }
        }
        let delims = match name {
            "pmatrix" => Some(["⎛", "⎞", "⎜", "⎟", "⎝", "⎠"]),
            "bmatrix" => Some(["⎡", "⎤", "⎢", "⎥", "⎣", "⎦"]),
            "Bmatrix" => Some(["⎧", "⎫", "⎨", "⎬", "⎩", "⎭"]),
            "vmatrix" => Some(["│"; 6]),
            "Vmatrix" => Some(["║"; 6]),
            _ => None,
        };
        let mut lines = Vec::with_capacity(matrix.len());
        for (i, row) in matrix.iter().enumerate() {
            let mut line = String::new();
            for (j, w) in widths.iter().enumerate() {
                if j != 0 {
                    line.push_str(" │ ");
                }
                let cell = row.get(j).map_or("", String::as_str);
                line.push_str(cell);
                line.extend(std::iter::repeat_n(PROTECTED, w - visible_width(cell)));
            }
            if let Some(d) = delims {
                let at = if i == 0 {
                    0
                } else if i + 1 == matrix.len() {
                    4
                } else {
                    2
                };
                line = format!("{} {line} {}", d[at], d[at + 1]);
            }
            lines.push(line);
        }
        if lines.len() <= 1 {
            Some(lines.pop().unwrap_or_default())
        } else {
            Some(self.emit(Node::Matrix { lines, baseline: 0 }))
        }
    }
}

fn trim_end(text: &mut String) {
    text.truncate(text.trim_end_matches(whitespace).len());
}

fn skip_columns(text: &str) -> &str {
    text.trim_start_matches(whitespace)
        .strip_prefix('{')
        .and_then(|s| s.split_once('}'))
        .map_or(text, |(_, rest)| rest)
}

fn normalized_script(text: &str) -> String {
    let mut out = String::new();
    let mut chars = trim(text).chars().peekable();
    while let Some(c) = chars.next() {
        if matches!(c, '=' | '+' | '-') {
            trim_end(&mut out);
            out.push(c);
            while chars.peek().is_some_and(|c| whitespace(*c)) {
                chars.next();
            }
        } else {
            out.push(c);
        }
    }
    out
}

fn unicode_script(text: &str, sub: bool) -> Option<String> {
    let mut out = String::new();
    for c in normalized_script(text).chars() {
        let mut bytes = [0; 4];
        let key = c.encode_utf8(&mut bytes);
        out.push_str(if sub {
            subscripts(key)?
        } else {
            superscripts(key)?
        });
    }
    Some(out)
}

fn format_script(text: &str, sub: bool) -> String {
    if let Some(unicode) = unicode_script(text, sub) {
        return unicode;
    }
    let text = normalized_script(text);
    let prefix = if sub { '_' } else { '^' };
    if text.chars().count() == 1
        || (sub && !text.is_empty() && text.bytes().all(|b| b.is_ascii_alphabetic()))
    {
        format!("{prefix}{text}")
    } else {
        format!("{prefix}({text})")
    }
}

fn fraction(num: &str, den: &str) -> String {
    let (num, den) = (trim(num), trim(den));
    let num = if SIMPLE.is_match(num) {
        num.to_string()
    } else {
        format!("({num})")
    };
    let den = if DENOMINATOR.is_match(den) || den.chars().count() == 1 {
        den.to_string()
    } else {
        format!("({den})")
    };
    format!("{num}/{den}")
}

fn root(text: &str, symbol: char) -> String {
    let text = trim(text);
    if SIMPLE.is_match(text) {
        format!("{symbol}{text}")
    } else {
        format!("{symbol}({text})")
    }
}

fn normalize(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    let mut previous = None;
    while let Some(c) = chars.next() {
        match c {
            NAMED_START => {
                if previous
                    .is_some_and(|p| letter_number(p) || matches!(p, ')' | ']' | '}' | '\u{f0001}'))
                {
                    out.push(' ');
                }
            }
            NAMED_END => {
                if chars
                    .peek()
                    .is_some_and(|n| letter_number(*n) || matches!(*n, '√' | START))
                {
                    out.push(' ');
                }
            }
            _ => out.push(c),
        }
        previous = Some(c);
    }
    let mut normalized = String::with_capacity(out.len());
    let mut space = false;
    for (i, line) in out.split('\n').enumerate() {
        if i > 0 {
            normalized.push('\n');
        }
        for c in trim(line).chars() {
            if matches!(c, ' ' | '\t') {
                if !space {
                    normalized.push(' ');
                }
                space = true;
            } else {
                normalized.push(c);
                space = false;
            }
        }
        space = false;
    }
    let trimmed = trim(&normalized).len();
    if trimmed != normalized.len() {
        trim(&normalized).to_string()
    } else {
        normalized
    }
}

fn letter_number(c: char) -> bool {
    LETTER_NUMBER.is_match(c.encode_utf8(&mut [0; 4]))
}
