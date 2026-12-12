use std::{io::ErrorKind, path::Path, process::Command};

use felan_catalog::{
    Model, builtin_catalog,
    host::ModelsCache,
    registry::{ModelRegistry, RequestAuth, RequestAuthInput},
};
use indexmap::{IndexMap, IndexSet};
use serde::Deserialize;
use serde_json::{Value, json};

fn oracle() -> Option<Value> {
    let scratch = tempfile::tempdir_in(if cfg!(windows) {
        std::env::temp_dir()
    } else {
        "/tmp".into()
    })
    .unwrap();
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/registry.mjs");
    let output = Command::new("node")
        .arg(path)
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .env("HOME", scratch.path())
        .env("USERPROFILE", scratch.path())
        .env("TMPDIR", scratch.path())
        .env("TEMP", scratch.path())
        .env("FELAN_AGENT_DIR", scratch.path().join("agent"))
        .output();
    let output = match output {
        Err(e) if e.kind() == ErrorKind::NotFound => {
            eprintln!("Skipping registry oracle: node is missing.");
            return None;
        }
        result => result.unwrap(),
    };
    if output.status.code() == Some(77) {
        eprint!("{}", String::from_utf8_lossy(&output.stderr));
        return None;
    }
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    Some(felan_json::parse(std::str::from_utf8(&output.stdout).unwrap()).unwrap())
}

fn strings(value: &Value) -> Option<IndexMap<String, String>> {
    value.as_object().map(|map| {
        map.iter()
            .map(|(key, value)| (key.clone(), value.as_str().unwrap().into()))
            .collect()
    })
}

#[test]
#[cfg_attr(not(feature = "migration"), ignore = "needs the TypeScript original")]
fn offline_registry_matches_pi_models_json() {
    let Some(cases) = oracle() else { return };
    for test in cases.as_array().unwrap() {
        let name = test["name"].as_str().unwrap();
        let store = test
            .get("store")
            .map(|store| ModelsCache::from_json(&felan_json::to_string(store)).unwrap());
        let registry = ModelRegistry::from_json_with_store(
            test["source"].as_str().unwrap(),
            "models.json",
            store.as_ref(),
        );
        let mut diagnostic = registry.error();
        if test["phaseOnly"] == true {
            diagnostic = diagnostic.map(|err| err.split([':', '\n']).next().unwrap().to_owned());
        }
        let expected = &test["expected"];
        assert_eq!(
            json!(diagnostic),
            expected["diagnostic"],
            "{name}: diagnostics"
        );
        let provider_order = registry
            .get_all()
            .map(|m| &m.provider)
            .collect::<IndexSet<_>>();
        let pi_order = expected["providerOrder"].as_array().unwrap();
        let (ultra, common): (Vec<_>, Vec<_>) = pi_order
            .iter()
            .partition(|p| p.as_str() == Some("google-ai-ultra"));
        assert_eq!(ultra.len(), 1, "{name}: Pi's runtime registers Ultra");
        assert!(registry.provider("google-ai-ultra").is_none());
        assert_eq!(
            json!(provider_order),
            json!(common),
            "{name}: provider order"
        );
        for (i, entry) in expected["selectedProviders"]
            .as_array()
            .unwrap()
            .iter()
            .enumerate()
        {
            let id = test["providers"][i].as_str().unwrap();
            let actual = registry
                .provider(id)
                .map(|p| {
                    let order: Vec<_> = registry
                        .provider_models(id)
                        .iter()
                        .map(|m| {
                            [
                                m["type"].as_str().unwrap_or("chat"),
                                m["id"].as_str().unwrap(),
                            ]
                        })
                        .collect();
                    json!([id, {"definition":p,"order":order}])
                })
                .unwrap_or_else(|| json!([id, null]));
            assert_eq!(&actual, entry, "{name}: provider {id}");
        }
        let env = strings(&test["env"]);
        let request_env = strings(&test["overrides"]["env"]);
        for (i, reference) in test["refs"].as_array().unwrap().iter().enumerate() {
            let provider = reference[0].as_str().unwrap();
            let id = reference[1].as_str().unwrap();
            let kind = reference[2].as_str().unwrap_or("chat");
            let expected = &expected["results"][i];
            let raw = registry.find_of_type(kind, provider, id);
            assert_eq!(
                felan_json::to_string(raw.unwrap_or(&Value::Null)),
                felan_json::to_string(&expected["model"]),
                "{name}: {kind} model {provider}/{id}"
            );
            if kind != "chat" {
                continue;
            }
            let actual = registry.find(provider, id);
            let want = (!expected["model"].is_null())
                .then(|| Model::deserialize(&expected["model"]).unwrap());
            assert_eq!(
                actual,
                want.as_ref(),
                "{name}: selectable model {provider}/{id}"
            );
            let Some(model) = actual else { continue };
            let oauth_auth = test.get("hostAuth").map(|host| RequestAuth {
                api_key: host["apiKey"].as_str().map(str::to_owned),
                base_url: host["baseUrl"].as_str().map(str::to_owned),
                ..Default::default()
            });
            let input = RequestAuthInput {
                env: env.as_ref(),
                credential: test["credentials"].get(provider),
                oauth_auth: oauth_auth.as_ref(),
                api_key: test["overrides"]["apiKey"].as_str(),
                request_env: request_env.as_ref(),
                ..Default::default()
            };
            let result = if test.get("overrides").is_some() {
                registry.resolve_auth(model, input)
            } else {
                registry.get_api_key_and_headers(model, input).map(Some)
            };
            let result = match result {
                Ok(Some(auth)) => {
                    let mut value = json!({"ok":true});
                    value.as_object_mut().unwrap().extend(
                        serde_json::to_value(auth)
                            .unwrap()
                            .as_object()
                            .unwrap()
                            .clone(),
                    );
                    value
                }
                Ok(None) => Value::Null,
                Err(error) => json!({"ok":false,"error":error}),
            };
            assert_eq!(
                felan_json::to_string(&result),
                felan_json::to_string(&expected["auth"]),
                "{name}: request auth for {provider}/{id}"
            );
        }
    }
    eprintln!(
        "checked {} offline registry cases",
        cases.as_array().unwrap().len()
    );
}

#[test]
fn missing_config_uses_builtin_registry() {
    let scratch = tempfile::tempdir_in(if cfg!(windows) {
        std::env::temp_dir()
    } else {
        "/tmp".into()
    })
    .unwrap();
    let registry = ModelRegistry::load(scratch.path().join("absent-models.json"));
    assert!(registry.diagnostics().is_empty());
    let catalog = builtin_catalog();
    assert!(registry.providers().eq(catalog.providers()));
    assert!(registry.get_all().eq(catalog.models()));
}

#[test]
fn host_controls_command_resolution() {
    let registry = ModelRegistry::from_json(
        r#"{"providers":{"custom":{"api":"openai-completions","baseUrl":"https://fixture.invalid",
            "apiKey":"!fixture key","headers":{"X-Header":"!fixture header"},"models":[{"id":"m"}]}}}"#,
        "models.json",
    );
    let model = registry.find("custom", "m").unwrap();
    assert!(
        registry
            .get_api_key_and_headers(model, RequestAuthInput::default())
            .is_err()
    );
    let command = |text: &str| Some(format!("\n\t{text} \n"));
    let auth = registry
        .get_api_key_and_headers(
            model,
            RequestAuthInput {
                command: Some(&command),
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(auth.api_key.as_deref(), Some("fixture key"));
    assert_eq!(auth.headers["X-Header"], "fixture header");
}

#[test]
fn anthropic_auth_selection_matches_pi() {
    let cases = felan_json::parse(include_str!("federation-auth.json")).unwrap();
    let registry = ModelRegistry::default();
    let model = registry.find("anthropic", "claude-haiku-4-5").unwrap();
    for case in cases.as_array().unwrap() {
        let env = strings(&case["env"]);
        let request_env = strings(&case["requestEnv"]);
        let result = registry
            .resolve_auth(
                model,
                RequestAuthInput {
                    env: env.as_ref(),
                    request_env: request_env.as_ref(),
                    credential: case.get("credential"),
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(json!(result), case["expected"], "{}", case["name"]);
    }
}
