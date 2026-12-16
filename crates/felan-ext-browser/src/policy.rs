use std::collections::HashMap;
#[derive(Copy, Clone, PartialEq)]
enum Kind {
    Switch,
    Boolean,
    Value,
}
fn blocked(s: &str) -> bool {
    matches!(
        s,
        "install"
            | "upgrade"
            | "doctor"
            | "mcp"
            | "chat"
            | "dashboard"
            | "stream"
            | "plugin"
            | "plugins"
            | "batch"
            | "confirm"
            | "deny"
            | "webmcp"
            | "auth"
            | "profile"
            | "profiles"
            | "restore"
            | "session"
            | "config"
            | "poppy"
            | "flow"
            | "addinitscript"
    )
}
fn known(s: &str) -> bool {
    matches!(
        s,
        "a11y"
            | "auth"
            | "autoconnect"
            | "back"
            | "batch"
            | "chat"
            | "check"
            | "click"
            | "clipboard"
            | "close"
            | "config"
            | "confirm"
            | "connect"
            | "console"
            | "cookies"
            | "dashboard"
            | "dblclick"
            | "deny"
            | "device"
            | "dialog"
            | "diff"
            | "doctor"
            | "download"
            | "drag"
            | "errors"
            | "eval"
            | "exit"
            | "fill"
            | "find"
            | "flow"
            | "focus"
            | "forward"
            | "frame"
            | "get"
            | "goto"
            | "highlight"
            | "hover"
            | "inspect"
            | "install"
            | "is"
            | "key"
            | "keyboard"
            | "keydown"
            | "keyup"
            | "mcp"
            | "mouse"
            | "navigate"
            | "network"
            | "open"
            | "pdf"
            | "plugin"
            | "plugins"
            | "poppy"
            | "press"
            | "profile"
            | "profiles"
            | "profiler"
            | "pushstate"
            | "quit"
            | "react"
            | "read"
            | "record"
            | "reload"
            | "removeinitscript"
            | "restore"
            | "screenshot"
            | "scroll"
            | "scrollinto"
            | "scrollintoview"
            | "select"
            | "session"
            | "set"
            | "skills"
            | "snapshot"
            | "state"
            | "storage"
            | "stream"
            | "swipe"
            | "tab"
            | "tap"
            | "trace"
            | "type"
            | "uncheck"
            | "upgrade"
            | "upload"
            | "vitals"
            | "wait"
            | "webmcp"
            | "window"
    )
}
fn global_value(s: &str) -> bool {
    matches!(
        s,
        "--headers"
            | "--proxy"
            | "--proxy-bypass"
            | "--user-agent"
            | "--device"
            | "--color-scheme"
            | "--download-path"
            | "--screenshot-dir"
            | "--screenshot-quality"
            | "--screenshot-format"
            | "--ca-cert"
            | "--model"
            | "--input-mode"
            | "--smooth-scrolling"
            | "--init-script"
    )
}
fn connection(s: &str) -> Option<Kind> {
    match s {
        "--auto-connect" | "--autoconnect" | "--no-auto-connect" => Some(Kind::Boolean),
        "--cdp" | "--cdp-headers" | "--capabilities" => Some(Kind::Value),
        _ => None,
    }
}
fn owned(s: &str) -> Option<Kind> {
    match s {
        "--json" | "--content-boundaries" => Some(Kind::Switch),
        "--confirm-interactive"
        | "--allow-file-access"
        | "--pin-tab"
        | "--no-pin-tab"
        | "--no-auto-dialog"
        | "--no-webmcp" => Some(Kind::Boolean),
        "--session" | "--namespace" | "--idle-timeout" | "--max-output" | "--config"
        | "--allowed-domains" | "--action-policy" | "--confirm-actions" | "--profile"
        | "--state" | "--session-name" | "--executable-path" | "--extension" | "--enable"
        | "--args" | "--provider" | "-p" | "--engine" | "--plugins" | "--plugin" | "--capture"
        | "--max-sessions" => Some(Kind::Value),
        _ => None,
    }
}
fn screenshot_option(s: &str) -> Option<Kind> {
    match s {
        "--full" | "-f" => Some(Kind::Switch),
        "--annotate"
        | "--headed"
        | "--debug"
        | "--hide-scrollbars"
        | "--ignore-https-errors"
        | "--no-ca-cert"
        | "--webgpu"
        | "--use-system-ca"
        | "--observe"
        | "--relaunch" => Some(Kind::Boolean),
        "--screenshot-format"
        | "--screenshot-quality"
        | "--screenshot-dir"
        | "--proxy"
        | "--proxy-bypass"
        | "--user-agent"
        | "--color-scheme"
        | "--download-path"
        | "--ca-cert"
        | "--headers"
        | "--input-mode"
        | "--smooth-scrolling"
        | "--init-script" => Some(Kind::Value),
        _ => None,
    }
}
fn command(s: &str) -> bool {
    s.as_bytes().first().is_some_and(u8::is_ascii_lowercase)
        && s.bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
}
fn option(s: &str) -> &str {
    s.split('=').next().unwrap_or(s)
}
fn needs_value(opt: &str) -> String {
    format!("Browser option {opt} requires a non-option value.")
}
fn separate(opt: &str) -> String {
    format!(
        "Use separate tokens for {opt} and its value; the reviewed CLI does not support this equals form."
    )
}
fn value(args: &[String], i: usize) -> Option<&str> {
    args.get(i)
        .map(String::as_str)
        .filter(|v| !v.is_empty() && !v.starts_with('-'))
}
pub(crate) fn validate(args: &[String]) -> Result<&str, String> {
    validate_mode(args, false)
}
pub(crate) fn validate_mode(args: &[String], attached: bool) -> Result<&str, String> {
    let cmd=args.first().filter(|s|command(s)).ok_or("browser run args must start with an exact lowercase agent-browser command, without whitespace; place global options after the command.")?.as_str();
    if args.iter().any(|a| a.contains('\0')) {
        return Err("browser args cannot contain NUL bytes".into());
    }
    let blocked_state = cmd == "state"
        && (attached || !matches!(args.get(1).map(String::as_str), Some("save" | "load")));
    if blocked(cmd) || blocked_state || (attached && cmd == "removeinitscript") {
        return Err(format!(
            "The browser tool does not run {cmd}; use /dependencies or host controls."
        ));
    }
    if matches!(cmd, "connect" | "autoconnect") {
        return Err("Existing-browser attachment requires browser_authorize; do not pass connection commands to browser.".into());
    }
    if cmd == "skills" {
        return Err("Use browser operation \"skill\" to retrieve version-matched agent-browser instructions.".into());
    }
    for (i, s) in args.iter().enumerate().skip(1) {
        let opt = option(s);
        if opt == "--" {
            return Err("The browser tool does not accept the -- option terminator because Felan enforces trailing session and output policy.".into());
        }
        if connection(opt).is_some() {
            return Err("Existing-browser attachment requires browser_authorize; do not pass CDP or auto-connect options to browser.".into());
        }
        if opt == "--authorizer" || (attached && opt == "--init-script") {
            return Err(format!(
                "The browser tool does not allow {opt} in this browser session."
            ));
        }
        if owned(opt).is_some() || opt == "--restore" || opt.starts_with("--restore-") {
            return Err(format!("The browser tool owns {opt}; omit it from args."));
        }
        if matches!(cmd, "close" | "exit" | "quit") && matches!(opt, "--all" | "-a") {
            return Err("The browser tool closes only its own Felan session; omit --all.".into());
        }
        if global_value(opt) {
            if s != opt {
                return Err(separate(opt));
            }
            if value(args, i + 1).is_none() {
                return Err(needs_value(opt));
            }
        }
    }
    Ok(cmd)
}
fn positional(s: &str) -> bool {
    !s.starts_with('-')
        || s.strip_prefix('-')
            .is_some_and(|n| !n.is_empty() && n.bytes().all(|c| c.is_ascii_digit()))
}
pub(crate) fn normalize_attached(args: &[String]) -> Result<Vec<String>, String> {
    if args.iter().any(|a| a.contains('\0')) {
        return Err("browser args cannot contain NUL bytes".into());
    }
    let mut out = vec![];
    let mut seen = false;
    let mut i = 0;
    while i < args.len() {
        let token = &args[i];
        let opt = option(token);
        i += 1;
        let next = value(args, i);
        if opt == "--restore" {
            if opt == token
                && next.is_some_and(|v| {
                    (seen && !known(v)) || (!seen && args.get(i + 1).is_some_and(|n| known(n)))
                })
            {
                i += 1;
            }
            continue;
        }
        if let Some(k) = connection(opt)
            .or_else(|| owned(opt))
            .or_else(|| opt.starts_with("--restore-").then_some(Kind::Value))
        {
            if opt == token {
                match k {
                    Kind::Value => {
                        if next.is_none_or(|v| {
                            !seen && known(v) && !(opt == "--capture" && v == "flow")
                        }) {
                            return Err(needs_value(opt));
                        }
                        i += 1;
                    }
                    Kind::Boolean if matches!(next, Some("true" | "false")) => i += 1,
                    _ => (),
                }
            }
            continue;
        }
        out.push(token.clone());
        seen |= command(token);
    }
    let mut i = 0;
    while i < out.len() {
        let s = &out[i];
        if positional(s) {
            out.rotate_left(i);
            break;
        }
        if global_value(option(s)) && !s.contains('=') {
            i += 1;
        }
        i += 1;
    }
    let cmd = validate_mode(&out, true)?;
    if cmd == "get" && out.get(1).is_some_and(|v| v == "cdp-url") {
        return Err(
            "The authorized browser connection endpoint is not exposed to browser commands.".into(),
        );
    }
    Ok(out)
}
pub(crate) fn screenshot(args: &[String]) -> Result<(bool, &str), String> {
    let mut pos = Vec::new();
    let mut opts = HashMap::new();
    let mut i = 1;
    while i < args.len() {
        let token = args[i].as_str();
        i += 1;
        if positional(token) {
            pos.push(token);
            continue;
        }
        let opt = option(token);
        let kind = screenshot_option(opt)
            .ok_or_else(|| format!("Unsupported browser option {opt} for this command."))?;
        if token != opt {
            return Err(separate(opt));
        }
        if opts.contains_key(opt) {
            return Err(format!("Duplicate browser option {opt}."));
        }
        let val = match kind {
            Kind::Value => {
                let v = value(args, i).ok_or_else(|| needs_value(opt))?;
                i += 1;
                v
            }
            Kind::Boolean if matches!(value(args, i), Some("true" | "false")) => {
                i += 1;
                &args[i - 1]
            }
            _ => "true",
        };
        opts.insert(opt, val);
    }
    if pos.len() > 2 {
        return Err("Unsupported arguments for browser screenshot.".into());
    }
    let fmt = opts.get("--screenshot-format").copied().unwrap_or("png");
    if !matches!(fmt, "png" | "jpeg") {
        return Err("Screenshot format must be png or jpeg.".into());
    }
    if let Some(q) = opts.get("--screenshot-quality")
        && (q.starts_with('+')
            || q.parse::<i64>()
                .ok()
                .is_none_or(|n| !(0..=100).contains(&n)))
    {
        return Err("Browser command requires an integer between 0 and 100.".into());
    }
    let path = pos.len() == 2
        || pos.first().is_some_and(|s| {
            s.starts_with("./")
                || s.starts_with("../")
                || (!s.starts_with(['.', '#', '@'])
                    && (s.contains('/')
                        || [".png", ".jpg", ".jpeg", ".webp"]
                            .iter()
                            .any(|x| s.ends_with(x))))
        });
    Ok((path, fmt))
}
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};
    fn capture<T: serde::Serialize>(result: Result<T, String>) -> Value {
        match result {
            Ok(v) => json!({"value":v}),
            Err(e) => json!({"error":e}),
        }
    }
    #[test]
    fn recorded_policies() {
        for line in include_str!("../tests/policies.jsonl").lines() {
            let r = felan_json::parse(line).unwrap();
            let args = serde_json::from_value::<Vec<String>>(r["args"].clone()).unwrap();
            assert_eq!(capture(validate(&args)), r["public"], "{args:?}");
            assert_eq!(
                capture(validate_mode(&args, true)),
                r["attachedValidation"],
                "{args:?}"
            );
            assert_eq!(
                capture(normalize_attached(&args)),
                r["attached"],
                "{args:?}"
            );
            if let Some(v) = r.get("screenshot") {
                assert_eq!(
                    capture(screenshot(&args)),
                    match v.get("value") {
                        Some(ok) => json!({"value":[ok.get("path").is_some(),ok["format"]]}),
                        None => v.clone(),
                    },
                    "{args:?}"
                );
            }
        }
    }
}
