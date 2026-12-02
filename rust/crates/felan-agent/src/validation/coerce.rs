use super::{accepts, pattern_matches};
use felan_json::to_string;
use serde_json::{Value, json};
pub(super) fn kind(v: &Value) -> &'static str {
    match v {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Number(n) if n.as_f64().is_some_and(|x| x.fract() == 0.) => "integer",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}
fn as_number(v: &Value) -> Option<f64> {
    match v {
        Value::Null => Some(0.),
        Value::Bool(b) => Some(u8::from(*b) as f64),
        Value::Number(n) => n.as_f64(),
        Value::String(s) => {
            let t = s.trim();
            if t.is_empty() || s.eq_ignore_ascii_case("false") {
                Some(0.)
            } else if s.eq_ignore_ascii_case("true") {
                Some(1.)
            } else if let Some((digits, radix)) = [("0x", 16), ("0o", 8), ("0b", 2)]
                .into_iter()
                .find_map(|(p, r)| {
                    t.get(..2)
                        .filter(|s| s.eq_ignore_ascii_case(p))
                        .map(|_| (&t[2..], r))
                })
            {
                u64::from_str_radix(digits, radix).ok().map(|n| n as f64)
            } else {
                if let Some(digits) = s.strip_suffix('n') {
                    let n = digits.parse::<i64>().ok()?;
                    (n.to_string() == digits && n.unsigned_abs() <= 9_007_199_254_740_991)
                        .then_some(n as f64)
                } else {
                    t.parse::<f64>().ok().filter(|n| n.is_finite())
                }
            }
        }
        _ => None,
    }
}
fn scalar(ty: &str, v: &Value) -> Value {
    match ty {
        "string" if !v.is_object() && !v.is_array() && !v.is_string() => {
            Value::String(to_string(v))
        }
        "integer" | "number" => as_number(v)
            .map(|n| json!(if ty == "integer" { n.trunc() } else { n }))
            .unwrap_or_else(|| v.clone()),
        "boolean" => match v {
            Value::Null => false.into(),
            Value::String(s) if s.eq_ignore_ascii_case("false") || s == "0" => false.into(),
            Value::String(s) if s.eq_ignore_ascii_case("true") || s == "1" => true.into(),
            Value::Number(n) if n.as_f64() == Some(0.) => false.into(),
            Value::Number(n) if n.as_f64() == Some(1.) => true.into(),
            _ => v.clone(),
        },
        "null"
            if v == false
                || v.as_f64() == Some(0.)
                || v.as_str().is_some_and(|s| {
                    matches!(
                        s.to_ascii_lowercase().as_str(),
                        "undefined" | "null" | "" | "0"
                    )
                }) =>
        {
            Value::Null
        }
        _ => v.clone(),
    }
}
pub(super) fn convert(root: &Value, mut value: Value) -> Value {
    drop_nulls(root, &mut value);
    coerce(root, root, value, 0, &std::cell::Cell::new(0))
}
fn items(s: &Value, i: usize) -> Option<&Value> {
    s["prefixItems"]
        .get(i)
        .or_else(|| s["items"].get(i))
        .or_else(|| s.get("items").filter(|s| !s.is_array()))
}
fn drop_nulls(s: &Value, v: &mut Value) {
    if let Some(array) = v.as_array_mut() {
        for (i, x) in array.iter_mut().enumerate() {
            if let Some(sc) = items(s, i) {
                drop_nulls(sc, x);
            }
        }
    }
    if let Some(obj) = v.as_object_mut() {
        obj.retain(|k, x| {
            let declared = s["properties"].get(k);
            let mut matched = declared.is_some();
            if let Some(sc) = declared {
                if x.is_null()
                    && sc.get("$ref").is_none()
                    && !s["required"]
                        .as_array()
                        .is_some_and(|a| a.iter().any(|e| e == k))
                    && !accepts(sc, x)
                {
                    return false;
                }
                drop_nulls(sc, x);
            }
            for (pat, sc) in s["patternProperties"].as_object().into_iter().flatten() {
                if pattern_matches(pat, k) {
                    matched = true;
                    drop_nulls(sc, x);
                }
            }
            if !matched && let Some(sc) = s.get("additionalProperties") {
                drop_nulls(sc, x);
            }
            true
        });
    }
}
fn coerce(
    root: &Value,
    s: &Value,
    mut v: Value,
    depth: usize,
    visits: &std::cell::Cell<usize>,
) -> Value {
    if depth > 128 || visits.get() >= 100_000 {
        return v;
    }
    visits.set(visits.get() + 1);
    let next = |s: &Value, v: Value| coerce(root, s, v, depth + 1, visits);
    if let Some(target) = s["$ref"]
        .as_str()
        .and_then(|r| r.strip_prefix('#'))
        .and_then(|p| root.pointer(p))
    {
        return next(target, v);
    }
    if let Some(literals) = s
        .get("const")
        .map(std::slice::from_ref)
        .or_else(|| s["enum"].as_array().map(Vec::as_slice))
    {
        if literals.contains(&v) {
            return v;
        }
        for lit in literals {
            let k = kind(lit);
            let converted = scalar(if k == "integer" { "number" } else { k }, &v);
            if to_string(&converted) == to_string(lit) {
                return converted;
            }
        }
        return v;
    }
    if let Some(branches) = s["anyOf"].as_array().or_else(|| s["oneOf"].as_array())
        && !branches.iter().any(|b| accepts(b, &v))
    {
        for b in branches {
            let n = next(b, v.clone());
            if accepts(s, &n) {
                v = n;
                break;
            }
        }
    }
    for sub in s["allOf"].as_array().into_iter().flatten() {
        v = next(sub, v);
    }
    if let Some(types) = s["type"].as_array() {
        if !types
            .iter()
            .any(|t| t == kind(&v) || (t == "number" && v.is_number()))
        {
            for ty in types.iter().filter_map(Value::as_str) {
                let n = match ty {
                    "integer" | "number"
                        if v.is_boolean()
                            || v.is_null()
                            || v.as_str().is_some_and(|s| {
                                !s.trim().is_empty() && s.trim().parse::<f64>().is_ok()
                            }) =>
                    {
                        as_number(&v).map(|f| json!(f)).unwrap_or_else(|| v.clone())
                    }
                    "string" if v.is_null() => "".into(),
                    "string" if v.is_boolean() || v.is_number() => to_string(&v).into(),
                    "null" if v == "" || v == false || v.as_f64() == Some(0.) => Value::Null,
                    "boolean" if v == "true" || v.as_f64() == Some(1.) => true.into(),
                    "boolean" if v == "false" || v.as_f64() == Some(0.) || v.is_null() => {
                        false.into()
                    }
                    _ => v.clone(),
                };
                if kind(&n) == ty || (ty == "number" && n.is_number()) {
                    v = n;
                    break;
                }
            }
        }
    } else if let Some(ty) = s["type"].as_str() {
        v = scalar(ty, &v);
    }
    let tuple = s["prefixItems"]
        .as_array()
        .or_else(|| s["items"].as_array());
    if (s["type"] == "array" || (s.get("type").is_none() && s.get("items").is_some()))
        && !v.is_array()
        && tuple.is_none()
    {
        v = Value::Array(vec![v]);
    }
    if let Some(arr) = v.as_array_mut() {
        for (i, el) in arr.iter_mut().enumerate() {
            if let Some(sc) = tuple
                .and_then(|t| t.get(i))
                .or_else(|| s.get("items").filter(|s| !s.is_array()))
            {
                *el = next(sc, el.take());
            }
        }
    }
    if let Some(obj) = v.as_object_mut() {
        for (k, x) in obj.iter_mut() {
            let declared = s["properties"].get(k);
            let mut matched = declared.is_some();
            if let Some(sc) = declared {
                *x = next(sc, x.take());
            }
            for (pat, sc) in s["patternProperties"].as_object().into_iter().flatten() {
                if pattern_matches(pat, k) {
                    matched = true;
                    *x = next(sc, x.take());
                }
            }
            if !matched && let Some(sc) = s.get("additionalProperties").filter(|s| s.is_object()) {
                *x = next(sc, x.take());
            }
        }
    }
    v
}
