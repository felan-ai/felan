//! The copied release data must follow the TypeScript packages until they are retired.

fn package_version(path: &str) -> String {
    let manifest = std::fs::read_to_string(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .join(path),
    )
    .unwrap();
    felan_json::parse(&manifest).unwrap()["version"]
        .as_str()
        .unwrap()
        .to_owned()
}

#[test]
#[cfg_attr(not(feature = "migration"), ignore = "needs the TypeScript original")]
fn versions_match_the_typescript_packages() {
    assert_eq!(
        felan_protocol::release::MANAGER_VERSION,
        package_version("original/apps/felan/package.json")
    );
    assert_eq!(
        felan_protocol::release::DAEMON_VERSION,
        package_version("original/apps/daemon/package.json")
    );
    let manifest = std::fs::read_to_string(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../original/apps/felan/package.json"),
    )
    .unwrap();
    assert_eq!(
        felan_json::parse(&manifest).unwrap()["name"],
        felan_protocol::release::MANAGER_PACKAGE
    );
}
