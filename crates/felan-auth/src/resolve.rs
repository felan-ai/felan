use crate::{Error, OAUTH_PROVIDERS, OAuthRuntime, Result, device, refresh, storage::AuthStorage};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{Arc, LazyLock, Mutex, MutexGuard, PoisonError},
    time::Duration,
};
use tokio::sync::oneshot;

/// Results of shell-command config values, by the command text after `!`. Pi keeps them for the
/// life of the process, so a key read from a secrets manager is fetched once and not for every
/// model request. `None` records a command that failed or printed nothing.
static COMMAND_RESULTS: LazyLock<Mutex<HashMap<String, Option<String>>>> =
    LazyLock::new(Default::default);

fn command_results() -> MutexGuard<'static, HashMap<String, Option<String>>> {
    COMMAND_RESULTS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
}

/// The result of an earlier run of `command`, if there was one.
pub fn remembered_command(command: &str) -> Option<Option<String>> {
    command_results().get(command).cloned()
}

/// Records the output of `command` and returns the value later lookups get: the trimmed output,
/// or `None` when the command failed or printed nothing.
pub fn remember_command(command: &str, output: Option<&str>) -> Option<String> {
    let value = output
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(str::to_owned);
    command_results().insert(command.to_owned(), value.clone());
    value
}

/// Saving a `!command` key runs it again on next use, even when the key did not change. A user
/// can sign in to a secrets manager and save the key again to recover from a failure.
pub fn forget_command(config: &str) {
    if let Some(command) = config.strip_prefix('!') {
        command_results().remove(command);
    }
}

pub trait AuthContext: Send + Sync {
    fn env(&self, name: &str) -> Option<String>;
    fn file_exists(&self, _path: &str) -> bool {
        false
    }
    fn command(&self, _command: &str) -> Result<Option<String>> {
        Err(Error::msg(
            "Command-based API keys require a host command resolver",
        ))
    }
}

pub struct ProcessContext;
impl AuthContext for ProcessContext {
    fn env(&self, name: &str) -> Option<String> {
        std::env::var(name).ok()
    }
    fn file_exists(&self, path: &str) -> bool {
        let path = match path.strip_prefix('~') {
            Some(relative) => std::env::home_dir().map(|mut dir| {
                dir.as_mut_os_string().push(relative);
                dir
            }),
            None => Some(PathBuf::from(path)),
        };
        path.is_some_and(|p| p.exists())
    }
}

pub fn config_value(input: &str, env: &Value, ctx: &dyn AuthContext) -> Result<Option<String>> {
    if let Some(command) = input.strip_prefix('!') {
        return ctx.command(command);
    }
    let mut result = String::new();
    let mut tail = input;
    while let Some((before, after)) = tail.split_once('$') {
        result.push_str(before);
        tail = after;
        match after.as_bytes().first() {
            Some(b'$' | b'!') => {
                result.push(after.as_bytes()[0] as char);
                tail = &after[1..];
            }
            Some(b'{') => {
                let Some((name, rest)) = after[1..].split_once('}') else {
                    result.push('$');
                    continue;
                };
                tail = rest;
                if name.is_empty() || name_len(name) != name.len() {
                    result.push_str("${");
                    result.push_str(name);
                    result.push('}');
                    continue;
                }
                let Some(value) = config_env(name, env, ctx) else {
                    return Ok(None);
                };
                result.push_str(&value);
            }
            _ => {
                let n = name_len(after);
                if n == 0 {
                    result.push('$');
                    continue;
                }
                let Some(value) = config_env(&after[..n], env, ctx) else {
                    return Ok(None);
                };
                result.push_str(&value);
                tail = &after[n..];
            }
        }
    }
    result.push_str(tail);
    Ok(Some(result))
}
fn name_len(s: &str) -> usize {
    s.bytes()
        .enumerate()
        .take_while(|(i, b)| *b == b'_' || b.is_ascii_alphabetic() || *i > 0 && b.is_ascii_digit())
        .count()
}
fn config_env(name: &str, env: &Value, ctx: &dyn AuthContext) -> Option<String> {
    env[name]
        .as_str()
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .or_else(|| ctx.env(name).filter(|s| !s.is_empty()))
}

pub fn oauth_auth(provider: &str, credential: &Value) -> Result<Value> {
    let access = credential["access"]
        .as_str()
        .ok_or_else(|| Error::msg("OAuth credential has no access token"))?;
    match provider {
        "github-copilot" => Ok(
            json!({"apiKey":access,"baseUrl":device::copilot_base_url(access,credential["enterpriseUrl"].as_str())}),
        ),
        "kimi-coding" => Ok(json!({"headers":{"Authorization":format!("Bearer {access}")}})),
        p if OAUTH_PROVIDERS.contains(&p) => Ok(json!({"apiKey":access})),
        p => Err(Error::msg(format!("Unknown OAuth provider: {p}"))),
    }
}

#[derive(Default)]
pub struct Overrides<'a> {
    pub api_key: Option<&'a str>,
    pub env: Option<&'a Value>,
    pub min_oauth_validity_ms: Option<i64>,
}

pub struct Resolver {
    store: Arc<AuthStorage>,
    runtime: Arc<dyn OAuthRuntime>,
}
impl Resolver {
    pub fn new(store: Arc<AuthStorage>, runtime: Arc<dyn OAuthRuntime>) -> Self {
        Self { store, runtime }
    }

    /// Some providers have no API-key handler. Pass `None` for their key variables.
    pub async fn resolve(
        &self,
        id: &str,
        key_vars: Option<&[&str]>,
        ctx: &dyn AuthContext,
        overrides: Overrides<'_>,
        oauth_options: &Value,
    ) -> Result<Option<Value>> {
        let overlay = overrides.env.unwrap_or(&Value::Null);
        if let (Some(key), Some(vars)) = (overrides.api_key, key_vars) {
            return Ok(api_key(Some(key), overlay, overlay, vars, ctx));
        }
        let stored = self.store.read(id).await?;
        match stored {
            Some(c) if c["type"] == "oauth" && OAUTH_PROVIDERS.contains(&id) => Ok(self
                .current_oauth(id, id, c, overrides.min_oauth_validity_ms, oauth_options)
                .await?
                .map(|auth| json!({"auth":auth,"source":"OAuth"}))),
            Some(c) if c["type"] == "api_key" && key_vars.is_some() => {
                let key = match c["key"].as_str() {
                    Some(s) => config_value(s, &c["env"], ctx)?,
                    None => None,
                };
                let mut env = c["env"].clone();
                if let Some(values) = overlay.as_object() {
                    let obj = env.as_object_mut();
                    if let Some(obj) = obj {
                        obj.extend(values.clone());
                    } else {
                        env = overlay.clone();
                    }
                }
                Ok(api_key(
                    key.as_deref(),
                    &env,
                    overlay,
                    key_vars.unwrap_or_default(),
                    ctx,
                ))
            }
            Some(_) => Ok(None),
            None => Ok(key_vars.and_then(|vars| api_key(None, &Value::Null, overlay, vars, ctx))),
        }
    }

    /// Uses `id` for storage and diagnostics, and `implementation` for the provider's OAuth flow.
    pub async fn current_oauth(
        &self,
        id: &str,
        implementation: &str,
        credential: Value,
        minimum: Option<i64>,
        options: &Value,
    ) -> Result<Option<Value>> {
        let validity = minimum.unwrap_or_default().max(300_000);
        let credential = if expires_soon(&credential, self.runtime.now(), validity) {
            let Some(refreshed) = self
                .refresh_stored(id, implementation, validity, options.clone())
                .await?
            else {
                return Ok(None);
            };
            if minimum.is_some() && expires_soon(&refreshed, self.runtime.now(), validity) {
                return Err(Error::msg(format!(
                    "OAuth refresh returned a token that expires too soon for {id}"
                )));
            }
            refreshed
        } else {
            credential
        };
        oauth_auth(implementation, &credential).map(Some)
    }

    async fn refresh_stored(
        &self,
        id: &str,
        implementation: &str,
        minimum: i64,
        options: Value,
    ) -> Result<Option<Value>> {
        let store = self.store.clone();
        let runtime = self.runtime.clone();
        let id = id.to_owned();
        let implementation = implementation.to_owned();
        let (reply, rx) = oneshot::channel();
        // A provider may rotate its refresh token before the caller notices cancellation.
        tokio::spawn(async move {
            let result = store
                .modify(&id, |current| async {
                    if reply.is_closed() {
                        return Err(Error::msg("OAuth refresh cancelled"));
                    }
                    let Some(current) = current else {
                        return Ok(None);
                    };
                    if current["type"] != "oauth" || !expires_soon(&current, runtime.now(), minimum)
                    {
                        return Ok(None);
                    }
                    let refreshed = tokio::time::timeout(
                        Duration::from_secs(15),
                        refresh(&implementation, &current, &options, &*runtime),
                    )
                    .await
                    .map_err(|_| Error::msg(format!("OAuth refresh failed for {id}: timed out")))?
                    .map_err(|err| Error::msg(format!("OAuth refresh failed for {id}: {err}")))?;
                    Ok(Some(refreshed))
                })
                .await;
            let _ = reply.send(result.map(|v| v.filter(|c| c["type"] == "oauth")));
        });
        rx.await
            .map_err(|_| Error::msg("OAuth refresh interrupted"))?
    }
}
fn expires_soon(cred: &Value, now: i64, minimum: i64) -> bool {
    cred["expires"]
        .as_f64()
        .is_some_and(|t| (now.saturating_add(minimum) as f64) >= t)
}
fn api_key(
    key: Option<&str>,
    env: &Value,
    overlay: &Value,
    vars: &[&str],
    ctx: &dyn AuthContext,
) -> Option<Value> {
    if let Some(key) = key.filter(|s| !s.is_empty()) {
        let mut result = json!({"auth":{"apiKey":key}});
        if !env.is_null() {
            result["env"] = env.clone();
        }
        result["source"] = json!("stored credential");
        return Some(result);
    }
    vars.iter().find_map(|name| {
        let value = overlay[name]
            .as_str()
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .or_else(|| ctx.env(name).filter(|s| !s.trim().is_empty()))?;
        Some(json!({"auth":{"apiKey":value},"source":name}))
    })
}
