use felan_auth::storage::AuthStorage;
use std::fs;

#[tokio::test]
async fn legacy_radius_auth_remains_unchanged() {
    let data =
        felan_json::parse(include_str!("../../felan-catalog/tests/legacy-radius.json")).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("auth.json");
    let storage = AuthStorage::new(&path);
    assert!(storage.legacy_radius_configs().unwrap().is_empty());
    assert!(!path.exists());
    let cases = data["cases"].as_array().unwrap();
    for case in cases {
        fs::write(&path, case["auth"].as_str().unwrap()).unwrap();
        let id = case["provider"].as_str().unwrap();
        assert_eq!(
            storage.read(id).await.unwrap(),
            case.get("credential").cloned(),
            "{}",
            case["name"]
        );
        let configs = storage.legacy_radius_configs().unwrap();
        let legacy = &case["credential"];
        assert_eq!(
            configs.get(id),
            if legacy["type"] == "oauth" {
                legacy.get("gatewayConfig")
            } else {
                None
            }
        );
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            case["authAfter"].as_str().unwrap()
        );
    }
    eprintln!("checked {} legacy Radius auth cases", cases.len());
}
