use crate::compat::{arr, s};
use serde_json::{Value, json};

fn allows_null(v: &Value) -> bool {
    v["type"] == "null"
        || arr(&v["type"]).contains(&json!("null"))
        || v.get("const") == Some(&Value::Null)
        || arr(&v["enum"]).contains(&Value::Null)
        || arr(&v["anyOf"]).iter().any(allows_null)
}
pub fn prepare_strict_schema(v: &mut Value, anthropic: bool) -> Result<(), String> {
    if !v.is_object() {
        return Err("boolean schemas are unsupported".into());
    }
    for k in [
        "$ref",
        "$defs",
        "definitions",
        "allOf",
        "oneOf",
        "patternProperties",
        "dependentSchemas",
        "dependencies",
        "unevaluatedProperties",
        "propertyNames",
        "contains",
        "prefixItems",
        "not",
        "if",
        "then",
        "else",
    ] {
        if v.get(k).is_some() {
            return Err(format!("{k} schemas are unsupported"));
        }
    }
    if anthropic {
        for (key, value) in v.as_object().into_iter().flatten() {
            let unsupported = match key.as_str() {
                "minimum" | "maximum" | "exclusiveMinimum" | "exclusiveMaximum" | "multipleOf"
                | "maxItems" | "uniqueItems" | "minContains" | "maxContains" | "minProperties"
                | "maxProperties" => true,
                "minItems" => value.as_f64() != Some(0.) && value.as_f64() != Some(1.),
                "format" => !matches!(
                    s(value),
                    "date-time"
                        | "time"
                        | "date"
                        | "duration"
                        | "email"
                        | "hostname"
                        | "uri"
                        | "ipv4"
                        | "ipv6"
                        | "uuid"
                ),
                _ => false,
            };
            if unsupported {
                return Err(format!(
                    "{key}: {} is unsupported",
                    felan_json::to_string(value)
                ));
            }
        }
    }
    if ["type", "anyOf", "enum"].iter().all(|k| v.get(k).is_none()) {
        return Err("schemas without a type are unsupported".into());
    }
    if let Some(any) = v.get_mut("anyOf") {
        let any = any
            .as_array_mut()
            .filter(|a| !a.is_empty())
            .ok_or("anyOf must contain at least one schema")?;
        for a in any {
            if matches!(s(&a["type"]), "object" | "array")
                || arr(&a["type"])
                    .iter()
                    .any(|t| t == "object" || t == "array")
                || a.get("properties").is_some()
                || a.get("items").is_some()
            {
                return Err("object and array unions are unsupported".into());
            }
            prepare_strict_schema(a, anthropic)?;
        }
    }
    if let Some(items) = v.get_mut("items") {
        if items.is_array() {
            return Err("tuple schemas are unsupported".into());
        }
        prepare_strict_schema(items, anthropic)?;
    }
    if v["type"] != "object" {
        return if v.get("properties").is_some() {
            Err("properties require type object".into())
        } else {
            Ok(())
        };
    }
    if v.get("additionalProperties").is_some_and(|p| p != false) {
        return Err("schema-valued or true additionalProperties is unsupported".into());
    }
    if v.get("properties").is_some_and(|v| !v.is_object()) {
        return Err("object properties must be a schema map".into());
    }
    let required = v.get("required").cloned().unwrap_or(json!([]));
    if !required.is_array() || arr(&required).iter().any(|v| !v.is_string()) {
        return Err("object required must be a string array".into());
    }
    if arr(&required)
        .iter()
        .any(|k| v["properties"].get(s(k)).is_none())
    {
        return Err("required contains an unknown property".into());
    }
    let mut names = vec![];
    if let Some(props) = v.get_mut("properties").and_then(Value::as_object_mut) {
        for (k, val) in props {
            prepare_strict_schema(val, anthropic)?;
            if !arr(&required).iter().any(|r| r == k) && !allows_null(val) {
                *val = json!({"anyOf":[val,{"type":"null"}]});
            }
            names.push(k.clone());
        }
    }
    v["required"] = json!(names);
    v["additionalProperties"] = json!(false);
    Ok(())
}
