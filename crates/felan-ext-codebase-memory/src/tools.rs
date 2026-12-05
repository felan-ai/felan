use crate::{
    catalog::{self, DEFINITIONS},
    services::{IndexResult, Services, auto_index_rejection_error},
};
use async_trait::async_trait;
use felan_agent::{AgentTool, AgentToolResult, CancellationToken, ToolUpdate};
use felan_extension::{Registration, Result, ToolMetadata};
use felan_models::Tool;
use serde_json::{Value, json};
use std::sync::Arc;

struct MemoryTool {
    services: Arc<Services>,
    mode: &'static str,
    declaration: Tool,
}
pub(crate) fn register_tools(
    reg: &Registration,
    services: Arc<Services>,
    mode: &'static str,
) -> Result<()> {
    for t in DEFINITIONS[mode]["tools"]
        .as_array()
        .expect("validated tool mode")
    {
        let declaration = serde_json::from_value(t.clone()).map_err(|e| e.to_string())?;
        let meta = ToolMetadata {
            prompt_snippet: t["promptSnippet"].as_str().map(str::to_owned),
            ..Default::default()
        };
        reg.register_tool(
            Arc::new(MemoryTool {
                services: services.clone(),
                mode,
                declaration,
            }),
            meta,
        )?;
    }
    Ok(())
}
fn spread(val: Value) -> Value {
    match val {
        Value::Object(_) => val,
        Value::Array(a) => Value::Object(
            a.into_iter()
                .enumerate()
                .map(|(i, v)| (i.to_string(), v))
                .collect(),
        ),
        Value::String(s) => Value::Object(
            s.encode_utf16()
                .enumerate()
                .map(|(i, c)| (i.to_string(), Value::String(String::from_utf16_lossy(&[c]))))
                .collect(),
        ),
        _ => json!({}),
    }
}
fn index_data(result: IndexResult, curated: bool) -> Value {
    match result {
        IndexResult::Skipped(reason) => json!({"status":"skipped","reason":reason}),
        IndexResult::Indexed(data) if curated => json!({"status":"indexed","data":data}),
        IndexResult::Indexed(data) => data,
    }
}
impl MemoryTool {
    async fn dispatch(
        &self,
        name: &str,
        mut args: Value,
        signal: CancellationToken,
    ) -> Result<Value> {
        catalog::validate(name, &args)?;
        if signal.is_cancelled() {
            return Err("This operation was aborted".into());
        }
        if name == "index_repository" {
            let path = args["repo_path"].as_str();
            if path.is_some_and(|p| {
                p.trim_matches(crate::auto_index_paths::js_whitespace)
                    .is_empty()
            }) {
                return Err("Codebase Memory repo_path must not be blank".into());
            }
            return Ok(index_data(
                self.services.index_repository(signal, path).await?,
                false,
            ));
        }
        if name != "list_projects" {
            if let Some(reason) = self
                .services
                .auto_index_rejection_reason(signal.clone())
                .await?
            {
                return Ok(auto_index_rejection_error(&reason));
            }
            let project = self.services.project(signal.clone()).await?;
            if args.get("project").is_some_and(|p| p != project.as_str()) {
                return Err("Codebase Memory queries must use the active project; omit project to select it automatically".into());
            }
            args["project"] = Value::String(project);
        }
        self.services.call(name, args, signal).await
    }
    async fn run(&self, mut input: Value, signal: CancellationToken) -> Result<Value> {
        let name = self.declaration.name.as_str();
        if self.mode == "direct" {
            return self.dispatch(name, input, signal).await;
        }
        if name == "codebase_memory" {
            let args = if input["arguments"].is_null() {
                json!({})
            } else {
                input["arguments"].take()
            };
            let command = input["command"].as_str().unwrap_or("undefined");
            if self.mode == "proxy" {
                return self.dispatch(command, args, signal).await;
            }
            let allowed = &self.declaration.parameters["properties"]["command"]["anyOf"];
            if !allowed
                .as_array()
                .unwrap()
                .iter()
                .any(|e| e["const"] == command)
            {
                return Err(format!("Unsupported Codebase Memory command: {command}"));
            }
            if command == "index_repository" {
                return Ok(index_data(
                    self.services
                        .index_repository(signal, args["repo_path"].as_str())
                        .await?,
                    true,
                ));
            }
            if let Some(reason) = self
                .services
                .auto_index_rejection_reason(signal.clone())
                .await?
            {
                return Ok(auto_index_rejection_error(&reason));
            }
            let mut args = spread(args);
            args["project"] = Value::String(self.services.project(signal.clone()).await?);
            return self.services.call(command, args, signal).await;
        }
        match name {
            "read_symbol" => self.services.read_symbol(&input, signal).await,
            "search_and_read_symbols" => {
                self.services.search_and_read_symbols(&input, signal).await
            }
            "search_code" => {
                if let Some(reason) = self
                    .services
                    .auto_index_rejection_reason(signal.clone())
                    .await?
                {
                    return Ok(auto_index_rejection_error(&reason));
                }
                let mut args = spread(input);
                args["project"] = Value::String(self.services.project(signal.clone()).await?);
                args["format"] = json!("json");
                self.services.call(name, args, signal).await
            }
            _ => Err(format!("Unsupported Codebase Memory tool: {name}")),
        }
    }
}
#[async_trait]
impl AgentTool for MemoryTool {
    fn declaration(&self) -> &Tool {
        &self.declaration
    }
    async fn execute(
        &self,
        _: &str,
        args: Value,
        signal: &CancellationToken,
        _: &ToolUpdate<'_>,
    ) -> Result<AgentToolResult> {
        let data = self.run(args, signal.clone()).await?;
        let text = data
            .as_str()
            .map(str::to_owned)
            .unwrap_or_else(|| felan_json::to_string_pretty(&data));
        Ok(
            json!({"content":[{"type":"text","text":text}],"details":{"data":data}})
                .as_object()
                .unwrap()
                .clone(),
        )
    }
}
