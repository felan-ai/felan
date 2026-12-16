mod support;
use felan_agent::{CancellationToken, ToolExecutionMode};
use felan_ext_browser::{
    BROWSER_AUTHORIZATION_SERVICE, BROWSER_LIVE_VIEW_SERVICE, BrowserExtension,
};
use felan_extension::{
    Binding, Extension, HostActions, Runner,
    config::ConfigOverride,
    hooks::{SessionShutdown, ShutdownReason},
    services::RUNTIME_DEPENDENCIES_SERVICE,
};
use serde_json::{Value, json};
use std::{
    path::Path,
    process::Command,
    sync::{Arc, Mutex},
};
use support::Fixture;

fn defs() -> Value {
    felan_json::parse(include_str!("../src/definition.json")).unwrap()
}
#[test]
fn package_config_and_optional_contracts() {
    let def = BrowserExtension.config_definition().unwrap();
    let field = &def.fields["authorizationPolicy"];
    let cfg = json!({"id":def.id,"title":def.title,"fields":{"authorizationPolicy":{"type":"string","default":field.default,"label":field.label,"description":field.description,"values":field.values}}});
    assert_eq!(cfg, defs()["config"]);
    let keys = BrowserExtension.service_requirements().optional;
    assert_eq!(
        json!(keys.iter().map(ToString::to_string).collect::<Vec<_>>()),
        defs()["optional"]
    );
    assert!(include_str!("../NOTICE").contains("agent-browser 0.45.1"));
    assert!(include_str!("../NOTICE").contains("TypeBox 1.1.38"));
    assert!(include_str!("../LICENSE").contains("MIT License"));
}
#[test]
#[cfg_attr(not(feature = "migration"), ignore = "needs the TypeScript original")]
fn live_typescript_oracle() {
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/generate.mjs");
    match Command::new("node").arg(script).status() {
        Ok(s) => assert!(s.success()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            eprintln!("Skipping browser live oracle: Node is missing.")
        }
        Err(e) => panic!("{e}"),
    }
}
#[tokio::test]
async fn recording_host_cases() {
    let defs = defs();
    for line in include_str!("cases.jsonl").lines() {
        let c = felan_json::parse(line).unwrap();
        let name = &c["name"];
        let h = Arc::new(Fixture::new(&c));
        let binding = Binding::new(h.clone(), h.clone());
        if !c["auth"].is_null() {
            binding
                .services
                .set(&BROWSER_AUTHORIZATION_SERVICE, h.clone())
                .unwrap();
        }
        if !c["setup"].is_null() {
            binding
                .services
                .set(&RUNTIME_DEPENDENCIES_SERVICE, h.clone())
                .unwrap();
        }
        if c["live"] == true {
            binding
                .services
                .set(&BROWSER_LIVE_VIEW_SERVICE, h.clone())
                .unwrap();
        }
        let errors = Arc::new(Mutex::new(Vec::new()));
        let sink = errors.clone();
        let mut runner = Runner::new(move |err| sink.lock().unwrap().push(err.error));
        let overrides = c["policy"].as_str().map(|p| ConfigOverride {
            extension_id: "browser".into(),
            source: "fixture".into(),
            values: [("authorizationPolicy".into(), json!(p))]
                .into_iter()
                .collect(),
        });
        runner
            .load(&BrowserExtension, overrides.as_slice(), binding)
            .await
            .unwrap();
        let tools = runner.tools();
        assert_eq!(tools.len(), if c["auth"].is_null() { 1 } else { 2 });
        let cap = runner.capabilities();
        assert_eq!(
            json!([{"id":cap[0].id,"instructions":cap[0].instructions}]),
            defs["capabilities"]
        );
        assert!(runner.has_handlers::<SessionShutdown>());
        for (i, t) in tools.values().enumerate() {
            let actual = json!({"declaration":t.tool.declaration(),"label":t.tool.label(),"executionMode":if t.tool.execution_mode()==Some(ToolExecutionMode::Sequential){"sequential"}else{"other"},"promptSnippet":t.metadata.prompt_snippet,"promptGuidelines":t.metadata.prompt_guidelines});
            assert_eq!(
                felan_json::to_string(&actual),
                felan_json::to_string(&defs["tools"][i])
            );
        }
        for (i, r) in c["rows"].as_array().unwrap().iter().enumerate() {
            let remaining_probes = || {
                h.calls
                    .lock()
                    .unwrap()
                    .iter()
                    .filter(|e| e["args"] == json!(["--version"]))
                    .map(|e| e["exec"].as_str().unwrap().to_owned())
                    .collect::<Vec<_>>()
            };
            let before = remaining_probes();
            let step = &r["step"];
            *h.step.lock().unwrap() = step.clone();
            let token = CancellationToken::new();
            *h.token.lock().unwrap() = token.clone();
            if step["abortBefore"] == true {
                token.cancel();
            }
            let actual = if step["expire"] == true {
                h.lease.lock().unwrap().as_ref().unwrap().cancel();
                tokio::task::yield_now().await;
                None
            } else if step["shutdown"] == true {
                runner
                    .notify(
                        &mut SessionShutdown {
                            reason: ShutdownReason::Quit,
                            target_session_file: None,
                        },
                        &h.context(),
                    )
                    .await;
                errors.lock().unwrap().pop().map(Err)
            } else {
                let key = if matches!(
                    step["operation"].as_str(),
                    Some("authorize" | "revoke" | "status")
                ) {
                    "browser_authorize"
                } else {
                    "browser"
                };
                let t = &tools[key].tool;
                let args = Value::Object(
                    step.as_object()
                        .unwrap()
                        .iter()
                        .filter(|(k, _)| {
                            [
                                "operation",
                                "reason",
                                "origin",
                                "args",
                                "commands",
                                "bail",
                                "skill",
                                "full",
                                "timeoutMs",
                            ]
                            .contains(&k.as_str())
                        })
                        .map(|(k, v)| (k.clone(), v.clone()))
                        .collect(),
                );
                Some(
                    t.execute(
                        "call",
                        t.prepare_arguments(args).unwrap(),
                        &token,
                        &|update| h.event(json!({"update":update})),
                    )
                    .await,
                )
            };
            let expected = r["events"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|e| e["args"] == json!(["--version"]))
                .map(|e| e["exec"].as_str().unwrap().to_owned())
                .collect::<Vec<_>>();
            assert_eq!(
                before.strip_suffix(&remaining_probes()[..]),
                Some(expected.as_slice()),
                "{name} step {i}: --version calls"
            );
            if let Some(a) = actual {
                let (k, v) = match a {
                    Ok(v) => ("result", Value::Object(v)),
                    Err(e) => ("error", json!(e)),
                };
                assert_eq!(
                    h.normalize(&felan_json::to_string(&v)),
                    felan_json::to_string(&r[k]),
                    "{name} step {i}"
                );
            } else {
                assert!(
                    r.get("error").is_none() && r.get("result").is_none(),
                    "{name} step {i}"
                );
            }
        }
        assert!(h.calls.lock().unwrap().is_empty(), "{name}: missing exec");
        let expected = c["rows"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|r| r["events"].as_array().unwrap())
            .filter(|e| e.get("exec").is_none())
            .collect::<Vec<_>>();
        assert_eq!(
            json!(*h.host_events.lock().unwrap()),
            json!(expected),
            "{name}"
        );
    }
}

#[tokio::test]
async fn invalid_policy_registers_nothing() {
    let h = Arc::new(Fixture::new(&json!({"rows":[]})));
    let binding = Binding::new(h.clone(), h.clone());
    binding
        .services
        .set(&BROWSER_AUTHORIZATION_SERVICE, h.clone())
        .unwrap();
    let mut runner = Runner::default();
    let invalid = ConfigOverride {
        extension_id: "browser".into(),
        source: "fixture".into(),
        values: [("authorizationPolicy".into(), json!("invalid"))]
            .into_iter()
            .collect(),
    };
    assert!(
        runner
            .load(&BrowserExtension, &[invalid], binding)
            .await
            .is_err()
    );
    assert!(runner.tools().is_empty());
    assert!(runner.capabilities().is_empty());
    assert!(h.host_events.lock().unwrap().is_empty());
}
