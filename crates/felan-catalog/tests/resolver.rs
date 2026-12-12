mod common;

#[test]
#[cfg_attr(not(feature = "migration"), ignore = "needs the TypeScript original")]
fn scope_recording_matches_installed_pi_minimatch() {
    let Some(text) = common::node("tests/scope.mjs") else {
        return;
    };
    assert_eq!(text, include_str!("scope.json"));
}
use felan_catalog::{Model, resolver::*};
use serde_json::{Value, json};

#[test]
#[cfg_attr(not(feature = "migration"), ignore = "needs the TypeScript original")]
fn references_scope_cli_and_initial_settings_match_pi() {
    let Some(text) = common::node("tests/resolver.mjs") else {
        return;
    };
    let matrix = felan_json::parse(&text).unwrap();
    let models: Vec<Model> = serde_json::from_value(matrix["models"].clone()).unwrap();
    let cases = matrix["cases"].as_array().unwrap();
    assert!(cases.len() >= 150);
    for (i, c) in cases.iter().enumerate() {
        let usable = |p: &str| {
            c["usable"]
                .as_array()
                .is_some_and(|keys| keys.iter().any(|k| k == p))
        };
        let input = &c["input"];
        let level = input["cliThinking"].as_str();
        let patterns: Vec<&str> = c["patterns"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|p| p.as_str().unwrap())
            .collect();
        let actual = match c["kind"].as_str().unwrap() {
            "reference" => {
                let r = &c["request"];
                let req = ReferenceRequest {
                    text: r["text"].as_str().unwrap(),
                    provider: r["provider"].as_str(),
                    fuzzy: r["fuzzy"].as_bool().unwrap(),
                    thinking_suffix: match r["thinkingSuffix"].as_str().unwrap() {
                        "none" => ThinkingSuffix::None,
                        "strict" => ThinkingSuffix::Strict,
                        _ => ThinkingSuffix::Lenient,
                    },
                };
                json!(resolve_reference(&req, &models, usable))
            }
            "cli" => json!(resolve_cli(
                input["cliProvider"].as_str(),
                input["cliModel"].as_str(),
                level,
                input["inlineApiKey"] == true,
                &models,
                usable
            )),
            "scope" => json!(resolve_scope(&patterns, &models)),
            "initial" => {
                let settings = InitialSettings {
                    continuing: input["isContinuing"] == true,
                    default_provider: input["defaultProvider"].as_str(),
                    default_id: input["defaultModelId"].as_str(),
                    default_thinking: input["defaultThinkingLevel"].as_str(),
                    model_thinking_levels: serde_json::from_value(
                        input["modelThinkingLevels"].clone(),
                    )
                    .unwrap(),
                };
                let scope = resolve_scope(&patterns, &models);
                let available: Vec<_> = models.iter().filter(|m| usable(&m.provider)).collect();
                json!(initial_model(
                    &settings,
                    &scope.scoped_models,
                    &models,
                    &available,
                    usable
                ))
            }
            other => panic!("unknown case {other}"),
        };
        let normalized: Value = felan_json::parse(&felan_json::to_string(&actual)).unwrap();
        assert_eq!(
            normalized, c["expected"],
            "case {i}: {} {} {} {} {}",
            c["name"], c["kind"], c["request"], c["input"], c["patterns"]
        );
    }
    eprintln!("checked {} resolver cases", cases.len());
}
