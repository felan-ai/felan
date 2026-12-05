use super::*;
use url::Url;

fn remote_url(text: &str, origin: bool) -> Result<()> {
    let err = || invalid("Invalid remote API URL");
    let u = Url::parse(text).map_err(|_| err())?;
    if !matches!(u.scheme(), "http" | "https")
        || u.host().is_none()
        || !u.username().is_empty()
        || u.password().is_some()
        || text
            .chars()
            .any(|c| c == '\\' || c <= ' ' || ('\u{7f}'..='\u{9f}').contains(&c))
        || (origin && text != u.origin().ascii_serialization())
    {
        return Err(err());
    }
    Ok(())
}
pub fn parse_remote_configure_params(v: &Value) -> Result<Value> {
    let p = parse_named("RemoteConfigureParamsSchema", v)?;
    if p["action"] == "login"
        && let Some(url) = p["apiUrl"].as_str()
    {
        remote_url(url, false)?;
    }
    Ok(p)
}
pub fn parse_remote_status(v: &Value) -> Result<Value> {
    let p = parse_named("RemoteStatusSchema", v)?;
    remote_url(s(&p["apiUrl"]), true)?;
    if let Some(row) = p.get("pairing") {
        remote_url(s(&row["verificationUri"]), false)?;
        remote_url(s(&row["verificationUriComplete"]), false)?
    }
    Ok(p)
}
pub fn is_published_change_type(t: &str) -> bool {
    PUBLISHED_CHANGE_TYPES.contains(&t)
}
pub fn parse_published_event(v: &Value) -> Result<Value> {
    let r = parse_named("PublishedEventSchema", v)?;
    let t = s(&r["change"]["type"]);
    if !is_published_change_type(t) {
        return Err(invalid("Change type is not published"));
    }
    if t == "tool.updated"
        && s(&r["change"]["tool"]["output"]).chars().count() > PUBLISHED_TOOL_OUTPUT_CHARACTERS
    {
        return Err(invalid("Published tool output exceeds limit"));
    }
    events::validate_row_event(&r)?;
    Ok(r)
}
pub fn parse_published_session(v: &Value) -> Result<Value> {
    let r = parse_named("PublishedSessionSchema", v)?;
    for skill in arr(&r["skills"]) {
        let path = s(&skill["path"]);
        let b = path.as_bytes();
        if path.starts_with(['/', '\\'])
            || (b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':')
        {
            return Err(invalid("Published skill path must be relative"));
        }
    }
    Ok(r)
}
pub fn parse_published_task_details(v: &Value) -> Result<Value> {
    let r = parse_named("PublishedTaskDetailsSchema", v)?;
    if !unique(arr(&r["tasks"]).iter().map(|t| &t["id"])) {
        return Err(invalid("Duplicate published task"));
    }
    if to_string(&json!({"p_session":r["session"],"p_tasks":r["tasks"]})).len()
        > publication_limits::BATCH_BYTES
    {
        return Err(invalid("Published task details exceed batch limit"));
    }
    Ok(r)
}
pub fn parse_host_registration(v: &Value) -> Result<Value> {
    let r = parse_named("HostRegistrationSchema", v)?;
    if !unique(arr(&r["projects"]).iter().map(|t| &t["id"])) {
        return Err(invalid("Duplicate host project"));
    }
    Ok(r)
}
pub fn parse_remote_command(v: &Value) -> Result<Value> {
    let r = parse_named("RemoteCommandSchema", v)?;
    let p = &r["params"];
    match s(&r["op"]) {
        "sessions.create" => {
            if let Some(prompt) = p.get("prompt") {
                validate_prompt(prompt)?
            }
        }
        "prompt" | "steer" | "follow_up" => validate_prompt(p)?,
        "command.invoke" if p.get("attachments").is_some() => validate_prompt(p)?,
        _ => {}
    }
    Ok(r)
}
macro_rules! parser {
    ($fn:ident,$schema:literal) => {
        pub fn $fn(v: &Value) -> Result<Value> {
            parse_named($schema, v)
        }
    };
}
parser!(parse_remote_command_outcome, "RemoteCommandOutcomeSchema");
parser!(parse_realtime_notification, "RealtimeNotificationSchema");
parser!(parse_host_token_request, "HostTokenRequestSchema");
parser!(
    parse_host_pairing_start_request,
    "HostPairingStartRequestSchema"
);
parser!(
    parse_host_pairing_poll_request,
    "HostPairingPollRequestSchema"
);
parser!(
    parse_host_pairing_poll_response,
    "HostPairingPollResponseSchema"
);
parser!(parse_host_pairing_error, "HostPairingErrorSchema");
pub fn parse_host_token_response(v: &Value) -> Result<Value> {
    let r = parse_named("HostTokenResponseSchema", v)?;
    if n(&r["refreshAt"]) > n(&r["expiresAt"]) {
        return Err(invalid("Token refresh is after expiry"));
    }
    Ok(r)
}
pub fn parse_host_pairing_start_response(v: &Value) -> Result<Value> {
    let r = parse_named("HostPairingStartResponseSchema", v)?;
    let uri = |s: &str| {
        let err = || invalid("Invalid verification URI");
        let u = Url::parse(s).map_err(|_| err())?;
        if !matches!(u.scheme(), "http" | "https")
            || !u.username().is_empty()
            || u.password().is_some()
            || u.fragment().is_some_and(|s| !s.is_empty())
        {
            return Err(err());
        }
        Ok(u)
    };
    if uri(s(&r["verificationUri"]))?.origin() != uri(s(&r["verificationUriComplete"]))?.origin() {
        return Err(invalid("Verification URIs must share an origin"));
    }
    Ok(r)
}
pub fn parse_host_token_claims(v: &Value) -> Result<Value> {
    let r = parse_named("HostTokenClaimsSchema", v)?;
    if r["sub"] != r["felan"]["host_id"] {
        return Err(invalid("Token subject must be the host"));
    }
    let exp = n(&r["exp"]);
    let iat = n(&r["iat"]);
    if exp <= iat || exp - iat > 900. {
        return Err(invalid("Invalid token lifetime"));
    }
    Ok(r)
}
