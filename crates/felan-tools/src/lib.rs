//! Felan's runtime-backed Pi coding tools, excluding the extension-owned shell tool.
mod diff;
mod edit;
mod files;
mod images;
mod listings;
mod queue;
mod read;

pub use images::normalize_prompt_images;

use async_trait::async_trait;
use felan_agent::{AgentTool, AgentToolResult, ToolUpdate};
use felan_json::number_to_string as js_num;
use felan_models::{CancellationToken, Model, Tool};
use felan_runtime::AgentRuntime;
use serde_json::{Value, json};
use std::sync::{Arc, LazyLock};

type Runtime = Arc<dyn AgentRuntime>;
type Outcome = Result<AgentToolResult, String>;
const MAX_BYTES: usize = 51200;
const MAX_SAFE: usize = 9007199254740991;

pub struct CodingToolDefinition {
    pub declaration: Tool,
    pub output_schema: Option<Value>,
    pub prompt_snippet: String,
    pub prompt_guidelines: Vec<String>,
}

pub fn definitions() -> &'static [CodingToolDefinition] {
    static DEFINITIONS: LazyLock<Vec<CodingToolDefinition>> = LazyLock::new(|| {
        let source = felan_json::parse(include_str!("definitions.json"))
            .expect("generated tool definitions");
        source
            .as_array()
            .unwrap()
            .iter()
            .map(|d| CodingToolDefinition {
                declaration: serde_json::from_value(d.clone()).unwrap(),
                output_schema: d.get("outputSchema").cloned(),
                prompt_snippet: d["promptSnippet"].as_str().unwrap().to_owned(),
                prompt_guidelines: d["promptGuidelines"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|s| s.as_str().unwrap().to_owned())
                    .collect(),
            })
            .collect()
    });
    &DEFINITIONS
}

pub fn create_runtime_coding_tools(runtime: Runtime) -> Vec<Arc<dyn AgentTool>> {
    create_runtime_coding_tools_with_model(runtime, None)
}

pub fn create_runtime_coding_tools_with_model(
    runtime: Runtime,
    model: Option<Arc<Model>>,
) -> Vec<Arc<dyn AgentTool>> {
    definitions()
        .iter()
        .map(|definition| {
            Arc::new(CodingTool {
                runtime: runtime.clone(),
                definition,
                model: model.clone(),
            }) as Arc<dyn AgentTool>
        })
        .collect()
}

struct CodingTool {
    runtime: Runtime,
    definition: &'static CodingToolDefinition,
    model: Option<Arc<Model>>,
}
#[async_trait]
impl AgentTool for CodingTool {
    fn declaration(&self) -> &Tool {
        &self.definition.declaration
    }
    fn output_schema(&self) -> Option<&Value> {
        self.definition.output_schema.as_ref()
    }
    fn prepare_arguments(&self, args: Value) -> Result<Value, String> {
        Ok(if self.label() == "edit" {
            edit::prepare(args)
        } else {
            args
        })
    }
    async fn execute(
        &self,
        _: &str,
        args: Value,
        signal: &CancellationToken,
        _: &ToolUpdate<'_>,
    ) -> Outcome {
        let rt = &*self.runtime;
        match self.label() {
            "write" | "edit" => {
                let editing = self.label() == "edit";
                if editing && args["edits"].as_array().is_none_or(Vec::is_empty) {
                    return Err(
                        "Edit tool input is invalid. edits must contain at least one replacement."
                            .into(),
                    );
                }
                let path = files::resolve(rt.cwd(), string(&args, "path")?)?;
                let rt = self.runtime.clone();
                let signal = signal.clone();
                queue::run(path.clone(), async move {
                    aborted(&signal)?;
                    if editing {
                        return edit::execute(&*rt, &args, &path, &signal).await;
                    }
                    rt.mkdir(path.parent().unwrap_or(&path), true)
                        .await
                        .map_err(err)?;
                    aborted(&signal)?;
                    rt.write_file(
                        &path,
                        string(&args, "content")?.as_bytes(),
                        &Default::default(),
                    )
                    .await
                    .map_err(err)?;
                    aborted(&signal)?;
                    Ok(text(
                        format!("Successfully wrote to {}", string(&args, "path")?),
                        None,
                    ))
                })
                .await
            }
            "grep" => listings::grep(rt, &args, signal).await,
            "ls" => {
                let limit = listings::ls_limit(&args)?;
                interruptible(signal, listings::ls(rt, &args, limit, signal)).await
            }
            "find" => interruptible(signal, listings::find(rt, &args, signal)).await,
            "read" => interruptible(signal, read::execute(rt, &args, self.model.as_deref())).await,
            _ => unreachable!("unknown generated tool"),
        }
    }
}
async fn interruptible(
    signal: &CancellationToken,
    operation: impl Future<Output = Outcome>,
) -> Outcome {
    tokio::select! {
        biased;
        _ = signal.cancelled() => Err("Operation aborted".into()),
        result = operation => result,
    }
}
fn aborted(signal: &CancellationToken) -> Result<(), String> {
    if signal.is_cancelled() {
        Err("Operation aborted".into())
    } else {
        Ok(())
    }
}
fn string<'a>(v: &'a Value, key: &str) -> Result<&'a str, String> {
    v[key]
        .as_str()
        .ok_or_else(|| format!("Expected string for {key}"))
}
fn err(e: impl ToString) -> String {
    e.to_string()
}
fn text(s: impl Into<String>, details: Option<Value>) -> AgentToolResult {
    let mut result = AgentToolResult::new();
    result.insert("content".into(), json!([{"type":"text","text":s.into()}]));
    if let Some(d) = details {
        result.insert("details".into(), d);
    }
    result
}
fn slice_index(value: f64, len: usize) -> usize {
    let i = value.trunc();
    if i < 0.0 {
        (len as f64 + i).max(0.0) as usize
    } else {
        (i as usize).min(len)
    }
}
