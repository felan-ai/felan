use crate::{Error, Result};
use reqwest::{ClientBuilder, Proxy, Url};
use serde_json::Value;
use std::{path::Path, sync::Arc, time::Duration};

const DEFAULT_IDLE_MS: u64 = 300_000;

pub(crate) fn read_settings(agent: &Path) -> Value {
    std::fs::read_to_string(agent.join("settings.json"))
        .ok()
        .and_then(|s| felan_json::parse(&s).ok())
        .unwrap_or_default()
}

fn http_url(value: &str) -> Option<Url> {
    Url::parse(value)
        .ok()
        .filter(|url| matches!(url.scheme(), "http" | "https") && url.has_host())
}

pub(crate) fn proxy_setting(value: Option<&Value>) -> Result<Option<&str>> {
    let Some(value) = value else { return Ok(None) };
    if let Some(proxy) = value.as_str().map(felan_engine::prompt::trim) {
        if proxy.is_empty() {
            return Ok(None);
        }
        if !proxy.bytes().any(|b| b <= b' ' || b == 127) && http_url(proxy).is_some() {
            return Ok(Some(proxy));
        }
    }
    Err(Error::new(
        "unavailable",
        "settings.json.httpProxy must be an HTTP(S) URL; ignoring it.",
    ))
}

pub(crate) fn parse_timeout(value: &Value) -> Option<u64> {
    let number = if let Some(value) = value.as_str().map(felan_engine::prompt::trim) {
        if value.eq_ignore_ascii_case("disabled") {
            return Some(0);
        }
        match value.as_bytes() {
            [b'0', radix @ (b'x' | b'X' | b'b' | b'B' | b'o' | b'O'), ..] => {
                let base = match radix.to_ascii_lowercase() {
                    b'x' => 16,
                    b'b' => 2,
                    _ => 8,
                };
                if value.len() == 2 {
                    return None;
                }
                value[2..].chars().try_fold(0_f64, |n, digit| {
                    Some(n * f64::from(base) + f64::from(digit.to_digit(base)?))
                })?
            }
            _ => value.parse().ok()?,
        }
    } else {
        value.as_f64()?
    };
    (number.is_finite() && number >= 0.0).then_some(number as u64)
}

fn idle_setting(value: Option<&Value>) -> Result<u64> {
    value.map_or(Ok(DEFAULT_IDLE_MS), |value| {
        parse_timeout(value).ok_or_else(|| {
            Error::new(
                "unavailable",
                "settings.json.httpIdleTimeoutMs is invalid; using the default.",
            )
        })
    })
}

#[derive(Clone)]
pub struct HttpSettings {
    proxy: Option<String>,
    idle_ms: u64,
    proxies: Arc<Proxies>,
    warnings: Vec<String>,
}

impl HttpSettings {
    pub fn load(agent: &Path) -> Self {
        Self::new(&read_settings(agent), |key| std::env::var(key).ok())
    }

    fn new(settings: &Value, env: impl Fn(&str) -> Option<String>) -> Self {
        let mut warnings = Vec::new();
        let proxy = proxy_setting(settings.get("httpProxy"))
            .unwrap_or_else(|error| {
                warnings.push(error.message);
                None
            })
            .map(str::to_owned);
        let idle_ms = idle_setting(settings.get("httpIdleTimeoutMs")).unwrap_or_else(|error| {
            warnings.push(error.message);
            DEFAULT_IDLE_MS
        });
        let get = |lower, upper| env(lower).or_else(|| env(upper));
        let configured_proxy = |lower, upper| {
            let proxy = get(lower, upper).or_else(|| proxy.clone())?;
            http_url(&proxy)
        };
        let http = configured_proxy("http_proxy", "HTTP_PROXY");
        let https = configured_proxy("https_proxy", "HTTPS_PROXY").or_else(|| http.clone());
        let bypass = get("no_proxy", "NO_PROXY")
            .unwrap_or_default()
            .split(|c: char| c == ',' || c.is_whitespace())
            .filter(|entry| !entry.is_empty())
            .map(Bypass::parse)
            .collect();
        Self {
            proxy,
            idle_ms,
            proxies: Arc::new(Proxies {
                http,
                https,
                bypass,
            }),
            warnings,
        }
    }

    pub fn configure(&self, mut builder: ClientBuilder) -> ClientBuilder {
        builder = builder.no_proxy();
        if self.idle_ms > 0 {
            builder = builder.read_timeout(Duration::from_millis(self.idle_ms));
        }
        if self.proxies.http.is_some() || self.proxies.https.is_some() {
            let proxies = self.proxies.clone();
            builder = builder.proxy(Proxy::custom(move |url| proxies.select(url).cloned()));
        }
        builder
    }

    pub(crate) fn check(&self, current: &Value) -> Result<Vec<String>> {
        let proxy = proxy_setting(current.get("httpProxy"));
        let idle = idle_setting(current.get("httpIdleTimeoutMs"));
        if proxy
            .as_ref()
            .is_ok_and(|value| *value != self.proxy.as_deref())
        {
            return Err(Error::new(
                "unavailable",
                "HTTP proxy configuration changed; restart the daemon to apply it",
            ));
        }
        if idle.as_ref().is_ok_and(|value| *value != self.idle_ms) {
            return Err(Error::new(
                "unavailable",
                "HTTP idle timeout configuration changed; restart the daemon to apply it",
            ));
        }
        Ok(self
            .warnings
            .iter()
            .cloned()
            .chain(
                [proxy.err(), idle.err()]
                    .into_iter()
                    .flatten()
                    .map(|error| error.message),
            )
            .collect())
    }
}

struct Proxies {
    http: Option<Url>,
    https: Option<Url>,
    bypass: Vec<Bypass>,
}

impl Proxies {
    fn select(&self, url: &Url) -> Option<&Url> {
        let host = url.host_str()?.trim_matches(['[', ']']);
        let host = host
            .strip_suffix('.')
            .filter(|s| !s.is_empty())
            .unwrap_or(host);
        let port = u64::from(url.port_or_known_default()?);
        if self.bypass.iter().any(|entry| entry.matches(host, port)) {
            return None;
        }
        match url.scheme() {
            "http" => self.http.as_ref(),
            "https" => self.https.as_ref(),
            _ => None,
        }
    }
}

struct Bypass {
    host: String,
    port: u64,
    wildcard: bool,
}

impl Bypass {
    fn parse(entry: &str) -> Self {
        let (host, port) = match entry.rsplit_once(':') {
            Some((host, port))
                if !host.contains(':') || (host.starts_with('[') && host.ends_with(']')) =>
            {
                port.parse().ok().map_or((entry, 0), |port| (host, port))
            }
            _ => (entry, 0),
        };
        let host = host.trim_matches(['[', ']']);
        let host = host
            .strip_prefix("*.")
            .or_else(|| host.strip_prefix('.'))
            .unwrap_or(host);
        Self {
            host: host
                .strip_suffix('.')
                .filter(|s| !s.is_empty())
                .unwrap_or(host)
                .to_ascii_lowercase(),
            port,
            wildcard: entry.starts_with('*'),
        }
    }

    fn matches(&self, host: &str, port: u64) -> bool {
        (self.port == 0 || self.port == port)
            && (self.host == "*"
                || (!self.wildcard && self.host == host)
                || host
                    .strip_suffix(&self.host)
                    .is_some_and(|prefix| prefix.ends_with('.')))
    }
}

#[cfg(test)]
mod tests;
