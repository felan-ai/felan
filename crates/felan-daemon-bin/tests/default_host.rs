//! The default host configuration is a copy of the TypeScript one until that build is retired.

#[test]
#[cfg_attr(not(feature = "migration"), ignore = "needs the TypeScript original")]
fn default_host_matches_the_typescript_host() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    assert_eq!(
        std::fs::read(root.join("src/host.json")).unwrap(),
        std::fs::read(root.join("../../original/apps/felan/src/host.json")).unwrap()
    );
}
