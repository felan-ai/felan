use std::collections::HashSet;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use time::{
    Date, Duration as TimeDuration, OffsetDateTime, format_description::well_known::Rfc3339,
    macros::format_description,
};

use super::{
    Error, LocalMemoryLease, LocalMemoryStore, MAX_CONTROL_BYTES, Result, StoredCheckpoint, delete,
    from_value, integer, read_json, timestamp, valid_digest, verify_lease, write_json,
};

pub const MEMORY_ATTEMPT_TIMEOUT_MS: u64 = 60 * 60 * 1000;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalMemoryAttemptIdentity {
    pub run_id: String,
    pub generation: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalMemoryAttempt {
    #[serde(flatten)]
    pub identity: LocalMemoryAttemptIdentity,
    pub lease_token: String,
    pub started_at: String,
    pub deadline_at: String,
    pub base_fingerprint: String,
    pub checkpoints: Vec<StoredCheckpoint>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub published: Option<LocalMemoryPublication>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LocalMemoryPublication {
    pub fingerprint: String,
    pub at: String,
}

pub struct BeginLocalMemoryAttempt<'a> {
    pub run_id: &'a str,
    pub base_fingerprint: &'a str,
    pub checkpoints: &'a [StoredCheckpoint],
    pub deadline_at: Option<&'a str>,
    pub bypass_retry_at: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LocalMemoryAttemptOutcome {
    Success,
    Failure { reason: String },
    Cancelled { reason: Option<String> },
}

impl LocalMemoryAttemptOutcome {
    fn status(&self) -> &'static str {
        match self {
            Self::Success => "success",
            Self::Failure { .. } => "failure",
            Self::Cancelled { .. } => "cancelled",
        }
    }

    fn is_cancelled(&self) -> bool {
        matches!(self, Self::Cancelled { .. })
    }
}

impl LocalMemoryStore {
    pub async fn read_control(&self) -> Result<Option<Value>> {
        let control = read_json(self.runtime.as_ref(), &self.control_path, MAX_CONTROL_BYTES)
            .await
            .map_err(|_| self.control_error())?;
        if control
            .as_ref()
            .is_some_and(|control| !valid_control(control))
        {
            return Err(self.control_error());
        }
        Ok(control)
    }

    pub async fn control(&self, now: OffsetDateTime) -> Result<Value> {
        match self.read_control().await? {
            Some(control) => Ok(control),
            None => empty_control(now),
        }
    }

    pub async fn begin_attempt(
        &self,
        lease: &LocalMemoryLease,
        input: BeginLocalMemoryAttempt<'_>,
        now: OffsetDateTime,
    ) -> Result<Option<LocalMemoryAttempt>> {
        self.state_lock(async {
            verify_lease(Some(lease)).await?;
            let mut control = self.control(now).await?;
            if control.get("autoDisabled").is_some()
                || control.get("activeAttempt").is_some()
                || (!input.bypass_retry_at
                    && parse_timestamp(&control["nextRetryAt"]).is_some_and(|retry| retry > now))
                || input.checkpoints.is_empty()
            {
                return Ok(None);
            }
            let started_at = timestamp(now)?;
            let deadline = match input.deadline_at {
                Some(deadline) => deadline.to_owned(),
                None => timestamp(add_millis(now, MEMORY_ATTEMPT_TIMEOUT_MS)?)?,
            };
            let attempt = json!({
                "runId": input.run_id,
                "generation": generation(&control)?,
                "leaseToken": lease.token,
                "startedAt": started_at,
                "deadlineAt": deadline,
                "baseFingerprint": input.base_fingerprint,
                "checkpoints": input.checkpoints,
            });
            if !valid_attempt(&attempt) {
                return Err(Error::message("Invalid memory attempt"));
            }
            let state = self.status().await?;
            if state["memoryFingerprint"] != input.base_fingerprint
                || self
                    .fingerprint_at(&self.current_directory)
                    .await?
                    .as_deref()
                    != Some(input.base_fingerprint)
            {
                return Err(Error::message("Memory changed before the attempt started"));
            }
            if input.checkpoints.iter().any(|entry| {
                !same_stored_checkpoint(
                    &state["pending"][&entry.checkpoint.session_id],
                    &entry.wire,
                )
            }) {
                return Ok(None);
            }
            let result = from_value(&attempt)?;
            verify_lease(Some(lease)).await?;
            control["activeAttempt"] = attempt;
            control["updatedAt"] = started_at.into();
            self.write_control(&control).await?;
            Ok(Some(result))
        })
        .await
    }

    pub async fn finish_attempt(
        &self,
        lease: Option<&LocalMemoryLease>,
        identity: &LocalMemoryAttemptIdentity,
        outcome: LocalMemoryAttemptOutcome,
        now: OffsetDateTime,
    ) -> Result<Value> {
        self.state_lock(async {
            if !outcome.is_cancelled() {
                verify_lease(lease).await?;
                if let Some(lease) = lease {
                    self.recover_transactions(lease).await?;
                }
            }
            let control = self.control_with_publication_evidence(now).await?;
            let active = &control["activeAttempt"];
            if !same_attempt(active, identity) {
                return Ok(control);
            }
            if !outcome.is_cancelled()
                && active["leaseToken"].as_str() != lease.map(|lease| lease.token.as_str())
            {
                return Err(Error::message(
                    "Memory attempt belongs to a different writer lease",
                ));
            }
            if matches!(outcome, LocalMemoryAttemptOutcome::Success)
                && active.get("published").is_none()
            {
                return Err(Error::message(
                    "Memory attempt has not published successfully",
                ));
            }
            let cancelled = outcome.is_cancelled();
            let next = self.finish_control(control, outcome, now)?;
            if !cancelled {
                verify_lease(lease).await?;
            }
            self.write_control(&next).await?;
            Ok(next)
        })
        .await
    }

    pub async fn reset_project_control(
        &self,
        now: OffsetDateTime,
        is_locally_eligible: impl Fn() -> bool,
    ) -> Result<Value> {
        self.state_lock(async {
            let control = self.control_with_publication_evidence(now).await?;
            let previous_generation = generation(&control)?;
            let last_disabled = control
                .get("lastDisabledRunId")
                .or_else(|| control["autoDisabled"].get("runId"))
                .cloned();
            let finished = self.finish_control(
                control.clone(),
                LocalMemoryAttemptOutcome::Cancelled { reason: None },
                now,
            )?;
            let mut next = empty_control(now)?;
            next["generation"] = (previous_generation + 1).into();
            if let Some(last_outcome) = finished.get("lastOutcome") {
                next["lastOutcome"] = last_outcome.clone();
            }
            if let Some(run_id) = last_disabled {
                next["lastDisabledRunId"] = run_id;
            }
            if !is_locally_eligible() {
                return Err(Error::message("Memory retry was cancelled"));
            }
            self.write_control(&next).await?;
            if !is_locally_eligible() {
                self.write_control(&control).await?;
                return Err(Error::message("Memory retry was cancelled"));
            }
            Ok(next)
        })
        .await
    }

    pub async fn cancel_active_attempt(&self, now: OffsetDateTime) -> Result<Value> {
        self.state_lock(async {
            let control = self.control_with_publication_evidence(now).await?;
            if control.get("activeAttempt").is_none() {
                return Ok(control);
            }
            let next = self.finish_control(
                control,
                LocalMemoryAttemptOutcome::Cancelled { reason: None },
                now,
            )?;
            self.write_control(&next).await?;
            Ok(next)
        })
        .await
    }

    pub async fn reconcile_abandoned_attempt(
        &self,
        lease: &LocalMemoryLease,
        now: OffsetDateTime,
    ) -> Result<Value> {
        self.state_lock(async {
            verify_lease(Some(lease)).await?;
            self.recover_transactions(lease).await?;
            let control = self.control_with_publication_evidence(now).await?;
            let Some(active) = control.get("activeAttempt") else {
                return Ok(control);
            };
            if active["leaseToken"] == lease.token
                && active.get("published").is_none()
                && parse_timestamp(&active["deadlineAt"]).is_some_and(|deadline| deadline > now)
            {
                return Ok(control);
            }
            let next = self.finish_control(
                control,
                LocalMemoryAttemptOutcome::Cancelled {
                    reason: Some("Memory writer was interrupted".into()),
                },
                now,
            )?;
            verify_lease(Some(lease)).await?;
            self.write_control(&next).await?;
            Ok(next)
        })
        .await
    }

    async fn control_with_publication_evidence(&self, now: OffsetDateTime) -> Result<Value> {
        let mut control = self.control(now).await?;
        let Some(active) = control.get("activeAttempt") else {
            return Ok(control);
        };
        if active.get("published").is_some() {
            return Ok(control);
        }
        let Some(state) = self.read_state().await? else {
            return Ok(control);
        };
        if acknowledged_commit(&state, &state["memoryFingerprint"], &active["checkpoints"])
            && self
                .fingerprint_at(&self.current_directory)
                .await?
                .as_deref()
                == state["memoryFingerprint"].as_str()
        {
            control["activeAttempt"]["published"] =
                json!({"fingerprint": state["memoryFingerprint"], "at": state["updatedAt"]});
        }
        Ok(control)
    }

    fn finish_control(
        &self,
        mut control: Value,
        outcome: LocalMemoryAttemptOutcome,
        now: OffsetDateTime,
    ) -> Result<Value> {
        let Some(active) = control
            .as_object_mut()
            .and_then(|object| object.shift_remove("activeAttempt"))
        else {
            return Ok(control);
        };
        let at = timestamp(now)?;
        let status = if active.get("published").is_some() {
            "success"
        } else {
            outcome.status()
        };
        let last_outcome = json!({"runId": active["runId"], "generation": active["generation"], "status": status, "at": at});
        if outcome.is_cancelled() {
            control["generation"] = (generation(&control)? + 1).into();
        }
        if status != "cancelled" {
            delete(&mut control, "nextRetryAt");
            delete(&mut control, "autoDisabled");
            if status == "success" {
                control["consecutiveFailures"] = 0.into();
            } else {
                let failures = (integer(&control["consecutiveFailures"]).unwrap_or(0) + 1).min(3);
                control["consecutiveFailures"] = failures.into();
                if failures == 3 {
                    control["generation"] = (generation(&control)? + 1).into();
                    control["autoDisabled"] = json!({"reason": "Three consecutive memory processing attempts failed", "runId": active["runId"], "at": at});
                    control["lastDisabledRunId"] = active["runId"].clone();
                } else {
                    let delay = self.retry_delays[(failures - 1) as usize];
                    let millis = u64::try_from(delay.as_millis())
                        .map_err(|_| Error::message("Invalid memory retry delay"))?;
                    control["nextRetryAt"] = timestamp(add_millis(now, millis)?)?.into();
                }
            }
        }
        control["lastOutcome"] = last_outcome;
        control["updatedAt"] = at.into();
        Ok(control)
    }

    pub(super) async fn write_control(&self, value: &Value) -> Result<()> {
        if !valid_control(value) || felan_json::to_string(value).len() > MAX_CONTROL_BYTES {
            return Err(self.control_error());
        }
        write_json(self.runtime.as_ref(), &self.control_path, value).await
    }

    fn control_error(&self) -> Error {
        Error::message(format!(
            "Local memory control is malformed or unsupported; processing is blocked: {}",
            self.control_path.display()
        ))
    }
}

pub(super) fn empty_control(now: OffsetDateTime) -> Result<Value> {
    Ok(json!({"version":1,"generation":0,"consecutiveFailures":0,"updatedAt":timestamp(now)?}))
}

pub(super) fn publication_allowed(
    control: &Value,
    attempt: Option<&LocalMemoryAttemptIdentity>,
    token: &str,
) -> bool {
    if control.get("autoDisabled").is_some() {
        return false;
    }
    let Some(attempt) = attempt else {
        return control.get("activeAttempt").is_none();
    };
    integer(&control["generation"]) == Some(attempt.generation)
        && same_attempt(&control["activeAttempt"], attempt)
        && control["activeAttempt"]["leaseToken"] == token
}

pub(super) fn same_stored_checkpoint(saved: &Value, candidate: &Value) -> bool {
    let (left, right) = (&saved["checkpoint"], &candidate["checkpoint"]);
    saved["recordedAt"] == candidate["recordedAt"]
        && left["sessionId"] == right["sessionId"]
        && left["sessionFile"] == right["sessionFile"]
        && left.get("leafId") == right.get("leafId")
        && left["transcriptDigest"] == right["transcriptDigest"]
}

pub(super) fn acknowledged_commit(state: &Value, fingerprint: &Value, checkpoints: &Value) -> bool {
    state["memoryFingerprint"] == *fingerprint
        && checkpoints.as_array().is_some_and(|checkpoints| {
            checkpoints.iter().all(|entry| {
                let Some(id) = entry["checkpoint"]["sessionId"].as_str() else {
                    return false;
                };
                let saved = &state["processed"][id];
                same_stored_checkpoint(saved, entry) && saved["memoryFingerprint"] == *fingerprint
            })
        })
}

fn same_attempt(active: &Value, attempt: &LocalMemoryAttemptIdentity) -> bool {
    active["runId"] == attempt.run_id && integer(&active["generation"]) == Some(attempt.generation)
}

fn valid_stored_checkpoint(value: &Value) -> bool {
    let checkpoint = &value["checkpoint"];
    parse_timestamp(&value["recordedAt"]).is_some()
        && optional(value, "acceptedUpdates", |count| {
            integer(count).is_some_and(|count| count > 0)
        })
        && nonempty(&checkpoint["sessionId"])
        && nonempty(&checkpoint["sessionFile"])
        && checkpoint
            .get("leafId")
            .is_some_and(|leaf| leaf.is_null() || nonempty(leaf))
        && nonempty(&checkpoint["transcriptDigest"])
}

pub(super) fn valid_checkpoints(entries: &Value) -> bool {
    let Some(entries) = entries.as_array() else {
        return false;
    };
    let mut ids = HashSet::with_capacity(entries.len());
    entries.iter().all(|entry| {
        valid_stored_checkpoint(entry) && ids.insert(entry["checkpoint"]["sessionId"].as_str())
    })
}

fn valid_attempt(value: &Value) -> bool {
    valid_identity(value)
        && nonempty(&value["leaseToken"])
        && parse_timestamp(&value["startedAt"])
            .zip(parse_timestamp(&value["deadlineAt"]))
            .is_some_and(|(start, end)| start < end)
        && is_fingerprint(&value["baseFingerprint"])
        && value["checkpoints"]
            .as_array()
            .is_some_and(|entries| !entries.is_empty())
        && valid_checkpoints(&value["checkpoints"])
        && optional(value, "published", |p| {
            is_fingerprint(&p["fingerprint"]) && parse_timestamp(&p["at"]).is_some()
        })
}

fn valid_control(value: &Value) -> bool {
    let Ok(generation) = generation(value) else {
        return false;
    };
    let Some(failures) = integer(&value["consecutiveFailures"]) else {
        return false;
    };
    if value["version"].as_f64() != Some(1.0)
        || failures > 3
        || parse_timestamp(&value["updatedAt"]).is_none()
    {
        return false;
    }
    let disabled = value.get("autoDisabled");
    optional(value, "nextRetryAt", |retry| {
        parse_timestamp(retry).is_some()
    }) && optional(value, "autoDisabled", |d| {
        nonempty(&d["reason"]) && is_run_id(&d["runId"]) && parse_timestamp(&d["at"]).is_some()
    }) && optional(value, "lastDisabledRunId", |id| {
        is_run_id(id) && disabled.is_none_or(|d| d["runId"] == *id)
    }) && optional(value, "activeAttempt", |a| {
        valid_attempt(a) && integer(&a["generation"]) == Some(generation) && disabled.is_none()
    }) && optional(value, "lastOutcome", |o| {
        valid_identity(o)
            && matches!(
                o["status"].as_str(),
                Some("success" | "failure" | "cancelled")
            )
            && parse_timestamp(&o["at"]).is_some()
            && integer(&o["generation"]).is_some_and(|g| g <= generation)
    }) && (disabled.is_some() == (failures == 3))
        && (value.get("nextRetryAt").is_some() == matches!(failures, 1 | 2))
}

pub(super) fn valid_identity(value: &Value) -> bool {
    is_run_id(&value["runId"]) && generation(value).is_ok()
}

fn generation(value: &Value) -> Result<u64> {
    integer(&value["generation"])
        .filter(|n| *n < 9_007_199_254_740_991)
        .ok_or_else(|| Error::message("Invalid memory generation"))
}

fn is_run_id(value: &Value) -> bool {
    value.as_str().is_some_and(|id| {
        !id.is_empty()
            && id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
    })
}

pub(super) fn is_fingerprint(value: &Value) -> bool {
    value.as_str().is_some_and(valid_digest)
}

pub(super) fn nonempty(value: &Value) -> bool {
    value.as_str().is_some_and(|s| !s.is_empty())
}

pub(super) fn optional(value: &Value, key: &str, check: impl FnOnce(&Value) -> bool) -> bool {
    value.get(key).is_none_or(check)
}

pub(super) fn parse_timestamp(value: &Value) -> Option<OffsetDateTime> {
    let date = value.as_str()?;
    OffsetDateTime::parse(date, &Rfc3339).ok().or_else(|| {
        Date::parse(date, format_description!("[year]-[month]-[day]"))
            .ok()
            .map(|d| d.midnight().assume_utc())
    })
}

fn add_millis(now: OffsetDateTime, millis: u64) -> Result<OffsetDateTime> {
    i64::try_from(millis)
        .ok()
        .and_then(|millis| now.checked_add(TimeDuration::milliseconds(millis)))
        .ok_or_else(|| Error::message("Invalid memory timestamp"))
}
