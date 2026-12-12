mod common;
use common::node;

use felan_catalog::{
    account_allows_model, builtin_catalog, clamp_thinking_level, default_model, env_api_key,
    find_env_keys, supported_thinking_levels,
};
use felan_models::{Context, StreamOptions, Usage, build_request, pricing::price_usage};
use serde::Deserialize;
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
    let ultra = "google-ai-ultra";
    assert!(default_model(ultra).is_some());
    assert!(catalog.provider(ultra).is_none());
    assert!(catalog.provider_models(ultra).is_empty());
    for (provider, id) in felan_catalog::default_models() {
        assert_eq!(
            catalog.find(provider, id).is_some(),
            provider != ultra,
            "{provider}/{id}"
        );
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
    eprintln!(
        "checked {} thinking, {} environment and {} account cases",
        cases.len(),
        oracle["environment"].as_array().unwrap().len(),
        oracle["account"].as_array().unwrap().len()
    );
}

#[test]
#[cfg_attr(not(feature = "migration"), ignore = "needs the TypeScript original")]
fn targeted_catalog_metadata_and_requests_match_pi() {
    let Some(text) = node("tests/targeted.mjs") else {
        return;
    };
    let oracle = felan_json::parse(&text).unwrap();
    let catalog = builtin_catalog();
    let ultra = &oracle["ultra"];
    let provider = ultra["provider"].as_str().unwrap();
    assert_eq!(
        json!(catalog.provider(provider).is_some()),
        ultra["registered"]
    );
    assert_eq!(json!(default_model(provider)), ultra["defaultId"]);
    for id in ultra["staticIds"].as_array().unwrap() {
        assert!(
            catalog.find(provider, id.as_str().unwrap()).is_none(),
            "{provider}/{id}"
        );
    }

    let metadata = oracle["metadata"].as_array().unwrap();
    for case in metadata {
        let provider = case["provider"].as_str().unwrap();
        let actual = catalog
            .provider_models(provider)
            .iter()
            .find(|m| m["id"] == case["id"] && m["type"] == case["type"]);
        assert_eq!(
            actual.unwrap_or(&Value::Null),
            &case["model"],
            "{provider}/{}",
            case["id"]
        );
    }
    for (api, count) in oracle["imageCounts"].as_object().unwrap() {
        let actual = catalog
            .provider_models("openrouter")
            .iter()
            .filter(|m| m["type"] == "image" && m["api"] == api.as_str())
            .count();
        assert_eq!(&json!(actual), count, "{api}");
    }

    let astra = oracle["astra"].as_array().unwrap();
    let actual_astra: Vec<_> = catalog
        .models()
        .iter()
        .filter(|m| m.id.contains("gpt-6.3-astra"))
        .collect();
    assert_eq!(actual_astra.len(), astra.len());
    for (model, case) in actual_astra.into_iter().zip(astra) {
        let actual = json!({
            "provider": model.provider, "id": model.id, "map": model.thinking_level_map,
            "levels": supported_thinking_levels(model).collect::<Vec<_>>(),
            "off": clamp_thinking_level(model, "off"), "minimal": clamp_thinking_level(model, "minimal"),
        });
        assert_eq!(actual, *case, "{}/{}", model.provider, model.id);
    }

    let priced = &catalog.find("openai", "gpt-6.3-astra").unwrap().cost;
    let pricing = oracle["pricing"].as_array().unwrap();
    for case in pricing {
        let mut actual = Usage::deserialize(&case["usage"]).unwrap();
        price_usage(&mut actual, priced, None);
        assert_eq!(
            felan_json::to_string(&json!(actual.cost)),
            felan_json::to_string(&case["cost"]),
            "gpt-6.3-astra pricing at threshold plus {}",
            case["delta"]
        );
    }

    let qwen = &oracle["qwen"];
    let model = catalog
        .find(
            qwen["provider"].as_str().unwrap(),
            qwen["id"].as_str().unwrap(),
        )
        .unwrap();
    let context = Context::deserialize(&qwen["context"]).unwrap();
    let options = StreamOptions::deserialize(&qwen["options"]).unwrap();
    let qwen_cases = qwen["cases"].as_array().unwrap();
    for case in qwen_cases {
        let mut model = model.clone();
        if case["nullOff"] == true {
            model
                .thinking_level_map
                .get_or_insert_default()
                .insert("off".into(), None);
        }
        let payload = build_request(&model, &context, &options).unwrap();
        let field = case["budgetField"].as_str().unwrap();
        assert!(case.get("budget").is_some());
        assert_eq!(
            felan_json::to_string(&payload[field]),
            felan_json::to_string(&case["budget"])
        );
        assert_eq!(
            json!(supported_thinking_levels(&model).collect::<Vec<_>>()),
            case["levels"]
        );
        assert_eq!(json!(clamp_thinking_level(&model, "off")), case["off"]);
    }
    eprintln!(
        "checked {} metadata, {} Astra, {} pricing and {} Qwen cases",
        metadata.len(),
        astra.len(),
        pricing.len(),
        qwen_cases.len()
    );
}
