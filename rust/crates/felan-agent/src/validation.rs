mod coerce;
use crate::AgentToolCall;
use coerce::kind;
use felan_json::{to_string, to_string_pretty};
use serde_json::{Value, json};

struct Offline;
impl jsonschema::Retrieve for Offline {
    fn retrieve(
        &self,
        _: &jsonschema::Uri<String>,
    ) -> Result<Value, Box<dyn std::error::Error + Send + Sync>> {
        Err("external schema retrieval is disabled".into())
    }
}
fn pattern_matches(pattern: &str, key: &str) -> bool {
    accepts(&json!({"pattern":pattern}), &json!(key))
}
fn contains_pointer_missing(root: &Value, r: &str) -> bool {
    r.strip_prefix("#/").is_some() && root.pointer(&r[1..]).is_none()
}
fn replace_missing(root: &Value, s: &mut Value) {
    if s["$ref"]
        .as_str()
        .is_some_and(|r| contains_pointer_missing(root, r))
    {
        *s = Value::Bool(false);
        return;
    }
    if let Some(obj) = s.as_object_mut() {
        for (k, child) in obj.iter_mut() {
            match k.as_str() {
                "$defs" | "definitions" | "properties" | "patternProperties"
                | "dependentSchemas" => {
                    if let Some(map) = child.as_object_mut() {
                        for item in map.values_mut() {
                            replace_missing(root, item);
                        }
                    }
                }
                "allOf" | "anyOf" | "oneOf" | "prefixItems" => {
                    if let Some(arr) = child.as_array_mut() {
                        for item in arr {
                            replace_missing(root, item);
                        }
                    }
                }
                "items"
                | "additionalItems"
                | "additionalProperties"
                | "not"
                | "if"
                | "then"
                | "else"
                | "contains"
                | "unevaluatedItems"
                | "unevaluatedProperties"
                | "propertyNames" => replace_missing(root, child),
                _ => {}
            }
        }
    }
}
fn validator(schema: &Value) -> Result<jsonschema::Validator, String> {
    jsonschema::options()
        .with_retriever(Offline)
        .should_validate_formats(true)
        .build(schema)
        .map_err(|e| e.to_string())
}
fn accepts(schema: &Value, v: &Value) -> bool {
    validator(schema).is_ok_and(|s| s.is_valid(v))
}
fn path(prefix: &str, key: &str) -> String {
    if prefix.is_empty() {
        key.to_owned()
    } else {
        format!("{prefix}.{key}")
    }
}
fn explain(root: &Value, s: &Value, v: &Value, p: &str, errors: &mut Vec<String>, depth: usize) {
    if depth > 128 {
        return;
    }
    if accepts(s, v) {
        return;
    }
    let location = if p.is_empty() { "root" } else { p };
    let note =
        |errors: &mut Vec<String>, msg: String| errors.push(format!("  - {location}: {msg}"));
    let start = errors.len();
    if let Some(r) = s["$ref"].as_str() {
        if let Some(target) = r.strip_prefix('#').and_then(|p| root.pointer(p)) {
            explain(root, target, v, p, errors, depth + 1);
        } else {
            note(errors, format!("unresolved reference {r}"));
        }
        return;
    }
    if s == false {
        note(errors, "no value is allowed here".into());
        return;
    }

    if let Some(t) = s.get("type")
        && !accepts(&json!({"type":t}), v)
    {
        let types = t.as_str().map(str::to_owned).unwrap_or_else(|| {
            t.as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .collect::<Vec<_>>()
                .join(" or ")
        });
        note(errors, format!("expected {types}, got {}", kind(v)));
        return;
    }
    if let Some(allowed) = s.get("enum")
        && !accepts(&json!({"enum":allowed}), v)
    {
        let list = allowed.as_array().filter(|a| a.len() > 20).map_or_else(
            || to_string(allowed),
            |a| {
                format!(
                    "{}, ... and {} more]",
                    to_string(&json!(&a[..20])).trim_end_matches(']'),
                    a.len() - 20
                )
            },
        );
        note(errors, format!("expected one of {list}"));
    }
    if let Some(c) = s.get("const")
        && !accepts(&json!({"const":c}), v)
    {
        note(errors, format!("expected {}", to_string(c)));
    }
    for (key, before, after) in [
        ("minLength", "expected at least ", " characters"),
        ("maxLength", "expected at most ", " characters"),
        ("pattern", "expected to match ", ""),
        ("format", "expected format ", ""),
        ("minimum", "expected >= ", ""),
        ("maximum", "expected <= ", ""),
        ("exclusiveMinimum", "expected > ", ""),
        ("exclusiveMaximum", "expected < ", ""),
        ("multipleOf", "expected a multiple of ", ""),
    ] {
        if let Some(n) = s.get(key)
            && !accepts(&json!({(key):n}), v)
        {
            let text = n
                .as_str()
                .map(str::to_owned)
                .unwrap_or_else(|| to_string(n));
            note(errors, format!("{before}{text}{after}"));
        }
    }
    if let Some(obj) = v.as_object() {
        for k in s["required"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
        {
            if !obj.contains_key(k) {
                errors.push(format!("  - {}: missing", path(p, k)));
            }
        }
        for (k, sc) in s["properties"].as_object().into_iter().flatten() {
            if let Some(x) = obj.get(k) {
                explain(root, sc, x, &path(p, k), errors, depth + 1);
            }
        }
        for (k, x) in obj {
            let mut matched = s["properties"].get(k).is_some();
            for (pat, sc) in s["patternProperties"].as_object().into_iter().flatten() {
                if pattern_matches(pat, k) {
                    matched = true;
                    explain(root, sc, x, &path(p, k), errors, depth + 1);
                }
            }
            if !matched && let Some(sc) = s.get("additionalProperties") {
                if sc == false {
                    errors.push(format!("  - {}: unknown field", path(p, k)));
                } else {
                    explain(root, sc, x, &path(p, k), errors, depth + 1);
                }
            }
        }
    }
    if let Some(items) = v.as_array() {
        for (i, x) in items.iter().enumerate() {
            if let Some(sc) = s["prefixItems"]
                .get(i)
                .or_else(|| s["items"].get(i))
                .or_else(|| s.get("items").filter(|s| !s.is_array()))
            {
                explain(root, sc, x, &path(p, &i.to_string()), errors, depth + 1);
            }
        }
    }
    for (key, before, after) in [
        ("minProperties", "expected at least ", " properties"),
        ("maxProperties", "expected at most ", " properties"),
        ("minItems", "expected at least ", " items"),
        ("maxItems", "expected at most ", " items"),
    ] {
        if let Some(n) = s.get(key)
            && !accepts(&json!({(key):n}), v)
        {
            note(errors, format!("{before}{n}{after}"));
        }
    }
    for sub in s["allOf"].as_array().into_iter().flatten() {
        explain(root, sub, v, p, errors, depth + 1);
    }
    for key in ["anyOf", "oneOf"] {
        if let Some(branches) = s[key].as_array() {
            let count = branches.iter().filter(|b| accepts(b, v)).count();
            if count > 1 && key == "oneOf" {
                note(errors, "matches more than one alternative".into());
            } else if count == 0 {
                explain_union(root, branches, v, p, errors, depth + 1);
            }
        }
    }
    if errors.len() == start {
        let msg = validator(s)
            .ok()
            .and_then(|valid| valid.validate(v).err().map(|e| e.to_string()))
            .unwrap_or_else(|| "invalid".into());
        note(errors, msg);
    }
}
fn explain_union(
    root: &Value,
    branches: &[Value],
    v: &Value,
    p: &str,
    errors: &mut Vec<String>,
    depth: usize,
) {
    let resolved: Vec<_> = branches
        .iter()
        .map(|b| {
            b["$ref"]
                .as_str()
                .and_then(|r| r.strip_prefix('#'))
                .and_then(|p| root.pointer(p))
                .unwrap_or(b)
        })
        .collect();
    if v.is_object()
        && let Some(first) = resolved.first().and_then(|s| s["properties"].as_object())
    {
        for k in first.keys() {
            let tags: Option<Vec<_>> = resolved
                .iter()
                .map(|b| {
                    b["properties"][k]
                        .get("const")
                        .filter(|v| !v.is_object() && !v.is_array())
                })
                .collect();
            if let Some(tags) = tags
                && tags.iter().enumerate().all(|(i, t)| !tags[..i].contains(t))
            {
                if let Some(i) = tags.iter().position(|t| Some(*t) == v.get(k)) {
                    explain(root, resolved[i], v, p, errors, depth);
                } else {
                    errors.push(format!(
                        "  - {}: expected one of {}",
                        path(p, k),
                        to_string(&json!(tags))
                    ));
                }
                return;
            }
        }
    }
    let mut best = None;
    for b in resolved {
        let mut issues = Vec::new();
        explain(root, b, v, p, &mut issues, depth);
        if let Some(first) = issues.first() {
            let score = (
                b["properties"]
                    .as_object()
                    .into_iter()
                    .flat_map(|m| m.keys())
                    .filter(|k| v.get(*k).is_some())
                    .count(),
                first
                    .split_once(": ")
                    .map_or(0, |(s, _)| s.encode_utf16().count()),
            );
            if best.as_ref().is_none_or(|(prev, _)| score > *prev) {
                best = Some((score, issues));
            }
        }
    }
    if let Some((_, issues)) = best {
        errors.extend(issues);
    }
}
pub(crate) fn validate(schema: &Value, call: &AgentToolCall, args: Value) -> Result<Value, String> {
    if let Some(e) = call.arguments_error.as_deref().filter(|s| !s.is_empty()) {
        return Err(format!("Invalid arguments for tool \"{}\": {e}", call.name));
    }
    let mut checked_schema = schema.clone();
    replace_missing(schema, &mut checked_schema);
    let compiled = validator(&checked_schema)?;
    let value = coerce::convert(schema, args.clone());
    if compiled.is_valid(&value) {
        return Ok(value);
    }
    let mut errors = Vec::new();
    explain(schema, schema, &value, "", &mut errors, 0);
    Err(format!(
        "Validation failed for tool \"{}\":\n{}\n\nReceived arguments:\n{}",
        call.name,
        errors.join("\n"),
        to_string_pretty(&args)
    ))
}
