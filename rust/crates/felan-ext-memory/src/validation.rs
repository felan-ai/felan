use std::{collections::HashSet, sync::LazyLock};

use regex::Regex;
use serde::Serialize;
use serde_json::Value;

use crate::{
    checkpoint::locale_compare,
    contracts::{DEFAULT_MEMORY_ARTIFACT_LIMITS, MemoryArtifact, MemoryArtifactLimits, MemoryFile},
    schema::{create_default_memory_index, js_trim},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ValidationMode {
    #[default]
    Strict,
    Read,
}

#[derive(Debug, Clone, Default)]
pub struct MemoryValidationOptions<'a> {
    pub limits: Option<MemoryArtifactLimits>,
    pub source_session_ids: Option<&'a [String]>,
    pub mode: ValidationMode,
    pub require_sources: Option<bool>,
    pub memory_path: Option<&'a str>,
}

#[derive(Debug, Clone, Serialize)]
pub struct MemoryValidationError {
    pub code: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    pub message: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct MemoryValidationResult {
    pub ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub artifact: Option<MemoryArtifact>,
    pub errors: Vec<MemoryValidationError>,
}

pub fn validate_memory_artifact(
    input: &Value,
    options: &MemoryValidationOptions<'_>,
) -> MemoryValidationResult {
    let mut errors = Vec::new();
    if input.is_object() && input["version"].as_f64() != Some(1.0) {
        errors.push(error(
            "unsupported_version",
            None,
            "Unsupported memory artifact version",
        ));
    }
    let files = input.as_array().or_else(|| input["files"].as_array());
    if files.is_none() {
        errors.push(error(
            "invalid_file_type",
            None,
            "Memory artifact files must be an array",
        ));
    }
    validate_files(
        files.into_iter().flatten().map(|file| {
            Some(MemoryFile {
                path: file["path"].as_str()?.into(),
                content: file["content"].as_str()?.into(),
            })
        }),
        options,
        errors,
    )
}

pub fn assert_valid_memory_artifact(
    artifact: MemoryArtifact,
    options: &MemoryValidationOptions<'_>,
) -> Result<MemoryArtifact, String> {
    let mut errors = Vec::new();
    if artifact.version != 1 {
        errors.push(error(
            "unsupported_version",
            None,
            "Unsupported memory artifact version",
        ));
    }
    normalized(validate_files(
        artifact.files.into_iter().map(Some),
        options,
        errors,
    ))
}

fn normalized(result: MemoryValidationResult) -> Result<MemoryArtifact, String> {
    result.artifact.ok_or_else(|| {
        format!(
            "Invalid memory artifact:\n{}",
            result
                .errors
                .into_iter()
                .map(|err| format!("- {}", err.message))
                .collect::<Vec<_>>()
                .join("\n")
        )
    })
}

fn validate_files(
    files: impl IntoIterator<Item = Option<MemoryFile>>,
    options: &MemoryValidationOptions<'_>,
    mut errors: Vec<MemoryValidationError>,
) -> MemoryValidationResult {
    let limits = options.limits.unwrap_or(DEFAULT_MEMORY_ARTIFACT_LIMITS);
    let read = options.mode == ValidationMode::Read;
    let mut seen = HashSet::new();
    let mut normalized = Vec::new();
    let mut total = 0;
    for file in files {
        let Some(file) = file else {
            errors.push(error(
                "invalid_file_type",
                None,
                "Memory entries must contain a path and string content",
            ));
            continue;
        };
        let path = file.path.as_str();
        if !is_safe_memory_path(path) {
            errors.push(error(
                "invalid_path",
                Some(path),
                format!(
                    "Unsafe memory path: {}",
                    felan_json::to_string(&Value::String(path.into()))
                ),
            ));
            continue;
        }
        if !seen.insert(file.path.clone()) {
            errors.push(error(
                "duplicate_path",
                Some(path),
                format!("Duplicate memory path: {path}"),
            ));
            continue;
        }
        total += file.content.len();
        check_file_limit(&file, limits, &mut errors);
        normalized.push(file);
    }
    for path in ["summary.md", "index.md"] {
        if seen.contains(path) {
            continue;
        }
        if read {
            let content = if path == "index.md" {
                create_default_memory_index(options.memory_path.unwrap_or(".memory"))
            } else {
                String::new()
            };
            total += content.len();
            let file = MemoryFile {
                path: path.into(),
                content,
            };
            check_file_limit(&file, limits, &mut errors);
            normalized.push(file);
        } else {
            errors.push(error(
                "missing_required_file",
                Some(path),
                format!("Memory must contain {path}"),
            ));
        }
    }
    if normalized.len() > limits.max_files {
        errors.push(error(
            "too_many_files",
            None,
            format!(
                "Memory contains {} files; the limit is {}",
                normalized.len(),
                limits.max_files
            ),
        ));
    }
    if total > limits.max_total_bytes {
        errors.push(error(
            "total_too_large",
            None,
            format!(
                "Memory contains {total} bytes; the limit is {}",
                limits.max_total_bytes
            ),
        ));
    }
    for file in normalized
        .iter()
        .filter(|f| f.path.starts_with("pages/") && !f.path.ends_with("/index.md"))
    {
        let path = file.path.as_str();
        let sources = extract_source_ids(&file.content);
        static HEADING: LazyLock<Regex> =
            LazyLock::new(|| Regex::new(r"^##\s+(?i:Sources)\s*$").expect("valid regex"));
        if options.require_sources.unwrap_or(!read)
            && (sources.is_empty()
                || !file
                    .content
                    .split(['\r', '\n', '\u{2028}', '\u{2029}'])
                    .any(|line| HEADING.is_match(line)))
        {
            errors.push(error(
                "missing_sources",
                Some(path),
                format!("{path} must include source session provenance"),
            ));
        }
        if let Some(allowed) = options.source_session_ids {
            for id in sources {
                if !allowed.iter().any(|allowed| allowed == id) {
                    errors.push(error(
                        "unknown_source",
                        Some(path),
                        format!("{path} cites a session outside the dream input: {id}"),
                    ));
                }
            }
        }
    }
    if !errors.is_empty() {
        return MemoryValidationResult {
            ok: false,
            artifact: None,
            errors,
        };
    }
    normalized.sort_by(|l, r| locale_compare(&l.path, &r.path));
    MemoryValidationResult {
        ok: true,
        artifact: Some(MemoryArtifact {
            version: 1,
            files: normalized,
        }),
        errors,
    }
}

fn check_file_limit(
    file: &MemoryFile,
    limits: MemoryArtifactLimits,
    errors: &mut Vec<MemoryValidationError>,
) {
    if file.content.len() > limits.max_file_bytes {
        errors.push(error(
            "file_too_large",
            Some(&file.path),
            format!(
                "{} exceeds the {}-byte file limit",
                file.path, limits.max_file_bytes
            ),
        ));
    }
}

fn error(
    code: &'static str,
    path: Option<&str>,
    message: impl Into<String>,
) -> MemoryValidationError {
    MemoryValidationError {
        code,
        path: path.map(str::to_owned),
        message: message.into(),
    }
}

pub fn is_safe_memory_path(path: &str) -> bool {
    if matches!(path, "summary.md" | "index.md") {
        return true;
    }
    let mut parts = path.split('/');
    let (Some("pages"), Some(area), Some(page), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return false;
    };
    let Some(stem) = page.get(..page.len().saturating_sub(3)) else {
        return false;
    };
    page.get(stem.len()..)
        .is_some_and(|ext| ext.eq_ignore_ascii_case(".md"))
        && safe_segment(area)
        && safe_segment(stem)
}

fn safe_segment(segment: &str) -> bool {
    segment
        .as_bytes()
        .first()
        .is_some_and(u8::is_ascii_alphanumeric)
        && segment
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
}

pub fn extract_source_ids(content: &str) -> Vec<&str> {
    static SOURCE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i-u:session(?:_id)?)\s*[:=]\s*([A-Za-z0-9][A-Za-z0-9._:-]*)")
            .expect("valid regex")
    });
    let mut seen = HashSet::new();
    SOURCE
        .captures_iter(content)
        .filter_map(|m| m.get(1))
        .map(|m| m.as_str())
        .filter(|id| seen.insert(*id))
        .collect()
}

pub(crate) static MARKDOWN_LINK: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(!?\[[^\]]*\]\()([^)\s]+)((?:\s+['"][^'"]*['"])?\))"#).expect("valid regex")
});
pub(crate) static WIKI_LINK: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(\[\[)([^\]|#]+)((?:#[^\]|]+)?(?:\|[^\]]+)?)\]\]").expect("valid regex")
});

pub fn extract_links(content: &str) -> Vec<&str> {
    MARKDOWN_LINK
        .captures_iter(content)
        .chain(WIKI_LINK.captures_iter(content))
        .filter_map(|m| m.get(2).map(|m| m.as_str()))
        .collect()
}

pub fn resolve_memory_link(
    source_path: &str,
    raw_target: &str,
    memory_path: &str,
) -> Option<String> {
    static URI_SCHEME: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^(?i:[a-z][a-z0-9+.-]*):").expect("valid regex"));
    let target = js_trim(raw_target);
    if target.is_empty() || target.starts_with('#') {
        return Some(String::new());
    }
    let decoded = decode_uri_component(target)?;
    let target = decoded.split(['?', '#']).next()?;
    if target.is_empty() || target.starts_with("//") || URI_SCHEME.is_match(target) {
        return None;
    }
    let prefix = memory_path.strip_suffix('/').unwrap_or(memory_path);
    let without_prefix = (!prefix.is_empty())
        .then(|| target.strip_prefix(prefix))
        .flatten()
        .and_then(|b| {
            if b.is_empty() {
                Some("")
            } else {
                b.strip_prefix('/')
            }
        });
    let target = if let Some(target) = without_prefix {
        target.into()
    } else if target.starts_with('/') {
        return None;
    } else {
        normalize_relative(
            source_path.rsplit_once('/').map_or("", |(dir, _)| dir),
            target,
        )
    };
    is_safe_memory_path(&target).then_some(target)
}

fn normalize_relative(base: &str, target: &str) -> String {
    let mut parts = Vec::new();
    for part in base.split('/').chain(target.split('/')) {
        match part {
            "" | "." => {}
            ".." if parts.last().is_some_and(|last| *last != "..") => {
                parts.pop();
            }
            _ => parts.push(part),
        }
    }
    let mut result = parts.join("/");
    if target.ends_with('/') {
        result.push('/');
    }
    result
}

fn decode_uri_component(text: &str) -> Option<String> {
    let mut bytes = text.bytes();
    let mut output = Vec::with_capacity(text.len());
    while let Some(byte) = bytes.next() {
        if byte == b'%' {
            output.push(
                (bytes.next()? as char).to_digit(16)? as u8 * 16
                    + (bytes.next()? as char).to_digit(16)? as u8,
            );
        } else {
            output.push(byte);
        }
    }
    String::from_utf8(output).ok()
}
