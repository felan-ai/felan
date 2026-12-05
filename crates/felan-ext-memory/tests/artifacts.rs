use std::sync::atomic::{AtomicUsize, Ordering};

use felan_agent::CancellationToken;
use felan_ext_memory::{
    contracts::{MemoryArtifactLimits, MemoryInputSession, SessionCheckpoint},
    hydration::{create_memory_projection_snapshot, create_memory_snapshot},
    input_materializer::{MaterializeMemoryInputDeltaOptions, materialize_memory_input_delta},
    manifest::{
        create_memory_input_manifest, memory_input_session_ids, parse_memory_input_manifest,
    },
    schema::{create_memory_dreamer_instructions, format_memory_prompt_context},
    validation::{MemoryValidationOptions, ValidationMode, validate_memory_artifact},
};
use futures::{StreamExt, stream};
use serde::Serialize;
use serde_json::{Value, json};

fn fixture() -> Value {
    felan_json::parse(include_str!("artifacts.json")).unwrap()
}
fn same<T: Serialize>(actual: &T, expected: &Value, name: &Value) {
    assert_eq!(
        felan_json::serialize(actual).unwrap(),
        felan_json::to_string(expected),
        "{name}"
    );
}
fn outcome<T: Serialize>(result: Result<T, String>) -> Value {
    match result {
        Ok(value) => json!({"value":value}),
        Err(error) => json!({"error":error}),
    }
}

#[test]
#[cfg_attr(not(feature = "migration"), ignore = "needs the TypeScript original")]
fn typescript_artifact_oracle_is_current() {
    match std::process::Command::new("node")
        .arg(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/artifacts-oracle.mjs"
        ))
        .status()
    {
        Ok(status) => assert!(status.success()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            eprintln!("SKIP: node missing")
        }
        Err(error) => panic!("node: {error}"),
    }
}

#[test]
fn artifact_validation_projection_and_prompts_match_typescript() {
    let fixture = fixture();
    for test in fixture["artifactCases"].as_array().unwrap() {
        let o = &test["options"];
        let ids: Option<Vec<String>> =
            serde_json::from_value(o["sourceSessionIds"].clone()).unwrap();
        let limits = o.get("limits").map(|v| {
            let get = |key| v[key].as_u64().unwrap() as usize;
            MemoryArtifactLimits {
                max_files: get("maxFiles"),
                max_file_bytes: get("maxFileBytes"),
                max_total_bytes: get("maxTotalBytes"),
            }
        });
        let options = MemoryValidationOptions {
            limits,
            source_session_ids: ids.as_deref(),
            mode: if o["mode"] == "read" {
                ValidationMode::Read
            } else {
                ValidationMode::Strict
            },
            require_sources: o["requireSources"].as_bool(),
            memory_path: o["memoryPath"].as_str(),
        };
        same(
            &validate_memory_artifact(&test["artifact"], &options),
            &test["expected"],
            &test["name"],
        );
    }
    let prompt = &fixture["prompts"];
    let memory_path = prompt["memoryPath"].as_str().unwrap();
    let canonical = create_memory_snapshot(
        serde_json::from_value(prompt["input"].clone()).unwrap(),
        memory_path,
        &Default::default(),
    )
    .unwrap();
    same(
        &canonical,
        &prompt["canonical"],
        &json!("canonical snapshot"),
    );
    let projected =
        create_memory_projection_snapshot(canonical, prompt["targetPath"].as_str().unwrap())
            .unwrap();
    same(
        &projected,
        &prompt["projected"],
        &json!("projected snapshot"),
    );
    assert_eq!(
        format_memory_prompt_context(&projected, prompt["label"].as_str().unwrap()),
        prompt["prompt"]
    );
    for (i, classified) in [false, true].into_iter().enumerate() {
        assert_eq!(
            create_memory_dreamer_instructions(memory_path, "/scratch/input", "team", classified),
            prompt["dream"][i]
        );
    }
}

#[test]
fn input_manifest_matches_typescript() {
    let fixture = fixture();
    for test in fixture["manifests"].as_array().unwrap() {
        let actual = parse_memory_input_manifest(&test["input"]);
        if let Ok(actual) = &actual {
            assert_eq!(memory_input_session_ids(actual), ["A-root", "demo"]);
        }
        same(&outcome(actual), &test["expected"], &test["name"]);
    }
    for test in fixture["createManifest"].as_array().unwrap() {
        let input = &test["input"];
        let sessions: Vec<MemoryInputSession> =
            serde_json::from_value(input["sessions"].clone()).unwrap();
        let actual = create_memory_input_manifest(
            input["baseMemoryFingerprint"].as_str().unwrap(),
            &sessions,
            input["createdAt"].as_str(),
        );
        same(
            &outcome(actual),
            &test["expected"],
            &json!("create manifest"),
        );
    }
}

#[tokio::test]
async fn two_pass_materialization_matches_typescript() {
    for test in fixture()["materializer"].as_array().unwrap() {
        let original: Vec<String> = serde_json::from_value(test["lines"].clone()).unwrap();
        let replay: Option<Vec<String>> = serde_json::from_value(test["replay"].clone()).unwrap();
        let pass = AtomicUsize::new(0);
        let lines = || {
            stream::iter(
                if pass.fetch_add(1, Ordering::Relaxed) == 1 {
                    replay.as_deref().unwrap_or(&original)
                } else {
                    &original
                }
                .iter()
                .cloned()
                .map(Ok),
            )
            .boxed()
        };
        let checkpoint = serde_json::from_value(test["checkpoint"].clone()).unwrap();
        let previous: Option<SessionCheckpoint> =
            serde_json::from_value(test["previous"].clone()).unwrap();
        let signal = CancellationToken::new();
        if test["cancelled"] == true {
            signal.cancel();
        }
        let actual = materialize_memory_input_delta(MaterializeMemoryInputDeltaOptions {
            checkpoint: &checkpoint,
            previous_checkpoint: previous.as_ref(),
            max_output_bytes: test["maxOutputBytes"].as_u64().map(|n| n as usize),
            lines: &lines,
            signal: Some(&signal),
        })
        .await;
        same(&actual, &test["expected"], &test["name"]);
    }
}
