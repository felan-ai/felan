use crate::{
    config, js_trim,
    providers::{ProviderName, ProviderSelection, Recency, SearchOptions},
    ssrf::canonical_url_key,
};
use felan_extension::Result;
use serde_json::Value;
use std::collections::HashSet;
use url::Url;

fn unique<'a>(
    values: impl IntoIterator<Item = &'a Value>,
    normalize: impl Fn(&str) -> Result<String>,
    key: impl Fn(&str) -> String,
    invalid: &str,
) -> Result<Vec<String>> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for item in values {
        let value = normalize(item.as_str().ok_or(invalid)?)?;
        if seen.insert(key(&value)) {
            out.push(value);
        }
    }
    Ok(out)
}
fn integer(v: Option<&Value>, default: usize, max: usize, label: &str) -> Result<usize> {
    match v {
        None => Ok(default),
        Some(v) => v
            .as_f64()
            .filter(|n| n.fract() == 0. && *n >= 1. && *n <= max as f64)
            .map(|n| n as usize)
            .ok_or_else(|| format!("{label} must be an integer between 1 and {max}")),
    }
}
fn parse_selection(v: &Value, label: &str) -> Result<ProviderSelection> {
    let value = config::selection(v, label)?;
    Ok(match value.as_str() {
        Some("auto") => ProviderSelection::Auto,
        Some("all") => ProviderSelection::All,
        Some(_) => ProviderSelection::One(serde_json::from_value::<ProviderName>(value).unwrap()),
        None => ProviderSelection::Many(serde_json::from_value(value).unwrap()),
    })
}
pub(super) fn search(
    args: &Value,
    settings: &Value,
) -> Result<(Vec<String>, ProviderSelection, SearchOptions)> {
    let list = match (args.get("query"), args.get("queries")) {
        (Some(query), None) => {
            if !query.is_string() {
                return Err("query must be a string".into());
            }
            std::slice::from_ref(query)
        }
        (None, Some(queries)) => queries
            .as_array()
            .filter(|a| a.iter().all(Value::is_string))
            .ok_or("queries must be an array of strings")?
            .as_slice(),
        _ => return Err("Provide exactly one of query or queries".into()),
    };
    if !(1..=4).contains(&list.len()) {
        return Err("queries must contain between one and 4 queries".into());
    }
    let queries = unique(
        list,
        |s| {
            let v = js_trim(s);
            if v.is_empty() || v.encode_utf16().count() > 500 {
                return Err(
                    "queries must contain non-empty strings of at most 500 characters".into(),
                );
            }
            Ok(v.into())
        },
        str::to_lowercase,
        "query must be a string",
    )?;
    let selection = match args.get("provider") {
        Some(v) => parse_selection(v, "provider")?,
        None => match settings.get("provider") {
            Some(v) => parse_selection(v, "configured provider")?,
            None => ProviderSelection::Auto,
        },
    };
    let num_results = integer(
        args.get("numResults").filter(|v| !v.is_null()),
        5,
        10,
        "numResults",
    )?;
    let domain_filter = match args.get("domainFilter") {
        None => vec![],
        Some(v) => {
            let a = v
                .as_array()
                .filter(|a| a.len() <= 20)
                .ok_or("domainFilter must contain at most 20 domains")?;
            let err = "domainFilter entries must be non-empty strings of at most 253 characters";
            unique(
                a,
                |s| {
                    if s.encode_utf16().count() > 253 || js_trim(s).is_empty() {
                        Err(err.into())
                    } else {
                        Ok(js_trim(s).into())
                    }
                },
                str::to_owned,
                err,
            )?
        }
    };
    let recency = match args["recencyFilter"].as_str() {
        Some("day") => Some(Recency::Day),
        Some("week") => Some(Recency::Week),
        Some("month") => Some(Recency::Month),
        Some("year") => Some(Recency::Year),
        _ => None,
    };
    Ok((
        queries,
        selection,
        SearchOptions {
            num_results,
            domain_filter,
            recency,
        },
    ))
}
pub(super) struct Fetch {
    pub urls: Vec<String>,
    pub queries: Vec<String>,
    pub limit: usize,
    pub ignore_llms_txt: bool,
}
pub(super) fn fetch(args: &Value) -> Result<Fetch> {
    let urls = args["urls"]
        .as_array()
        .filter(|a| (1..=5).contains(&a.len()))
        .ok_or("urls must contain between one and five URLs")?;
    let terms = args["findText"]
        .as_array()
        .filter(|a| (1..=10).contains(&a.len()))
        .ok_or("findText must contain between one and ten terms")?;
    let limit = integer(args.get("limit"), 3000, 4000, "limit")?;
    let ignore_llms_txt = args.get("ignoreLlmsTxt").map_or(Ok(false), |v| {
        v.as_bool().ok_or("ignoreLlmsTxt must be a boolean")
    })?;
    let urls = unique(
        urls,
        |s| {
            let s = js_trim(s);
            if s.is_empty() {
                return Err("urls must contain only non-empty URLs".into());
            }
            let u = Url::parse(s).map_err(|_| "URL must be an absolute HTTP(S) URL")?;
            if !matches!(u.scheme(), "http" | "https") {
                return Err("Only HTTP and HTTPS URLs are supported".into());
            }
            if !u.username().is_empty() || u.password().is_some() {
                return Err("URLs with embedded credentials are not supported".into());
            }
            Ok(s.into())
        },
        canonical_url_key,
        "urls must contain only non-empty URLs",
    )?;
    let queries = unique(
        terms,
        |s| {
            let q = js_trim(s);
            if q.is_empty() {
                Err("findText must contain only non-empty terms".into())
            } else {
                Ok(q.into())
            }
        },
        str::to_lowercase,
        "findText must contain only non-empty terms",
    )?;
    Ok(Fetch {
        urls,
        queries,
        limit,
        ignore_llms_txt,
    })
}
