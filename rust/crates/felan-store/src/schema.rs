use crate::{Result, invalid, string};
use regex::Regex;
use serde_json::{Map, Value};
use std::{collections::HashMap, sync::LazyLock};

static ROWS: LazyLock<Value> = LazyLock::new(|| {
    felan_json::parse(include_str!("schema/rows.json")).expect("built-in control schemas")
});
static INTERACTIONS: LazyLock<Value> = LazyLock::new(|| {
    felan_json::parse(include_str!(
        "../../../contract/protocol-v1/schema/InteractionSchema.json"
    ))
    .expect("built-in interaction schema")
});
static CATALOG: LazyLock<Value> = LazyLock::new(|| {
    felan_json::parse(include_str!("../../../contract/protocol-v1/constants.json"))
        .expect("built-in operation catalog")
});
pub(crate) fn durable(op: &Value) -> bool {
    CATALOG["OPERATION_CATALOG"][string(op)]["storage"] == "durable"
}
static PATTERNS: LazyLock<HashMap<String, Regex>> = LazyLock::new(|| {
    fn collect(v: &Value, out: &mut HashMap<String, Regex>) {
        match v {
            Value::Array(a) => a.iter().for_each(|c| collect(c, out)),
            Value::Object(o) => {
                for (k, v) in o {
                    if k == "pattern" {
                        let p = string(v);
                        out.entry(p.to_owned())
                            .or_insert_with(|| Regex::new(p).expect("control schema pattern"));
                    }
                    if k == "patternProperties"
                        && let Some(o) = v.as_object()
                    {
                        for p in o.keys() {
                            out.entry(p.clone()).or_insert_with(|| {
                                Regex::new(p).expect("control schema property pattern")
                            });
                        }
                    }
                    collect(v, out)
                }
            }
            _ => (),
        }
    }
    let mut out = HashMap::new();
    collect(&ROWS, &mut out);
    collect(&INTERACTIONS, &mut out);
    out
});
pub(crate) fn check_json(v: &Value, depth: usize) -> Result<()> {
    if depth > 32 {
        return Err(invalid("JSON nesting limit exceeded"));
    }
    match v {
        Value::Array(a) => {
            for c in a {
                check_json(c, depth + 1)?;
            }
        }
        Value::Object(o) => {
            for (k, c) in o {
                if k == "__proto__" {
                    return Err(invalid("Unsafe JSON property"));
                }
                check_json(c, depth + 1)?;
            }
        }
        _ => (),
    }
    Ok(())
}
pub(crate) fn parse_row(table: &str, v: &Value) -> Result<Value> {
    check_json(v, 0)?;
    let mut result = normalize(
        if table == "interactions" {
            &INTERACTIONS
        } else {
            &ROWS[table]
        },
        v,
    )?;
    felan_json::order_keys(&mut result);
    Ok(result)
}
fn size_ok(n: usize, s: &Value, min: &str, max: &str) -> bool {
    s[min].as_u64().is_none_or(|m| n as u64 >= m) && s[max].as_u64().is_none_or(|m| n as u64 <= m)
}
fn normalize(s: &Value, v: &Value) -> Result<Value> {
    let err = || invalid("Schema validation failed");
    if s.get("const")
        .is_some_and(|x| x != v && !(x.is_number() && x.as_f64() == v.as_f64()))
        || s["enum"].as_array().is_some_and(|x| !x.contains(v))
    {
        return Err(err());
    }
    if let Some(max) = s["x-maxEncodedBytes"].as_u64()
        && felan_json::to_string(v).len() as u64 > max
    {
        return Err(invalid("Encoded field limit exceeded"));
    }
    if let Some(branches) = s["anyOf"].as_array() {
        return branches
            .iter()
            .find_map(|s| normalize(s, v).ok())
            .ok_or_else(err);
    }
    match s["type"].as_str() {
        Some("string") => {
            let text = v.as_str().ok_or_else(err)?;
            if !size_ok(text.encode_utf16().count(), s, "minLength", "maxLength")
                || s["pattern"]
                    .as_str()
                    .is_some_and(|p| !PATTERNS[p].is_match(text))
            {
                return Err(err());
            }
            if s["x-maxBytes"]
                .as_u64()
                .is_some_and(|n| text.len() as u64 > n)
            {
                return Err(invalid("UTF-8 field limit exceeded"));
            }
        }
        Some("integer" | "number") => {
            let n = v.as_f64().ok_or_else(err)?;
            if (s["type"] == "integer" && n.fract() != 0.)
                || s["minimum"].as_f64().is_some_and(|m| n < m)
                || s["maximum"].as_f64().is_some_and(|m| n > m)
            {
                return Err(err());
            }
        }
        Some("boolean") if !v.is_boolean() => return Err(err()),
        Some("null") if !v.is_null() => return Err(err()),
        Some("array") => {
            let a = v.as_array().ok_or_else(err)?;
            if !size_ok(a.len(), s, "minItems", "maxItems")
                || (s["uniqueItems"] == true
                    && a.iter().enumerate().any(|(i, x)| a[..i].contains(x)))
            {
                return Err(err());
            }
            return Ok(Value::Array(
                a.iter()
                    .map(|x| normalize(&s["items"], x))
                    .collect::<Result<_>>()?,
            ));
        }
        Some("object") => {
            let o = v.as_object().ok_or_else(err)?;
            if s["required"]
                .as_array()
                .is_some_and(|a| a.iter().any(|k| !o.contains_key(string(k))))
            {
                return Err(err());
            }
            let mut out = Map::new();
            for (k, v) in o {
                let child = s["patternProperties"]
                    .as_object()
                    .and_then(|p| {
                        p.iter()
                            .find(|(pat, _)| PATTERNS[*pat].is_match(k))
                            .map(|(_, s)| s)
                    })
                    .or_else(|| s["properties"].get(k));
                if let Some(c) = child {
                    out.insert(k.clone(), normalize(c, v)?);
                } else if s["additionalProperties"].is_object() {
                    out.insert(k.clone(), normalize(&s["additionalProperties"], v)?);
                } else if s["additionalProperties"] == true {
                    out.insert(k.clone(), v.clone());
                } else if s["additionalProperties"] == false {
                    return Err(err());
                }
            }
            return Ok(Value::Object(out));
        }
        _ => (),
    }
    Ok(v.clone())
}
