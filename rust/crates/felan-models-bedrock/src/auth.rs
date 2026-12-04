use crate::{BedrockOptions, StaticCredentials};
use felan_models::Model;
use indexmap::IndexMap;
use reqwest::header::{HeaderMap, HeaderValue};
use ring::{digest, hmac};
use std::{collections::BTreeMap, path::PathBuf};
use time::{OffsetDateTime, macros::format_description};
use url::Url;

pub(crate) fn ambient(options: &BedrockOptions, name: &str) -> Option<String> {
    match &options.ambient_env {
        Some(env) => env.get(name).cloned(),
        None => std::env::var(name).ok(),
    }
    .filter(|s| !s.is_empty())
}

fn scoped<'a>(options: &'a BedrockOptions, name: &str) -> Option<&'a str> {
    options
        .common
        .env
        .get(name)
        .map(String::as_str)
        .filter(|s| !s.is_empty())
}

pub(crate) fn env(options: &BedrockOptions, name: &str) -> Option<String> {
    scoped(options, name)
        .map(str::to_owned)
        .or_else(|| ambient(options, name))
}

pub(crate) fn configured_region(options: &BedrockOptions) -> Option<String> {
    options
        .region
        .clone()
        .filter(|s| !s.is_empty())
        .or_else(|| env(options, "AWS_REGION"))
        .or_else(|| env(options, "AWS_DEFAULT_REGION"))
}

fn endpoint_region(url: &Url) -> Option<&str> {
    let (label, rest) = url.host_str()?.split_once('.')?;
    if !matches!(label, "bedrock-runtime" | "bedrock-runtime-fips") {
        return None;
    }
    let (region, suffix) = rest.split_once('.')?;
    (valid_region(region) && matches!(suffix, "amazonaws.com" | "amazonaws.com.cn"))
        .then_some(region)
}

fn valid_region(region: &str) -> bool {
    !region.is_empty()
        && region
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

fn arn_region(id: &str) -> Option<&str> {
    let mut parts = id.split(':');
    let (prefix, partition, service, region) =
        (parts.next()?, parts.next()?, parts.next()?, parts.next()?);
    (prefix == "arn"
        && (partition == "aws" || partition.strip_prefix("aws-").is_some_and(valid_region))
        && service == "bedrock"
        && valid_region(region)
        && parts.next().is_some())
    .then_some(region)
}

fn profile_file(options: &BedrockOptions, var: &str, file: &str) -> Option<PathBuf> {
    if let Some(path) = ambient(options, var) {
        return Some(PathBuf::from(path));
    }
    let home = ambient(options, "HOME").or_else(|| ambient(options, "USERPROFILE"))?;
    Some(PathBuf::from(home).join(".aws").join(file))
}

async fn read_profile(
    options: &BedrockOptions,
    var: &str,
    file: &str,
    name: &str,
    config: bool,
) -> IndexMap<String, String> {
    let Some(path) = profile_file(options, var, file) else {
        return IndexMap::new();
    };
    let Ok(data) = tokio::fs::read_to_string(path).await else {
        return IndexMap::new();
    };
    let mut entries = IndexMap::new();
    let mut selected = false;
    for line in data.lines() {
        let line = line
            .split_once(['#', ';'])
            .map_or(line, |(left, _)| left)
            .trim();
        if line.is_empty() {
            continue;
        }
        if let Some(section) = line.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
            let section = section.trim();
            selected = if config && section != "default" {
                section
                    .strip_prefix("profile")
                    .filter(|rest| rest.starts_with(char::is_whitespace))
                    .is_some_and(|rest| rest.trim().trim_matches(['\'', '"']) == name)
            } else {
                section == name
            };
        } else if selected && let Some((key, value)) = line.split_once('=') {
            entries.insert(key.trim().to_ascii_lowercase(), value.trim().to_owned());
        }
    }
    entries
}

pub(crate) enum Authentication {
    Bearer(String),
    Signed(StaticCredentials, &'static str),
}

pub(crate) struct Target {
    pub(crate) base: Url,
    pub(crate) region: String,
    pub(crate) auth: Authentication,
    pub(crate) attempts: u32,
    pub(crate) custom_endpoint: bool,
}

fn configured_keys(options: &BedrockOptions) -> Option<StaticCredentials> {
    Some(StaticCredentials {
        access_key_id: env(options, "AWS_ACCESS_KEY_ID")?,
        secret_access_key: env(options, "AWS_SECRET_ACCESS_KEY")?,
        session_token: env(options, "AWS_SESSION_TOKEN"),
    })
}

fn profile_keys(fields: &IndexMap<String, String>) -> Option<StaticCredentials> {
    if fields.contains_key("role_arn")
        && (fields.contains_key("source_profile") || fields.contains_key("credential_source"))
    {
        return None;
    }
    let get = |name| fields.get(name).cloned().filter(|s| !s.is_empty());
    Some(StaticCredentials {
        access_key_id: get("aws_access_key_id")?,
        secret_access_key: get("aws_secret_access_key")?,
        session_token: get("aws_session_token"),
    })
}

fn standard_endpoint(
    region: &str,
    config: &IndexMap<String, String>,
    options: &BedrockOptions,
) -> (String, bool) {
    if let Some(endpoint) = ambient(options, "AWS_ENDPOINT_URL_BEDROCK_RUNTIME")
        .or_else(|| ambient(options, "AWS_ENDPOINT_URL"))
    {
        return (endpoint, true);
    }
    let enabled = |variable, key| {
        ambient(options, variable)
            .or_else(|| config.get(key).cloned())
            .as_deref()
            == Some("true")
    };
    let fips = enabled("AWS_USE_FIPS_ENDPOINT", "use_fips_endpoint");
    let dualstack = enabled("AWS_USE_DUALSTACK_ENDPOINT", "use_dualstack_endpoint");
    let (standard, dual) = if region.starts_with("cn-") {
        ("amazonaws.com.cn", "api.amazonwebservices.com.cn")
    } else if region.starts_with("us-iso-") {
        ("c2s.ic.gov", "api.aws.ic.gov")
    } else if region.starts_with("us-isob-") {
        ("sc2s.sgov.gov", "api.aws.scloud")
    } else {
        ("amazonaws.com", "api.aws")
    };
    let fips = if fips { "-fips" } else { "" };
    let domain = if dualstack { dual } else { standard };
    (
        format!("https://bedrock-runtime{fips}.{region}.{domain}"),
        false,
    )
}

impl Target {
    pub(crate) async fn new(model: &Model, options: &BedrockOptions) -> Result<Self, String> {
        let configured = configured_region(options);
        let ambient_profile = ambient(options, "AWS_PROFILE");
        let explicit_profile = options
            .profile
            .as_deref()
            .filter(|p| !p.is_empty())
            .or_else(|| scoped(options, "AWS_PROFILE"));
        let profile = explicit_profile
            .or(ambient_profile.as_deref())
            .unwrap_or("default");
        let base = if model.base_url.is_empty() {
            None
        } else {
            Some(Url::parse(&model.base_url).map_err(|e| e.to_string())?)
        };
        let pin_endpoint = base.as_ref().is_some_and(|url| {
            endpoint_region(url).is_none() || (configured.is_none() && ambient_profile.is_none())
        });
        let skip = env(options, "AWS_BEDROCK_SKIP_AUTH").as_deref() == Some("1");
        let token = options
            .bearer_token
            .clone()
            .filter(|v| !v.is_empty())
            .or_else(|| options.common.api_key.clone().filter(|v| !v.is_empty()))
            .or_else(|| env(options, "AWS_BEARER_TOKEN_BEDROCK"));
        let mut auth = if skip {
            Some(Authentication::Signed(
                StaticCredentials {
                    access_key_id: "dummy-access-key".into(),
                    secret_access_key: "dummy-secret-key".into(),
                    session_token: None,
                },
                "e",
            ))
        } else if let Some(token) = token {
            Some(Authentication::Bearer(token))
        } else {
            options
                .credentials
                .clone()
                .or_else(|| {
                    if explicit_profile.is_none() {
                        configured_keys(options)
                    } else {
                        None
                    }
                })
                .map(|keys| Authentication::Signed(keys, "e"))
        };
        let mut region = arn_region(&model.id)
            .map(str::to_owned)
            .or(configured)
            .or_else(|| {
                if pin_endpoint {
                    base.as_ref().and_then(endpoint_region).map(str::to_owned)
                } else {
                    None
                }
            })
            .or_else(|| ambient_profile.is_none().then(|| "us-east-1".into()));
        let max_attempts = ambient(options, "AWS_MAX_ATTEMPTS");
        let mut config = IndexMap::new();
        if auth.is_none() || region.is_none() || !pin_endpoint || max_attempts.is_none() {
            config = read_profile(options, "AWS_CONFIG_FILE", "config", profile, true).await;
        }
        if region.is_none() {
            region = config.get("region").cloned().filter(|v| !v.is_empty());
            if region.is_none() {
                region = read_profile(
                    options,
                    "AWS_SHARED_CREDENTIALS_FILE",
                    "credentials",
                    profile,
                    false,
                )
                .await
                .get("region")
                .cloned()
                .filter(|v| !v.is_empty());
            }
        }
        let region = region.ok_or("Region is missing")?;
        if !valid_region(&region) {
            return Err("Invalid AWS region".into());
        }
        if auth.is_none() {
            let credentials = read_profile(
                options,
                "AWS_SHARED_CREDENTIALS_FILE",
                "credentials",
                profile,
                false,
            )
            .await;
            let selected = if credentials.is_empty() {
                &config
            } else {
                &credentials
            };
            auth = profile_keys(selected).map(|keys| Authentication::Signed(keys, "n"));
        }
        let (base, custom_endpoint) = if pin_endpoint {
            (base.ok_or("Invalid Bedrock endpoint")?, true)
        } else {
            let (endpoint, custom) = standard_endpoint(&region, &config, options);
            (Url::parse(&endpoint).map_err(|e| e.to_string())?, custom)
        };
        if !matches!(base.scheme(), "http" | "https")
            || !base.username().is_empty()
            || base.password().is_some()
            || base.fragment().is_some()
        {
            return Err("Invalid Bedrock endpoint".into());
        }
        let attempts = max_attempts
            .as_deref()
            .or_else(|| config.get("max_attempts").map(String::as_str))
            .and_then(|v| v.parse::<u32>().ok())
            .filter(|n| *n > 0)
            .unwrap_or(3);
        Ok(Self {
            base,
            region,
            auth: auth.ok_or("Could not load credentials from any providers")?,
            attempts,
            custom_endpoint,
        })
    }

    pub(crate) fn url(&self, id: &str) -> Url {
        let mut url = self.base.clone();
        let path = format!(
            "{}/model/{}/converse-stream",
            url.path().trim_end_matches('/'),
            escape(id, false)
        );
        url.set_path(&path);
        url.set_query(None);
        url
    }
}

fn escape(text: &str, path: bool) -> String {
    let mut out = String::new();
    const HEX: &[u8] = b"0123456789ABCDEF";
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric()
            || matches!(byte, b'-' | b'.' | b'_' | b'~')
            || (path && byte == b'/')
        {
            out.push(byte.into());
        } else {
            out.push('%');
            out.push(HEX[usize::from(byte >> 4)].into());
            out.push(HEX[usize::from(byte & 15)].into());
        }
    }
    out
}

fn sha(data: &[u8]) -> String {
    hex::encode(digest::digest(&digest::SHA256, data))
}
fn mac(key: &[u8], data: &str) -> hmac::Tag {
    hmac::sign(&hmac::Key::new(hmac::HMAC_SHA256, key), data.as_bytes())
}

fn signed_header(name: &str) -> bool {
    !matches!(
        name,
        "authorization"
            | "cache-control"
            | "connection"
            | "expect"
            | "from"
            | "keep-alive"
            | "max-forwards"
            | "pragma"
            | "referer"
            | "te"
            | "trailer"
            | "transfer-encoding"
            | "upgrade"
            | "user-agent"
            | "x-amzn-trace-id"
    ) && !name.starts_with("proxy-")
        && !name.starts_with("sec-")
}

pub(crate) fn set(headers: &mut HeaderMap, name: &'static str, text: &str) -> Result<(), String> {
    let mut value = HeaderValue::from_str(text).map_err(|e| e.to_string())?;
    if matches!(name, "authorization" | "x-amz-security-token") {
        value.set_sensitive(true);
    }
    headers.insert(name, value);
    Ok(())
}

pub(crate) fn sign(
    target: &Target,
    time: OffsetDateTime,
    url: &Url,
    headers: &mut HeaderMap,
    body: &str,
) -> Result<(), String> {
    let Authentication::Signed(keys, _) = &target.auth else {
        if let Authentication::Bearer(token) = &target.auth {
            set(headers, "authorization", &format!("Bearer {token}"))?;
        }
        return Ok(());
    };
    let date = time
        .to_offset(time::UtcOffset::UTC)
        .format(format_description!(
            "[year][month][day]T[hour][minute][second]Z"
        ))
        .map_err(|e| e.to_string())?;
    let day = date.get(..8).ok_or("Invalid AWS signing date")?;
    let payload = sha(body.as_bytes());
    set(headers, "x-amz-date", &date)?;
    set(headers, "x-amz-content-sha256", &payload)?;
    if let Some(token) = &keys.session_token {
        set(headers, "x-amz-security-token", token)?;
    }
    let mut canonical = BTreeMap::new();
    for (name, value) in headers.iter() {
        if signed_header(name.as_str()) {
            let value = value
                .to_str()
                .map_err(|e| e.to_string())?
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ");
            canonical.insert(name.as_str(), value);
        }
    }
    let signed = canonical.keys().copied().collect::<Vec<_>>().join(";");
    let path = format!(
        "/{}",
        url.path()
            .split('/')
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join("/")
    );
    let request = format!(
        "POST\n{}\n\n{}\n{signed}\n{payload}",
        escape(&path, true),
        canonical
            .iter()
            .map(|(k, v)| format!("{k}:{v}\n"))
            .collect::<String>()
    );
    let scope = format!("{day}/{}/bedrock/aws4_request", target.region);
    let string = format!(
        "AWS4-HMAC-SHA256\n{date}\n{scope}\n{}",
        sha(request.as_bytes())
    );
    let date_key = mac(format!("AWS4{}", keys.secret_access_key).as_bytes(), day);
    let region_key = mac(date_key.as_ref(), &target.region);
    let service_key = mac(region_key.as_ref(), "bedrock");
    let signing_key = mac(service_key.as_ref(), "aws4_request");
    let signature = hex::encode(mac(signing_key.as_ref(), &string));
    set(
        headers,
        "authorization",
        &format!(
            "AWS4-HMAC-SHA256 Credential={}/{scope}, SignedHeaders={signed}, Signature={signature}",
            keys.access_key_id
        ),
    )
}
