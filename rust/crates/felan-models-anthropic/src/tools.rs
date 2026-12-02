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
pub(crate) fn tool_name(name: &str, oauth: bool) -> &str {
    if oauth
        && let Some(s) = [
            "Read",
            "Write",
            "Edit",
            "Bash",
            "Grep",
            "Glob",
            "AskUserQuestion",
            "EnterPlanMode",
            "ExitPlanMode",
            "KillShell",
            "NotebookEdit",
            "Skill",
            "Task",
            "TaskOutput",
            "TodoWrite",
            "WebFetch",
            "WebSearch",
        ]
        .into_iter()
        .find(|t| t.eq_ignore_ascii_case(name))
    {
        s
    } else {
        name
    }
}
pub(crate) struct ToolBuilder {
    pub oauth: bool,
    pub eager: bool,
    pub strict: bool,
    pub disable_preferred: bool,
    pub preferred: bool,
}
impl ToolBuilder {
    pub fn convert(
        &mut self,
        tools: &[Value],
        cache: Option<&Value>,
    ) -> Result<Vec<Value>, String> {
        let mut out = vec![];
        for (i, t) in tools.iter().enumerate() {
            let config = &t["constrainedSampling"];
            let pref = config["strict"] == "prefer";
            let mut schema = t["parameters"].clone();
            let mut is_strict = false;
            if config["type"] == "json_schema" && !(pref && self.disable_preferred) {
                let mut candidate = schema.clone();
                let check = if self.strict && !candidate.is_object() {
                    Err("root schema must have type object".into())
                } else if self.strict {
                    strict(&mut candidate).and_then(|_| {
                        if candidate["type"] == "object" {
                            Ok(())
                        } else {
                            Err("root schema must have type object".into())
                        }
                    })
                } else {
                    Err("strict tools are unsupported".into())
                };
                match check {
                    Ok(()) => {
                        is_strict = true;
                        self.preferred |= pref;
                        schema = candidate;
                    }
                    Err(e) if config["strict"] == "require" => {
                        return Err(format!(
                            "Tool \"{}\" requires JSON-schema constrained sampling, but {e}.",
                            s(&t["name"])
                        ));
                    }
                    _ => {}
                }
            }
            let mut input = if is_strict { schema.clone() } else { json!({}) };
            input["type"] = "object".into();
            input["properties"] = schema
                .get("properties")
                .cloned()
                .unwrap_or_else(|| json!({}));
            input["required"] = schema.get("required").cloned().unwrap_or_else(|| json!([]));
            for k in ["additionalProperties", "$schema", "$defs", "definitions"] {
                if let Some(v) = schema.get(k) {
                    input[k] = v.clone()
                }
            }
            let mut definition =
                json!({"name":tool_name(s(&t["name"]),self.oauth),"description":t["description"]});
            if self.eager {
                definition["eager_input_streaming"] = true.into();
            }
            if is_strict {
                definition["strict"] = true.into();
            }
            definition["input_schema"] = input;
            if i + 1 == tools.len()
                && let Some(cache) = cache
            {
                definition["cache_control"] = cache.clone();
            }
            out.push(definition);
        }
        Ok(out)
    }
}
