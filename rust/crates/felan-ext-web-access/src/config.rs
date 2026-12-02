use crate::{DEFINITIONS, js_trim};
use felan_extension::{
    Result,
    config::{ConfigDefinition, ConfigField, FieldType},
};
use serde_json::{Map, Value, json};
use std::{net::IpAddr, sync::Arc};
use url::Url;

pub(crate) fn definition() -> ConfigDefinition {
    let source = &DEFINITIONS["config"];
    let fields = source["fields"]
        .as_object()
        .unwrap()
        .iter()
        .map(|(name, spec)| {
            let kind = match spec["type"].as_str().unwrap() {
                "string" => FieldType::String,
                "json" => FieldType::Json,
                _ => unreachable!("unknown generated field type"),
            };
            let mut field = ConfigField::new(
                kind,
                spec["default"].clone(),
                spec["description"].as_str().unwrap(),
            );
            field.sensitive = spec["sensitive"] == true;
            if matches!(
                name.as_str(),
                "provider"
                    | "searchProvider"
                    | "searxngBaseUrl"
                    | "searxngHeaders"
                    | "pdf"
                    | "fetchContent"
                    | "ssrf"
            ) {
                let key = name.clone();
                field.validate = Some(Arc::new(move |v| validate(&key, v).err()));
            }
            (name.clone(), field)
        })
        .collect();
    ConfigDefinition {
        id: source["id"].as_str().unwrap().into(),
        title: source["title"].as_str().unwrap().into(),
        fields,
    }
}

pub(crate) fn settings(values: &Map<String, Value>) -> Value {
    let mut out = Map::new();
    if let Some(v) = values
        .get("searchProvider")
        .filter(|v| !v.is_null())
        .or_else(|| values.get("provider"))
    {
        out.insert("provider".into(), v.clone());
    }
    for key in [
        "openaiApiKey",
        "openaiSearchModel",
        "exaApiKey",
        "braveApiKey",
        "searxngBaseUrl",
        "searxngHeaders",
        "pdf",
        "fetchContent",
        "ssrf",
    ] {
        if let Some(v) = values.get(key) {
            out.insert(key.into(), v.clone());
        }
    }
    out.into()
}

pub(crate) fn selection(v: &Value, label: &str) -> Result<Value> {
    let named = |s: &str| matches!(s, "openai" | "exa" | "brave" | "searxng");
    if v.as_str()
        .is_some_and(|s| named(s) || matches!(s, "auto" | "all"))
    {
        return Ok(v.clone());
    }
    if let Some(list) = v
        .as_array()
        .filter(|l| (1..=4).contains(&l.len()) && l.iter().all(|i| i.as_str().is_some_and(named)))
    {
        let mut unique = Vec::new();
        for item in list {
            if !unique.contains(&item) {
                unique.push(item);
            }
        }
        return Ok(json!(unique));
    }
    Err(format!(
        "{label} must be auto, all, openai, exa, brave, searxng, or a non-empty array of up to four named providers"
    ))
}

fn object(v: &Value) -> Result<&Map<String, Value>> {
    v.as_object().ok_or_else(|| "must be an object".into())
}
fn check_keys(map: &Map<String, Value>, allowed: &[&str]) -> Result<()> {
    if let Some(k) = map.keys().find(|k| !allowed.contains(&k.as_str())) {
        return Err(format!("contains unknown field: {k}"));
    }
    Ok(())
}
fn check_arrays(map: &Map<String, Value>, allowed: &[&str]) -> Result<()> {
    for (k, v) in map {
        if !allowed.contains(&k.as_str()) {
            return Err(format!("contains unknown field: {k}"));
        }
        if !v.as_array().is_some_and(|a| a.iter().all(Value::is_string)) {
            return Err(format!("{k} must be an array of strings"));
        }
    }
    Ok(())
}
fn pdf_mb(v: &Value) -> Result<f64> {
    let map = object(v)?;
    check_keys(map, &["maxSizeMB"])?;
    map.get("maxSizeMB").map_or(Ok(20.), |v| {
        v.as_f64()
            .filter(|n| *n > 0. && *n <= 20.)
            .ok_or_else(|| "maxSizeMB must be a number greater than 0 and at most 20".into())
    })
}
pub(crate) fn pdf_maximum_bytes(config: &Value) -> Result<usize> {
    let mb = config
        .get("pdf")
        .map_or(Ok(20.), pdf_mb)
        .map_err(|e| format!("Invalid pdf configuration: {e}"))?;
    Ok((mb * 1024. * 1024.).floor() as usize)
}
pub(super) fn valid_header(name: &str, value: &str) -> bool {
    reqwest::header::HeaderName::from_bytes(name.as_bytes()).is_ok()
        && value.chars().all(|c| u32::from(c) <= 255)
        && !value
            .trim_matches([' ', '\t', '\n', '\r'])
            .contains(['\0', '\r', '\n'])
}
fn validate(name: &str, v: &Value) -> Result<()> {
    match name {
        "searchProvider" if v.is_null() => (),
        "searchProvider" | "provider" => {
            selection(v, "provider")?;
        }
        "searxngBaseUrl" => {
            let s = v.as_str().ok_or("must be a string")?;
            if !s.is_empty() {
                let u = Url::parse(s).map_err(|_| "must be an HTTP(S) URL")?;
                if !matches!(u.scheme(), "http" | "https")
                    || !u.username().is_empty()
                    || u.password().is_some()
                {
                    return Err("must be an HTTP(S) URL without credentials".into());
                }
            }
        }
        "searxngHeaders" => {
            for (name, value) in object(v)? {
                if !value.as_str().is_some_and(|text| valid_header(name, text)) {
                    return Err(format!("contains an invalid header: {name}"));
                }
            }
        }
        "pdf" => {
            pdf_mb(v)?;
        }
        "fetchContent" => {
            let map = object(v)?;
            check_keys(map, &["domainPolicy"])?;
            if let Some(policy) = map.get("domainPolicy") {
                let map = policy.as_object().ok_or("domainPolicy must be an object")?;
                check_arrays(map, &["allow", "deny"])?;
                for (key, values) in map {
                    for raw in values.as_array().unwrap().iter().filter_map(Value::as_str) {
                        let domain = js_trim(raw);
                        let domain = domain.strip_suffix('.').unwrap_or(domain);
                        if domain.is_empty()
                            || domain
                                .contains(|c: char| crate::js_space(c) || "\\/?:#@".contains(c))
                        {
                            return Err(format!("{key} contains an invalid hostname"));
                        }
                    }
                }
            }
        }
        "ssrf" => {
            let map = object(v)?;
            check_arrays(map, &["allowRanges"])?;
            if let Some(list) = map.get("allowRanges").and_then(Value::as_array) {
                for range in list.iter().filter_map(Value::as_str) {
                    let (ip, prefix) = range
                        .split_once('/')
                        .map_or((range, None), |(a, b)| (a, Some(b)));
                    if !ip.parse::<IpAddr>().is_ok_and(|addr| {
                        prefix.is_none_or(|p| {
                            p.bytes().all(|c| c.is_ascii_digit())
                                && p.parse::<u16>().is_ok_and(|n| {
                                    (1..=if addr.is_ipv4() { 32 } else { 128 }).contains(&n)
                                })
                        })
                    }) {
                        return Err(format!("allowRanges contains an invalid CIDR: {range}"));
                    }
                }
            }
        }
        _ => (),
    }
    Ok(())
}
