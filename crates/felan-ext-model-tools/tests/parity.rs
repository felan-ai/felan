mod support;
use felan_ext_model_tools::ModelToolsExtension;
use felan_extension::{
    Binding, Extension, ExtensionContext, Runner,
    hooks::{SessionStart, StartReason},
    services::MODELS_SERVICE,
};
use serde_json::{Value, json};
use std::{io::ErrorKind, process::Command};
use support::Host;

async fn start(runner: &Runner) {
    runner
        .notify(
            &mut SessionStart {
                reason: StartReason::Startup,
                previous_session_file: None,
            },
            &ExtensionContext::default(),
        )
        .await
}

#[tokio::test]
async fn replay_model_tools() {
    let definitions = felan_json::parse(include_str!("../src/definitions.json")).unwrap();
    let requirements = ModelToolsExtension.service_requirements();
    assert!(requirements.required.is_empty());
    assert_eq!(requirements.optional, [MODELS_SERVICE.key()]);
    for line in include_str!("cases.jsonl").lines() {
        let row = felan_json::parse(line).unwrap();
        let h = Host::new(row["settings"].clone());
        let settings = &h.case;
        let name = &settings["name"];
        let mut runner = Runner::new(move |e| panic!("unexpected hook error: {e:?}"));
        let binding = Binding::new(h.clone(), h.clone());
        if !settings["discovery"].is_null() {
            binding.services.set(&MODELS_SERVICE, h.clone()).unwrap();
        }
        runner
            .load(&ModelToolsExtension, &[], binding)
            .await
            .unwrap();
        if runner.has_handlers::<SessionStart>() {
            h.push(json!(["on", "session_start"]));
        }
        if settings["overlap"] == true {
            tokio::join!(start(&runner), start(&runner));
        } else {
            for _ in 0..settings["starts"].as_u64().unwrap_or(0) {
                start(&runner).await;
            }
        }
        let tools = runner.tools();
        for (n, t) in &tools {
            let d = t.tool.declaration();
            let full = json!({"name":d.name,"label":t.tool.label(),"description":d.description,"parameters":d.parameters});
            assert_eq!(
                felan_json::to_string(&full),
                felan_json::to_string(&definitions[n]),
                "{n}"
            );
            assert!(
                d.constrained_sampling.is_none()
                    && t.metadata.prompt_snippet.is_none()
                    && t.metadata.prompt_guidelines.is_empty()
            );
        }
        if settings["abort"] == "before" {
            h.signal.cancel()
        }
        let mut results = vec![];
        if let Some(tool) = settings["tool"].as_str() {
            for _ in 0..settings["repeat"].as_u64().unwrap_or(1) {
                let outcome = tools[tool]
                    .tool
                    .execute("case", settings["input"].clone(), &h.signal, &|_| {
                        panic!("unexpected update")
                    })
                    .await;
                results.push(match outcome {
                    Err(s) => json!({"error":s}),
                    Ok(v) => {
                        let mut v = Value::Object(v);
                        assert_eq!(
                            v["content"][0]["text"],
                            felan_json::to_string(&v["details"]),
                            "{name}"
                        );
                        let detail = &mut v["details"];
                        if tool == "generate_images"
                            && let Some(a) =
                                detail.get_mut("artifacts").and_then(Value::as_array_mut)
                        {
                            for e in a {
                                e["path"] = json!(h.normalize(e["path"].as_str().unwrap()));
                            }
                            assert!(detail["elapsedMs"].is_u64());
                            detail["elapsedMs"] = json!(0);
                        }
                        if tool == "classify"
                            && settings["evaluation"]["metadata"]["elapsedMs"].is_null()
                        {
                            assert!(detail["metadata"]["elapsedMs"].as_f64().unwrap() >= 0.);
                            detail["metadata"]["elapsedMs"] = json!(0);
                        }
                        v["content"][0]["text"] = json!(felan_json::to_string(detail));
                        v
                    }
                });
            }
        }
        let mut log = h.log.lock().unwrap();
        let mut names = tools.keys();
        for entry in &mut *log {
            if entry[0] == "tool" {
                entry
                    .as_array_mut()
                    .unwrap()
                    .push(json!(names.next().unwrap()));
            }
        }
        assert!(names.next().is_none());
        assert_eq!(
            felan_json::to_string(&json!(*log)),
            felan_json::to_string(&row["log"]),
            "calls: {name}"
        );
        assert_eq!(
            felan_json::to_string(&json!(results)),
            felan_json::to_string(&row["results"]),
            "results: {name}"
        );
    }
}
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
