use felan_agent::{AgentTool, AgentToolCall, CancellationToken, ToolCallContext};
use felan_extension::RegisteredTool;
use futures::future::BoxFuture;
use indexmap::{IndexMap, IndexSet};
use serde_json::Value;
use std::sync::{Arc, Mutex};

type Approval = dyn for<'a> Fn(
        &'a AgentToolCall,
        &'a Value,
        &'a CancellationToken,
    ) -> BoxFuture<'a, Result<bool, String>>
    + Send
    + Sync;

pub struct ToolApproval {
    pub approval_exempt_tools: Vec<String>,
    pub trusted_inline_paths: Vec<String>,
    pub request: Arc<Approval>,
}

pub(crate) struct ToolApprovals {
    request: Arc<Approval>,
    exempt: Mutex<IndexMap<String, Arc<dyn AgentTool>>>,
    runtime: IndexSet<String>,
}

impl ToolApprovals {
    pub(crate) fn new(
        config: ToolApproval,
        registry: &IndexMap<String, RegisteredTool>,
        runtime: &IndexSet<String>,
        custom: &[RegisteredTool],
    ) -> Self {
        let trusted: IndexSet<_> = config
            .trusted_inline_paths
            .iter()
            .map(String::as_str)
            .collect();
        let exempt: IndexMap<_, _> = config
            .approval_exempt_tools
            .into_iter()
            .filter_map(|name| {
                let entry = registry.get(&name)?;
                if custom
                    .iter()
                    .any(|tool| Arc::ptr_eq(&tool.tool, &entry.tool))
                {
                    return None;
                }
                let source = &entry.source;
                let builtin = source.starts_with("builtin:")
                    || trusted.contains(source.as_str())
                    || (!source.starts_with('<')
                        && trusted.contains(format!("<inline:{source}>").as_str()));
                builtin.then(|| (name, entry.tool.clone()))
            })
            .collect();
        Self {
            runtime: runtime
                .iter()
                .filter(|name| exempt.contains_key(*name))
                .cloned()
                .collect(),
            exempt: Mutex::new(exempt),
            request: config.request,
        }
    }

    pub(crate) fn refresh_runtime(
        &self,
        registry: &IndexMap<String, RegisteredTool>,
        runtime: &IndexSet<String>,
    ) {
        // The engine rebuilds its own coding tools for model changes. Extension replacements do not inherit their exemption.
        let mut exempt = self.exempt.lock().unwrap();
        for name in self.runtime.iter().filter(|name| runtime.contains(*name)) {
            exempt[name] = registry[name].tool.clone();
        }
    }

    pub(crate) async fn approve(
        &self,
        call: &ToolCallContext<'_>,
        signal: &CancellationToken,
        registry: &Mutex<IndexMap<String, RegisteredTool>>,
    ) -> Result<bool, String> {
        let exempt = {
            let registry = registry.lock().unwrap();
            self.exempt
                .lock()
                .unwrap()
                .get(&call.tool_call.name)
                .is_some_and(|tool| {
                    tool.implementation_ptr() == call.implementation.implementation_ptr()
                        && registry
                            .get(&call.tool_call.name)
                            .is_some_and(|entry| Arc::ptr_eq(&entry.tool, tool))
                })
        };
        if exempt {
            return Ok(true);
        }
        (self.request)(call.tool_call, call.args, signal).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use async_trait::async_trait;
    use felan_agent::{AgentContext, AgentToolResult, ToolUpdate};
    use felan_models::Tool;
    use serde_json::json;

    struct TestTool(Tool);

    #[async_trait]
    impl AgentTool for TestTool {
        fn declaration(&self) -> &Tool {
            &self.0
        }
        async fn execute(
            &self,
            _: &str,
            _: Value,
            _: &CancellationToken,
            _: &ToolUpdate<'_>,
        ) -> Result<AgentToolResult, String> {
            unreachable!("The approval test does not execute tools")
        }
    }

    fn registered(name: &str, source: &str) -> RegisteredTool {
        RegisteredTool {
            source: source.into(),
            tool: Arc::new(TestTool(Tool {
                name: name.into(),
                description: String::new(),
                parameters: json!({"type":"object"}),
                constrained_sampling: None,
            })),
            metadata: Default::default(),
        }
    }

    fn config() -> ToolApproval {
        ToolApproval {
            approval_exempt_tools: vec!["read".into(), "grep".into(), "ls".into()],
            trusted_inline_paths: vec!["<inline:@trusted/tools>".into()],
            request: Arc::new(|_, _, _| Box::pin(async { Ok(false) })),
        }
    }

    async fn approve(
        trust: &ToolApprovals,
        registry: &Mutex<IndexMap<String, RegisteredTool>>,
        tool: &RegisteredTool,
    ) -> bool {
        let args = json!({});
        trust
            .approve(
                &ToolCallContext {
                    parent_tool_call_id: None,
                    assistant_message: &json!({}),
                    tool_call: &AgentToolCall {
                        id: "call".into(),
                        name: tool.tool.declaration().name.clone(),
                        arguments: args.clone(),
                        arguments_error: None,
                        thought_signature: None,
                        namespace: None,
                    },
                    implementation: tool.tool.as_ref(),
                    args: &args,
                    context: &AgentContext::default(),
                },
                &CancellationToken::new(),
                registry,
            )
            .await
            .unwrap()
    }

    #[tokio::test]
    async fn exemption_requires_the_original_trusted_implementation() {
        let builtin = registered("read", "builtin:read");
        let external = registered("grep", "/tmp/extension.js");
        let custom = registered("ls", "<inline:@trusted/tools>");
        let registry = IndexMap::from([
            ("read".into(), builtin.clone()),
            ("grep".into(), external.clone()),
            ("ls".into(), custom.clone()),
        ]);
        let trust = ToolApprovals::new(
            config(),
            &registry,
            &IndexSet::new(),
            std::slice::from_ref(&custom),
        );
        let registry = Mutex::new(registry);
        assert!(approve(&trust, &registry, &builtin).await);
        assert!(!approve(&trust, &registry, &external).await);
        assert!(!approve(&trust, &registry, &custom).await);

        let replacement = registered("read", "builtin:read");
        assert!(!approve(&trust, &registry, &replacement).await);
        registry
            .lock()
            .unwrap()
            .insert("read".into(), replacement.clone());
        assert!(!approve(&trust, &registry, &replacement).await);
        assert!(!approve(&trust, &registry, &builtin).await);
    }

    #[tokio::test]
    async fn runtime_refresh_keeps_the_exemption_for_engine_tools() {
        let builtin = registered("read", "@trusted/tools");
        let mut registry = IndexMap::from([("read".into(), builtin.clone())]);
        let runtime = IndexSet::from(["read".into()]);
        let trust = ToolApprovals::new(config(), &registry, &runtime, &[]);
        let refreshed = registered("read", "@trusted/tools");
        registry.insert("read".into(), refreshed.clone());
        trust.refresh_runtime(&registry, &runtime);
        let registry = Mutex::new(registry);
        assert!(approve(&trust, &registry, &refreshed).await);
        assert!(!approve(&trust, &registry, &builtin).await);
    }
}
