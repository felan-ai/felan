use async_trait::async_trait;
use felan_agent::{AgentTool, AgentToolResult, CancellationToken, ToolUpdate};
use felan_extension::{RegisteredTool, Runner, ToolMetadata};
use felan_models::{Model, Tool};
use felan_runtime::{AgentRuntime, ExecOptions, ShellOptions};
use indexmap::{IndexMap, IndexSet};
use serde_json::{Value, json};
use std::sync::Arc;

struct Shell {
    rt: Arc<dyn AgentRuntime>,
    tool: Tool,
    output_schema: Value,
}
#[async_trait]
impl AgentTool for Shell {
    fn declaration(&self) -> &Tool {
        &self.tool
    }
    fn output_schema(&self) -> Option<&Value> {
        Some(&self.output_schema)
    }
    async fn execute(
        &self,
        _: &str,
        args: Value,
        signal: &CancellationToken,
        _: &ToolUpdate<'_>,
    ) -> Result<AgentToolResult, String> {
        let secs = args["timeout"].as_f64();
        let result = self
            .rt
            .shell(
                args["command"].as_str().ok_or("Expected a command")?,
                &ShellOptions {
                    exec: ExecOptions {
                        timeout: secs.map(|s| (s * 1000.) as u64),
                        signal: Some(signal.clone()),
                        max_output_bytes: Some(51200),
                        ..Default::default()
                    },
                    ..Default::default()
                },
            )
            .await
            .map_err(|e| e.to_string())?;
        if result.killed {
            return Err(if signal.is_cancelled() {
                "Command aborted".into()
            } else {
                format!(
                    "Command timed out after {} seconds",
                    secs.map(felan_json::number_to_string)
                        .unwrap_or("undefined".into())
                )
            });
        }
        let mut s = [result.stdout, result.stderr]
            .into_iter()
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join("\n");
        if s.is_empty() {
            s = "(no output)".into();
        }
        let truncated = result.truncated == Some(true);
        if truncated {
            s.push_str("\n\n[Output truncated at 51200 bytes]");
        }
        if result.code != 0 {
            return Err(format!("{s}\n\nCommand exited with code {}", result.code));
        }
        let mut out = AgentToolResult::new();
        out.insert("content".into(), json!([{"type":"text","text":s}]));
        if truncated {
            out.insert(
                "details".into(),
                json!({"outputTruncated":true,"maxOutputBytes":51200}),
            );
        }
        Ok(out)
    }
}
pub fn registry(
    rt: Arc<dyn AgentRuntime>,
    model: Model,
    runner: &Runner,
    custom: &[RegisteredTool],
) -> IndexMap<String, RegisteredTool> {
    registry_with_runtime(rt, model, runner, custom).0
}
pub(crate) fn registry_with_runtime(
    rt: Arc<dyn AgentRuntime>,
    model: Model,
    runner: &Runner,
    custom: &[RegisteredTool],
) -> (IndexMap<String, RegisteredTool>, IndexSet<String>) {
    let mut map = runner.tools();
    let mut runtime = IndexSet::new();
    let bash = felan_json::parse(include_str!("bash.json")).expect("generated bash definition");
    let shell: Arc<dyn AgentTool> = Arc::new(Shell {
        rt: rt.clone(),
        tool: serde_json::from_value(bash.clone()).expect("generated bash declaration"),
        output_schema: bash["outputSchema"].clone(),
    });
    let mut tools = felan_tools::create_runtime_coding_tools_with_model(rt, Some(Arc::new(model)));
    tools.insert(1, shell);
    for t in tools {
        let name = t.declaration().name.clone();
        let meta = if name == "bash" {
            ToolMetadata {
                prompt_snippet: bash["promptSnippet"].as_str().map(str::to_owned),
                prompt_guidelines: vec![bash["promptGuidelines"][0].as_str().unwrap().into()],
                ..Default::default()
            }
        } else {
            let d = felan_tools::definitions()
                .iter()
                .find(|d| d.declaration.name == name)
                .expect("known coding tool");
            ToolMetadata {
                prompt_snippet: Some(d.prompt_snippet.clone()),
                prompt_guidelines: d.prompt_guidelines.clone(),
                ..Default::default()
            }
        };
        map.entry(name.clone()).or_insert_with(|| {
            runtime.insert(name);
            RegisteredTool {
                source: "<inline:@felan-ai/agent-core/runtime-tools>".into(),
                tool: t,
                metadata: meta,
            }
        });
    }
    for t in custom {
        let name = &t.tool.declaration().name;
        runtime.shift_remove(name);
        map.insert(name.clone(), t.clone());
    }
    (map, runtime)
}

pub(crate) struct DeclaredTool {
    definition: Tool,
    inner: Arc<dyn AgentTool>,
}
#[async_trait]
impl AgentTool for DeclaredTool {
    fn declaration(&self) -> &Tool {
        &self.definition
    }
    fn implementation_ptr(&self) -> *const () {
        self.inner.implementation_ptr()
    }
    fn label(&self) -> &str {
        self.inner.label()
    }
    fn execution_mode(&self) -> Option<felan_agent::ToolExecutionMode> {
        self.inner.execution_mode()
    }
    fn replay(&self) -> Option<felan_agent::ReplayPolicy> {
        self.inner.replay()
    }
    fn output_schema(&self) -> Option<&Value> {
        self.inner.output_schema()
    }
    fn prepare_arguments(&self, v: Value) -> Result<Value, String> {
        self.inner.prepare_arguments(v)
    }
    async fn execute(
        &self,
        id: &str,
        args: Value,
        signal: &CancellationToken,
        update: &ToolUpdate<'_>,
    ) -> Result<AgentToolResult, String> {
        self.inner.execute(id, args, signal, update).await
    }
}
pub(crate) fn loadout(
    map: &IndexMap<String, RegisteredTool>,
    active: &indexmap::IndexSet<String>,
) -> (Vec<Arc<dyn AgentTool>>, Vec<String>) {
    use felan_extension::{ToolExposure, ToolLoadout};
    let registered = map.values().cloned().collect::<Vec<_>>();
    let declared = active.iter().map(|n| map[n].clone()).collect::<Vec<_>>();
    let callable = registered
        .iter()
        .filter(|t| {
            matches!(
                t.metadata.exposure,
                ToolExposure::Codemode | ToolExposure::Deferred
            ) || matches!(t.metadata.exposure, ToolExposure::Direct)
                && active.contains(&t.tool.declaration().name)
        })
        .cloned()
        .collect::<Vec<_>>();
    let load = ToolLoadout {
        declared: &declared,
        callable: &callable,
        registered: &registered,
    };
    let mut descriptions = IndexMap::new();
    let mut hidden = indexmap::IndexSet::new();
    for t in &declared {
        if let Some(changes) = t.metadata.prepare_loadout.as_ref().and_then(|f| f(&load)) {
            descriptions.extend(changes.descriptions.into_iter().flatten());
            hidden.extend(changes.hidden_declarations.into_iter().flatten());
        }
    }
    let tools = declared
        .into_iter()
        .map(|t| {
            let description = descriptions.get(&t.tool.declaration().name);
            if let Some(description) = description {
                let mut definition = t.tool.declaration().clone();
                definition.description = description.clone();
                Arc::new(DeclaredTool {
                    definition,
                    inner: t.tool,
                }) as Arc<dyn AgentTool>
            } else {
                t.tool
            }
        })
        .collect();
    (tools, hidden.into_iter().collect())
}
