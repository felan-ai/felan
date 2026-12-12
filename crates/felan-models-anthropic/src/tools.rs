use crate::history::s;
use felan_models::schema::prepare_strict_schema;
use serde_json::{Value, json};
pub(crate) fn tool_name(name: &str, claude_code_tool_names: bool) -> &str {
    if claude_code_tool_names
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
    pub claude_code_tool_names: bool,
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
                    prepare_strict_schema(&mut candidate, true).and_then(|_| {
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
            let mut definition = json!({"name":tool_name(s(&t["name"]),self.claude_code_tool_names),"description":t["description"]});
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
