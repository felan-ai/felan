use std::future::Future;
use std::io;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};

use reqwest::dns::{Addrs, Name, Resolve, Resolving};
use reqwest::header::{HeaderMap, LOCATION};
use reqwest::{Client, Method, Response, StatusCode};
use serde_json::Value;
use url::Url;

use crate::http::RequestSignal;

const MAX_REDIRECTS: usize = 5;

#[derive(Debug)]
pub struct SsrfSettings {
    allow_ranges: Vec<Cidr>,
    allow_domains: Vec<String>,
    deny_domains: Vec<String>,
}

pub fn ssrf_settings(config: &Value) -> Result<SsrfSettings, String> {
    let allow_ranges = string_array(config.pointer("/ssrf/allowRanges"), "ssrf.allowRanges")?
        .into_iter()
        .map(|range| {
            Cidr::parse(range).ok_or_else(|| format!("Invalid CIDR in ssrf.allowRanges: {range}"))
        })
        .collect::<Result<_, _>>()?;
    Ok(SsrfSettings {
        allow_ranges,
        allow_domains: domain_array(config, "allow")?,
        deny_domains: domain_array(config, "deny")?,
    })
}

pub fn endpoint_ssrf_settings(config: &Value) -> Result<SsrfSettings, String> {
    let mut settings = ssrf_settings(config)?;
    settings.allow_domains.clear();
    settings.deny_domains.clear();
    Ok(settings)
}

pub fn canonical_url_key(raw: &str) -> String {
    let Ok(mut url) = Url::parse(raw) else {
        return raw.to_owned();
    };
    if let Some(hostname) = url.host_str().map(str::to_lowercase) {
        let _ = url.set_host(Some(&hostname));
    }
    url.set_fragment(None);
    url.into()
}

pub async fn validate_remote_url(
    input: &str,
    settings: &SsrfSettings,
    signal: &RequestSignal<'_>,
) -> Result<Url, String> {
    let url = parse_url(input)?;
    resolve_remote_url(&url, settings, signal, system_lookup).await?;
    Ok(url)
}

#[derive(Debug)]
pub struct RemoteRequest {
    pub method: Method,
    pub headers: HeaderMap,
    pub body: Option<String>,
    pub allow_cross_origin_redirects: bool,
}

impl Default for RemoteRequest {
    fn default() -> Self {
        Self {
            method: Method::GET,
            headers: HeaderMap::new(),
            body: None,
            allow_cross_origin_redirects: true,
        }
    }
}

pub async fn fetch_remote_url(
    input: &str,
    request: RemoteRequest,
    settings: &SsrfSettings,
    signal: &RequestSignal<'_>,
) -> Result<Response, String> {
    fetch_with_lookup(input, request, settings, signal, system_lookup).await
}

async fn fetch_with_lookup<L>(
    input: &str,
    mut request: RemoteRequest,
    settings: &SsrfSettings,
    signal: &RequestSignal<'_>,
    lookup: impl Fn(String, u16) -> L,
) -> Result<Response, String>
where
    L: Future<Output = io::Result<Vec<SocketAddr>>> + Send,
{
    let mut url = parse_url(input)?;
    let mut addresses = resolve_remote_url(&url, settings, signal, &lookup).await?;
    // The client must derive authority and body framing from the validated URL and body.
    request.headers.remove(reqwest::header::HOST);
    request.headers.remove(reqwest::header::CONTENT_LENGTH);
    request.headers.remove(reqwest::header::TRANSFER_ENCODING);

    for redirects in 0..=MAX_REDIRECTS {
        let response = send(&url, addresses, &request, signal).await?;
        let status = response.status();
        if !matches!(status.as_u16(), 301 | 302 | 303 | 307 | 308) {
            return Ok(response);
        }
        let Some(location) = response
            .headers()
            .get(LOCATION)
            .filter(|value| !value.is_empty())
        else {
            return Ok(response);
        };
        if redirects == MAX_REDIRECTS {
            return Err(format!("Too many redirects fetching {url}"));
        }
        let location = location
            .as_bytes()
            .iter()
            .copied()
            .map(char::from)
            .collect::<String>();
        let next = url.join(&location).map_err(|_| "Invalid URL".to_owned())?;
        drop(response);

        addresses = resolve_remote_url(&next, settings, signal, &lookup).await?;
        if url.origin() != next.origin() {
            if !request.allow_cross_origin_redirects {
                return Err(format!(
                    "Cross-origin redirect blocked: {} to {}",
                    url.origin().ascii_serialization(),
                    next.origin().ascii_serialization(),
                ));
            }
            strip_credentials(&mut request.headers);
        }
        if status == StatusCode::SEE_OTHER
            || (matches!(status.as_u16(), 301 | 302) && request.method == Method::POST)
        {
            request.body = None;
            request.method = Method::GET;
        }
        url = next;
    }
    Err("Too many redirects".to_owned())
}

async fn send(
    url: &Url,
    addresses: Vec<SocketAddr>,
    request: &RemoteRequest,
    signal: &RequestSignal<'_>,
) -> Result<Response, String> {
    signal.check()?;
    let hostname = url.host_str().ok_or("URL must include a hostname")?;
    let request_error = || format!("Remote request failed for {hostname}");
    if matches!(request.method.as_str(), "CONNECT" | "TRACE" | "TRACK")
        || (matches!(request.method, Method::GET | Method::HEAD) && request.body.is_some())
    {
        return Err(request_error());
    }
    let client = Client::builder()
        .tls_backend_native()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .referer(false)
        .retry(reqwest::retry::never())
        .dns_resolver(PinnedDns {
            hostname: hostname.to_owned(),
            addresses,
        })
        .build()
        .map_err(|_| request_error())?;
    let mut request_url = url.clone();
    request_url.set_fragment(None);
    let mut builder = client
        .request(request.method.clone(), request_url)
        .headers(request.headers.clone());
    if let Some(body) = &request.body {
        builder = builder.body(body.clone());
    }
    signal
        .run(builder.send())
        .await?
        .map_err(|_| request_error())
}

fn parse_url(input: &str) -> Result<Url, String> {
    Url::parse(input).map_err(|_| "URL must be an absolute HTTP(S) URL".to_owned())
}

async fn resolve_remote_url<L>(
    url: &Url,
    settings: &SsrfSettings,
    signal: &RequestSignal<'_>,
    lookup: impl Fn(String, u16) -> L,
) -> Result<Vec<SocketAddr>, String>
where
    L: Future<Output = io::Result<Vec<SocketAddr>>> + Send,
{
    if !matches!(url.scheme(), "http" | "https") {
        return Err("Only HTTP and HTTPS URLs are supported".to_owned());
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err("URLs with embedded credentials are not supported".to_owned());
    }
    let hostname = normalize_hostname(url.host_str().unwrap_or_default());
    if hostname.is_empty() {
        return Err("URL must include a hostname".to_owned());
    }
    if matches_domains(&hostname, &settings.deny_domains) {
        return Err(format!(
            "Blocked hostname by fetch_content domain policy: {hostname}"
        ));
    }
    if !settings.allow_domains.is_empty() && !matches_domains(&hostname, &settings.allow_domains) {
        return Err(format!(
            "Hostname not allowed by fetch_content domain policy: {hostname}"
        ));
    }
    if hostname == "localhost" || hostname.ends_with(".localhost") {
        return Err(format!("Blocked internal hostname: {hostname}"));
    }

    let port = url
        .port_or_known_default()
        .ok_or("URL must include a port")?;
    let addresses = if let Ok(ip) = hostname.parse::<IpAddr>() {
        vec![SocketAddr::new(ip, port)]
    } else {
        signal
            .run(lookup(hostname.clone(), port))
            .await?
            .map_err(|error| format!("Failed to resolve {hostname}: {error}"))?
    };
    if addresses.is_empty() {
        return Err(format!(
            "Failed to resolve {hostname}: no addresses returned"
        ));
    }
    for addr in &addresses {
        if matches!(addr, SocketAddr::V6(v6) if v6.scope_id() != 0) {
            return Err(format!("Resolved invalid address for {hostname}"));
        }
        check_address(addr.ip(), &hostname, &settings.allow_ranges)?;
    }
    Ok(addresses)
}

async fn system_lookup(hostname: String, port: u16) -> io::Result<Vec<SocketAddr>> {
    Ok(tokio::net::lookup_host((hostname.as_str(), port))
        .await?
        .collect())
}

struct PinnedDns {
    hostname: String,
    addresses: Vec<SocketAddr>,
}

impl Resolve for PinnedDns {
    fn resolve(&self, name: Name) -> Resolving {
        let result = if name.as_str() != self.hostname {
            Err("Pinned DNS lookup hostname mismatch".into())
        } else if self.addresses.is_empty() {
            Err("Pinned DNS lookup has no matching address".into())
        } else {
            let addresses: Addrs = Box::new(self.addresses.clone().into_iter());
            Ok(addresses)
        };
        Box::pin(std::future::ready(result))
    }
}

fn strip_credentials(headers: &mut HeaderMap) {
    for name in [
        "authorization",
        "proxy-authorization",
        "cookie",
        "x-api-key",
        "x-subscription-token",
        "chatgpt-account-id",
    ] {
        headers.remove(name);
    }
    let cf_names = headers
        .keys()
        .filter(|name| name.as_str().starts_with("cf-access-"))
        .cloned()
        .collect::<Vec<_>>();
    for name in cf_names {
        headers.remove(name);
    }
}

fn matches_domains(hostname: &str, domains: &[String]) -> bool {
    domains.iter().any(|domain| {
        hostname == domain
            || hostname
                .strip_suffix(domain)
                .is_some_and(|prefix| prefix.ends_with('.'))
    })
}

fn domain_array(config: &Value, key: &str) -> Result<Vec<String>, String> {
    let pointer = format!("/fetchContent/domainPolicy/{key}");
    let label = format!("fetchContent.domainPolicy.{key}");
    string_array(config.pointer(&pointer), &label)?
        .into_iter()
        .map(|domain| {
            let domain = normalize_hostname(domain);
            if domain.is_empty() || domain.contains(|c| crate::js_space(c) || "\\/?:#@".contains(c))
            {
                Err(format!("{label} contains an invalid hostname"))
            } else {
                Ok(domain)
            }
        })
        .collect()
}

fn string_array<'a>(value: Option<&'a Value>, label: &str) -> Result<Vec<&'a str>, String> {
    let Some(value) = value else {
        return Ok(Vec::new());
    };
    let invalid = || format!("{label} must be an array of strings");
    value
        .as_array()
        .ok_or_else(invalid)?
        .iter()
        .map(|value| value.as_str().map(crate::js_trim).ok_or_else(invalid))
        .filter(|value| !matches!(value, Ok("")))
        .collect()
}

fn normalize_hostname(value: &str) -> String {
    let value = value.strip_prefix('[').unwrap_or(value);
    let value = value.strip_suffix(']').unwrap_or(value);
    value.strip_suffix('.').unwrap_or(value).to_lowercase()
}

#[derive(Clone, Copy, Debug)]
enum Cidr {
    V4(u32, u8),
    V6(u128, u8),
}

impl Cidr {
    fn parse(value: &str) -> Option<Self> {
        let (ip, prefix) = match value.rsplit_once('/') {
            Some((address, prefix)) => {
                if prefix.is_empty() || !prefix.bytes().all(|b| b.is_ascii_digit()) {
                    return None;
                }
                (address, Some(prefix.parse::<u8>().ok()?))
            }
            None => (value, None),
        };
        match (ip.parse::<IpAddr>().ok()?, prefix) {
            (IpAddr::V4(ip), None) => Some(Self::V4(ip.into(), 32)),
            (IpAddr::V6(ip), None) => Some(Self::V6(ip.into(), 128)),
            (IpAddr::V4(ip), Some(bits @ 1..=32)) => Some(Self::V4(ip.into(), bits)),
            (IpAddr::V6(ip), Some(bits @ 1..=128)) => Some(Self::V6(ip.into(), bits)),
            _ => None,
        }
    }

    fn matches(self, address: IpAddr) -> bool {
        match (self, address) {
            (Self::V4(network, bits), IpAddr::V4(ip)) => {
                u32::from(ip) >> (32 - bits) == network >> (32 - bits)
            }
            (Self::V6(network, bits), IpAddr::V6(ip)) => {
                u128::from(ip) >> (128 - bits) == network >> (128 - bits)
            }
            _ => false,
        }
    }
}

const BLOCKED_V4: [Cidr; 15] = [
    Cidr::V4(u32::from_be_bytes([0, 0, 0, 0]), 8),
    Cidr::V4(u32::from_be_bytes([10, 0, 0, 0]), 8),
    Cidr::V4(u32::from_be_bytes([100, 64, 0, 0]), 10),
    Cidr::V4(u32::from_be_bytes([127, 0, 0, 0]), 8),
    Cidr::V4(u32::from_be_bytes([169, 254, 0, 0]), 16),
    Cidr::V4(u32::from_be_bytes([172, 16, 0, 0]), 12),
    Cidr::V4(u32::from_be_bytes([192, 0, 0, 0]), 24),
    Cidr::V4(u32::from_be_bytes([192, 0, 2, 0]), 24),
    Cidr::V4(u32::from_be_bytes([192, 88, 99, 0]), 24),
    Cidr::V4(u32::from_be_bytes([192, 168, 0, 0]), 16),
    Cidr::V4(u32::from_be_bytes([198, 18, 0, 0]), 15),
    Cidr::V4(u32::from_be_bytes([198, 51, 100, 0]), 24),
    Cidr::V4(u32::from_be_bytes([203, 0, 113, 0]), 24),
    Cidr::V4(u32::from_be_bytes([224, 0, 0, 0]), 4),
    Cidr::V4(u32::from_be_bytes([240, 0, 0, 0]), 4),
];

fn check_address(ip: IpAddr, hostname: &str, allowed: &[Cidr]) -> Result<(), String> {
    if allowed.iter().any(|rule| rule.matches(ip)) {
        return Ok(());
    }
    let blocked = match ip {
        IpAddr::V4(_) => BLOCKED_V4.iter().any(|rule| rule.matches(ip)),
        IpAddr::V6(v6) => {
            let segments = v6.segments();
            let embedded = match segments {
                [0, 0, 0, 0, 0, 0xffff, hi, lo]
                | [0x64, 0xff9b, 0, 0, 0, 0, hi, lo]
                | [0x2002, hi, lo, ..] => {
                    Some(Ipv4Addr::from((u32::from(hi) << 16) | u32::from(lo)))
                }
                _ => None,
            };
            if let Some(v4) = embedded {
                return check_address(v4.into(), hostname, allowed);
            }
            let [a, b, ..] = segments;
            a & 0xe000 != 0x2000
                || (a == 0x2001 && (b < 0x0200 || b == 0x0db8))
                || (a == 0x3fff && b < 0x1000)
        }
    };
    if blocked {
        Err(format!("Blocked internal address for {hostname}: {ip}"))
    } else {
        Ok(())
    }
}

#[cfg(test)]
#[path = "../tests/network/replay.rs"]
mod tests;
