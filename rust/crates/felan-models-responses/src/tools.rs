use crate::history::{arr, s};
use serde_json::{Value, json};
fn allows_null(v: &Value) -> bool {
    v["type"] == "null"
        || arr(&v["type"]).contains(&json!("null"))
        || v.get("const") == Some(&Value::Null)
        || arr(&v["enum"]).contains(&Value::Null)
        || arr(&v["anyOf"]).iter().any(allows_null)
}
fn strict(v: &mut Value) -> Result<(), String> {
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
            strict(a)?;
        }
    }
    if let Some(items) = v.get_mut("items") {
        if items.is_array() {
            return Err("tuple schemas are unsupported".into());
        }
        strict(items)?;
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
            strict(val)?;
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
pub(crate) fn grammar_property(t: &Value, c: &Value) -> Result<Option<String>, String> {
    let config = &t["constrainedSampling"];
    if c["supportsOpenAIGrammarTools"] != true || config["type"] != "grammar" {
        return Ok(None);
    }
    let sc = &t["parameters"];
    let k = &sc["required"][0];
    let error = if ["openai_lark", "openai_regex"]
        .iter()
        .all(|k| s(&config["variants"][k]).trim().is_empty())
    {
        Some("no supported grammar variant was provided".into())
    } else if sc["type"] != "object" {
        Some("grammar constrained sampling requires an object parameter schema".into())
    } else if arr(&sc["required"]).len() != 1 || !k.is_string() {
        Some("grammar constrained sampling requires exactly one required string property".into())
    } else if sc["properties"][s(k)].is_null() {
        Some(format!(
            "grammar constrained sampling requires a properties entry for {}",
            s(k)
        ))
    } else if sc["properties"][s(k)]["type"] != "string" {
        Some(format!(
            "grammar constrained sampling property {} must have type string",
            s(k)
        ))
    } else {
        None
    };
    if let Some(msg) = error {
        Err(format!(
            "Tool \"{}\" cannot use grammar constrained sampling: {msg}.",
            s(&t["name"])
        ))
    } else {
        Ok(Some(s(k).into()))
    }
}
pub(crate) fn convert_tools(
    tools: &[Value],
    c: &Value,
    codex: bool,
    deferred: bool,
) -> Result<Vec<Value>, String> {
    tools
        .iter()
        .map(|t| convert_tool(t, c, codex, deferred))
        .collect()
}
fn convert_tool(t: &Value, c: &Value, codex: bool, deferred: bool) -> Result<Value, String> {
    let config = &t["constrainedSampling"];
    if grammar_property(t, c)?.is_some() {
        let variants = &config["variants"];
        let (syntax, key) = if s(&variants["openai_lark"]).trim().is_empty() {
            ("regex", "openai_regex")
        } else {
            ("lark", "openai_lark")
        };
        let mut v = json!({"type":"custom","name":t["name"],"description":t["description"],"format":{"type":"grammar","syntax":syntax,"definition":variants[key]}});
        if deferred {
            v["defer_loading"] = true.into();
        }
        return Ok(v);
    }
    let mut params = t["parameters"].clone();
    let supported = c["supportsStrictMode"] == true;
    let mut strict_mode = false;
    if config["type"] == "json_schema" {
        let mut candidate = params.clone();
        let schema = if supported {
            strict(&mut candidate).and_then(|_| {
                if candidate["type"] == "object" {
                    Ok(candidate)
                } else {
                    Err("root schema must have type object".into())
                }
            })
        } else {
            Err("strict tools are unsupported".into())
        };
        match schema {
            Ok(v) => {
                strict_mode = true;
                params = v;
            }
            Err(e) if config["strict"] == "require" => {
                return Err(format!(
                    "Tool \"{}\" requires JSON-schema constrained sampling, but {e}.",
                    s(&t["name"])
                ));
            }
            Err(_) => {}
        }
    }
    let mut desc = json!({"type":"function","name":t["name"],"description":t["description"],"parameters":params});
    if deferred {
        desc["defer_loading"] = true.into();
    }
    if supported {
        desc["strict"] = if !strict_mode && codex {
            Value::Null
        } else {
            json!(strict_mode)
        };
    }
    Ok(desc)
}
