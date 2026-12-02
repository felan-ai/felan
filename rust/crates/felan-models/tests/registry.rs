use felan_models::{
    Context, ModelRegistry, StreamFn, StreamOptions, get_default_stream_fn, set_default_stream_fn,
};
use serde_json::json;
use std::{fs, process::Command};
#[tokio::test]
async fn registry_fixtures() {
    if std::env::var_os("FELAN_B6_REGISTRY_CHILD").is_none() {
        let status = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "registry_fixtures"])
            .env("FELAN_B6_REGISTRY_CHILD", "1")
            .env("FELAN_TEST_PROVIDER_KEY", "environment-fixture")
            .env("FELAN_TEST_HEADER", "env-header")
            .status()
            .unwrap();
        assert!(status.success());
        return;
    }
    let f = felan_json::parse(include_str!("registry.json")).unwrap();
    let dir = tempfile::tempdir_in("/tmp").unwrap();
    fs::write(
        dir.path().join("models.json"),
        format!("\u{feff}// models\n{}", felan_json::to_string(&f["cfg"])),
    )
    .unwrap();
    fs::write(
        dir.path().join("auth.json"),
        format!("\u{feff}{}", felan_json::to_string(&f["credentials"])),
    )
    .unwrap();
    let registry = ModelRegistry::load(dir.path());
    assert_eq!(registry.diagnostics(), &[] as &[String]);
    assert_eq!(
        felan_json::parse(&felan_json::serialize(&registry.get_all()).unwrap()).unwrap(),
        f["models"]
    );
    for (i, m) in registry.get_all().iter().enumerate() {
        let auth = registry
            .get_api_key_and_headers(m, &StreamOptions::default())
            .unwrap();
        let mut value = serde_json::to_value(auth).unwrap();
        value["ok"] = json!(true);
        assert_eq!(value, f["auth"][i]);
    }
    for (i, reference) in f["refs"].as_array().unwrap().iter().enumerate() {
        assert_eq!(
            json!(
                registry
                    .resolve_reference(reference.as_str().unwrap())
                    .map(|m| &m.id)
            ),
            f["resolutions"][i]
        );
    }
    fs::write(
        dir.path().join("auth.json"),
        felan_json::to_string(&f["changedCredentials"]),
    )
    .unwrap();
    let changed = registry
        .get_api_key_and_headers(
            registry.find("fixture-stored", "stored").unwrap(),
            &StreamOptions::default(),
        )
        .unwrap();
    let mut changed = json!(changed);
    changed["ok"] = true.into();
    assert_eq!(changed, f["changed"]);
    let missing = registry
        .stream(
            registry.find("fixture-no-key", "bare").unwrap(),
            &Context::default(),
            StreamOptions::default(),
        )
        .unwrap()
        .result()
        .await
        .unwrap();
    let mut missing = felan_json::parse(&felan_json::serialize(&missing).unwrap()).unwrap();
    missing["timestamp"] = json!(0);
    missing["durationMs"] = json!(0);
    assert_eq!(missing, f["missing"]);
    set_default_stream_fn(None);
    assert_eq!(
        get_default_stream_fn().err().as_deref(),
        f["missingDefault"].as_str()
    );
}
