use std::{
    collections::{HashMap, HashSet},
    sync::LazyLock,
};

use felan_agent::CancellationToken;
use futures::{StreamExt, stream::BoxStream};
use regex::{Captures, Regex};
use serde::Serialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::{
    checkpoint::{ActiveBranchDigester, is_memory_context_entry, write_canonical_json},
    contracts::{
        MEMORY_INPUT_PROJECTION_VERSION, MemoryInputProjection, MemoryInputRelation,
        SessionCheckpoint,
    },
    schema::js_trim,
};

pub const MEMORY_INPUT_JSONL_FORMAT: &str = "felan-memory-input-jsonl-v1";
pub type MemoryTranscriptLineSource<'a> =
    dyn Fn() -> BoxStream<'a, Result<String, String>> + Send + Sync + 'a;

pub struct MaterializeMemoryInputDeltaOptions<'a> {
    pub checkpoint: &'a SessionCheckpoint,
    pub previous_checkpoint: Option<&'a SessionCheckpoint>,
    pub max_output_bytes: Option<usize>,
    pub lines: &'a MemoryTranscriptLineSource<'a>,
    pub signal: Option<&'a CancellationToken>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum MemoryInputMaterializationFailureCode {
    Cancelled,
    CheckpointChanged,
    InvalidCheckpoint,
    InvalidSource,
    OutputTooLarge,
    PreviousCheckpointChanged,
    SourceChanged,
    SourceUnavailable,
}
use MemoryInputMaterializationFailureCode::*;

#[derive(Debug, Clone, Serialize)]
pub struct MemoryInputMaterializationFailure {
    pub ok: bool,
    pub code: MemoryInputMaterializationFailureCode,
    pub message: &'static str,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MemoryInputMaterializationSuccess {
    pub ok: bool,
    pub format: &'static str,
    pub text: String,
    pub materialized_digest: String,
    pub byte_length: usize,
    pub redaction_count: usize,
    pub projection: MemoryInputProjection,
}

#[derive(Debug, Clone, Serialize)]
#[serde(untagged)]
pub enum MemoryInputMaterializationResult {
    Failure(MemoryInputMaterializationFailure),
    Success(MemoryInputMaterializationSuccess),
}

#[derive(Debug)]
struct Entry {
    line: usize,
    parent: Option<String>,
    hidden: bool,
}
type Entries = HashMap<String, Entry>;
type Failure = MemoryInputMaterializationFailure;

pub async fn materialize_memory_input_delta(
    options: MaterializeMemoryInputDeltaOptions<'_>,
) -> MemoryInputMaterializationResult {
    match materialize(options).await {
        Ok(result) => MemoryInputMaterializationResult::Success(result),
        Err(error) => MemoryInputMaterializationResult::Failure(error),
    }
}

async fn materialize(
    options: MaterializeMemoryInputDeltaOptions<'_>,
) -> Result<MemoryInputMaterializationSuccess, Failure> {
    validate_options(&options)?;
    let (entries, line_digests) = index_source(&options).await?;
    validate_graph(&entries)?;
    let (current, hidden) = select_branch(&entries, options.checkpoint.leaf_id.as_deref())?;
    let previous = options
        .previous_checkpoint
        .map(|p| select_branch(&entries, p.leaf_id.as_deref()).map(|b| b.0))
        .transpose()?;
    let prefix = previous.as_ref().map_or(0, |previous| {
        current
            .iter()
            .zip(previous)
            .take_while(|(l, r)| l == r)
            .count()
    });
    use MemoryInputRelation::*;
    let relation = match &previous {
        None => Initial,
        Some(previous) if prefix == previous.len() && prefix == current.len() => Unchanged,
        Some(previous) if prefix == previous.len() => Appended,
        Some(_) => Diverged,
    };
    let included = &current[if relation == Diverged { 0 } else { prefix }..];
    replay(
        &options,
        &entries,
        &line_digests,
        Selection {
            current: &current,
            previous: previous.as_deref(),
            included,
            hidden,
            relation,
        },
    )
    .await
}

struct Selection<'a> {
    current: &'a [&'a str],
    previous: Option<&'a [&'a str]>,
    included: &'a [&'a str],
    hidden: usize,
    relation: MemoryInputRelation,
}

async fn replay(
    options: &MaterializeMemoryInputDeltaOptions<'_>,
    entries: &Entries,
    line_digests: &[[u8; 32]],
    select: Selection<'_>,
) -> Result<MemoryInputMaterializationSuccess, Failure> {
    let current: HashSet<_> = select.current.iter().copied().collect();
    let previous: HashSet<_> = select.previous.into_iter().flatten().copied().collect();
    let selected: HashSet<_> = select.included.iter().copied().collect();
    let mut current_digest = ActiveBranchDigester::new();
    let mut previous_digest = ActiveBranchDigester::new();
    let mut text = String::new();
    let (mut evidence_count, mut removed_count, mut redactions, mut line_number) =
        (0, select.hidden, 0, 0);
    let mut output_too_large = false;
    check_cancelled(options.signal)?;
    let mut lines = (options.lines)();
    while let Some(line) = next_line(&mut lines, options.signal).await? {
        let expected = line_digests.get(line_number);
        line_number += 1;
        let digest: [u8; 32] = Sha256::digest(line.as_bytes()).into();
        if expected != Some(&digest) {
            return Err(source_changed());
        }
        if line_number == 1 || js_trim(&line).is_empty() {
            continue;
        }
        let mut entry = parse_record(&line)?;
        let id = nonempty(&entry["id"]).unwrap_or_default();
        let in_current = current.contains(id);
        let in_previous = previous.contains(id);
        if !in_current && !in_previous {
            continue;
        }
        let in_evidence = selected.contains(id);
        let parent = visible_parent(entries, entry["parentId"].as_str());
        if entry["parentId"].as_str() != parent {
            entry["parentId"] = parent.map_or(Value::Null, |v| Value::String(v.into()));
        }
        if in_current {
            let _ = current_digest.update(&entry);
        }
        if in_previous {
            let _ = previous_digest.update(&entry);
        }
        if !in_evidence {
            continue;
        }
        let Some(mut evidence) = project_evidence(entry) else {
            removed_count += 1;
            continue;
        };
        evidence_count += 1;
        redact_value(&mut evidence, &mut redactions);
        let mut record = String::new();
        write_canonical_json(&evidence, |part| record.push_str(part));
        record.push('\n');
        if options
            .max_output_bytes
            .is_some_and(|max| text.len().saturating_add(record.len()) > max)
        {
            output_too_large = true;
        }
        if !output_too_large {
            text.push_str(&record);
        }
    }
    if line_number != line_digests.len() {
        return Err(source_changed());
    }
    if current_digest.digest().as_deref() != Ok(options.checkpoint.transcript_digest.as_str()) {
        return Err(failure(
            CheckpointChanged,
            "Memory checkpoint transcript changed before processing",
        ));
    }
    if options
        .previous_checkpoint
        .is_some_and(|p| previous_digest.digest().as_deref() != Ok(p.transcript_digest.as_str()))
    {
        return Err(failure(
            PreviousCheckpointChanged,
            "Previously processed memory checkpoint changed before processing",
        ));
    }
    if output_too_large {
        return Err(failure(
            OutputTooLarge,
            "Memory checkpoint evidence exceeds the output byte limit",
        ));
    }
    Ok(MemoryInputMaterializationSuccess {
        ok: true,
        format: MEMORY_INPUT_JSONL_FORMAT,
        byte_length: text.len(),
        materialized_digest: hex::encode(Sha256::digest(text.as_bytes())),
        text,
        redaction_count: redactions,
        projection: MemoryInputProjection {
            version: MEMORY_INPUT_PROJECTION_VERSION,
            relation: select.relation,
            included_entry_count: select.included.len(),
            evidence_record_count: evidence_count,
            removed_entry_count: removed_count,
            previous_checkpoint: options.previous_checkpoint.cloned(),
        },
    })
}

fn failure(code: MemoryInputMaterializationFailureCode, message: &'static str) -> Failure {
    Failure {
        ok: false,
        code,
        message,
    }
}
fn source_changed() -> Failure {
    failure(
        SourceChanged,
        "Memory checkpoint source changed while it was being read",
    )
}
fn invalid_source(message: &'static str) -> Failure {
    failure(InvalidSource, message)
}
fn check_cancelled(signal: Option<&CancellationToken>) -> Result<(), Failure> {
    if signal.is_some_and(CancellationToken::is_cancelled) {
        return Err(failure(
            Cancelled,
            "Memory input materialization was cancelled",
        ));
    }
    Ok(())
}

async fn next_line(
    lines: &mut BoxStream<'_, Result<String, String>>,
    signal: Option<&CancellationToken>,
) -> Result<Option<String>, Failure> {
    let next = lines.next().await;
    check_cancelled(signal)?;
    next.transpose()
        .map_err(|_| failure(SourceUnavailable, "Memory checkpoint source is unavailable"))
}

fn validate_options(options: &MaterializeMemoryInputDeltaOptions<'_>) -> Result<(), Failure> {
    validate_checkpoint(options.checkpoint, "Current memory checkpoint is invalid")?;
    if let Some(previous) = options.previous_checkpoint {
        validate_checkpoint(previous, "Previous memory checkpoint is invalid")?;
        if previous.session_id != options.checkpoint.session_id {
            return Err(failure(
                InvalidCheckpoint,
                "Previous memory checkpoint belongs to another session",
            ));
        }
    }
    if options
        .max_output_bytes
        .is_some_and(|n| n as u64 > 9_007_199_254_740_991)
    {
        return Err(failure(
            InvalidCheckpoint,
            "Memory input output byte limit is invalid",
        ));
    }
    Ok(())
}

pub(crate) fn valid_digest(digest: &str) -> bool {
    digest.len() == 64
        && digest
            .bytes()
            .all(|c| matches!(c, b'0'..=b'9' | b'a'..=b'f'))
}

fn validate_checkpoint(checkpoint: &SessionCheckpoint, error: &'static str) -> Result<(), Failure> {
    if checkpoint.session_id.is_empty()
        || checkpoint.session_file.is_empty()
        || checkpoint.leaf_id.as_deref() == Some("")
        || !valid_digest(&checkpoint.transcript_digest)
    {
        return Err(failure(InvalidCheckpoint, error));
    }
    Ok(())
}

fn nonempty(value: &Value) -> Option<&str> {
    value.as_str().filter(|s| !s.is_empty())
}

async fn index_source(
    options: &MaterializeMemoryInputDeltaOptions<'_>,
) -> Result<(Entries, Vec<[u8; 32]>), Failure> {
    check_cancelled(options.signal)?;
    let mut lines = (options.lines)();
    let mut entries = HashMap::new();
    let mut digests = Vec::new();
    while let Some(line) = next_line(&mut lines, options.signal).await? {
        let line_number = digests.len();
        digests.push(Sha256::digest(line.as_bytes()).into());
        if line.contains(['\n', '\r']) {
            return Err(invalid_source(
                "Memory checkpoint source yielded an invalid line",
            ));
        }
        if line_number == 0 {
            let header = parse_record(&line)?;
            if header["type"] != "session"
                || nonempty(&header["id"]) != Some(options.checkpoint.session_id.as_str())
                || ["timestamp", "cwd", "parentSession"]
                    .into_iter()
                    .any(|key| header.get(key).is_some_and(|v| nonempty(v).is_none()))
                || header.get("version").is_some_and(|v| {
                    !v.as_f64().is_some_and(|n| {
                        (1.0..=9_007_199_254_740_991.0).contains(&n) && n.fract() == 0.0
                    })
                })
            {
                return Err(invalid_source(
                    "Memory checkpoint session header is invalid",
                ));
            }
            continue;
        }
        if js_trim(&line).is_empty() {
            continue;
        }
        let entry = parse_record(&line)?;
        if entry["type"] == "session" {
            return Err(invalid_source(
                "Memory checkpoint source contains multiple session headers",
            ));
        }
        let invalid = || invalid_source("Memory checkpoint source contains an invalid entry");
        let id = nonempty(&entry["id"]).ok_or_else(invalid)?;
        let parent = entry.get("parentId").ok_or_else(invalid)?;
        let parent = if parent.is_null() {
            None
        } else {
            Some(nonempty(parent).ok_or_else(invalid)?.into())
        };
        if nonempty(&entry["type"]).is_none() {
            return Err(invalid());
        }
        if entries
            .insert(
                id.into(),
                Entry {
                    line: line_number,
                    parent,
                    hidden: is_memory_context_entry(&entry),
                },
            )
            .is_some()
        {
            return Err(invalid_source(
                "Memory checkpoint source contains duplicate entry IDs",
            ));
        }
    }
    if digests.is_empty() {
        return Err(invalid_source(
            "Memory checkpoint session header is missing",
        ));
    }
    Ok((entries, digests))
}

fn parse_record(line: &str) -> Result<Value, Failure> {
    let value = felan_json::parse(line)
        .map_err(|_| invalid_source("Memory checkpoint source contains invalid JSONL"))?;
    if !value.is_object() {
        return Err(invalid_source(
            "Memory checkpoint source contains an invalid record",
        ));
    }
    Ok(value)
}

fn validate_graph(entries: &Entries) -> Result<(), Failure> {
    if entries
        .values()
        .filter_map(|e| e.parent.as_deref())
        .any(|p| !entries.contains_key(p))
    {
        return Err(invalid_source(
            "Memory checkpoint source contains a missing parent",
        ));
    }
    let mut complete = HashSet::new();
    for id in entries.keys() {
        let mut path = HashSet::new();
        let mut current = Some(id.as_str());
        while let Some(id) = current.filter(|id| !complete.contains(id)) {
            if !path.insert(id) {
                return Err(invalid_source(
                    "Memory checkpoint transcript contains a cycle",
                ));
            }
            current = entries[id].parent.as_deref();
        }
        complete.extend(path);
    }
    if entries.values().any(|e| {
        e.parent
            .as_deref()
            .is_some_and(|id| entries[id].line >= e.line)
    }) {
        return Err(invalid_source(
            "Memory checkpoint source contains an invalid branch order",
        ));
    }
    Ok(())
}

fn select_branch<'a>(
    entries: &'a Entries,
    leaf: Option<&'a str>,
) -> Result<(Vec<&'a str>, usize), Failure> {
    let mut ids = Vec::new();
    let mut hidden = 0;
    let mut current = leaf;
    while let Some(id) = current {
        let entry = entries.get(id).ok_or_else(|| {
            invalid_source("Memory checkpoint leaf is not present in the transcript")
        })?;
        if entry.hidden {
            hidden += 1;
        } else {
            ids.push(id);
        }
        current = entry.parent.as_deref();
    }
    ids.reverse();
    Ok((ids, hidden))
}

fn visible_parent<'a>(entries: &'a Entries, mut parent: Option<&'a str>) -> Option<&'a str> {
    while let Some(entry) = parent
        .and_then(|id| entries.get(id))
        .filter(|entry| entry.hidden)
    {
        parent = entry.parent.as_deref();
    }
    parent
}

fn project_evidence(mut entry: Value) -> Option<Value> {
    if matches!(
        entry["type"].as_str(),
        Some("compaction" | "branch_summary")
    ) {
        return Some(entry);
    }
    if entry["type"] != "message" || !entry["message"].is_object() {
        return None;
    }
    let mut message = entry["message"].take();
    let content = message["content"].take();
    let role = message["role"].as_str()?;
    let projected = match role {
        "user" | "assistant" => {
            json!({"role":role,"content":project_content(content, role == "assistant")})
        }
        "toolResult" => {
            json!({"role":role,"toolName":message["toolName"].as_str()?,"isError":message["isError"] == true,"content":project_content(content, false)})
        }
        _ => return None,
    };
    Some(
        json!({"type":"message","id":entry["id"].take(),"parentId":entry["parentId"].take(),"message":projected}),
    )
}

fn project_content(value: Value, tool_calls: bool) -> Value {
    match value {
        Value::String(_) => value,
        Value::Array(values) => Value::Array(values.into_iter().filter_map(|mut value| match value["type"].as_str()? {
            "text" if value["text"].is_string() => Some(json!({"type":"text","text":value["text"].take()})),
            "image" => Some(json!({"type":"image","data":"[IMAGE_DATA_OMITTED]"})),
            "toolCall" if tool_calls && value["name"].is_string() => {
                let arguments = value.as_object_mut()?.shift_remove("arguments").unwrap_or(Value::Null);
                Some(json!({"type":"toolCall","name":value["name"].take(),"arguments":arguments}))
            }
            _ => None,
        }).collect()),
        _ => Value::Array(Vec::new()),
    }
}

fn redact_value(value: &mut Value, count: &mut usize) {
    static SECRET_FIELDS: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^(?i-u:api[_-]?key|access[_-]?token|refresh[_-]?token|password|secret|authorization)$").expect("valid regex")
    });
    match value {
        Value::String(text) => redact_string(text, count),
        Value::Array(values) => values
            .iter_mut()
            .for_each(|entry| redact_value(entry, count)),
        Value::Object(object) => {
            let image = object.get("type").is_some_and(|v| v == "image")
                && object.get("data").is_some_and(Value::is_string);
            for (field, mut entry) in std::mem::take(object) {
                let secret = !entry.is_null() && SECRET_FIELDS.is_match(&field);
                let image_data = image && field == "data";
                let mut field = field;
                redact_string(&mut field, count);
                if image_data || secret {
                    *count += 1;
                    entry = Value::String(
                        if image_data {
                            "[IMAGE_DATA_OMITTED]"
                        } else {
                            "[REDACTED_SECRET]"
                        }
                        .into(),
                    );
                } else {
                    redact_value(&mut entry, count);
                }
                if field != "__proto__" {
                    object.insert(field, entry);
                }
            }
        }
        _ => {}
    }
}

fn redact_string(text: &mut String, count: &mut usize) {
    static PATTERNS: LazyLock<[(Regex, &str); 4]> = LazyLock::new(|| {
        [
        (r"(?s:-----BEGIN [^-]*PRIVATE KEY-----.*?-----END [^-]*PRIVATE KEY-----)", "[REDACTED_PRIVATE_KEY]"),
        (r"(?-u:\b)(?:sk-[A-Za-z0-9_-]{16,}|ghp_[A-Za-z0-9]{20,}|github_pat_[A-Za-z0-9_]{20,}|xox[baprs]-[A-Za-z0-9-]{12,})(?-u:\b)", "[REDACTED_TOKEN]"),
        (r"((?i:Bearer)\s+)[A-Za-z0-9._~+/=\-]{12,}", "[REDACTED_TOKEN]"),
        (r#"(["']?(?i:api[_-]?key|access[_-]?token|refresh[_-]?token|password|secret|authorization)["']?\s*[:=]\s*["']?)[^"'\s,}]+"#, "[REDACTED_SECRET]"),
    ].map(|(pattern, replacement)| (Regex::new(pattern).expect("valid regex"), replacement))
    });
    for (pattern, replacement) in &*PATTERNS {
        if let std::borrow::Cow::Owned(redacted) =
            pattern.replace_all(text, |caps: &Captures<'_>| {
                *count += 1;
                format!("{}{replacement}", caps.get(1).map_or("", |m| m.as_str()))
            })
        {
            *text = redacted;
        }
    }
}
