use crate::{
    Error, Result,
    token::{self, HostTokenSource},
};
use felan_protocol::{request_timestamp, wire};
use serde_json::{Value, json};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};
pub struct PlatformClient {
    source: HostTokenSource,
    http: reqwest::Client,
    api: String,
    key: String,
    host: String,
}
impl PlatformClient {
    pub async fn connect(mut source: HostTokenSource) -> Result<Self> {
        source.token().await?;
        let info = source
            .current()
            .ok_or_else(|| Error::msg("Host token metadata is unavailable."))?;
        Ok(Self {
            http: source.http.clone(),
            api: token::endpoint(info["supabase"]["url"].as_str().unwrap_or_default())?,
            key: info["supabase"]["publishableKey"]
                .as_str()
                .unwrap_or_default()
                .into(),
            host: info["host"]["id"].as_str().unwrap_or_default().into(),
            source,
        })
    }
    pub fn info(&self) -> Result<&Value> {
        self.source
            .current()
            .ok_or_else(|| Error::msg("Host token metadata is unavailable."))
    }
    pub fn refresh_at(&self) -> Option<i64> {
        self.source.refresh_at()
    }
    pub async fn authorize(&mut self) -> Result<&Value> {
        self.source.token().await?;
        let info = self.info()?;
        if token::endpoint(info["supabase"]["url"].as_str().unwrap_or_default())? != self.api
            || info["supabase"]["publishableKey"] != self.key
            || info["host"]["id"] != self.host
        {
            return Err(Error::new(
                "revoked",
                "Host authorization is no longer valid.",
            ));
        }
        Ok(info)
    }
    pub(crate) async fn reauthorize(&mut self) -> Result<()> {
        self.source.invalidate();
        self.authorize().await?;
        Ok(())
    }
    async fn rpc(&mut self, name: &str, args: &Value) -> Result<Value> {
        let info = self.authorize().await?;
        let token = info["token"]
            .as_str()
            .ok_or_else(|| Error::msg("Host token is unavailable."))?
            .to_owned();
        let r = self
            .http
            .post(format!("{}/rest/v1/rpc/{name}", self.api))
            .header("content-type", "application/json")
            .header("content-profile", "public")
            .header("x-client-info", "supabase-js-node/2.97.0")
            .header("apikey", &self.key)
            .bearer_auth(token)
            .body(felan_json::to_string(args))
            .send()
            .await
            .map_err(|_| Error::new("retry", "Platform is temporarily unavailable."))?;
        let status = r.status();
        let body = token::body(r, 8 * 1024 * 1024).await;
        if !status.is_success() {
            return Err(platform_error(
                &body.unwrap_or_default(),
                status.as_u16(),
                name.starts_with("publish_"),
            ));
        }
        body
    }
    pub async fn register(&mut self, row: &Value) -> Result<()> {
        let r = wire::parse_host_registration(row)
            .map_err(|_| Error::new("invalid", "Invalid host registration."))?;
        self.rpc("host_register", &json!({"p_registration":r}))
            .await?;
        Ok(())
    }
    pub async fn heartbeat(&mut self) -> Result<()> {
        self.rpc("host_heartbeat", &json!({})).await?;
        Ok(())
    }
    pub async fn publish(&mut self, row: &Value, events: &[Value]) -> Result<i64> {
        let invalid = || Error::new("invalid", "Invalid publication payload.");
        let row = wire::parse_published_session(row).map_err(|_| invalid())?;
        let events = events
            .iter()
            .map(wire::parse_published_event)
            .collect::<felan_protocol::Result<Vec<_>>>()
            .map_err(|_| invalid())?;
        if events.len() > 500
            || events.iter().any(|e| {
                e["session"] != row["session"]
                    || felan_json::to_string(&e["change"]).len() > 1048576
            })
        {
            return Err(invalid());
        }
        let args = json!({"p_session":row,"p_events":events});
        if felan_json::to_string(&args).len() > 4194304 {
            return Err(invalid());
        }
        sequence(&self.rpc("publish_session_events", &args).await?).ok_or_else(|| {
            Error::new(
                "invalid",
                "Platform returned an invalid publication sequence.",
            )
        })
    }
    pub async fn publish_tasks(&mut self, id: &str, tasks: &[Value]) -> Result<()> {
        let r = wire::parse_published_task_details(&json!({"session":id,"tasks":tasks}))
            .map_err(|_| Error::new("invalid", "Invalid task publication payload."))?;
        self.rpc(
            "publish_session_tasks",
            &json!({"p_session":r["session"],"p_tasks":r["tasks"]}),
        )
        .await?;
        Ok(())
    }
    pub async fn claim(&mut self) -> Result<Vec<Value>> {
        let rows = self.rpc("claim_session_commands", &json!({})).await?;
        Ok(rows
            .as_array()
            .ok_or_else(|| Error::new("invalid", "Platform returned an invalid command batch."))?
            .iter()
            .map(claimed)
            .collect())
    }
    pub async fn complete(&mut self, id: &str, outcome: &Value) -> Result<()> {
        if request_timestamp(id).is_err()
            || outcome["re"] != id
            || wire::parse_remote_command_outcome(outcome).is_err()
        {
            return Err(Error::new("invalid", "Invalid command outcome."));
        }
        self.rpc(
            "complete_session_command",
            &json!({"p_id":id,"p_outcome":outcome}),
        )
        .await?;
        Ok(())
    }
}
fn sequence(v: &Value) -> Option<i64> {
    v.as_i64()
        .or_else(|| {
            v.as_f64()
                .filter(|n| n.fract() == 0.0 && *n >= 0.0 && *n <= felan_store::MAX_SAFE as f64)
                .map(|n| n as i64)
        })
        .or_else(|| {
            let s = v.as_str()?;
            s.bytes()
                .all(|b| b.is_ascii_digit())
                .then(|| s.parse().ok())
                .flatten()
        })
        .filter(|n| (0..=felan_store::MAX_SAFE).contains(n))
}
pub(crate) fn timestamp(v: &Value) -> Option<i64> {
    if v.is_string() {
        let n = OffsetDateTime::parse(v.as_str()?, &Rfc3339)
            .ok()?
            .unix_timestamp_nanos()
            / 1000000;
        return i64::try_from(n).ok().filter(|n| *n >= 0);
    }
    sequence(v)
}
fn claimed(raw: &Value) -> Value {
    let id = raw["id"]
        .as_str()
        .filter(|s| request_timestamp(s).is_ok())
        .unwrap_or_default();
    let parse = || -> Option<Value> {
        let mut cmd = json!({"op":raw["op"],"params":raw["params"]});
        if !raw["session_id"].is_null() {
            if raw["op"] == "sessions.create" {
                return None;
            }
            cmd["session"] = raw["session_id"].clone();
        }
        let command = wire::parse_remote_command(&cmd).ok()?;
        let mut r = json!({"id":id,"host":raw["host_id"],"command":command,"createdAt":timestamp(&raw["created_at"])?,"expiresAt":timestamp(&raw["expires_at"])?});
        if !raw["requester_user_id"].is_null() {
            r["requester"] = raw["requester_user_id"].clone();
        }
        if !raw["channel_provider"].is_null() {
            r["channel"] = json!({"provider":raw["channel_provider"]});
        }
        if !raw["automation_source"].is_null() {
            r["automation"] = json!({"source":raw["automation_source"]});
        }
        felan_protocol::parse_named("RemoteCommandRowSchema", &r).ok()?;
        let mut result = json!({"id":id});
        if raw["session_id"].is_string() {
            result["session"] = raw["session_id"].clone();
        }
        crate::commands::copy_optional(&mut result, &r, &["requester", "command", "expiresAt"]);
        if !matches!(
            raw["state"].as_str(),
            Some("pending" | "claimed" | "completed" | "expired")
        ) {
            return None;
        }
        result["state"] = raw["state"].clone();
        crate::commands::copy_optional(&mut result, &r, &["channel", "automation"]);
        if !raw["claimed_at"].is_null() {
            result["claimedAt"] = json!(timestamp(&raw["claimed_at"])?);
        }
        Some(result)
    };
    parse().unwrap_or_else(|| json!({"id":id,"invalid":"Invalid claimed command row."}))
}
fn platform_error(v: &Value, status: u16, publish: bool) -> Error {
    let decoded = v.as_str().and_then(|s| felan_json::parse(s).ok());
    let v = decoded.as_ref().unwrap_or(v);
    let code = v["code"].as_str().unwrap_or_default();
    let msg = v["message"].as_str().unwrap_or_default();
    if code.len() == 5 && code.starts_with("PT") && code[2..].bytes().all(|b| b.is_ascii_digit()) {
        let d = v["details"]
            .as_str()
            .and_then(|s| felan_json::parse(s).ok());
        let d = d.as_ref().unwrap_or(&v["details"]);
        match msg {
            "sequence_gap" => {
                let mut e = Error::new(msg, "Publication sequence has a gap.");
                e.last_seq = sequence(&d["lastSeq"]).or_else(|| sequence(&d["last_seq"]));
                return e;
            }
            "session_deleted" => return Error::new(msg, "Published session was deleted."),
            "not_a_host" | "host_revoked" | "not_a_member" => {
                return Error::new("revoked", "Host authorization is no longer valid.");
            }
            "forbidden" => return Error::new(msg, "Host cannot publish this session."),
            "unsupported_schema" => {
                let mut e = Error::new(
                    msg,
                    "Remote publication requires a supported schema version.",
                );
                e.supported = d["supported"]
                    .as_array()
                    .filter(|versions| {
                        versions
                            .iter()
                            .all(|n| n.is_number() && sequence(n).is_some_and(|n| n >= 1))
                    })
                    .map(|_| Box::new(d["supported"].clone()));
                return e;
            }
            "conflict" => return Error::new(msg, "Remote command is no longer claimed."),
            "invalid_request" if code == "PT400" => {
                return Error::new("invalid", "Platform rejected the request.");
            }
            "limit_exceeded" if code == "PT413" => {
                return Error::new("invalid", "Platform rejected the request.");
            }
            _ => {}
        }
    }
    if matches!(status, 408 | 429 | 500..) {
        let mut e = Error::new("retry", "Platform is temporarily unavailable.");
        e.rate_limited = status == 429;
        return e;
    }
    if matches!(status, 401 | 403) || matches!(code, "PGRST301" | "PGRST302" | "PGRST303" | "42501")
    {
        let mut e = Error::new("revoked", "Host authorization is no longer valid.");
        e.http_status = Some(status);
        return e;
    }
    if publish && (matches!(status, 400 | 404 | 413 | 422) || invalid_sql_code(code)) {
        Error::new("invalid", "Platform rejected the publication payload.")
    } else {
        Error::new("retry", "Platform is temporarily unavailable.")
    }
}

fn invalid_sql_code(code: &str) -> bool {
    matches!(code, "23502" | "23514")
        || code.strip_prefix("22").is_some_and(|s| {
            s.len() == 3 && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
        })
        || code
            .strip_prefix("PGRST1")
            .is_some_and(|s| s.len() == 2 && s.bytes().all(|b| b.is_ascii_digit()))
}

#[cfg(test)]
#[test]
fn platform_errors_match_recorded_bodies() {
    let f = felan_json::parse(include_str!("../tests/fixtures/gaps.json")).unwrap();
    for (index, case) in f["errors"].as_array().unwrap().iter().enumerate() {
        let error = platform_error(
            &case["body"],
            case["status"].as_u64().unwrap() as u16,
            case["operation"] == "publish",
        );
        assert_eq!(
            json!({"kind":error.code,"message":error.message,"lastSeq":error.last_seq,"supported":error.supported,"rateLimited":error.rate_limited,"httpStatus":error.http_status}),
            case["expected"],
            "error case {index}"
        );
    }
}
