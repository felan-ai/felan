use super::{CodexExtension, ResponsesOptions, json, model, parse, policy};

#[test]
fn recorded_priority_and_eligibility() {
    let fixture = parse(include_str!("../tests/request.json"));
    for row in fixture["eligibility"].as_array().unwrap() {
        let selected = row.get("model").map(model);
        assert_eq!(
            policy::eligible(selected.as_ref()),
            row["eligible"],
            "{row}"
        );
    }
    let ids = fixture["priorityIds"].as_array().unwrap();
    for row in fixture["priority"].as_array().unwrap() {
        let config = row["overrides"].as_object().unwrap();
        let policy = policy::Policy::new(config);
        let tiers = row["tiers"].as_array().unwrap();
        assert_eq!(ids.len(), tiers.len());
        for (id, expected) in ids.iter().zip(tiers) {
            let m = model(&json!({"id":id,"provider":row["provider"],"api":row["api"]}));
            let mut payload = json!({"model":id,"reasoning":{"effort":"high"}});
            let output = policy.request(&mut payload, Some(&m)).unwrap();
            assert_eq!(output["service_tier"], expected[0], "{row}: {id}");
            for (i, transport) in ["sse", "websocket"].into_iter().enumerate() {
                let mut options = ResponsesOptions {
                    transport: Some(transport.into()),
                    ..Default::default()
                };
                CodexExtension::prepare_response_options(config, &m, &mut options);
                assert_eq!(
                    json!(options.service_tier),
                    expected[i + 1],
                    "{row}: {id} {transport}"
                );
            }
        }
    }
}

#[cfg(unix)]
#[tokio::test]
async fn recorded_request_hooks_and_native_options() {
    use super::{
        Binding, ConfigOverride, ExtensionContext, Host, ModelSelect, ModelSelectSource, Runner,
    };
    use felan_runtime::{HostAgentRuntime, HostAgentRuntimeOptions};
    use std::sync::Arc;

    let fixture = parse(include_str!("../tests/request.json"));
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let runtime = Arc::new(
        HostAgentRuntime::new(
            root,
            HostAgentRuntimeOptions::new(root.join("session"), root.join("agent")),
        )
        .unwrap(),
    );
    for trace in fixture["traces"].as_array().unwrap() {
        let config = trace["overrides"].as_object().unwrap();
        let mut runner = Runner::new(|err| panic!("{err:?}"));
        runner
            .load(
                &CodexExtension,
                &[ConfigOverride {
                    extension_id: "codex".into(),
                    source: "fixture".into(),
                    values: config.clone(),
                }],
                Binding::new(runtime.clone(), Arc::new(Host::default())),
            )
            .await
            .unwrap();
        for row in trace["steps"].as_array().unwrap() {
            let ctx = ExtensionContext {
                model: row.get("model").map(model),
                ..Default::default()
            };
            if row["select"] == true {
                runner
                    .notify(
                        &mut ModelSelect {
                            model: ctx.model.clone().unwrap(),
                            previous_model: None,
                            source: ModelSelectSource::Set,
                        },
                        &ctx,
                    )
                    .await;
            }
            let expected = row.get("output").unwrap_or(&row["payload"]);
            let output = runner
                .before_provider_request(row["payload"].clone(), &ctx)
                .await;
            assert_eq!(
                felan_json::to_string(&output),
                felan_json::to_string(expected),
                "{}: {row}",
                trace["name"]
            );
            if let Some(m) = ctx.model.as_ref() {
                let mut options = row
                    .get("options")
                    .map_or_else(ResponsesOptions::default, |value| {
                        serde_json::from_value(value.clone()).unwrap()
                    });
                CodexExtension::prepare_response_options(config, m, &mut options);
                for (field, actual) in [
                    ("serviceTier", options.service_tier.as_deref()),
                    ("transport", options.transport.as_deref()),
                    ("textVerbosity", options.text_verbosity.as_deref()),
                    ("sessionId", options.session_id.as_deref()),
                ] {
                    assert_eq!(
                        actual,
                        row["native"][field].as_str(),
                        "{}: {field}: {row}",
                        trace["name"]
                    );
                }
            }
        }
    }
}
