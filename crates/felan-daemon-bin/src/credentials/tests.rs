use super::*;
use std::{fs, os::unix::fs::symlink};

fn fixture() -> tempfile::TempDir {
    tempfile::Builder::new()
        .prefix("felan-credentials-")
        .tempdir_in("/tmp")
        .unwrap()
}

#[test]
fn session_catalog_skips_unrelated_json_and_preserves_overlays() {
    use felan_ext_discretestack::data::DISCRETESTACK_MODELS;

    let root = fixture();
    let path = root.path().join("models.json");
    assert!(overlay_catalog(&path).is_none());
    fs::write(&path, r#"{"providers":{}}"#).unwrap();
    assert!(overlay_catalog(&path).is_none());
    for config in [
        r#"{"providers":{"discret\u0065stack":{"modelOverrides":{"discretestack-max":{"name":"Fixture"}}}}}"#,
        r#"{"providers":{"discretestack":{"modelOverrides":{"discretestack-max":{"name":"Fixture",}}}}}"#,
    ] {
        fs::write(&path, config).unwrap();
        let models = |catalog: ModelRegistry| {
            catalog
                .overlay_native_models(DISCRETESTACK_PROVIDER_ID, &*DISCRETESTACK_MODELS)
                .unwrap()
                .unwrap()
        };
        assert_eq!(
            models(overlay_catalog(&path).unwrap()),
            models(ModelRegistry::load(&path))
        );
    }
}

#[tokio::test]
async fn only_looks_up_discretestack_from_the_isolated_agent_directory() {
    let root = fixture();
    let agent = root.path().join("agent");
    fs::create_dir(&agent).unwrap();
    let lookup = StoredCredentials::open(&agent).unwrap();
    let auth = agent.join("auth.json");
    assert!(lookup.read().await.unwrap().is_none());
    assert!(!auth.exists());
    fs::write(
        &auth,
        r#"{"other":{"type":"api_key","key":"other-fixture-key"}}"#,
    )
    .unwrap();
    assert!(lookup.read().await.unwrap().is_none());
    let next = agent.join("next.json");
    fs::write(&next, r#"{"discretestack":{"type":"api_key","key":"fixture-key","env":{"DISCRETESTACK_KEY_TYPE":"provider"}}}"#).unwrap();
    fs::rename(next, auth).unwrap();
    let Some(Credential::ApiKey { key, env }) = lookup.read().await.unwrap() else {
        panic!("missing stored DiscreteStack key");
    };
    assert_eq!(key, "fixture-key");
    assert_eq!(env["DISCRETESTACK_KEY_TYPE"], "provider");
}

#[tokio::test]
async fn resolves_stored_key_templates_and_keeps_unresolved_rows() {
    let root = fixture();
    let auth = root.path().join("auth.json");
    let lookup = StoredCredentials::open(root.path()).unwrap();
    fs::write(
        &auth,
        r#"{"discretestack":{"type":"api_key","key":"${TOKEN}$$","env":{"TOKEN":"fixture","DISCRETESTACK_KEY_TYPE":"provider"}}}"#,
    )
    .unwrap();
    let Some(Credential::ApiKey { key, env }) = lookup.read().await.unwrap() else {
        panic!("missing stored DiscreteStack key");
    };
    assert_eq!(key, "fixture$");
    assert_eq!(env["DISCRETESTACK_KEY_TYPE"], "provider");

    fs::write(
        auth,
        r#"{"discretestack":{"type":"api_key","key":"${FELAN_TEST_MISSING_DISCRETESTACK_TOKEN}"}}"#,
    )
    .unwrap();
    let Some(Credential::ApiKey { key, .. }) = lookup.read().await.unwrap() else {
        panic!("unresolved stored credential was lost");
    };
    assert!(key.is_empty());
}

#[tokio::test]
async fn rejects_symlinks_hardlinks_and_oversized_auth_files() {
    let root = fixture();
    let agent = root.path().join("agent");
    fs::create_dir(&agent).unwrap();
    let auth = agent.join("auth.json");
    let outside = root.path().join("auth.json");
    fs::write(
        &outside,
        r#"{"discretestack":{"type":"api_key","key":"outside-fixture-key"}}"#,
    )
    .unwrap();
    let lookup = StoredCredentials::open(&agent).unwrap();
    symlink(&outside, &auth).unwrap();
    assert_eq!(lookup.read().await.err().as_deref(), Some(READ_FAILED));
    fs::remove_file(&auth).unwrap();
    fs::hard_link(&outside, &auth).unwrap();
    assert_eq!(lookup.read().await.err().as_deref(), Some(READ_FAILED));
    fs::remove_file(&auth).unwrap();
    File::create(&auth).unwrap().set_len(MAX_BYTES + 1).unwrap();
    assert_eq!(lookup.read().await.err().as_deref(), Some(READ_FAILED));
}

#[tokio::test]
async fn runs_a_stored_command_key_once_and_again_after_it_is_forgotten() {
    let root = fixture();
    let runs = root.path().join("runs");
    let command = format!(
        "printf x >> '{}'; printf ' fixture-command-key\\n'",
        runs.display()
    );
    let row =
        serde_json::json!({"discretestack": {"type": "api_key", "key": format!("!{command}")}});
    fs::write(root.path().join("auth.json"), row.to_string()).unwrap();
    let lookup = StoredCredentials::open(root.path()).unwrap();
    for _ in 0..2 {
        let Some(Credential::ApiKey { key, .. }) = lookup.read().await.unwrap() else {
            panic!("missing stored DiscreteStack key");
        };
        assert_eq!(key, "fixture-command-key");
    }
    assert_eq!(fs::read_to_string(&runs).unwrap(), "x");
    felan_auth::resolve::forget_command(&format!("!{command}"));
    assert!(lookup.read().await.unwrap().is_some());
    assert_eq!(fs::read_to_string(&runs).unwrap(), "xx");
}

#[tokio::test]
async fn a_failing_stored_command_key_leaves_the_key_empty() {
    let root = fixture();
    let command = format!("exit 3 # {}", root.path().display());
    let row =
        serde_json::json!({"discretestack": {"type": "api_key", "key": format!("!{command}")}});
    fs::write(root.path().join("auth.json"), row.to_string()).unwrap();
    let lookup = StoredCredentials::open(root.path()).unwrap();
    let Some(Credential::ApiKey { key, .. }) = lookup.read().await.unwrap() else {
        panic!("unresolved stored credential was lost");
    };
    assert!(key.is_empty());
}

#[tokio::test]
async fn host_provider_uses_extension_models_and_stored_credentials() {
    use felan_ext_discretestack::data::DISCRETESTACK_MODELS;
    use felan_runtime::{HostAgentRuntime, HostAgentRuntimeOptions};

    let root = fixture();
    let path = root.path();
    let credentials = Arc::new(StoredCredentials::open(path).unwrap());
    let native = discretestack_host_provider(credentials);
    let runtime = HostAgentRuntime::new(path, HostAgentRuntimeOptions::new(path, path)).unwrap();
    let provider = (native.create)(Arc::new(runtime));
    assert_eq!(provider.models(), &*DISCRETESTACK_MODELS);
    fs::write(
        path.join("auth.json"),
        r#"{"discretestack":{"type":"api_key","key":"fixture-key","env":{"DISCRETESTACK_KEY_TYPE":"provider"}}}"#,
    )
    .unwrap();
    assert!(provider.configured().await.unwrap());
    let auth = provider
        .resolve_auth(&provider.models()[0], &Default::default())
        .await
        .unwrap();
    assert_eq!(auth.api_key.as_deref(), Some("fixture-key"));
    assert_eq!(auth.env["DISCRETESTACK_KEY_TYPE"], "provider");
}
