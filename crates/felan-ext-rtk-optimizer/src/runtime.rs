mod gain;
mod installer;
pub(crate) mod path;
mod recovery;

pub(crate) use gain::{GainSegment, create_segment, flush_segments, wrap_with_gain};
pub use installer::MANAGED_RTK_VERSION;
pub(crate) use installer::install_managed_rtk;
pub(crate) use recovery::persist_recovery;

use felan_runtime::{AgentRuntime, ExecOptions};
use regex::Regex;
use std::{
    sync::LazyLock,
    time::{SystemTime, UNIX_EPOCH},
};

#[derive(Clone, Debug, Default)]
pub struct Status {
    pub available: bool,
    pub checked_at: Option<SystemTime>,
    pub command: Option<String>,
    pub version: Option<String>,
    pub source: Option<&'static str>,
    pub error: Option<String>,
}

pub(crate) async fn inspect(runtime: &dyn AgentRuntime) -> Status {
    let managed =
        installer::supports_managed_rtk(runtime).then(|| installer::managed_executable(runtime));
    let candidates = managed
        .as_deref()
        .map(|command| (command, "managed"))
        .into_iter()
        .chain([("rtk", "path")]);
    let mut failures = Vec::new();
    for (command, source) in candidates {
        let detail = match runtime
            .exec(
                command,
                &["--version".into()],
                &ExecOptions {
                    timeout: Some(5_000),
                    ..Default::default()
                },
            )
            .await
        {
            Ok(result) if result.killed => "timed out or was terminated".into(),
            Ok(result) if result.code == 0 => {
                let version = trim_message(&result.stdout, 220);
                return Status {
                    available: true,
                    checked_at: Some(SystemTime::now()),
                    command: Some(command.into()),
                    version: (!version.is_empty()).then_some(version),
                    source: Some(source),
                    error: None,
                };
            }
            Ok(result) => {
                let detail = trim_message(&format!("{} {}", result.stderr, result.stdout), 220);
                if detail.is_empty() {
                    format!("exit {}", result.code)
                } else {
                    detail
                }
            }
            Err(error) => trim_message(&error.to_string(), 220),
        };
        failures.push(format!("{source}: {detail}"));
    }
    Status {
        checked_at: Some(SystemTime::now()),
        error: Some(trim_message(&failures.join("; "), 220)),
        ..Default::default()
    }
}

pub(crate) async fn rewrite(
    runtime: &dyn AgentRuntime,
    command: &str,
    executable: Option<&str>,
) -> Result<Option<String>, String> {
    if command.trim_matches(js_space).is_empty() {
        return Ok(None);
    }
    let effective =
        strip_leading_env(command.trim_start_matches(js_space)).trim_start_matches(js_space);
    let managed = executable.filter(|executable| !executable.is_empty() && *executable != "rtk");
    if managed.is_some_and(|executable| effective.starts_with(&managed_path_prefix(executable))) {
        return Ok(None);
    }
    if effective == "rtk" || effective.starts_with("rtk ") {
        return Ok(managed.map(|executable| qualify(command, executable)));
    }

    let executable = executable.unwrap_or("rtk");
    let result = runtime
        .exec(
            executable,
            &["rewrite".into(), command.into()],
            &ExecOptions {
                timeout: Some(3_000),
                ..Default::default()
            },
        )
        .await
        .map_err(|error| error.to_string())?;
    let rewritten = result.stdout.trim_matches(js_space);
    match result.code {
        1 => Ok(None),
        2 => {
            let detail = result.stderr.trim_matches(js_space);
            Err(if detail.is_empty() {
                "rtk denied rewrite".into()
            } else {
                detail.into()
            })
        }
        0 | 3 if rewritten.is_empty() => Err("rtk returned empty output".into()),
        0 | 3 if rewritten == command => Ok(None),
        0 | 3 => Ok(Some(qualify(rewritten, executable))),
        code => Err(format!("unexpected exit code {code}")),
    }
}

fn strip_leading_env(input: &str) -> &str {
    static PREFIX: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(&format!(r#"^(?:[A-Za-z_][A-Za-z0-9_]*=(?:"[^"]*"|'(?:'\\''|[^'])*'|[^{JS_SPACE}]+)[{JS_SPACE}]+)*"#))
            .expect("valid environment assignment pattern")
    });
    PREFIX
        .find(input)
        .map_or(input, |matched| &input[matched.end()..])
}

fn qualify(rewritten: &str, executable: &str) -> String {
    if executable == "rtk" {
        rewritten.into()
    } else {
        format!("{}{rewritten}\n\n)", managed_path_prefix(executable))
    }
}

fn managed_path_prefix(executable: &str) -> String {
    let directory = executable
        .rsplit_once('/')
        .map_or(".", |(directory, _)| directory);
    format!("(PATH={}:\"$PATH\"; export PATH; ", quote_posix(directory))
}

const JS_SPACE: &str = r"\x09-\x0D\x20\u{00A0}\u{1680}\u{2000}-\u{200A}\u{2028}\u{2029}\u{202F}\u{205F}\u{3000}\u{FEFF}";

fn js_space(c: char) -> bool {
    matches!(c, '\t'..='\r' | ' ' | '\u{a0}' | '\u{1680}' | '\u{2000}'..='\u{200a}' | '\u{2028}' | '\u{2029}' | '\u{202f}' | '\u{205f}' | '\u{3000}' | '\u{feff}')
}

pub(crate) fn trim_message(s: &str, limit: usize) -> String {
    let clean = s
        .split(js_space)
        .filter(|word| !word.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    if clean.encode_utf16().count() <= limit {
        clean
    } else {
        format!("{}…", take_utf16(&clean, limit.saturating_sub(1)))
    }
}

fn take_utf16(s: &str, limit: usize) -> &str {
    let mut units = 0;
    for (offset, c) in s.char_indices() {
        units += c.len_utf16();
        if units > limit {
            return &s[..offset];
        }
    }
    s
}

fn quote_posix(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

fn hex_digest(bytes: &[u8]) -> String {
    let mut hex = String::with_capacity(bytes.len() * 2);
    for &byte in bytes {
        const DIGITS: &[u8; 16] = b"0123456789abcdef";
        hex.push(char::from(DIGITS[usize::from(byte >> 4)]));
        hex.push(char::from(DIGITS[usize::from(byte & 0x0f)]));
    }
    hex
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

fn file_name(path: &std::path::Path) -> String {
    path.to_string_lossy()
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or_default()
        .to_owned()
}

#[cfg(test)]
#[path = "../tests/runtime_replay/mod.rs"]
mod replay;
