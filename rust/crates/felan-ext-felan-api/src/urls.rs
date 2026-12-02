use crate::trim;
use felan_extension::services::ApiQueryValue;
use indexmap::IndexMap;
use url::Url;

pub(crate) fn base(input: &str, docs: bool) -> Result<Url, String> {
    let name = if docs {
        "Felan documentation"
    } else {
        "Felan API"
    };
    let mut url = Url::parse(input)
        .map_err(|_| format!("{name} base URL must be an absolute HTTP(S) URL"))?;
    if !matches!(url.scheme(), "http" | "https")
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some_and(|s| !s.is_empty())
        || url.fragment().is_some_and(|s| !s.is_empty())
    {
        return Err(format!(
            "{name} base URL must be an HTTP(S) URL without credentials, query, or fragment"
        ));
    }
    let path = url.path().trim_end_matches('/');
    let path = if docs || path.ends_with("/api/v1") {
        format!("{path}/")
    } else {
        format!("{path}/api/v1/")
    };
    url.set_path(&path);
    Ok(url)
}

pub(crate) fn safe_path(path: Option<&str>) -> String {
    path.and_then(|s| s.split(['?', '#']).next())
        .map(trim)
        .filter(|s| !s.is_empty())
        .map(|s| {
            let mut units = 0;
            s.chars()
                .take_while(|c| {
                    units += c.len_utf16();
                    units <= 256
                })
                .collect()
        })
        .unwrap_or_else(|| "[invalid path]".into())
}
fn has_scheme(s: &str) -> bool {
    s.split_once(':').is_some_and(|(scheme, _)| {
        scheme
            .as_bytes()
            .first()
            .is_some_and(u8::is_ascii_alphabetic)
            && scheme
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'.' | b'-'))
    })
}
fn validate_segment(s: &str) -> Result<(), &'static str> {
    const ENCODING: &str = "Felan API path contains invalid encoding.";
    if !s.contains('%') && s != "." && s != ".." {
        return Ok(());
    }
    let mut bytes = s.bytes();
    let mut decoded = Vec::with_capacity(s.len());
    while let Some(b) = bytes.next() {
        if b == b'%' {
            let mut digit = || {
                bytes
                    .next()
                    .and_then(|b| char::from(b).to_digit(16))
                    .ok_or(ENCODING)
            };
            decoded.push((digit()? * 16 + digit()?) as u8);
        } else {
            decoded.push(b);
        }
    }
    let decoded = std::str::from_utf8(&decoded).map_err(|_| ENCODING)?;
    if matches!(decoded, "." | "..") || decoded.contains(['/', '\\']) {
        return Err("Felan API path cannot traverse outside /api/v1.");
    }
    Ok(())
}
pub(crate) fn api_url(
    base: &Url,
    path: Option<&str>,
    query: IndexMap<String, ApiQueryValue>,
) -> Result<Url, &'static str> {
    let path = trim(path.ok_or("Felan API path must be a relative API path.")?);
    if path.is_empty()
        || path.encode_utf16().count() > 2048
        || path.starts_with("//")
        || path.contains(['\\', '?', '#'])
        || has_scheme(path)
        || path.bytes().any(|b| b.is_ascii_control())
    {
        return Err("Felan API path must be relative to /api/v1 without a query or fragment.");
    }
    let relative = path.strip_prefix('/').unwrap_or(path);
    for segment in relative.split('/') {
        validate_segment(segment)?;
    }
    let mut url = base
        .join(relative)
        .map_err(|_| "Felan API request is invalid.")?;
    if url.origin() != base.origin()
        || !url.path().starts_with(base.path())
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return Err("Felan API path cannot traverse outside /api/v1.");
    }
    if query.len() > 100 {
        return Err("Felan API query supports at most 100 entries.");
    }
    if !query.is_empty() {
        let mut pairs = url.query_pairs_mut();
        let mut sorted: Vec<_> = query.into_iter().collect();
        sorted.sort_by_key(|(name, _)| {
            name.parse::<u32>()
                .ok()
                .filter(|n| n.to_string() == *name)
                .unwrap_or(u32::MAX)
        });
        for (k, v) in sorted {
            if k.is_empty()
                || k.encode_utf16().count() > 128
                || k.bytes().any(|b| b.is_ascii_control())
            {
                return Err("Felan API query contains an invalid name.");
            }
            let s = match v {
                ApiQueryValue::String(s) if s.encode_utf16().count() <= 4096 => s,
                ApiQueryValue::Bool(b) => b.to_string(),
                ApiQueryValue::Number(n) => felan_json::to_string(&n.into()),
                _ => {
                    return Err(
                        "Felan API query values must be bounded strings, finite numbers, or booleans.",
                    );
                }
            };
            pairs.append_pair(&k, &s);
        }
    }
    Ok(url)
}

pub(crate) fn docs_url(base: &Url, path: Option<&str>) -> Result<Url, &'static str> {
    const INVALID: &str = "Documentation path is invalid.";
    let path = trim(path.unwrap_or(""));
    if path.is_empty() {
        return base.join("llms.txt").map_err(|_| INVALID);
    }
    let path = path.trim_matches('/');
    let path = path.strip_prefix("docs/").unwrap_or(path);
    let path = match path.rsplit_once('.') {
        Some((stem, ext)) if ext.eq_ignore_ascii_case("md") => stem,
        _ => path,
    };
    let alnum = |c: char| c.is_ascii_alphanumeric() || matches!(c, 'ſ' | 'K');
    if !path.split('/').all(|segment| {
        let mut chars = segment.chars();
        chars.next().is_some_and(alnum) && chars.all(|c| alnum(c) || matches!(c, '.' | '_' | '-'))
    }) {
        return Err(INVALID);
    }
    base.join(&format!("{path}.md")).map_err(|_| INVALID)
}
