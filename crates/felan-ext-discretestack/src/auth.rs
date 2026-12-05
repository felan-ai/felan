use crate::data::*;
use async_trait::async_trait;
use felan_extension::Result;
use felan_models::StreamOptions;
use felan_runtime::AgentRuntime;
use indexmap::IndexMap;
use serde::{Deserialize, Serialize};
use std::future::Future;

const STORED_SOURCE: &str = "stored credential";
pub const INVALID_KEY_TYPE: &str = "DISCRETESTACK_KEY_TYPE must be \"user\" or \"provider\".";
pub const LOGIN_NAME: &str = "DiscreteStack API key";
pub const LOGIN_PROMPT: LoginPrompt = LoginPrompt {
    kind: "secret",
    message: "Enter your DiscreteStack API key",
};

#[derive(Clone, Copy, Serialize)]
pub struct LoginPrompt {
    #[serde(rename = "type")]
    pub kind: &'static str,
    pub message: &'static str,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Credential {
    ApiKey {
        #[serde(default)]
        key: String,
        #[serde(default, skip_serializing_if = "IndexMap::is_empty")]
        env: IndexMap<String, String>,
    },
    #[serde(other)]
    Unsupported,
}

impl Credential {
    pub fn personal(key: String) -> Self {
        Self::ApiKey {
            key,
            env: IndexMap::new(),
        }
    }
}

pub async fn login<F>(prompt: impl FnOnce(LoginPrompt) -> F) -> Result<Credential>
where
    F: Future<Output = Result<String>>,
{
    prompt(LOGIN_PROMPT).await.map(Credential::personal)
}

#[async_trait]
pub trait CredentialLookup: Send + Sync {
    async fn read(&self) -> Result<Option<Credential>>;
}

#[derive(Serialize)]
pub struct AuthCheck {
    #[serde(rename = "type")]
    kind: &'static str,
    pub source: &'static str,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Auth {
    pub api_key: String,
    pub base_url: &'static str,
}

#[derive(Serialize)]
pub struct ResolvedAuth {
    pub auth: Auth,
    pub env: IndexMap<String, String>,
    pub source: &'static str,
}

pub(crate) async fn check(
    runtime: &dyn AgentRuntime,
    lookup: Option<&dyn CredentialLookup>,
) -> Result<Option<AuthCheck>> {
    let source = match read(lookup).await? {
        Some(Credential::ApiKey { key, .. }) if !key.is_empty() => STORED_SOURCE,
        Some(_) => return Ok(None),
        None => match runtime.get_environment_variable(DISCRETESTACK_API_KEY_ENV) {
            Ok(Some(key)) if !key.is_empty() => DISCRETESTACK_API_KEY_ENV,
            Ok(_) => return Ok(None),
            Err(err) => {
                return Err(format!(
                    "API key auth check failed for provider {DISCRETESTACK_PROVIDER_ID}: {err}"
                ));
            }
        },
    };
    Ok(Some(AuthCheck {
        kind: "api_key",
        source,
    }))
}

pub(crate) async fn resolve(
    runtime: &dyn AgentRuntime,
    lookup: Option<&dyn CredentialLookup>,
    options: &StreamOptions,
) -> Result<Option<ResolvedAuth>> {
    tokio::select! {
        biased;
        _ = options.signal.cancelled() => Err("This operation was aborted".into()),
        result = resolve_key(runtime, lookup, options) => result,
    }
}

async fn resolve_key(
    runtime: &dyn AgentRuntime,
    lookup: Option<&dyn CredentialLookup>,
    options: &StreamOptions,
) -> Result<Option<ResolvedAuth>> {
    let request_type = options
        .env
        .get(DISCRETESTACK_KEY_TYPE_ENV)
        .map(String::as_str);
    if let Some(key) = &options.api_key {
        return resolved(key, request_type, STORED_SOURCE);
    }
    match read(lookup).await? {
        Some(Credential::ApiKey { key, env }) => resolved(
            &key,
            request_type.or_else(|| env.get(DISCRETESTACK_KEY_TYPE_ENV).map(String::as_str)),
            STORED_SOURCE,
        ),
        Some(Credential::Unsupported) => Ok(None),
        None => {
            let Some(key) = ambient(runtime, options, DISCRETESTACK_API_KEY_ENV)? else {
                return Ok(None);
            };
            if key.is_empty() {
                return Ok(None);
            }
            let kind = ambient(runtime, options, DISCRETESTACK_KEY_TYPE_ENV)?;
            resolved(&key, kind.as_deref(), DISCRETESTACK_API_KEY_ENV)
        }
    }
}

async fn read(lookup: Option<&dyn CredentialLookup>) -> Result<Option<Credential>> {
    match lookup {
        Some(lookup) => lookup.read().await.map_err(|err| {
            format!("Credential store read failed for {DISCRETESTACK_PROVIDER_ID}: {err}")
        }),
        None => Ok(None),
    }
}

fn ambient(
    runtime: &dyn AgentRuntime,
    options: &StreamOptions,
    name: &str,
) -> Result<Option<String>> {
    if let Some(value) = options.env.get(name).filter(|value| !value.is_empty()) {
        Ok(Some(value.clone()))
    } else {
        runtime.get_environment_variable(name).map_err(auth_failure)
    }
}

fn auth_failure(cause: impl std::fmt::Display) -> String {
    format!("API key auth failed for provider {DISCRETESTACK_PROVIDER_ID}: {cause}")
}

fn resolved(key: &str, kind: Option<&str>, source: &'static str) -> Result<Option<ResolvedAuth>> {
    if key.is_empty() {
        return Ok(None);
    }
    let (kind, base_url) = match kind {
        None | Some("" | "user") => ("user", DISCRETESTACK_USER_BASE_URL),
        Some("provider") => ("provider", DISCRETESTACK_PROVIDER_BASE_URL),
        _ => return Err(auth_failure(INVALID_KEY_TYPE)),
    };
    Ok(Some(ResolvedAuth {
        auth: Auth {
            api_key: key.into(),
            base_url,
        },
        env: IndexMap::from([(DISCRETESTACK_KEY_TYPE_ENV.into(), kind.into())]),
        source,
    }))
}
