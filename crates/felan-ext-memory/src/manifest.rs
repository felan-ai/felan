use std::collections::HashSet;

use serde_json::Value;
use time::{
    Date, OffsetDateTime, format_description::well_known::Rfc3339, macros::format_description,
};

use crate::{
    checkpoint::locale_compare,
    contracts::{
        MEMORY_INPUT_MANIFEST_VERSION, MEMORY_INPUT_PROJECTION_VERSION, MemoryInputManifest,
        MemoryInputProjection, MemoryInputRelation, MemoryInputSession, SessionCheckpoint,
    },
    input_materializer::valid_digest,
    local::lease::timestamp,
};

pub fn create_memory_input_manifest(
    base_memory_fingerprint: &str,
    sessions: &[MemoryInputSession],
    created_at: Option<&str>,
) -> Result<MemoryInputManifest, String> {
    let sessions = sessions
        .iter()
        .map(|session| serde_json::to_value(session).map_err(|error| error.to_string()))
        .collect::<Result<Vec<_>, _>>()?;
    let sessions = normalize_sessions(&sessions)?;
    if !valid_digest(base_memory_fingerprint) {
        return Err("Memory input base fingerprint must be a SHA-256 digest".into());
    }
    let created_at = created_at.map_or_else(
        || timestamp(OffsetDateTime::now_utc()).map_err(|error| error.to_string()),
        |v| Ok(v.to_owned()),
    )?;
    if !valid_date(&created_at) {
        return Err("Memory input createdAt must be an ISO timestamp".into());
    }
    Ok(MemoryInputManifest {
        version: MEMORY_INPUT_MANIFEST_VERSION,
        created_at,
        base_memory_fingerprint: base_memory_fingerprint.into(),
        sessions,
    })
}

pub fn parse_memory_input_manifest(value: &Value) -> Result<MemoryInputManifest, String> {
    if value["version"].as_f64() != Some(MEMORY_INPUT_MANIFEST_VERSION as f64) {
        return Err("Unsupported memory input manifest version".into());
    }
    let created_at = value["createdAt"]
        .as_str()
        .filter(|v| valid_date(v))
        .ok_or("Memory input manifest createdAt is invalid")?;
    let fingerprint = value["baseMemoryFingerprint"]
        .as_str()
        .filter(|v| valid_digest(v))
        .ok_or("Memory input manifest base fingerprint is invalid")?;
    let sessions = value["sessions"]
        .as_array()
        .ok_or("Memory input manifest sessions must be an array")?;
    Ok(MemoryInputManifest {
        version: MEMORY_INPUT_MANIFEST_VERSION,
        created_at: created_at.into(),
        base_memory_fingerprint: fingerprint.into(),
        sessions: normalize_sessions(sessions)?,
    })
}

pub fn memory_input_session_ids(manifest: &MemoryInputManifest) -> Vec<&str> {
    manifest
        .sessions
        .iter()
        .map(|s| s.checkpoint.session_id.as_str())
        .collect()
}

fn normalize_sessions(raw_sessions: &[Value]) -> Result<Vec<MemoryInputSession>, String> {
    let mut seen = HashSet::new();
    let mut sessions = Vec::with_capacity(raw_sessions.len());
    for raw in raw_sessions {
        if !raw.is_object() {
            return Err("Memory input session must be an object".into());
        }
        if !raw["checkpoint"].is_object() {
            return Err("Memory input session checkpoint is missing".into());
        }
        let checkpoint = checkpoint_fields(&raw["checkpoint"])?;
        let id = checkpoint.session_id.as_str();
        if !valid_digest(&checkpoint.transcript_digest) {
            return Err(format!("Invalid transcript digest for {id}"));
        }
        let metadata_path = string_field(raw, "metadataPath")?;
        let transcript_path = string_field(raw, "transcriptPath")?;
        if !is_safe_input_path(metadata_path) || !is_safe_input_path(transcript_path) {
            return Err(format!("Unsafe memory input path for {id}"));
        }
        let materialized_digest = raw["materializedDigest"]
            .as_str()
            .filter(|digest| valid_digest(digest))
            .ok_or_else(|| format!("Invalid materialized transcript digest for {id}"))?;
        let byte_length = non_negative_safe_int(&raw["byteLength"])
            .ok_or_else(|| format!("Invalid materialized transcript byte length for {id}"))?;
        let redaction_count = non_negative_safe_int(&raw["redactionCount"])
            .ok_or_else(|| format!("Invalid transcript redaction count for {id}"))?;
        if !seen.insert(id.to_owned()) {
            return Err(format!("Duplicate memory input session: {id}"));
        }
        let projection = raw
            .get("projection")
            .map(|v| normalize_projection(v, id))
            .transpose()?;
        sessions.push(MemoryInputSession {
            checkpoint,
            metadata_path: metadata_path.into(),
            transcript_path: transcript_path.into(),
            materialized_digest: materialized_digest.into(),
            byte_length,
            redaction_count,
            projection,
        });
    }
    sessions.sort_by(|left, right| {
        locale_compare(&left.checkpoint.session_id, &right.checkpoint.session_id)
    });
    Ok(sessions)
}

fn normalize_projection(value: &Value, id: &str) -> Result<MemoryInputProjection, String> {
    if value["version"].as_f64() != Some(MEMORY_INPUT_PROJECTION_VERSION as f64) {
        return Err(format!("Invalid memory input projection for {id}"));
    }
    use MemoryInputRelation::*;
    let relation = match value["relation"].as_str() {
        Some("initial") => Initial,
        Some("unchanged") => Unchanged,
        Some("appended") => Appended,
        Some("diverged") => Diverged,
        _ => return Err(format!("Invalid memory input projection relation for {id}")),
    };
    let count = |key| {
        non_negative_safe_int(&value[key])
            .ok_or_else(|| format!("Invalid memory input projection count for {id}"))
    };
    let included_entry_count = count("includedEntryCount")?;
    let evidence_record_count = count("evidenceRecordCount")?;
    let removed_entry_count = count("removedEntryCount")?;
    let previous_checkpoint = value
        .get("previousCheckpoint")
        .map(|v| {
            let invalid = || format!("Invalid previous memory checkpoint for {id}");
            if !v.is_object() {
                return Err(invalid());
            }
            let checkpoint = checkpoint_fields(v)?;
            if checkpoint.session_id != id || !valid_digest(&checkpoint.transcript_digest) {
                return Err(invalid());
            }
            Ok(checkpoint)
        })
        .transpose()?;
    Ok(MemoryInputProjection {
        version: MEMORY_INPUT_PROJECTION_VERSION,
        relation,
        included_entry_count,
        evidence_record_count,
        removed_entry_count,
        previous_checkpoint,
    })
}

fn checkpoint_fields(value: &Value) -> Result<SessionCheckpoint, String> {
    Ok(SessionCheckpoint {
        session_id: string_field(value, "sessionId")?.into(),
        session_file: string_field(value, "sessionFile")?.into(),
        leaf_id: if value.get("leafId").is_some_and(Value::is_null) {
            None
        } else {
            Some(string_field(value, "leafId")?.into())
        },
        transcript_digest: string_field(value, "transcriptDigest")?.into(),
    })
}

fn string_field<'a>(value: &'a Value, key: &str) -> Result<&'a str, String> {
    value[key]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| format!("Memory input {key} must be a non-empty string"))
}

fn non_negative_safe_int(value: &Value) -> Option<usize> {
    value
        .as_f64()
        .filter(|n| (0.0..=9_007_199_254_740_991.0).contains(n) && n.fract() == 0.0)
        .and_then(|n| usize::try_from(n as u64).ok())
}

pub fn is_safe_input_path(path: &str) -> bool {
    path.split('/').all(|segment| {
        !matches!(segment, "" | "." | "..")
            && segment
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'_' | b'-'))
    })
}

pub(crate) fn valid_date(date: &str) -> bool {
    OffsetDateTime::parse(date, &Rfc3339).is_ok()
        || Date::parse(date, format_description!("[year]-[month]-[day]")).is_ok()
}
