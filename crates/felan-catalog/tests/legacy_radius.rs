use felan_catalog::{host::FileModelsStore, registry::ModelRegistry};
use serde_json::json;
use std::fs;

#[test]
fn legacy_radius_models_and_cache_match_pi() {
    let data = felan_json::parse(include_str!("legacy-radius.json")).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("models.json");
    fs::write(&path, felan_json::to_string(&data["config"])).unwrap();
    let cases = data["cases"].as_array().unwrap();
    for (i, case) in cases.iter().enumerate() {
        let provider = case["provider"].as_str().unwrap();
        let store_path = dir.path().join(format!("{i}-models-store.json"));
        fs::write(&store_path, felan_json::to_string(&case["stored"])).unwrap();
        let store = FileModelsStore::new(store_path);
        let configs = if case["credential"]["type"] == "oauth" {
            json!({provider: case["credential"]["gatewayConfig"]})
        } else {
            json!({})
        };
        let (catalog, imports) = ModelRegistry::load_with_legacy_radius(
            &path,
            Some(&store.load().unwrap()),
            configs.as_object().unwrap(),
            data["now"].as_u64().unwrap(),
        );
        store.write_missing(imports).unwrap();
        assert_eq!(
            store.read(provider).unwrap(),
            case.get("persisted").cloned(),
            "cache: {}",
            case["name"]
        );
        assert_eq!(
            catalog.provider_models(provider),
            case["models"].as_array().unwrap(),
            "list: {}",
            case["name"]
        );
        let reopened = ModelRegistry::load_with_store(&path, Some(&store.load().unwrap()));
        assert_eq!(
            catalog.provider_models(provider),
            reopened.provider_models(provider),
            "reopen: {}",
            case["name"]
        );
        if let Some(entry) = case.get("persisted") {
            let mut newer = entry.clone();
            newer["checkedAt"] = 1.into();
            store.write(provider, newer.clone()).unwrap();
            let imports = json!({provider: entry}).as_object().unwrap().clone();
            store.write_missing(imports).unwrap();
            assert_eq!(store.read(provider).unwrap(), Some(newer));
        }
    }
    eprintln!("checked {} legacy Radius catalog cases", cases.len());
}
