use crate::{Error, Result, daemon::Daemon, journal::Journal};
use felan_protocol::{request_timestamp, wire};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::fmt::Write;

pub trait Sharing {
    fn is_shared(&self, session: &str) -> Result<bool>;
    fn mark_web_created(&mut self, session: &str) -> Result<()>;
}

pub struct CommandContext<'a> {
    pub daemon: &'a dyn Daemon,
    pub sharing: &'a mut dyn Sharing,
    pub owner: Option<&'a str>,
    pub capabilities: &'a Value,
    pub projects: &'a [Value],
    pub started_at: i64,
    pub received_at: i64,
    pub unrecorded_is_indeterminate: bool,
}

fn canonical(v: &Value, out: &mut String) {
    match v {
        Value::Array(a) => {
            out.push('[');
            for (i, item) in a.iter().enumerate() {
                if i != 0 {
                    out.push(',');
                }
                canonical(item, out);
            }
            out.push(']');
        }
        Value::Object(m) => {
            let mut keys: Vec<_> = m.keys().collect();
            keys.sort_unstable_by(|a, b| a.encode_utf16().cmp(b.encode_utf16()));
            out.push('{');
            for (i, key) in keys.into_iter().enumerate() {
                if i != 0 {
                    out.push(',');
                }
                out.push_str(&felan_json::to_string(&json!(key)));
                out.push(':');
                canonical(&m[key], out);
            }
            out.push('}');
        }
        scalar => out.push_str(&felan_json::to_string(scalar)),
    }
}

fn identity(row: &Value, command: &Value) -> String {
    let mut fields = json!({"command":command});
    if let Some(user) = row["requester"].as_str().filter(|s| !s.is_empty()) {
        fields["requester"] = json!(user.to_ascii_lowercase());
    }
    copy_optional(&mut fields, row, &["channel", "automation"]);
    let mut s = String::new();
    canonical(&fields, &mut s);
    hex::encode(Sha256::digest(s))
}

pub fn remote_prompt_request_id(command_id: &str) -> Result<String> {
    request_timestamp(command_id)?;
    let id = command_id.to_ascii_lowercase();
    let digest = hex::encode(Sha256::digest(format!("remote-initial-prompt:{id}")));
    let mut result = id[..14].to_string();
    write!(
        result,
        "7{}-8{}-{}",
        &digest[..3],
        &digest[3..6],
        &digest[6..18]
    )
    .unwrap();
    Ok(result)
}

pub(crate) fn copy_optional(to: &mut Value, from: &Value, fields: &[&str]) {
    for &key in fields {
        if let Some(val) = from.get(key) {
            to[key] = val.clone();
        }
    }
}
pub(crate) fn failure(id: &str, code: &str, message: &str) -> Value {
    json!({"v":1,"re":id,"outcome":if code=="indeterminate" {"indeterminate"}else{"rejected"},"error":{"code":code,"message":message,"retryable":false}})
}

fn map(id: &str, command: &Value, projects: &[Value]) -> Result<Value> {
    let mut request = json!({"v":1,"id":id});
    if command["op"] == "sessions.create" {
        let params = &command["params"];
        let project = projects
            .iter()
            .find(|p| p["id"] == params["project"])
            .ok_or_else(|| Error::new("not_found", "Project is not open for remote sessions."))?;
        let mut mapped = json!({"cwd":project["path"]});
        copy_optional(&mut mapped, params, &["model", "thinking", "instructions"]);
        request["op"] = command["op"].clone();
        request["params"] = mapped;
    } else {
        request
            .as_object_mut()
            .unwrap()
            .extend(command.as_object().unwrap().clone());
    }
    Ok(wire::parse_client_envelope(&request)?)
}

fn complete(
    journal: &Journal<'_>,
    id: &str,
    identity: &str,
    outcome: Value,
) -> Result<Option<Value>> {
    wire::parse_remote_command_outcome(&outcome)?;
    let entry = json!({"id":id,"identity":identity,"state":"completed","outcome":outcome});
    if let Err(e) = journal.write(&entry) {
        if e.code == "request_capacity" && outcome["outcome"] == "rejected" {
            return Ok(Some(failure(
                id,
                "request_capacity",
                "Remote command was rejected.",
            )));
        }
        return Err(e);
    }
    Ok(Some(outcome))
}

pub async fn execute(
    journal: &mut Journal<'_>,
    row: &Value,
    ctx: &mut CommandContext<'_>,
) -> Result<Option<Value>> {
    let id = row["id"].as_str().unwrap_or_default().to_ascii_lowercase();
    request_timestamp(&id)?;
    let entry = journal.get(&id)?;
    let invalid_identity = || hex::encode(Sha256::digest(felan_json::to_string(row)));
    if entry.is_none() && ctx.unrecorded_is_indeterminate {
        let hash = if row.get("invalid").is_some() {
            invalid_identity()
        } else {
            identity(row, &row["command"])
        };
        return complete(
            journal,
            &id,
            &hash,
            failure(
                &id,
                "indeterminate",
                "Remote command journal was lost. Inspect the session before retrying.",
            ),
        );
    }
    let command = wire::parse_remote_command(&row["command"]);
    let valid_requester = row.get("requester").is_none_or(|v| {
        v.as_str()
            .is_some_and(|s| s.len() == 36 && uuid::Uuid::parse_str(s).is_ok())
    });
    let valid = row.get("invalid").is_none() && command.is_ok() && valid_requester;
    let hash = if valid {
        identity(row, command.as_ref().unwrap())
    } else {
        invalid_identity()
    };
    if let Some(e) = &entry
        && e["identity"] != hash
    {
        return Ok(Some(failure(
            &id,
            "request_conflict",
            "Remote command identity changed.",
        )));
    }
    if valid
        && let Some(owner) = ctx.owner
        && !row["requester"]
            .as_str()
            .is_some_and(|r| r.eq_ignore_ascii_case(owner))
    {
        let rejected = failure(&id, "forbidden", "Remote commands require the host owner.");
        return if entry.is_some() {
            Ok(Some(rejected))
        } else {
            complete(journal, &id, &hash, rejected)
        };
    }
    if let Some(e) = &entry
        && e["state"] == "completed"
    {
        return Ok(Some(e["outcome"].clone()));
    }
    let result = if valid {
        dispatch(journal, &id, &hash, row, &command?, ctx, entry).await
    } else {
        Err(Error::new("invalid_request", "Invalid remote command row."))
    };
    match result {
        Ok(None) => Ok(None),
        Ok(Some(response)) => complete(journal, &id, &hash, response),
        Err(err) => {
            let state = journal.get(&id)?;
            if let Some(e) = &state
                && e["state"] == "completed"
            {
                return Ok(Some(e["outcome"].clone()));
            }
            let (code, message) = if state.is_some() {
                (
                    "indeterminate",
                    "Remote command outcome is unknown. Inspect the session before retrying.",
                )
            } else {
                (
                    if felan_protocol::ERROR_CODES.contains(&err.code.as_str()) {
                        &err.code
                    } else {
                        "unavailable"
                    },
                    "Remote command was rejected.",
                )
            };
            complete(journal, &id, &hash, failure(&id, code, message))
        }
    }
}

async fn dispatch(
    journal: &Journal<'_>,
    id: &str,
    hash: &str,
    row: &Value,
    cmd: &Value,
    ctx: &mut CommandContext<'_>,
    previous: Option<Value>,
) -> Result<Option<Value>> {
    let fresh = previous
        .as_ref()
        .is_none_or(|e| e["deferred"] == true && e.get("createdSession").is_none());
    let old_claim = row["claimedAt"]
        .as_i64()
        .is_none_or(|t| t < ctx.started_at.saturating_sub(5000));
    if fresh
        && old_claim
        && row["expiresAt"]
            .as_i64()
            .is_none_or(|t| t <= ctx.received_at.saturating_sub(5000))
    {
        return Ok(Some(failure(
            id,
            "expired",
            "Remote command expired before admission.",
        )));
    }
    let can = |op: &Value| {
        ctx.capabilities["operations"]
            .as_array()
            .is_some_and(|ops| ops.contains(op))
    };
    let create = cmd["op"] == "sessions.create";
    if !can(&cmd["op"])
        || create && cmd["params"].get("prompt").is_some() && !can(&json!("prompt"))
        || !create
            && !ctx
                .sharing
                .is_shared(cmd["session"].as_str().unwrap_or_default())?
    {
        return Err(Error::new("forbidden", "Remote command was rejected."));
    }
    let replay = previous.as_ref().is_some_and(|e| e["deferred"] != true);
    let mut entry = match previous {
        Some(mut e) => {
            if !replay {
                e.as_object_mut().unwrap().shift_remove("deferred");
                journal.write(&e)?;
            }
            e
        }
        None => {
            let e = json!({"id":id,"identity":hash,"state":"dispatching","request":map(id,cmd,ctx.projects)?});
            journal.write(&e)?;
            e
        }
    };
    let mut remote = json!({});
    if let Some(user) = row["requester"].as_str() {
        remote["user"] = json!(user.to_ascii_lowercase());
    }
    remote["command"] = json!(id);
    copy_optional(&mut remote, row, &["channel", "automation"]);
    remote["interactionKinds"] = ctx.capabilities["interactionKinds"].clone();
    if entry["request"]["op"] == "sessions.create" {
        copy_optional(&mut remote, &cmd["params"], &["sessionId"]);
    }
    if replay {
        if !ctx
            .daemon
            .retained(entry["request"]["id"].as_str().unwrap_or_default())?
        {
            return Ok(Some(failure(
                id,
                "indeterminate",
                "The admitted request is no longer retained.",
            )));
        }
        remote["requireRetained"] = json!(true);
    }
    let Some(mut response) = submit(journal, ctx.daemon, &mut entry, &remote).await? else {
        return Ok(None);
    };
    if create && response["outcome"] == "accepted" {
        let session = entry
            .get("createdSession")
            .unwrap_or(&response["result"]["sessionId"])
            .as_str()
            .ok_or_else(|| Error::new("indeterminate", "Missing session ID."))?
            .to_owned();
        ctx.sharing.mark_web_created(&session)?;
        if entry.get("createdSession").is_none()
            && let Some(prompt) = cmd["params"].get("prompt")
        {
            let request = wire::parse_client_envelope(
                &json!({"v":1,"id":remote_prompt_request_id(id)?,"op":"prompt","session":session,"params":prompt}),
            )?;
            entry = json!({"id":id,"identity":hash,"state":"dispatching","request":request,"createdSession":session});
            journal.write(&entry)?;
            for key in ["sessionId", "requireRetained"] {
                remote.as_object_mut().unwrap().shift_remove(key);
            }
            let Some(prompt_response) = submit(journal, ctx.daemon, &mut entry, &remote).await?
            else {
                return Ok(None);
            };
            response = prompt_response;
        }
        if response["outcome"] == "accepted" {
            return Ok(Some(
                json!({"v":1,"re":id,"outcome":"accepted","result":{"sessionId":session}}),
            ));
        }
    }
    if !response.is_object() {
        return Err(Error::msg("Invalid admission response."));
    }
    response["re"] = json!(id);
    wire::parse_remote_command_outcome(&response)?;
    Ok(Some(response))
}

async fn submit(
    journal: &Journal<'_>,
    daemon: &dyn Daemon,
    entry: &mut Value,
    remote: &Value,
) -> Result<Option<Value>> {
    let admission = daemon.submit(&entry["request"], remote).await?;
    if admission.deferred
        && admission.response["outcome"] == "rejected"
        && !daemon.retained(entry["request"]["id"].as_str().unwrap_or_default())?
    {
        entry["deferred"] = json!(true);
        journal.write(entry)?;
        Ok(None)
    } else {
        Ok(Some(admission.response))
    }
}
