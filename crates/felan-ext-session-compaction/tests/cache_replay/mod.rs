use super::*;
use serde_json::json;
use std::{io::ErrorKind, path::Path, process::Command};

#[test]
fn cache_state_matches_typescript() {
    let records = felan_json::parse(include_str!("../cache_cases.json")).unwrap();
    for case in records.as_array().unwrap() {
        let model: Option<Model> = serde_json::from_value(case["model"].clone()).unwrap();
        let state = prompt_cache_state(model.as_ref(), case["entries"].as_array().unwrap());
        let mut replay = json!({"cached":state.refreshed_at.is_some()});
        if let Some(refresh) = state.refreshed_at {
            replay["refreshedAt"] = json!(refresh);
        }
        if let Some((lifetime, source)) = state.lifetime {
            replay["lifetimeMs"] = json!(lifetime);
            replay["lifetimeSource"] = json!(match source {
                LifetimeSource::Declared => "declared",
                LifetimeSource::Reported => "reported",
            });
        }
        if let Some(expiry) = state.expires_at() {
            replay["expiresAt"] = json!(expiry);
        }
        assert_eq!(
            felan_json::to_string(&replay),
            felan_json::to_string(&case["expected"]),
            "{}",
            case["name"]
        );
    }
}

#[test]
#[cfg_attr(not(feature = "migration"), ignore = "needs the TypeScript original")]
fn verify_typescript_oracle_records() {
    let oracle = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/cache_oracle.mjs");
    match Command::new("node").arg(oracle).output() {
        Ok(result) => {
            let stderr = String::from_utf8_lossy(&result.stderr);
            assert!(result.status.success(), "{stderr}");
            if !stderr.is_empty() {
                eprint!("{stderr}");
            }
        }
        Err(error) if error.kind() == ErrorKind::NotFound => {
            eprintln!("SKIP: Node binary is missing.")
        }
        Err(error) => panic!("Node could not run the TypeScript oracle: {error}"),
    }
}
