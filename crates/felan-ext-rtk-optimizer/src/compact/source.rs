use std::borrow::Cow;

use super::text::{rx, trim};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Language {
    TypeScript,
    JavaScript,
    Python,
    Rust,
    Go,
    Java,
    C,
    Cpp,
    Unknown,
}

pub(super) fn detect_language(path: &str) -> Language {
    match path
        .rsplit_once('.')
        .map(|(_, ext)| ext.to_lowercase())
        .as_deref()
    {
        Some("ts" | "tsx") => Language::TypeScript,
        Some("js" | "jsx" | "mjs") => Language::JavaScript,
        Some("py" | "pyw") => Language::Python,
        Some("rs") => Language::Rust,
        Some("go") => Language::Go,
        Some("java") => Language::Java,
        Some("c" | "h") => Language::C,
        Some("cpp" | "hpp" | "cc") => Language::Cpp,
        _ => Language::Unknown,
    }
}

impl Language {
    fn comment(self) -> (&'static str, &'static str, &'static str) {
        if self == Self::Python {
            ("#", "\"\"\"", "\"\"\"")
        } else {
            ("//", "/*", "*/")
        }
    }
}

pub(super) fn filter_minimal(content: &str, language: Language) -> String {
    let (line_comment, block_start, block_end) = language.comment();
    let mut result = Vec::new();
    let (mut in_block, mut in_docstring, mut in_metadata) = (false, false, false);
    for line in content.split('\n') {
        let trimmed = trim(line);
        if rx!(r"^//\s*==\s*(?i-u:userscript)\s*==$").is_match(trimmed) {
            in_metadata = true;
            result.push(line);
            continue;
        }
        if in_metadata {
            result.push(line);
            if rx!(r"^//\s*==\s*/(?i-u:userscript)\s*==$").is_match(trimmed) {
                in_metadata = false;
            }
            continue;
        }
        if !in_docstring
            && trimmed.contains(block_start)
            && !(language != Language::Python && trimmed.starts_with("/**"))
        {
            in_block = true;
        }
        if in_block {
            if trimmed.contains(block_end) {
                in_block = false;
            }
            continue;
        }
        if language == Language::Python && trimmed.starts_with("\"\"\"") {
            in_docstring = !in_docstring;
            result.push(line);
            continue;
        }
        if in_docstring
            || !trimmed.starts_with(line_comment)
            || (language == Language::Rust && trimmed.starts_with("///"))
        {
            if trimmed.is_empty() && !in_docstring {
                result.push("");
            } else {
                result.push(line);
            }
        }
    }
    trim(&rx!(r"\n{3,}").replace_all(&result.join("\n"), "\n\n")).into()
}

fn code_portion(mut line: &str, language: Language) -> String {
    let (line_comment, block_start, block_end) = language.comment();
    let mut result = String::new();
    let mut quote = None;
    let mut escaped = false;
    while let Some(ch) = line.chars().next() {
        if escaped {
            escaped = false;
        } else if let Some(active) = quote {
            if ch == '\\' {
                escaped = true;
            } else if ch == active {
                quote = None;
            }
        } else if line.starts_with(line_comment) {
            break;
        } else if let Some(rest) = line.strip_prefix(block_start) {
            let Some((_, rest)) = rest.split_once(block_end) else {
                break;
            };
            line = rest;
            continue;
        } else if matches!(ch, '\'' | '"' | '`') {
            quote = Some(ch);
        } else {
            result.push(ch);
        }
        line = &line[ch.len_utf8()..];
    }
    result
}

fn is_signature(text: &str) -> bool {
    rx!(r"^(?:pub\s+)?(?:async\s+)?(?:fn|def|function|func|class|struct|enum|trait|interface|type)\s+\w+").is_match(text)
}

fn is_import(text: &str) -> bool {
    rx!(r"^(?:use\s+|import\s+|from\s+|require\(|#include)").is_match(text)
}

pub(super) fn filter_aggressive(content: &str, language: Language) -> String {
    let minimal = filter_minimal(content, language);
    let mut result = Vec::new();
    let mut depth = 0;
    let mut in_implementation = false;
    for line in minimal.split('\n') {
        let trimmed = trim(line);
        if is_import(trimmed) {
            result.push(line);
        } else if is_signature(trimmed) {
            result.push(line);
            in_implementation = true;
            depth = 0;
        } else if in_implementation {
            let code = code_portion(line, language);
            depth += code
                .bytes()
                .map(|b| match b {
                    b'{' => 1,
                    b'}' => -1,
                    _ => 0,
                })
                .sum::<i64>();
            let code = trim(&code);
            if depth <= 1 && (code.ends_with('{') || code == "}") {
                result.push(line);
            }
            if depth <= 0 {
                in_implementation = false;
                if !trimmed.is_empty() && trimmed != "}" {
                    result.push("    // ... implementation");
                }
            }
        } else if rx!(r"^(?:const|static|let|pub\s+const|pub\s+static)\s+").is_match(trimmed) {
            result.push(line);
        }
    }
    trim(&result.join("\n")).into()
}

pub(super) fn filter_source<'a>(content: &'a str, language: Language, level: &str) -> Cow<'a, str> {
    match level {
        "minimal" => Cow::Owned(filter_minimal(content, language)),
        "aggressive" => Cow::Owned(filter_aggressive(content, language)),
        _ => Cow::Borrowed(content),
    }
}

pub(super) fn smart_truncate(content: &str, max_lines: usize) -> Cow<'_, str> {
    let lines = content.split('\n');
    let count = lines.clone().count();
    if count <= max_lines {
        return Cow::Borrowed(content);
    }
    let mut result = Vec::new();
    let mut kept = 0;
    let mut skipped = false;
    for line in lines {
        let trimmed = trim(line);
        let important = is_signature(trimmed)
            || is_import(trimmed)
            || trimmed.starts_with("pub ")
            || trimmed.starts_with("export ")
            || matches!(trimmed, "{" | "}");
        if important || kept < max_lines.div_ceil(2) {
            if skipped {
                result.push(Cow::Owned(format!(
                    "    // ... {} lines omitted",
                    count - kept
                )));
                skipped = false;
            }
            result.push(Cow::Borrowed(line));
            kept += 1;
        } else {
            skipped = true;
        }
        if kept >= max_lines.saturating_sub(1) {
            break;
        }
    }
    if skipped || kept < count {
        result.push(Cow::Owned(format!(
            "// ... {} more lines (total: {count})",
            count - kept
        )));
    }
    Cow::Owned(result.join("\n"))
}
