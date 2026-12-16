#![cfg(unix)]

#[test]
fn foreground_host_failures_match_the_original_without_the_comparison_wrapper() {
    let cases = felan_json::parse(include_str!("start-failure.json")).unwrap();
    for case in cases.as_array().unwrap() {
        let root = tempfile::Builder::new()
            .prefix("felan-start-failure-")
            .tempdir_in("/tmp")
            .unwrap();
        let directory = root.path().join("rt");
        let home = root.path().join("home");
        let agent = directory.join("agent");
        std::fs::create_dir_all(&agent).unwrap();
        std::fs::create_dir(&home).unwrap();
        let host = root.path().join("host.json");
        if let Some(content) = case["content"].as_str() {
            std::fs::write(&host, content).unwrap();
        }
        let target = serde_json::json!({
            "kind": "isolated", "directory": directory,
            "namespaceId": "start-failure", "storeRoots": [directory]
        });
        let output = std::process::Command::new(env!("CARGO_BIN_EXE_felan-daemon"))
            .env_clear()
            .env("HOME", home)
            .env("FELAN_AGENT_DIR", agent)
            .env("TMPDIR", root.path())
            .env("FELAN_DEPENDENCY_INSTALLS", "deny")
            .env("FELAN_DAEMON_FIXTURE_HOST_IO", "1")
            .arg(felan_json::to_string(&target))
            .args(["--foreground", "--host-config"])
            .arg(host)
            .output()
            .unwrap();
        assert_eq!(
            output.status.code(),
            case["status"].as_i64().map(|n| n as i32),
            "{}",
            case["name"]
        );
        assert_eq!(
            String::from_utf8(output.stdout).unwrap(),
            case["stdout"].as_str().unwrap(),
            "{}",
            case["name"]
        );
        assert_eq!(
            String::from_utf8(output.stderr).unwrap(),
            case["stderr"].as_str().unwrap(),
            "{}",
            case["name"]
        );
    }
}
