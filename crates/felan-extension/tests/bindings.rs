#![cfg(unix)]
use async_trait::async_trait;
use felan_agent::CancellationToken;
use felan_extension::{config::*, hooks::*, services::*, ui::*, *};
use felan_models::{Model, Tool};
use felan_runtime::{HostAgentRuntime, HostAgentRuntimeOptions};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};
fn obj(v: Value) -> Config {
    v.as_object().unwrap().clone()
}
fn definition() -> ConfigDefinition {
    let max = ConfigField::new(FieldType::Number, json!(2), "Items");
    let mut secret = ConfigField::new(FieldType::String, json!(""), "Private");
    secret.sensitive = true;
    let mut style = ConfigField::new(FieldType::String, Value::Null, "Style");
    style.values = Some(vec!["a".into(), "b".into()]);
    style.default = None;
    style.optional = true;
    let mut json = ConfigField::new(FieldType::Json, json!({"a":1}), "JSON");
    json.cli_name = CliName::Disabled;
    ConfigDefinition {
        id: "demo".into(),
        title: "Probe".into(),
        fields: [
            ("maxItems", max),
            ("secret", secret),
            ("style", style),
            ("json", json),
        ]
        .into_iter()
        .map(|(k, f)| (k.into(), f))
        .collect(),
    }
}
struct Host;
#[async_trait]
impl HostActions for Host {
    fn context(&self) -> ExtensionContext {
        ExtensionContext {
            session_id: "session".into(),
            ..Default::default()
        }
    }
    fn refresh_tools(&self) -> Result<()> {
        Ok(())
    }
    fn send_message(&self, _: CustomMessage, _: MessageOptions) -> Result<()> {
        unreachable!()
    }
    fn get_active_tools(&self) -> Result<Vec<String>> {
        unreachable!()
    }
    fn set_active_tools(&self, _: Vec<String>) -> Result<()> {
        unreachable!()
    }
    async fn set_model(&self, _: Model, _: bool) -> Result<bool> {
        unreachable!()
    }
    fn set_thinking_level(&self, _: &str, _: bool) -> Result<()> {
        unreachable!()
    }
}
type Calls = Arc<Mutex<Vec<Value>>>;
fn tool(label: String, calls: Calls, host: Arc<dyn HostActions>) -> Arc<ExtensionTool> {
    Arc::new(ExtensionTool {
        declaration: Tool {
            name: "common".into(),
            description: "probe".into(),
            parameters: json!({"type":"object"}),
            constrained_sampling: None,
        },
        label,
        mode: None,
        replay: None,
        output_schema: None,
        prepare: None,
        host,
        execute: Arc::new(move |id, args, signal, update, ctx| {
            let calls = calls.clone();
            Box::pin(async move {
                update(obj(json!({"content":[]})));
                calls.lock().unwrap().push(json!([
                    id,
                    args,
                    signal.is_cancelled(),
                    ctx.session_id
                ]));
                Ok(obj(json!({"content":[],"details":null})))
            })
        }),
    })
}
struct Probe {
    source: &'static str,
    api: Mutex<Option<ExtensionApi>>,
    calls: Calls,
}
#[async_trait]
impl Extension for Probe {
    fn name(&self) -> &str {
        self.source
    }
    fn config_definition(&self) -> Option<ConfigDefinition> {
        Some(definition())
    }
    async fn register(&self, init: &mut Init<'_>) -> Result<()> {
        let api = init.api.clone();
        let name = self.source;
        init.register_capability(name, &format!(" {name} text "))?;
        api.registration.register_command(
            "demo",
            Command {
                description: None,
                handler: Arc::new(|_, _| Box::pin(async { Ok(()) })),
            },
        )?;
        api.registration.register_tool(
            tool(name.into(), self.calls.clone(), api.actions.clone()),
            ToolMetadata::default(),
        )?;
        let captured = api.clone();
        let calls = self.calls.clone();
        api.registration.on::<SessionStart>(move |_, _| {
            let api = captured.clone();
            let calls = calls.clone();
            Box::pin(async move {
                api.registration.register_tool(
                    tool(format!("{name} late"), calls, api.actions.clone()),
                    ToolMetadata::default(),
                )?;
                api.registration.register_shortcut(
                    if name == "first" { "CTRL+Y" } else { "ctrl+y" },
                    Shortcut {
                        description: None,
                        handler: Arc::new(|_| Box::pin(async { Ok(()) })),
                    },
                )?;
                Ok(None)
            })
        })?;
        *self.api.lock().unwrap() = Some(api);
        Ok(())
    }
}
fn tools(r: &Runner) -> Vec<Value> {
    r.tools()
        .iter()
        .map(|(k, t)| json!([k, t.tool.label()]))
        .collect()
}
#[tokio::test]
async fn bindings_match_agent_core() {
    let key = ServiceContract::<String>::new("example.probe", 1).unwrap();
    let other = ServiceContract::<String>::new("example.missing", 2).unwrap();
    let svc = Services::default();
    svc.set(&key, Arc::new("parent".into())).unwrap();
    let child = svc.fork().unwrap();
    let access = Requirements {
        required: vec![key.key()],
        ..Default::default()
    }
    .bind(child.clone())
    .unwrap();
    let parent = access.get(&key).unwrap().unwrap();
    child.set(&key, Arc::new("child".into())).unwrap();
    let mut service = vec![
        json!(*parent),
        json!(*access.get(&key).unwrap().unwrap()),
        json!(child.set(&key, Arc::new("duplicate".into())).unwrap_err()),
        json!(access.get(&other).unwrap_err()),
        json!(
            Requirements {
                required: vec![key.key()],
                optional: vec![key.key()]
            }
            .bind(child.clone())
            .err()
            .unwrap()
        ),
        json!(
            Requirements {
                required: vec![other.key()],
                optional: vec![]
            }
            .bind(child.clone())
            .unwrap()
            .get(&other)
            .unwrap_err()
        ),
    ];
    child.revoke();
    service.extend([
        json!(access.get(&key).unwrap_err()),
        json!(*svc.get(&key).unwrap().unwrap()),
    ]);
    let overrides = [("a", 3), ("b", 9)].map(|(s, n)| ConfigOverride {
        extension_id: "demo".into(),
        values: obj(json!({"maxItems":n})),
        source: s.into(),
    });
    let defs = [definition()];
    let cli = cli_options(&defs).unwrap();
    let runtime = Arc::new(
        HostAgentRuntime::new(
            "/probe",
            HostAgentRuntimeOptions::new("/probe/session", "/probe/agent"),
        )
        .unwrap(),
    );
    let mut r = Runner::default();
    let writes = Calls::default();
    let calls = Calls::default();
    let mut api = None;
    for name in ["first", "second"] {
        let w = writes.clone();
        let probe = Probe {
            source: name,
            api: Default::default(),
            calls: calls.clone(),
        };
        assert!(matches!(
            r.load(
                &probe,
                &overrides,
                Binding {
                    runtime: runtime.clone(),
                    agent_dir: "/agent".into(),
                    services: svc.clone(),
                    ui: Arc::new(UnavailableUi),
                    actions: Arc::new(Host),
                    automation: Default::default(),
                    config_activations: Default::default(),
                    config_writer: Some(Arc::new(move |n, p| {
                        w.lock().unwrap().push(json!([n, p]));
                        Box::pin(async { Ok(()) })
                    }))
                }
            )
            .await
            .unwrap(),
            LoadResult::Loaded
        ));
        if name == "first" {
            api = probe.api.into_inner().unwrap();
        }
    }
    let api = api.unwrap();
    let numbers = [
        "0x10",
        "0x10000000000000000000000000000000000003",
        "0x20000000000003",
    ]
    .map(|s| cli[0].parse(&json!(s)).unwrap());
    let config_results = json!([
        api.config.as_ref(),
        cli.iter().map(|o| &o.name).collect::<Vec<_>>(),
        numbers,
        cli[1].parse(&json!("c")).unwrap_err()
    ]);
    let early = tools(&r);
    let ctx = Host.context();
    r.notify(
        &mut SessionStart {
            reason: StartReason::Startup,
            previous_session_file: None,
        },
        &ctx,
    )
    .await;
    let late = tools(&r);
    let result = r.tools()["common"]
        .tool
        .execute("call", json!({"n":2}), &CancellationToken::new(), &|u| {
            calls.lock().unwrap().push(json!(u))
        })
        .await
        .unwrap();
    let shortcuts = r.shortcuts(&Default::default());
    let commands: Vec<_> = r
        .commands()
        .into_iter()
        .map(|c| c.invocation_name)
        .collect();
    let form: UiForm = serde_json::from_value(
        json!({"title":"Probe","fallback":"Probe","input":{"fields":[]},"actions":[]}),
    )
    .unwrap();
    let aborted = CancellationToken::new();
    aborted.cancel();
    let ui = json!([
        api.ui.can_request(&form, None),
        api.ui
            .request(form.clone(), Default::default())
            .await
            .unwrap(),
        api.ui
            .request(
                form,
                RequestOptions {
                    signal: Some(aborted),
                    ..Default::default()
                }
            )
            .await
            .unwrap(),
        api.ui.remove_status("id").await.unwrap_err()
    ]);
    api.config_binding
        .update(obj(json!({"maxItems":6})))
        .await
        .unwrap();
    let mut config_errors = vec![];
    for patch in [
        json!({"secret":"x"}),
        json!({"unknown":true}),
        json!({"maxItems":"wrong"}),
    ] {
        config_errors.push(api.config_binding.update(obj(patch)).await.unwrap_err());
    }
    r.notify(
        &mut SessionShutdown {
            reason: ShutdownReason::Quit,
            target_session_file: None,
        },
        &ctx,
    )
    .await;
    config_errors.push(
        api.config_binding
            .update(obj(json!({"maxItems":3})))
            .await
            .unwrap_err(),
    );
    let actual = json!({"svc":service,"configResults":config_results,"early":early,"late":late,"commands":commands,"shortcuts":shortcuts.keys.into_iter().map(|(k,(p,_))|[k,p]).collect::<Vec<_>>(),"warnings":shortcuts.warnings,"capabilities":format_capabilities(r.capabilities()),"calls":*calls.lock().unwrap(),"result":result,"ui":ui,"writes":*writes.lock().unwrap(),"configErrors":config_errors});
    assert_eq!(
        felan_json::to_string(&actual),
        felan_json::to_string(&felan_json::parse(include_str!("bindings.json")).unwrap())
    );
}
