mod common;
use common::node;

use felan_catalog::{
    account_allows_model, builtin_catalog, clamp_thinking_level, env_api_key, find_env_keys,
    supported_thinking_levels,
};
use serde_json::{Value, json};

#[test]
#[cfg_attr(not(feature = "migration"), ignore = "needs the TypeScript original")]
fn generated_catalog_matches_every_installed_provider_and_model() {
    let Some(text) = node("scripts/generate.mjs") else {
        return;
    };
    let pi = felan_json::parse(&text).unwrap();
    let catalog = builtin_catalog();
    let providers = pi["providers"].as_array().unwrap();
    assert_eq!(catalog.providers().len(), providers.len());
    let mut chats = 0;
    for (id, p) in catalog.providers().zip(providers) {
        assert_eq!(id, p["definition"]["id"]);
        assert_eq!(catalog.provider(id).unwrap(), &p["definition"]);
        let expected = p["models"].as_array().unwrap();
        let actual = catalog.provider_models(id);
        assert_eq!(actual.len(), expected.len(), "{id}");
        for (m, data) in actual.iter().zip(expected) {
            assert_eq!(m, data, "{id}/{}", data["id"]);
            if data["type"] == "chat" {
                assert!(std::ptr::eq(
                    &catalog.models()[chats],
                    catalog.find(id, data["id"].as_str().unwrap()).unwrap()
                ));
                chats += 1;
            }
        }
    }
    assert_eq!(catalog.models().len(), chats);
    assert!(
        text == include_str!("../data/catalog.json"),
        "catalog differs from generator output; regenerate data/catalog.json"
    );
}

#[test]
fn builtin_snapshot_loads_without_node() {
    let catalog = builtin_catalog();
    for (provider, id) in felan_catalog::default_models() {
        assert!(catalog.find(provider, id).is_some(), "{provider}/{id}");
    }
    assert!(!catalog.models().is_empty());
}

#[test]
#[cfg_attr(not(feature = "migration"), ignore = "needs the TypeScript original")]
fn offline_catalog_restoration_matches_pi() {
    let Some(text) = node("tests/restored.mjs") else {
        return;
    };
    let catalog = builtin_catalog();
    let data = felan_json::parse(&text).unwrap();
    let cases = data.as_array().unwrap();
    for case in cases {
        let provider = case["id"].as_str().unwrap();
        let stored = case.get("stored").filter(|v| !v.is_null());
        let restored = felan_catalog::restored_models(
            provider,
            catalog.provider_models(provider),
            stored,
            Some(catalog.generated_at()),
        );
        let actual: Vec<_> = restored
            .iter()
            .map(|m| [&m["type"], &m["id"], &m["name"], &m["api"]])
            .collect();
        assert_eq!(
            json!(actual),
            case["expected"],
            "{}: {stored:?}",
            case["name"]
        );
    }
    eprintln!("checked {} offline catalog cases", cases.len());
}

#[test]
#[cfg_attr(not(feature = "migration"), ignore = "needs the TypeScript original")]
fn thinking_levels_environment_and_account_filters_match_pi() {
    let Some(text) = node("tests/builtin.mjs") else {
        return;
    };
    let oracle = felan_json::parse(&text).unwrap();
    let catalog = builtin_catalog();
    let cases = oracle["thinking"].as_array().unwrap();
    assert_eq!(cases.len(), catalog.models().len());
    for c in cases {
        let model = catalog
            .find(c["provider"].as_str().unwrap(), c["id"].as_str().unwrap())
            .unwrap();
        assert_eq!(
            json!(supported_thinking_levels(model).collect::<Vec<_>>()),
            c["levels"]
        );
        let levels = [
            "off", "minimal", "low", "medium", "high", "xhigh", "max", "unknown",
        ];
        assert_eq!(
            json!(levels.map(|level| clamp_thinking_level(model, level))),
            c["clamped"]
        );
    }
    for c in oracle["environment"].as_array().unwrap() {
        let provider = c["provider"].as_str().unwrap();
        let env = serde_json::from_value(c["env"].clone()).unwrap();
        assert_eq!(
            json!(find_env_keys(provider, &env).collect::<Vec<_>>()),
            c["keys"],
            "{c}"
        );
        assert_eq!(
            json!(env_api_key(
                provider,
                &env,
                c["adcExists"].as_bool().unwrap()
            )),
            c["key"],
            "{c}"
        );
    }
    for c in oracle["account"].as_array().unwrap() {
        let p = c["provider"].as_str().unwrap();
        let allowed: Vec<[&Value; 2]> = catalog
            .provider_models(p)
            .iter()
            .filter(|m| {
                account_allows_model(
                    p,
                    m["id"].as_str().unwrap(),
                    m["type"].as_str().unwrap(),
                    &c["credential"],
                )
            })
            .map(|m| [&m["type"], &m["id"]])
            .collect();
        assert_eq!(json!(allowed), c["allowed"], "{c}");
    }
}
