use std::{io::ErrorKind, process::Command};
#[test]
#[cfg_attr(not(feature = "migration"), ignore = "needs the TypeScript original")]
fn typescript_oracle_is_current() {
    match Command::new("node")
        .arg(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/generate.mjs"))
        .status()
    {
        Ok(s) => assert!(s.success()),
        Err(e) if e.kind() == ErrorKind::NotFound => eprintln!("SKIP: node is missing"),
        Err(e) => panic!("node: {e}"),
    }
}
#[test]
fn package_attribution() {
    let n = include_str!("../NOTICE");
    for s in [
        "packages/pi-context",
        "7e72e509fe45a5a87c4c2e176cb711de994a8c1d",
        "Pi-TUI",
    ] {
        assert!(n.contains(s))
    }
    assert!(include_str!("../LICENSE").contains("MIT"));
}
#[cfg(unix)]
mod registrations {
    use async_trait::async_trait;
    use felan_ext_context_view::ContextViewExtension;
    use felan_extension::{hooks::*, *};
    use felan_models::Model;
    use felan_runtime::{HostAgentRuntime, HostAgentRuntimeOptions};
    use serde_json::json;
    use std::sync::Arc;
    struct Host;
    #[async_trait]
    impl HostActions for Host {
        fn context(&self) -> ExtensionContext {
            ExtensionContext::default()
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
            unreachable!()
        }
        async fn set_model(&self, _: Model, _: bool) -> Result<bool> {
            unreachable!()
        }
        fn set_thinking_level(&self, _: &str, _: bool) -> Result<()> {
            unreachable!()
        }
    }
    #[tokio::test]
    async fn recorded_registrations_and_shutdown() {
        let oracle = felan_json::parse(include_str!("registration.json")).unwrap();
        let mut runner = Runner::new(|e| panic!("{e:?}"));
        let cwd = env!("CARGO_MANIFEST_DIR");
        let runtime = HostAgentRuntime::new(cwd, HostAgentRuntimeOptions::new(cwd, cwd)).unwrap();
        runner
            .load(
                &ContextViewExtension,
                &[],
                Binding::new(Arc::new(runtime), Arc::new(Host)),
            )
            .await
            .unwrap();
        assert_eq!(ContextViewExtension.name(), "@felan-ai/ext-context-view");
        assert!(runner.tools().is_empty());
        let mut reg = vec![];
        if runner.has_handlers::<SessionShutdown>() {
            reg.push(json!({"hook":SessionShutdown::NAME}))
        }
        if runner.has_handlers::<BeforeAgentStart>() {
            reg.push(json!({"hook":BeforeAgentStart::NAME}))
        }
        if runner.has_handlers::<ContextWithSystem>() {
            reg.push(json!({"hook":ContextWithSystem::NAME}))
        }
        let commands = runner.commands();
        for c in &commands {
            assert!(c.get_argument_completions.is_none());
            reg.push(json!({"name":c.name,"description":c.command.description}));
        }
        assert_eq!(json!(reg), oracle["registrations"]);
        let ctx = Host.context();
        let mut before = BeforeAgentStart::new(
            Trigger::User {
                prompt: "test".into(),
                images: None,
            },
            Default::default(),
            Arc::new(|_| Ok("test".into())),
        );
        assert!(
            runner
                .before_agent_start(&mut before, &ctx)
                .await
                .is_empty()
        );
        let messages = vec![
            json!({"role":"custom","customType":"felan-project-instructions","details":{"contextText":"test"}}),
        ];
        assert_eq!(runner.context(messages.clone(), &ctx).await, messages);
        assert!(runner.context(vec![], &ctx).await.is_empty());
        runner
            .notify(
                &mut SessionShutdown {
                    reason: ShutdownReason::Quit,
                    target_session_file: None,
                },
                &ctx,
            )
            .await;
        assert_eq!(
            json!([{"name":BeforeAgentStart::NAME},{"name":ContextWithSystem::NAME},{"name":SessionShutdown::NAME}]),
            oracle["replies"]
        );
        assert_eq!(
            (commands[0].command.handler)("", &ctx).await.unwrap_err(),
            oracle["stopped"]
        );
    }
}
