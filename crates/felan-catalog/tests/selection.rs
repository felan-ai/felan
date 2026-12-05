mod common;
use felan_catalog::{
    clamp_thinking_level,
    registry::{ModelRegistry, RequestAuthInput},
    resolver::resolve_cli,
};
use serde_json::json;

#[test]
#[cfg_attr(not(feature = "migration"), ignore = "needs the TypeScript original")]
fn configured_selection_headers_levels_and_errors_match_pi() {
    let Some(text) = common::node("tests/selection.mjs") else {
        return;
    };
    let matrix = felan_json::parse(&text).unwrap();
    let mut count = 0;
    for entry in matrix.as_array().unwrap() {
        let registry = ModelRegistry::from_json(
            &felan_json::to_string(&entry["config"]),
            "fixture/models.json",
        );
        assert!(
            registry.diagnostics().is_empty(),
            "{:?}",
            registry.diagnostics()
        );
        for c in entry["cases"].as_array().unwrap() {
            let options = &c["options"];
            let level = options["cliThinking"].as_str();
            let result = resolve_cli(
                options["cliProvider"].as_str(),
                c["text"].as_str(),
                level,
                options["inlineApiKey"] == true,
                registry.get_all(),
                |p| {
                    entry["usable"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .any(|key| key == p)
                },
            );
            let mut actual = json!(result);
            if let Some(model) = &result.model {
                actual["level"] = json!(clamp_thinking_level(
                    model,
                    level
                        .or(result.thinking_level.as_deref())
                        .unwrap_or("medium")
                ));
                let auth = registry.get_api_key_and_headers(model, RequestAuthInput::default());
                actual["auth"] = match auth {
                    Ok(a) => {
                        let mut value = json!(a);
                        value["ok"] = json!(true);
                        value
                    }
                    Err(error) => json!({"ok":false,"error":error}),
                };
            }
            assert_eq!(
                felan_json::parse(&felan_json::to_string(&actual)).unwrap(),
                c["expected"],
                "{} {}",
                c["text"],
                options
            );
            count += 1;
        }
    }
    assert!(count >= 150);
    eprintln!("checked {count} configured selections");
}
