use std::{collections::HashMap, path::PathBuf, time::Instant};

use base64::{
    Engine, alphabet,
    engine::general_purpose::{GeneralPurpose, GeneralPurposeConfig},
};

const BASE64: GeneralPurpose = GeneralPurpose::new(
    &alphabet::STANDARD,
    GeneralPurposeConfig::new().with_decode_allow_trailing_bits(true),
);
use felan_agent::AgentToolResult;
use felan_runtime::{AgentRuntime, FileWriteOptions};
use serde::Serialize;
use serde_json::{Value, json};

use crate::vm::{Outcome, Output};

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CallRecord {
    pub id: String,
    pub name: String,
    pub args: String,
    pub status: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

enum Item {
    Text(String),
    Image { data: String, mime: String },
}

fn text(value: Value) -> String {
    match value {
        Value::String(s) => s,
        value => felan_json::to_string(&value),
    }
}

fn join_text(items: Vec<Item>) -> Vec<Item> {
    let mut joined = Vec::new();
    for item in items {
        match (joined.last_mut(), item) {
            (Some(Item::Text(previous)), Item::Text(next)) => {
                if !previous.is_empty() && !previous.ends_with('\n') {
                    previous.push('\n');
                }
                previous.push_str(&next);
            }
            (_, item) => joined.push(item),
        }
    }
    joined
}

fn format_output(output: Vec<Output>) -> Vec<Item> {
    let total = output
        .iter()
        .filter(|v| matches!(v, Output::Text(_)))
        .count();
    let (mut items, mut console, mut index) = (Vec::new(), Vec::new(), 0);
    for value in output {
        match value {
            Output::Image { data, mime } => items.push(Item::Image { data, mime }),
            Output::Console(log) => console.push(log),
            Output::Text(text) => {
                index += 1;
                items.push(Item::Text(if total > 1 {
                    format!("==> text {index}/{total} <==\n{text}")
                } else {
                    text
                }));
            }
        }
    }
    if !console.is_empty() {
        items.push(Item::Text(format!(
            "<console_output>\n{}\n</console_output>",
            console.join("\n")
        )));
    }
    items
}

pub(crate) fn details(calls: &[CallRecord]) -> Value {
    json!({"calls":calls})
}

fn head(text: &str, max_units: usize) -> &str {
    let mut units = 0;
    for (i, c) in text.char_indices() {
        units += c.len_utf16();
        if units > max_units {
            return &text[..i];
        }
    }
    text
}

fn tail(text: &str, max_units: usize) -> &str {
    let mut units = 0;
    for (i, c) in text.char_indices().rev() {
        units += c.len_utf16();
        if units > max_units {
            return &text[i + c.len_utf8()..];
        }
    }
    text
}

pub(crate) fn preview(text: &str, max_units: usize) -> String {
    if head(text, max_units).len() != text.len() {
        format!("{}...", head(text, max_units - 3))
    } else {
        text.to_owned()
    }
}

async fn spill(
    runtime: &dyn AgentRuntime,
    temp: &std::path::Path,
    ext: &str,
    bytes: &[u8],
) -> Result<String, String> {
    let path = temp.join(format!("pi-codemode-{:016x}.{ext}", rand::random::<u64>()));
    runtime
        .write_file(
            &path,
            bytes,
            &FileWriteOptions {
                exclusive: true,
                no_follow: true,
                read_only: false,
            },
        )
        .await
        .map_err(|e| e.to_string())?;
    Ok(path.to_string_lossy().into_owned())
}

fn size(bytes: usize) -> String {
    match bytes {
        0..1024 => format!("{bytes}B"),
        1024..1_048_576 => format!("{:.1}KB", bytes as f64 / 1024.),
        _ => format!("{:.1}MB", bytes as f64 / 1_048_576.),
    }
}

fn summary(calls: &[CallRecord]) -> String {
    if calls.is_empty() {
        return "No tool calls were made.".into();
    }
    let summary = calls
        .iter()
        .map(|call| format!("{} ({})", call.name, call.status))
        .collect::<Vec<_>>()
        .join(", ");
    format!("Tool calls made before the failure (they are not undone): {summary}")
}

fn header(start: Instant, ok: bool) -> Value {
    let status = if ok { "completed" } else { "failed" };
    let seconds = start.elapsed().as_secs_f64();
    json!({"type":"text","text":format!("Script {status}\nWall time {seconds:.1} seconds\nOutput:\n")})
}

pub(crate) fn did_not_start(
    start: Instant,
    error: String,
    calls: &[CallRecord],
) -> AgentToolResult {
    json!({"content":[header(start, false), {"type":"text","text":format!("Script error:\n{error}\n\nThe script did not start.")}],"details":details(calls),"isError":true}).as_object_mut().map(std::mem::take).unwrap_or_default()
}

pub(crate) async fn format(
    runtime: &dyn AgentRuntime,
    temp: &std::path::Path,
    start: Instant,
    mut outcome: Outcome,
    calls: &[CallRecord],
    max_tokens: u64,
) -> AgentToolResult {
    let ok = outcome.result.is_ok();
    if let Ok(result) = &mut outcome.result
        && let Some(value) = result.value.take()
    {
        outcome.output.push(Output::Text(text(value)));
    }
    let mut items = format_output(outcome.output);
    if let Err(error) = outcome.result {
        items.push(Item::Text(format!(
            "Script error:\n{error}\n\n{}",
            summary(calls)
        )));
    }
    let mut items = join_text(items);
    let chars = items
        .iter()
        .filter_map(|item| match item {
            Item::Text(s) => Some(s.encode_utf16().count()),
            _ => None,
        })
        .enumerate()
        .map(|(i, n)| usize::from(i != 0) + n)
        .sum::<usize>();
    let budget = max_tokens.saturating_mul(4).min(usize::MAX as u64) as usize;
    let mut details = details(calls);
    if chars > budget {
        let combined = items
            .iter()
            .filter_map(|item| match item {
                Item::Text(s) => Some(s.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("\n");
        let count = chars.div_ceil(4);
        let lines = combined.split('\n').count();
        let removed = (chars - budget).div_ceil(4);
        let mut output = format!(
            "Warning: truncated output (original token count: {count})\nTotal output lines: {lines}\n\n{}…{removed} tokens truncated…{}",
            head(&combined, budget / 2),
            tail(&combined, budget - budget / 2)
        );
        match spill(runtime, temp, "txt", combined.as_bytes()).await {
            Ok(path) => {
                output.push_str(&format!(
                    "\n\n[Full output: {path} (read with offset/limit)]"
                ));
                details["fullOutputPath"] = path.into();
            }
            Err(error) => {
                output.push_str(&format!("\n\n[Could not save the full output: {error}]"))
            }
        }
        items.retain(|i| matches!(i, Item::Image { .. }));
        items.insert(0, Item::Text(output));
    }
    let mut paths: HashMap<&str, String> = HashMap::new();
    let mut labels = Vec::with_capacity(items.len());
    for item in &items {
        let Item::Image { data, mime } = item else {
            labels.push(None);
            continue;
        };
        let label = if let Some(label) = paths.get(data.as_str()) {
            label.clone()
        } else {
            let ext = match mime.as_str() {
                "image/png" => "png",
                "image/jpeg" => "jpg",
                "image/gif" => "gif",
                "image/webp" => "webp",
                _ => "bin",
            };
            let label = match BASE64.decode(data) {
                Ok(bytes) => {
                    let kind = format!("{mime}, {}", size(bytes.len()));
                    match spill(runtime, temp, ext, &bytes).await {
                        Ok(path) => format!("[Image saved to {path} ({kind})]"),
                        Err(error) => format!("[Image ({kind}) could not be saved: {error}]"),
                    }
                }
                Err(error) => format!("[Image ({mime}) could not be saved: {error}]"),
            };
            paths.insert(data, label.clone());
            label
        };
        labels.push(Some(label));
    }
    drop(paths);
    let labeled = items
        .into_iter()
        .zip(labels)
        .flat_map(|(item, label)| {
            label
                .map(Item::Text)
                .into_iter()
                .chain(std::iter::once(item))
        })
        .collect();
    let content = std::iter::once(header(start, ok))
        .chain(join_text(labeled).into_iter().map(|item| match item {
            Item::Text(text) => json!({"type":"text","text":text}),
            Item::Image { data, mime } => json!({"type":"image","data":data,"mimeType":mime}),
        }))
        .collect::<Vec<_>>();
    let mut result = AgentToolResult::from_iter([
        ("content".into(), json!(content)),
        ("details".into(), details),
    ]);
    if !ok {
        result.insert("isError".into(), true.into());
    }
    result
}

pub(crate) fn local_temp(runtime: &dyn AgentRuntime) -> PathBuf {
    let names = if cfg!(windows) {
        &["TEMP", "TMP"][..]
    } else {
        &["TMPDIR", "TMP", "TEMP"][..]
    };
    names
        .iter()
        .find_map(|name| {
            runtime
                .get_environment_variable(name)
                .ok()
                .flatten()
                .filter(|v| !v.is_empty())
        })
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
}
