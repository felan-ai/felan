use crate::history::{arr, s};
use felan_models::schema::prepare_strict_schema;
use serde_json::{Value, json};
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
            prepare_strict_schema(&mut candidate, false).and_then(|_| {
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
