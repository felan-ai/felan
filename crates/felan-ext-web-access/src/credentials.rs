use crate::js_trim;
use felan_agent::CancellationToken;
use felan_extension::Result;
use felan_runtime::{AgentRuntime, ExecOptions, ExecResult, ShellFlavor, ShellOptions};
use serde_json::Value;

const MAX_BYTES: usize = 16_384;
const ALLOW: [&str; 13] = [
    "HOME",
    "USER",
    "LOGNAME",
    "PATH",
    "LANG",
    "LC_ALL",
    "LC_CTYPE",
    "TERM",
    "TMPDIR",
    "XDG_CONFIG_HOME",
    "XDG_RUNTIME_DIR",
    "DBUS_SESSION_BUS_ADDRESS",
    "SSH_AUTH_SOCK",
];

fn normalized(s: &str) -> Option<&str> {
    let value = js_trim(s);
    (!value.is_empty()).then_some(value)
}
fn env(name: &str) -> Option<String> {
    std::env::var(name).ok()
}
pub(crate) fn has_source(configured: &Value, name: &str) -> bool {
    configured.as_str().and_then(normalized).is_some()
        || env(name).as_deref().and_then(normalized).is_some()
}
fn quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\"'\"'"))
}
fn op_session(s: &str) -> bool {
    s.strip_prefix("OP_SESSION_").is_some_and(|tail| {
        !tail.is_empty() && tail.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
    })
}
fn command_env() -> Vec<(String, String)> {
    let mut vars: Vec<_> = ALLOW
        .iter()
        .filter_map(|&k| env(k).map(|v| (k.to_owned(), v)))
        .collect();
    vars.extend(std::env::vars_os().filter_map(|(k, v)| {
        let k = k.to_str()?;
        op_session(k).then(|| (k.to_owned(), v.to_string_lossy().into_owned()))
    }));
    vars
}
fn command_line(cmd: &str, vars: Vec<(String, String)>) -> String {
    let mut line = String::from("env -i");
    for (name, value) in vars {
        line.push_str(&format!(" {name}={}", quote(&value)));
    }
    line.push_str(" /bin/sh -lc ");
    line.push_str(&quote(cmd));
    line
}

enum Source {
    Value(Option<String>),
    Command(String),
}
pub(super) fn env_source(tail: &str) -> Option<&str> {
    let name = tail
        .strip_prefix('{')
        .and_then(|s| s.strip_suffix('}'))
        .unwrap_or(tail);
    (name
        .as_bytes()
        .first()
        .is_some_and(|c| c.is_ascii_alphabetic() || *c == b'_')
        && name.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_'))
    .then_some(name)
}
fn source(
    provider: &str,
    configured: &Value,
    env_name: &str,
    var: impl Fn(&str) -> Option<String>,
) -> Result<Source> {
    let value = configured.as_str().and_then(normalized);
    let lookup = |name: &str| var(name).and_then(|s| normalized(&s).map(str::to_owned));
    if let Some(s) = value {
        if s.starts_with("$$") || s.starts_with("$!") {
            return Ok(Source::Value(Some(s[1..].into())));
        }
        if let Some(cmd) = s.strip_prefix('!') {
            let cmd =
                normalized(cmd).ok_or_else(|| format!("{provider} credential source is empty"))?;
            return Ok(Source::Command(cmd.into()));
        }
        if let Some(name) = s.strip_prefix('$') {
            let name = env_source(name)
                .ok_or_else(|| format!("{provider} credential source is invalid"))?;
            let resolved = lookup(name)
                .ok_or_else(|| format!("{provider} credential environment variable is empty"))?;
            return Ok(Source::Value(Some(resolved)));
        }
    }
    Ok(Source::Value(
        lookup(env_name).or_else(|| value.map(str::to_owned)),
    ))
}
async fn execute<F: Future<Output = Result<ExecResult>>>(
    src: Source,
    provider: &str,
    signal: &CancellationToken,
    environment: impl FnOnce() -> Vec<(String, String)>,
    shell: impl FnOnce(String, ShellOptions) -> F,
) -> Result<Option<String>> {
    let command = match src {
        Source::Value(value) => return Ok(value),
        Source::Command(cmd) => command_line(&cmd, environment()),
    };
    let result = shell(
        command,
        ShellOptions {
            shell_flavor: ShellFlavor::Posix,
            exec: ExecOptions {
                timeout: Some(5_000),
                max_output_bytes: Some(MAX_BYTES),
                signal: Some(signal.clone()),
                ..Default::default()
            },
            ..Default::default()
        },
    )
    .await?;
    let error = if signal.is_cancelled() || result.killed {
        "was aborted"
    } else if result.code != 0 {
        "failed"
    } else if result.truncated == Some(true) || result.stdout.len() > MAX_BYTES {
        "output is too large"
    } else {
        let value = js_trim(&result.stdout);
        if value.is_empty() {
            "returned no value"
        } else if value.bytes().any(|c| c < 32 || c == 127) {
            "returned invalid output"
        } else {
            return Ok(Some(value.into()));
        }
    };
    Err(format!("{provider} credential command {error}"))
}
pub(crate) async fn resolve(
    provider: &str,
    configured: &Value,
    env_name: &str,
    runtime: &dyn AgentRuntime,
    signal: &CancellationToken,
) -> Result<Option<String>> {
    execute(
        source(provider, configured, env_name, env)?,
        provider,
        signal,
        command_env,
        |cmd, opts| async move { runtime.shell(&cmd, &opts).await.map_err(|e| e.to_string()) },
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[tokio::test]
    async fn credential_sources() {
        let cases = felan_json::parse(include_str!("../tests/credentials.json")).unwrap();
        let environment = cases["environment"].as_object().unwrap();
        for row in cases["credentials"].as_array().unwrap() {
            let req = &row["request"];
            let provider = req["provider"].as_str().unwrap();
            let src = source(
                provider,
                &req["configuredValue"],
                req["environmentName"].as_str().unwrap(),
                |k| {
                    environment
                        .get(k)
                        .and_then(Value::as_str)
                        .map(str::to_owned)
                },
            );
            let signal = CancellationToken::new();
            if row["aborted"] == true {
                signal.cancel();
            }
            let actual=match src {
                Ok(src)=>execute(src,provider,&signal,||{
                    ALLOW.iter().copied().chain(environment.keys().map(String::as_str).filter(|k|op_session(k))).filter_map(|k|environment.get(k).map(|v|(k.into(),v.as_str().unwrap().into()))).collect()
                },|cmd,opts|async move{
                    let called=json!({"command":cmd,"options":{"maxOutputBytes":opts.exec.max_output_bytes,"shellFlavor":if opts.shell_flavor==ShellFlavor::Posix {"posix"}else{"default"},"timeout":opts.exec.timeout}});
                    assert_eq!(called,row["called"]); Ok(serde_json::from_value(row["result"].clone()).unwrap())
                }).await,
                Err(err)=>Err(err),
            };
            match actual {
                Ok(v) => assert_eq!(json!(v), row["value"]),
                Err(e) => assert_eq!(e, row["error"]),
            }
        }
    }
}
