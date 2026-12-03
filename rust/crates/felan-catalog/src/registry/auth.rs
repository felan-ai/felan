use std::borrow::Cow;

use felan_models::Model;
use indexmap::IndexMap;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{ModelRegistry, compose::entries};
use crate::env_api_key;

type Strings = IndexMap<String, String>;
pub type CommandResolver<'a> = dyn Fn(&str) -> Option<String> + Send + Sync + 'a;

#[derive(Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RequestAuth {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub api_key: Option<String>,
    #[serde(default, skip_serializing_if = "IndexMap::is_empty")]
    pub headers: IndexMap<String, String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub base_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub env: Option<IndexMap<String, String>>,
}

/// Auth state for one provider. No ambient process environment is read by the registry.
#[derive(Clone, Copy, Default)]
pub struct RequestAuthInput<'a> {
    pub env: Option<&'a IndexMap<String, String>>,
    pub adc_exists: bool,
    /// A stored Pi auth.json entry for this model's provider, if present.
    pub credential: Option<&'a Value>,
    /// Auth derived by the host from the provider's stored OAuth credential.
    pub oauth_auth: Option<&'a RequestAuth>,
    pub api_key: Option<&'a str>,
    pub request_env: Option<&'a IndexMap<String, String>>,
    /// Resolves a configured `!command` without the leading `!`. The host controls execution.
    pub command: Option<&'a CommandResolver<'a>>,
}

impl ModelRegistry {
    /// Returns live request auth, or None when no credential can be used.
    /// Unlike `get_api_key_and_headers`, this does not return unauthenticated headers.
    pub fn resolve_auth(
        &self,
        model: &Model,
        input: RequestAuthInput<'_>,
    ) -> Result<Option<RequestAuth>, String> {
        let provider_id = &model.provider;
        let Some(provider) = self.providers.get(provider_id) else {
            return Ok(None);
        };
        let config = &self.config[provider_id];
        let overlay = if provider.composed {
            config
        } else {
            &Value::Null
        };
        let methods = &provider.definition["auth"];
        let supports_key = methods.get("apiKey").is_some();
        let explicit_key = input.api_key.filter(|_| supports_key);
        let ambient_provider = provider.ambient_auth_provider;
        let mut credential_env = None;
        let mut oauth = false;
        let auth = if let Some(key) = explicit_key {
            credential_env = input.request_env.cloned();
            api_key_auth(ambient_provider, Some(key), credential_env.as_ref(), input)
        } else if let Some(credential) = input.credential {
            match credential["type"].as_str() {
                Some("oauth") if methods.get("oauth").is_some() => {
                    oauth = true;
                    credential_env = credential["env"].as_object().map(string_entries);
                    input.oauth_auth.cloned()
                }
                Some("api_key") if supports_key => {
                    let stored_env = credential["env"].as_object().map(string_entries);
                    let key = credential["key"].as_str().and_then(|key| {
                        let env = |name: &str| lookup(stored_env.as_ref(), input.env, name);
                        resolve_value(key, "stored key", env, input.command).ok()
                    });
                    credential_env = if let Some(request) = input.request_env {
                        let mut merged = stored_env.unwrap_or_default();
                        merged.extend(request.clone());
                        Some(merged)
                    } else {
                        stored_env
                    };
                    api_key_auth(
                        ambient_provider,
                        key.as_deref(),
                        credential_env.as_ref(),
                        input,
                    )
                }
                _ => None,
            }
        } else if supports_key {
            let key = if let Some(key) = overlay["apiKey"].as_str() {
                let env = |name: &str| lookup(input.request_env, input.env, name);
                Some(resolve_value(
                    key,
                    &format!("API key for provider \"{provider_id}\""),
                    env,
                    input.command,
                )?)
            } else {
                None
            };
            api_key_auth(ambient_provider, key.as_deref(), None, input)
        } else {
            None
        };
        let Some(mut auth) = auth else {
            return Ok(None);
        };
        let provider_env = |name: &str| {
            if oauth {
                lookup(credential_env.as_ref(), input.env, name)
            } else if let Some(value) = env_value(auth.env.as_ref(), name)
                .or_else(|| env_value(credential_env.as_ref(), name))
            {
                nonempty(value).or_else(|| lookup(None, input.env, name))
            } else {
                lookup(input.request_env, input.env, name)
            }
        };
        let provider_headers = string_entries_from(&overlay["headers"]);
        auth.headers.extend(resolve_headers(
            provider_headers,
            &format!("provider \"{provider_id}\""),
            provider_env,
            input.command,
        )?);
        if overlay["authHeader"] == true {
            let key = auth
                .api_key
                .as_deref()
                .filter(|v| !v.is_empty())
                .ok_or_else(|| no_api_key(provider_id))?;
            auth.headers
                .insert("Authorization".into(), format!("Bearer {key}"));
        }
        merge_case_insensitive(
            &mut auth.headers,
            model
                .headers
                .iter()
                .flatten()
                .map(|(k, v)| (k.clone(), v.clone())),
        );
        let model_env = |name: &str| {
            env_value(input.request_env, name)
                .or_else(|| env_value(auth.env.as_ref(), name))
                .and_then(nonempty)
                .or_else(|| lookup(None, input.env, name))
        };
        let headers = resolve_headers(
            model_headers(model, config),
            &model_label(model),
            model_env,
            input.command,
        )?;
        merge_case_insensitive(&mut auth.headers, headers);
        Ok(Some(auth))
    }

    /// Pi ModelRegistry compatibility lookup, including headers when no auth is configured.
    pub fn get_api_key_and_headers(
        &self,
        model: &Model,
        input: RequestAuthInput<'_>,
    ) -> Result<RequestAuth, String> {
        if let Some(auth) = self.resolve_auth(model, input)? {
            return Ok(auth);
        }
        let config = &self.config[&model.provider];
        let mut raw = string_entries_from(&config["headers"]);
        raw.extend(model_headers(model, config));
        let env = |name: &str| lookup(None, input.env, name);
        let headers = resolve_headers(raw, &model_label(model), env, input.command)?;
        if config["authHeader"] == true {
            return Err(no_api_key(&model.provider));
        }
        let mut auth = RequestAuth {
            headers: model.headers.clone().unwrap_or_default(),
            ..Default::default()
        };
        auth.headers.extend(headers);
        Ok(auth)
    }
}

fn no_api_key(provider: &str) -> String {
    format!("No API key found for \"{provider}\"")
}

fn model_label(model: &Model) -> String {
    format!("model \"{}/{}\"", model.provider, model.id)
}

fn model_headers(model: &Model, config: &Value) -> Strings {
    if model.r#type.as_deref().unwrap_or("chat") != "chat" {
        return Strings::new();
    }
    let mut headers = string_entries_from(&config["modelOverrides"][&model.id]["headers"]);
    if let Some(def) = config["models"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|def| def["id"] == model.id)
    {
        headers.extend(string_entries_from(&def["headers"]));
    }
    headers
}

fn string_entries_from(value: &Value) -> Strings {
    value.as_object().map(string_entries).unwrap_or_default()
}

fn string_entries(object: &serde_json::Map<String, Value>) -> Strings {
    object
        .iter()
        .filter_map(|(k, v)| Some((k.clone(), v.as_str()?.into())))
        .collect()
}

fn lookup<'a>(
    local: Option<&'a Strings>,
    ambient: Option<&'a Strings>,
    name: &str,
) -> Option<&'a str> {
    env_value(local, name)
        .and_then(nonempty)
        .or_else(|| env_value(ambient, name).and_then(nonempty))
}

fn env_value<'a>(env: Option<&'a Strings>, name: &str) -> Option<&'a str> {
    env?.get(name).map(String::as_str)
}

fn nonempty(value: &str) -> Option<&str> {
    (!value.is_empty()).then_some(value)
}

fn api_key_auth(
    inherited: Option<&str>,
    key: Option<&str>,
    credential_env: Option<&Strings>,
    input: RequestAuthInput<'_>,
) -> Option<RequestAuth> {
    if let Some(key) = key.and_then(nonempty) {
        return Some(RequestAuth {
            api_key: Some(key.into()),
            env: if inherited == Some("google-vertex") {
                None
            } else {
                credential_env.cloned()
            },
            ..Default::default()
        });
    }
    let id = inherited?;
    let empty = Strings::new();
    let mut effective = Cow::Borrowed(input.env.unwrap_or(&empty));
    if let Some(request) = input.request_env {
        effective.to_mut().extend(
            request
                .iter()
                .filter(|(_, s)| !s.is_empty())
                .map(|(k, v)| (k.clone(), v.clone())),
        );
    }
    let environment = |name: &str| lookup(None, Some(&effective), name);
    let from_credential = |name: &str| env_value(credential_env, name);
    if id == "anthropic"
        && let Some(token) = environment("ANTHROPIC_AUTH_TOKEN")
    {
        return Some(RequestAuth {
            headers: IndexMap::from([("Authorization".into(), format!("Bearer {token}"))]),
            ..Default::default()
        });
    }
    if id == "google-vertex" {
        let key = key.or_else(|| environment("GOOGLE_CLOUD_API_KEY"));
        if let Some(key) = key.filter(|k| !k.is_empty()) {
            return Some(RequestAuth {
                api_key: Some(key.into()),
                ..Default::default()
            });
        }
        let project = from_credential("GOOGLE_CLOUD_PROJECT")
            .or_else(|| environment("GOOGLE_CLOUD_PROJECT"))
            .or_else(|| environment("GCLOUD_PROJECT"));
        let location = from_credential("GOOGLE_CLOUD_LOCATION")
            .or_else(|| environment("GOOGLE_CLOUD_LOCATION"));
        return (input.adc_exists
            && project.is_some_and(|s| !s.is_empty())
            && location.is_some_and(|s| !s.is_empty()))
        .then_some(RequestAuth {
            env: credential_env.cloned(),
            ..Default::default()
        });
    }
    let ambient_key = env_api_key(id, &effective, input.adc_exists);
    if id == "amazon-bedrock" {
        if environment("AWS_BEARER_TOKEN_BEDROCK").is_some() {
            return Some(RequestAuth::default());
        }
        if from_credential("AWS_PROFILE")
            .or_else(|| environment("AWS_PROFILE"))
            .is_some_and(|s| !s.is_empty())
        {
            return Some(RequestAuth {
                env: credential_env.cloned(),
                ..Default::default()
            });
        }
        if from_credential("AWS_PROFILE").is_some() {
            effective.to_mut().shift_remove("AWS_PROFILE");
            return env_api_key(id, &effective, input.adc_exists).map(|_| RequestAuth::default());
        }
        return ambient_key.map(|_| RequestAuth::default());
    }
    if let Some(key) = ambient_key {
        return Some(RequestAuth {
            api_key: Some(key),
            ..Default::default()
        });
    }
    if id == "anthropic" {
        let required = [
            "ANTHROPIC_FEDERATION_RULE_ID",
            "ANTHROPIC_ORGANIZATION_ID",
            "ANTHROPIC_IDENTITY_TOKEN_FILE",
        ];
        if required
            .into_iter()
            .all(|name: &str| environment(name).is_some())
        {
            let env = required
                .into_iter()
                .chain(["ANTHROPIC_SERVICE_ACCOUNT_ID", "ANTHROPIC_WORKSPACE_ID"])
                .filter_map(|name: &str| Some((name.into(), environment(name)?.into())))
                .collect();
            return Some(RequestAuth {
                env: Some(env),
                ..Default::default()
            });
        }
    }
    None
}

fn merge_case_insensitive(
    target: &mut Strings,
    headers: impl IntoIterator<Item = (String, String)>,
) {
    for (name, value) in headers {
        let lower_name = name.to_lowercase();
        target.retain(|key, _| key.to_lowercase() != lower_name);
        target.insert(name, value);
    }
}

fn resolve_headers<'a>(
    raw: Strings,
    label: &str,
    env: impl Fn(&str) -> Option<&'a str>,
    command: Option<&CommandResolver<'_>>,
) -> Result<Strings, String> {
    let mut ordered = Value::Object(
        raw.into_iter()
            .map(|(k, v)| (k, Value::String(v)))
            .collect(),
    );
    felan_json::order_keys(&mut ordered);
    entries(&ordered)
        .map(|(key, value)| {
            let resolved = resolve_value(
                value.as_str().unwrap_or_default(),
                &format!("{label} header \"{key}\""),
                &env,
                command,
            )?;
            Ok((key.clone(), resolved))
        })
        .collect()
}

fn resolve_value<'a>(
    value: &str,
    label: &str,
    env: impl Fn(&str) -> Option<&'a str>,
    command: Option<&CommandResolver<'_>>,
) -> Result<String, String> {
    if let Some(text) = value.strip_prefix('!') {
        return command
            .and_then(|run| run(text))
            .map(|output| output.trim().to_owned())
            .filter(|output| !output.is_empty())
            .ok_or_else(|| format!("Failed to resolve {label} from shell command: {text}"));
    }
    let mut out = String::new();
    let mut missing = Vec::new();
    let mut rest = value;
    while let Some((before, after)) = rest.split_once('$') {
        out.push_str(before);
        rest = after;
        let name = if rest.starts_with(['!', '$']) {
            out.push(rest.as_bytes()[0] as char);
            rest = &rest[1..];
            continue;
        } else if let Some((name, remainder)) = rest
            .strip_prefix('{')
            .and_then(|braced| braced.split_once('}'))
        {
            rest = remainder;
            if identifier_len(name) != name.len() || name.is_empty() {
                out.push_str("${");
                out.push_str(name);
                out.push('}');
                continue;
            }
            name
        } else {
            let len = identifier_len(rest);
            if len == 0 {
                out.push('$');
                continue;
            }
            let (name, remainder) = rest.split_at(len);
            rest = remainder;
            name
        };
        if let Some(value) = env(name) {
            out.push_str(value);
        } else if !missing.contains(&name) {
            missing.push(name);
        }
    }
    out.push_str(rest);
    if missing.is_empty() {
        return Ok(out);
    }
    let suffix = if missing.len() == 1 { "" } else { "s" };
    Err(format!(
        "Failed to resolve {label} from environment variable{suffix}: {}",
        missing.join(", ")
    ))
}

fn identifier_len(text: &str) -> usize {
    text.bytes()
        .enumerate()
        .take_while(|(i, b)| {
            b.is_ascii_alphabetic() || *b == b'_' || (*i != 0 && b.is_ascii_digit())
        })
        .count()
}
