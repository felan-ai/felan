use super::*;
use felan_extension::config::FieldType;
use serde_json::json;

#[test]
fn config_and_boundaries() {
    let rows = felan_json::parse(include_str!("../tests/config.json")).unwrap();
    let def = config::definition();
    for row in rows.as_array().unwrap() {
        let input = &row["input"];
        let outcome: Result<Value> = match row["op"].as_str().unwrap() {
            "validate" => Ok(json!(def.fields[input["name"].as_str().unwrap()]
                .validate
                .as_ref()
                .unwrap()(&input["value"]))),
            "settings" => Ok(config::settings(input.as_object().unwrap())),
            "configured" => config::settings(input.as_object().unwrap())
                .get("provider")
                .map_or(Ok(Value::Null), |v| {
                    config::selection(v, "configured provider")
                }),
            "selection" => config::selection(input, "provider"),
            "pdfBytes" => config::pdf_maximum_bytes(input).map(|n| json!(n)),
            "wrap" => Ok(json!(output::wrap(input))),
            _ => unreachable!(),
        };
        match outcome {
            Ok(v) => assert_eq!(
                felan_json::to_string(&v),
                felan_json::to_string(&row["value"]),
                "{input}"
            ),
            Err(e) => assert_eq!(row["error"], e, "{input}"),
        }
    }
}
#[test]
#[cfg_attr(not(feature = "migration"), ignore = "needs the TypeScript original")]
fn original_registrations_and_cases() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/generate.mjs");
    match std::process::Command::new("node").arg(path).status() {
        Ok(s) => assert!(s.success()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            eprintln!("Skipping live web-access oracle: node is missing.")
        }
        Err(e) => panic!("run generator: {e}"),
    }
}
#[test]
fn package_notice() {
    let notice = include_str!("../NOTICE");
    assert!(notice.contains("pi-web-access 0.18.0"));
    assert!(notice.contains("d2aab00dcf0547572276d9de4bc4a2a49d640e13"));
    assert!(include_str!("../LICENSE").contains("MIT License"));
}
#[cfg(unix)]
#[tokio::test]
async fn registration() {
    use felan_extension::{hooks::CustomMessage, *};
    use felan_models::Model;
    use felan_runtime::{HostAgentRuntime, HostAgentRuntimeOptions};
    struct Actions;
    #[async_trait]
    impl HostActions for Actions {
        fn context(&self) -> ExtensionContext {
            ExtensionContext::default()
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
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path();
    let runtime = HostAgentRuntime::new(path, HostAgentRuntimeOptions::new(path, path)).unwrap();
    let ext = WebAccessExtension;
    let mut r = Runner::default();
    assert!(matches!(
        r.load(
            &ext,
            &[],
            Binding::new(Arc::new(runtime), Arc::new(Actions))
        )
        .await
        .unwrap(),
        LoadResult::Loaded
    ));
    let tools:Vec<_>=r.tools().values().map(|t|{let d=t.tool.declaration();assert!(t.tool.execution_mode().is_none());assert!(t.metadata.prompt_snippet.is_none() && t.metadata.prompt_guidelines.is_empty());json!({"name":d.name,"label":t.tool.label(),"description":d.description,"parameters":d.parameters})}).collect();
    assert!(r.capabilities().is_empty());
    assert!(r.commands().is_empty());
    let requirements = ext.service_requirements();
    assert!(requirements.required.is_empty() && requirements.optional.is_empty());
    assert_eq!(
        felan_json::to_string(&json!(tools)),
        felan_json::to_string(&DEFINITIONS["tools"])
    );
    let d = ext.config_definition().unwrap();
    let mut fields = json!({});
    for (k, f) in d.fields {
        let kind = match f.kind {
            FieldType::Json => "json",
            FieldType::String => "string",
            _ => panic!("unexpected field type"),
        };
        let mut spec = json!({"type":kind,"default":f.default,"description":f.description});
        if f.sensitive {
            spec["sensitive"] = true.into();
        }
        fields[k] = spec;
    }
    assert_eq!(
        felan_json::to_string(&json!({"id":d.id,"title":d.title,"fields":fields})),
        felan_json::to_string(&DEFINITIONS["config"])
    );
}
