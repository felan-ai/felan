use felan_client::{DaemonBuildMismatch, InstalledClientBuild, daemon_matches_installed_build};
use serde_json::Value;

#[test]
fn installed_build_decisions_match_original() {
    let records = felan_json::parse(include_str!("../cases/build-mismatch.json")).unwrap();
    let records = records.as_array().unwrap();
    for record in records {
        let value = &record["mismatch"];
        let mismatch = DaemonBuildMismatch {
            daemon_version: value["daemonVersion"].as_str().unwrap().into(),
            expected_daemon_version: value["expectedDaemonVersion"].as_str().map(str::to_owned),
            composition: value
                .get("composition")
                .map(|v| serde_json::from_value(v.clone()).unwrap()),
            expected_composition: None,
            active_work: value["activeWork"].as_u64(),
        };
        let installed: InstalledClientBuild =
            serde_json::from_value(record["installed"].clone()).unwrap();
        assert_eq!(
            Value::Bool(daemon_matches_installed_build(&mismatch, &installed)),
            record["expected"],
            "{}",
            record["name"]
        );
    }
    println!("{} installed-build decisions match", records.len());
}
