use felan_ext_session_compaction::SessionCompactionExtension;
use felan_extension::{
    Extension,
    config::{ConfigOverride, resolve_configs},
};
use serde_json::{Value, json};
#[test]
fn package_and_configuration() {
    let extension = SessionCompactionExtension;
    assert_eq!(extension.name(), "@felan-ai/ext-session-compaction");
    assert!(include_str!("../LICENSE").contains("MIT License"));
    assert!(include_str!("../NOTICE").contains("original Felan"));
    let def = extension.config_definition().unwrap();
    let resolved = resolve_configs(std::slice::from_ref(&def), &[]).unwrap();
    assert_eq!(
        Value::Object(resolved[&def.id].clone()),
        json!({"method":"summary","model":"inherit","compactBeforeCacheExpiry":true,"minContextTokens":200000})
    );
    for value in [json!(-1), json!(0.5), json!("200000"), Value::Null] {
        assert!(
            def.validate_value("minContextTokens", &value, "test")
                .is_err()
        );
    }
    for value in [0, 1, 200000] {
        assert!(
            def.validate_value("minContextTokens", &json!(value), "test")
                .is_ok()
        );
    }
}
#[test]
#[cfg_attr(not(feature = "migration"), ignore = "needs the TypeScript original")]
fn typescript_oracle_is_current() {
    match std::process::Command::new("node")
        .arg(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/generate.mjs"))
        .status()
    {
        Ok(s) => assert!(s.success()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => eprintln!("SKIP: node missing"),
        Err(e) => panic!("node: {e}"),
    }
}
#[cfg(unix)]
mod registered {
    use super::*;
    use async_trait::async_trait;
    use felan_agent::CancellationToken;
    use felan_extension::{hooks::*, *};
    use felan_models::Model;
    use felan_runtime::{HostAgentRuntime, HostAgentRuntimeOptions};
    use std::{collections::BTreeSet, sync::Arc};
    struct Host;
    #[async_trait]
    impl HostActions for Host {
        fn context(&self) -> ExtensionContext {
            ExtensionContext {
                session_id: "session-1".into(),
                ..Default::default()
            }
        }
        fn send_message(&self, _: CustomMessage, _: MessageOptions) -> Result<()> {
            unreachable!()
        }
        fn get_active_tools(&self) -> Result<Vec<String>> {
            Ok(vec![])
        }
        fn set_active_tools(&self, _: Vec<String>) -> Result<()> {
            unreachable!()
        }
        fn refresh_tools(&self) -> Result<()> {
            Ok(())
        }
        async fn set_model(&self, _: Model, _: bool) -> Result<bool> {
            unreachable!()
        }
        fn set_thinking_level(&self, _: &str, _: bool) -> Result<()> {
            unreachable!()
        }
    }
    #[tokio::test]
    async fn recorded_registrations_and_tool_errors() {
        let registrations = felan_json::parse(include_str!("registrations.json")).unwrap();
        let definition = felan_json::parse(include_str!("../src/definition.json")).unwrap();
        let recall = felan_json::parse(include_str!("recall.json")).unwrap();
        let tmp = tempfile::tempdir_in("/tmp").unwrap();
        for row in registrations.as_array().unwrap() {
            let mut runner = Runner::new(|err| panic!("{err:?}"));
            let runtime = HostAgentRuntime::new(
                tmp.path(),
                HostAgentRuntimeOptions::new(tmp.path(), tmp.path()),
            )
            .unwrap();
            runner
                .load(
                    &SessionCompactionExtension,
                    &[ConfigOverride {
                        extension_id: "sessionCompaction".into(),
                        values: json!({"compactBeforeCacheExpiry":row["enabled"]})
                            .as_object()
                            .unwrap()
                            .clone(),
                        source: "fixture".into(),
                    }],
                    Binding::new(Arc::new(runtime), Arc::new(Host)),
                )
                .await
                .unwrap();
            assert!(runner.commands().is_empty());
            assert!(runner.capabilities().is_empty());
            assert_eq!(runner.execution_contributions().count(), 0);
            let mut names = BTreeSet::new();
            macro_rules! check {($($event:ty),*)=>{$(if runner.has_handlers::<$event>(){names.insert(<$event>::NAME);})*};}
            check!(
                SessionStart,
                AgentSettled,
                SessionTree,
                ModelSelect,
                AgentStart,
                SessionCompact,
                SessionShutdown,
                SessionBeforeSwitch,
                SessionBeforeFork,
                SessionBeforeCompact,
                SessionCompactFailed,
                SessionBeforeTree
            );
            assert_eq!(
                names,
                row["hooks"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|n| n.as_str().unwrap())
                    .collect()
            );
            let tools = runner.tools();
            assert_eq!(tools.len(), 1);
            let t = &tools[0];
            let decl = t.tool.declaration();
            let actual = json!({"name":decl.name,"label":t.tool.label(),"description":decl.description,"promptSnippet":t.metadata.prompt_snippet,"parameters":decl.parameters});
            assert_eq!(
                felan_json::to_string(&actual),
                felan_json::to_string(&definition)
            );
            for case in recall["cases"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|c| c["branch"].is_null())
            {
                let token = CancellationToken::new();
                if case["abort"] == true {
                    token.cancel();
                }
                let result = t
                    .tool
                    .execute("call", case["args"].clone(), &token, &|_| {
                        panic!("unexpected update")
                    })
                    .await;
                if let Some(e) = case["error"].as_str() {
                    assert_eq!(result.unwrap_err(), e);
                } else {
                    assert_eq!(
                        felan_json::to_string(&Value::Object(result.unwrap())),
                        felan_json::to_string(&case["result"])
                    );
                }
            }
        }
    }
}
