#[test]
fn rejects_production_before_accessing_a_runtime() {
    let root = tempfile::Builder::new()
        .prefix("c4b-refusal-")
        .tempdir_in("/tmp")
        .unwrap();
    let runtime = root.path().join("rt");
    let home = root.path().join("home");
    let agent = runtime.join("agent");
    std::fs::create_dir(&home).unwrap();
    std::fs::create_dir_all(&agent).unwrap();
    let target = format!(
        r#"{{"kind":"production","directory":"{}"}}"#,
        runtime.display()
    );
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_felan-daemon"))
        .env_clear()
        .env("HOME", home)
        .env("FELAN_AGENT_DIR", agent)
        .env("TMPDIR", root.path())
        .args([&target, "--foreground"])
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(!runtime.join("runtime").exists());
    assert!(!root.path().join("coordinator").exists());
}
