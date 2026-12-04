use std::{collections::HashSet, net::IpAddr, path::Path, sync::LazyLock};

use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct OptionSpec {
    name: String,
    pub(crate) extension_id: String,
    pub(crate) field: String,
    #[serde(rename = "type")]
    pub(crate) kind: String,
    values: Option<Vec<String>>,
    description: String,
    pub(crate) presentation: bool,
}

static OPTIONS: LazyLock<Vec<OptionSpec>> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../recordings/config.json")).expect("recorded CLI config")
});
static DIAGNOSTICS: LazyLock<Vec<String>> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../recordings/diagnostics.json"))
        .expect("recorded diagnostics")
});
static DAEMON_VERSION: LazyLock<String> = LazyLock::new(|| {
    let package = felan_json::parse(include_str!("../../../../apps/daemon/package.json"))
        .expect("daemon package manifest");
    package["version"]
        .as_str()
        .expect("daemon package version")
        .to_owned()
});

pub(crate) fn version() -> &'static str {
    DIAGNOSTICS[0].trim_start_matches("Felan Code version: ")
}
pub(crate) fn daemon_version() -> &'static str {
    &DAEMON_VERSION
}
pub(crate) fn diagnostics() -> &'static [String] {
    &DIAGNOSTICS
}
pub(crate) fn find(name: &str) -> Option<&'static OptionSpec> {
    OPTIONS.iter().find(|o| o.name == name)
}

pub(crate) fn help() -> String {
    let mut help = r"Usage: felan [options] [message]

Options:
  --mode <text|json>  Run one headless session (JSON emits machine-readable JSONL)
  --provider <name>   Select a headless model provider
  --model <name>      Select a headless model or provider/model reference
  --thinking <level>  Select headless thinking: off|minimal|low|medium|high|xhigh|max
  -e, --extension <path>  Load a local Pi extension (repeatable; interactive TUI only)
  -c, --continue     Continue the most recent session for this directory
  -r, --resume       Pick a session to resume
  --session <id>     Resume a specific session
  --session-dir <dir> Session directory for --session
  --daemon-runtime <dir> Explicit isolated runtime directory (tests/CI only)
  --diagnostics      Print local runtime versions and configuration mode
  update             Update a global npm installation of Felan Code
  update --check [--json]  Check for a newer release without installing it
  savings            Show persisted estimated API-equivalent savings
  acp [login]        Serve Agent Client Protocol v1 or authenticate in a terminal
  daemon [command]   Start, inspect, stop or restart the local daemon
  -h, --help         Show this help
  -v, --version      Print the Felan Code version
  --verbose          Show verbose startup details
"
    .to_owned();
    for (index, option) in OPTIONS.iter().enumerate() {
        if index != 0 {
            help.push('\n');
        }
        help.push_str("  --");
        help.push_str(&option.name);
        if option.kind != "boolean" {
            help.push_str(" <");
            help.push_str(
                &option
                    .values
                    .as_ref()
                    .map_or_else(|| option.kind.clone(), |v| v.join("|")),
            );
            help.push('>');
        }
        help.push_str("  ");
        help.push_str(&option.description);
    }
    help
}

pub(crate) fn parse_value(option: &OptionSpec, raw: &str) -> Result<Value, String> {
    let name = &option.name;
    let fail = |reason: &str| format!("--{name} {reason}");
    let value = match option.kind.as_str() {
        "boolean" => match raw {
            "true" => Value::Bool(true),
            "false" => Value::Bool(false),
            _ => return Err(fail("must be true or false")),
        },
        "number" => {
            let raw = raw.trim_matches(|c: char| c.is_whitespace() || c == '\u{feff}');
            if raw.is_empty() {
                return Err(fail("requires a number"));
            }
            json!(
                number(raw)
                    .filter(|n| n.is_finite())
                    .ok_or_else(|| fail("must be a number"))?
            )
        }
        "json" => felan_json::parse(raw).map_err(|error| {
            let reason = if raw.trim().is_empty() || error.to_string().starts_with("EOF") {
                "Unexpected end of JSON input".into()
            } else {
                format!("{error}")
            };
            fail(&format!("must be valid JSON: {reason}"))
        })?,
        _ => Value::String(raw.into()),
    };
    if let Some(values) = &option.values
        && !values.iter().any(|allowed| value == allowed.as_str())
    {
        return Err(fail(&format!("must be one of: {}", values.join(", "))));
    }
    validate(option, &value).map_err(|message| {
        if option.presentation {
            message
        } else {
            fail(&message)
        }
    })?;
    Ok(value)
}

fn number(raw: &str) -> Option<f64> {
    let prefixes = [("0x", "0X", 16), ("0b", "0B", 2), ("0o", "0O", 8)];
    for (lower, upper, radix) in prefixes {
        if let Some(digits) = raw.strip_prefix(lower).or_else(|| raw.strip_prefix(upper)) {
            if digits.is_empty() {
                return None;
            }
            return digits.chars().try_fold(0.0, |n, d| {
                Some(n * f64::from(radix) + f64::from(d.to_digit(radix)?))
            });
        }
    }
    raw.parse().ok()
}

fn validate(option: &OptionSpec, value: &Value) -> Result<(), String> {
    let name = option.name.as_str();
    let n = value.as_f64().unwrap_or(f64::NAN);
    let text = value.as_str().unwrap_or_default();
    let integer = |min, max| n.fract() == 0.0 && n >= min && n <= max;
    let bound = match name {
        "fusion-concurrency" => Some((1, 8)),
        "fusion-timeout-seconds" => Some((10, 600)),
        "fusion-max-output-chars" => Some((1000, 50000)),
        "rtk-optimizer-truncate-max-chars" => Some((1000, 200000)),
        "rtk-optimizer-smart-truncate-max-lines" => Some((40, 4000)),
        "powerline-period-days" => Some((1, 3650)),
        "powerline-max-windows" => Some((1, 8)),
        _ => None,
    };
    if let Some((min, max)) = bound
        && !integer(f64::from(min), f64::from(max))
    {
        return Err(if name.starts_with("fusion-") {
            format!("Value must be an integer between {min} and {max}.")
        } else {
            format!("must be an integer from {min} to {max}")
        });
    }
    let message = match name {
        "powerline-padding" if !(0.0..=4096.0).contains(&n) => "Schema validation failed",
        "ask-user-overlay-toggle-key" | "ask-user-comment-toggle-key" => return shortcut(text),
        "powerline-lines" => return display_lines(value),
        "prewalk-target-model"
            if !["low", "medium", "high", "xhigh"].contains(&text.trim())
                && !text.trim().split_once('/').is_some_and(|(provider, id)| {
                    !provider.trim().is_empty() && !id.trim().is_empty()
                }) =>
        {
            "must be a model tier or provider/model-id"
        }
        "fusion-fusion-model" if text != "inherit" && !model_ref(text) => {
            "Fusion model must be inherit or use provider/model format."
        }
        "fusion-participants" => {
            let array = value.as_array().filter(|a| a.len() <= 8 && a.iter().all(Value::is_string))
                .ok_or("Participant models must be an array of at most eight provider/model references.")?;
            let mut seen = HashSet::new();
            if !array
                .iter()
                .map(|v| v.as_str().unwrap_or_default())
                .all(|s| seen.insert(s))
            {
                "Participant models must be unique."
            } else if !seen.iter().all(|s| model_ref(s)) {
                "Each participant must use provider/model format."
            } else {
                return Ok(());
            }
        }
        "background-bash-foreground-timeout-seconds" if n < 0.0 => {
            "must be a finite non-negative number"
        }
        "claude-code-force-two-hundred-k" if !string_array(value) => "must be an array of strings",
        "claude-code-path-to-claude-code-executable"
            if !Path::new(text).is_absolute() || text.contains('\0') =>
        {
            "must be an absolute path"
        }
        "session-compaction-min-context-tokens" if n.fract() != 0.0 || n < 0.0 => {
            "Must be a finite integer greater than or equal to 0"
        }
        "codebase-memory-max-cache-bytes" if !integer(0.0, 9_007_199_254_740_991.0) => {
            "must be a non-negative integer"
        }
        "codebase-memory-auto-index-path" if !text.is_empty() => {
            if text.trim() != text {
                "must not include leading or trailing whitespace"
            } else if text.contains('\0') {
                "must not contain NUL bytes"
            } else if !Path::new(text).is_absolute()
                && !text
                    .as_bytes()
                    .get(1..3)
                    .is_some_and(|s| s == b":/" || s == b":\\")
            {
                "must be an absolute path"
            } else if text.split(['/', '\\']).any(|s| matches!(s, "." | "..")) {
                "must not contain dot path segments"
            } else {
                return Ok(());
            }
        }
        "output-style-instructions-file" if text.contains('\0') => "must not contain NUL bytes",
        "web-access-provider" | "web-access-search-provider" => {
            let named = ["openai", "exa", "brave", "searxng"];
            if (value.is_null() && name == "web-access-search-provider")
                || named.contains(&text)
                || ["auto", "all"].contains(&text)
                || value.as_array().is_some_and(|a| {
                    !a.is_empty()
                        && a.len() <= named.len()
                        && a.iter()
                            .all(|e| e.as_str().is_some_and(|s| named.contains(&s)))
                })
            {
                return Ok(());
            }
            "provider must be auto, all, openai, exa, brave, searxng, or a non-empty array of up to four named providers"
        }
        "web-access-searxng-base-url" if !text.is_empty() => {
            let url = url::Url::parse(text).map_err(|_| "must be an HTTP(S) URL")?;
            if ["http", "https"].contains(&url.scheme())
                && url.username().is_empty()
                && url.password().is_none()
            {
                return Ok(());
            }
            "must be an HTTP(S) URL without credentials"
        }
        "web-access-pdf" => {
            let object = object_with(value, &["maxSizeMB"])?;
            if let Some(max) = object.get("maxSizeMB")
                && !max.as_f64().is_some_and(|n| n > 0.0 && n <= 20.0)
            {
                "maxSizeMB must be a number greater than 0 and at most 20"
            } else {
                return Ok(());
            }
        }
        "web-access-fetch-content" => {
            let object = object_with(value, &["domainPolicy"])?;
            if let Some(policy) = object.get("domainPolicy") {
                if !policy.is_object() {
                    return Err("domainPolicy must be an object".into());
                }
                for (key, array) in string_arrays(policy, &["allow", "deny"])? {
                    if array
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(Value::as_str)
                        .any(|s| {
                            let raw = s.trim();
                            let host = raw.strip_suffix('.').unwrap_or(raw);
                            host.is_empty()
                                || host
                                    .chars()
                                    .any(|c| c.is_whitespace() || "\\/?:#@".contains(c))
                        })
                    {
                        return Err(format!("{key} contains an invalid hostname"));
                    }
                }
            }
            return Ok(());
        }
        "web-access-ssrf" => {
            let object = string_arrays(value, &["allowRanges"])?;
            for range in object
                .get("allowRanges")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
            {
                let mut parts = range.split('/');
                let ip = parts.next().and_then(|s| s.parse::<IpAddr>().ok());
                let prefix = parts.next();
                if !ip.is_some_and(|ip| {
                    prefix.is_none_or(|p| {
                        p.bytes().all(|b| b.is_ascii_digit())
                            && p.parse::<u16>()
                                .is_ok_and(|n| n > 0 && n <= if ip.is_ipv4() { 32 } else { 128 })
                    })
                }) || parts.next().is_some()
                {
                    return Err(format!("allowRanges contains an invalid CIDR: {range}"));
                }
            }
            return Ok(());
        }
        _ => return Ok(()),
    };
    Err(message.into())
}

fn model_ref(raw: &str) -> bool {
    raw.trim().split_once('/').is_some_and(|(provider, id)| {
        !provider.is_empty()
            && !provider.chars().any(char::is_whitespace)
            && !id.is_empty()
            && !id.contains(['\n', '\r', '\u{2028}', '\u{2029}'])
    })
}

fn string_array(value: &Value) -> bool {
    value
        .as_array()
        .is_some_and(|a| a.iter().all(Value::is_string))
}

fn object_with<'a>(
    value: &'a Value,
    allowed: &[&str],
) -> Result<&'a serde_json::Map<String, Value>, String> {
    let object = value.as_object().ok_or("must be an object")?;
    if let Some(key) = object.keys().find(|k| !allowed.contains(&k.as_str())) {
        return Err(format!("contains unknown field: {key}"));
    }
    Ok(object)
}

fn string_arrays<'a>(
    value: &'a Value,
    allowed: &[&str],
) -> Result<&'a serde_json::Map<String, Value>, String> {
    let object = value.as_object().ok_or("must be an object")?;
    for (key, value) in object {
        if !allowed.contains(&key.as_str()) {
            return Err(format!("contains unknown field: {key}"));
        }
        if !string_array(value) {
            return Err(format!("{key} must be an array of strings"));
        }
    }
    Ok(object)
}

fn shortcut(value: &str) -> Result<(), String> {
    if value.encode_utf16().count() > 128 || value.chars().any(|c| c.is_ascii_control()) {
        return Err("Schema validation failed".into());
    }
    let normalized = value.trim().to_ascii_lowercase();
    if ["", "off", "none", "disabled"].contains(&normalized.as_str())
        || (!normalized.starts_with('+')
            && !normalized.ends_with('+')
            && !normalized.contains("++")
            && normalized.bytes().all(|b| {
                b.is_ascii_alphanumeric() || b"+_-!@#$%^&*()|~`'\":;,./<>?[]{}=\\".contains(&b)
            }))
    {
        Ok(())
    } else {
        Err("Invalid ask-user shortcut.".into())
    }
}

fn display_lines(value: &Value) -> Result<(), String> {
    let lines = value
        .as_array()
        .filter(|a| a.len() <= 32)
        .ok_or("Schema validation failed")?;
    let names = [
        "directory",
        "git",
        "model",
        "session",
        "subscription",
        "savings",
        "context",
        "status",
        "version",
    ];
    let booleans = [
        "showSha",
        "showTag",
        "showTimeSinceCommit",
        "showUpstream",
        "showRepoName",
        "showPercentageOnly",
        "showTokensOnly",
        "showProviderName",
        "showReset",
        "showPercentage",
    ];
    let numbers = ["width", "warningThreshold", "criticalThreshold"];
    let choices: &[(&str, &[&str])] = &[
        (
            "colorKey",
            &[
                "directory",
                "git",
                "model",
                "session",
                "subscription",
                "savings",
                "context",
                "status",
                "version",
                "warning",
                "critical",
                "muted",
                "extensionStatus1",
                "extensionStatus2",
                "extensionStatus3",
                "extensionStatus4",
            ],
        ),
        ("align", &["left", "right"]),
        ("style", &["full", "fish", "basename"]),
        ("type", &["cost", "tokens", "both", "breakdown"]),
        (
            "displayStyle",
            &["text", "bar", "blocks", "blocks-line", "dots"],
        ),
    ];
    for (i, line) in lines.iter().enumerate() {
        if !line.is_object() {
            return Err(format!("lines[{i}] must be an object"));
        }
        let segments = line["segments"]
            .as_object()
            .ok_or_else(|| format!("lines[{i}].segments must be an object"))?;
        for (name, value) in segments {
            let source = format!("lines[{i}].segments.{name}");
            if !names.contains(&name.as_str()) {
                return Err(format!(
                    "lines[{i}].segments contains unknown segment: {name}"
                ));
            }
            let object = value
                .as_object()
                .ok_or_else(|| format!("{source} must be an object"))?;
            for key in object.keys().map(String::as_str) {
                if key != "enabled"
                    && !choices.iter().any(|(s, _)| *s == key)
                    && !booleans.contains(&key)
                    && !numbers.contains(&key)
                {
                    return Err(format!("{source} contains unknown field: {key}"));
                }
            }
            for (key, allowed) in choices {
                if *key == "align" && object.get("enabled").is_some_and(|v| !v.is_boolean()) {
                    return Err(format!("{source}.enabled must be a boolean"));
                }
                if object
                    .get(*key)
                    .is_some_and(|v| !v.as_str().is_some_and(|s| allowed.contains(&s)))
                {
                    return Err(format!("{source}.{key} is invalid"));
                }
            }
            for key in booleans {
                if object.get(key).is_some_and(|v| !v.is_boolean()) {
                    return Err(format!("{source}.{key} must be a boolean"));
                }
            }
            for key in numbers {
                if object.get(key).is_some_and(|v| !v.is_number()) {
                    return Err(format!("{source}.{key} must be a finite number"));
                }
            }
            if value["width"]
                .as_f64()
                .is_some_and(|n| !(0.0..=4096.0).contains(&n))
            {
                return Err(format!("{source}.width must be from 0 to 4096"));
            }
        }
    }
    Ok(())
}
