#![cfg(unix)]
use felan_protocol::JsonValue as Value;
use felan_voice_runtime::{
    endpoint::{check_voice_directory, voice_endpoint_for},
    ownership::claim_unix_listener,
    terminal_focus::{observe_terminal_focus, terminal_focus},
};
use serde_json::json;
use std::{
    fs,
    os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt, symlink},
    path::Path,
};
fn cases() -> Vec<Value> {
    felan_json::parse(include_str!("cases.json")).unwrap()["cases"]
        .as_array()
        .unwrap()
        .clone()
}
fn outcome<T: serde::Serialize>(result: Result<T, felan_voice_runtime::VoiceError>) -> Value {
    match result {
        Ok(value) => json!({"value":value}),
        Err(error) => json!({"error":error.0}),
    }
}
/// The cases are recorded on macOS, where `/tmp` is a link into `/private`. Elsewhere the original
/// resolves the same paths without that prefix.
fn recorded(value: &Value) -> Value {
    if cfg!(target_os = "macos") {
        return value.clone();
    }
    felan_json::parse(
        &felan_json::to_string(value)
            .replace("/private/tmp/", "/tmp/")
            .replace("/private$ROOT", "$ROOT"),
    )
    .unwrap()
}
fn normalize(value: Value, root: &Path) -> Value {
    felan_json::parse(
        &felan_json::to_string(&value)
            .replace(root.to_str().unwrap().trim_end_matches('/'), "$ROOT"),
    )
    .unwrap()
}
#[test]
fn recorded_endpoint_and_focus() {
    let cwd = std::env::current_dir().unwrap();
    std::env::set_current_dir("/tmp").unwrap();
    let mut matched = 0;
    for case in cases() {
        let input = &case["input"];
        let actual = match case["kind"].as_str().unwrap() {
            "endpoint" => {
                let agent = Path::new(input["agentDir"].as_str().unwrap());
                let agent = if agent.is_absolute() {
                    agent.to_owned()
                } else {
                    Path::new(input["cwd"].as_str().unwrap()).join(agent)
                };
                normalize(
                    outcome(
                        voice_endpoint_for(
                            &agent,
                            input["platform"].as_str().unwrap(),
                            if input["tmpdir"] == "$ROOT" {
                                std::env::temp_dir()
                            } else {
                                Path::new(input["tmpdir"].as_str().unwrap()).to_owned()
                            }
                            .as_path(),
                        )
                        .map(|location| match location.directory {
                            Some(directory) => json!({"path":location.path,"directory":directory}),
                            None => json!({"path":location.path}),
                        }),
                    ),
                    &std::env::temp_dir(),
                )
            }
            "focus.parse" => match terminal_focus(input["data"].as_str().unwrap()) {
                Some(value) => json!({"value":value}),
                None => json!({"undefined":true}),
            },
            "focus.observe" => {
                let mut effects = vec![];
                for data in input["input"].as_array().unwrap() {
                    let observed = observe_terminal_focus(data.as_str().unwrap(), |focused| {
                        effects.push(json!(["focus", focused]))
                    });
                    effects.push(json!(["input", observed]));
                }
                let expected: Vec<_> = case["expected"]["effects"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .filter(|effect| effect[0] == "focus" || effect[0] == "input")
                    .cloned()
                    .collect();
                assert_eq!(effects, expected, "{}", case["name"]);
                matched += 1;
                continue;
            }
            _ => continue,
        };
        assert_eq!(actual, recorded(&case["expected"]), "{}", case["name"]);
        matched += 1;
    }
    assert_eq!(matched, 32);
    std::env::set_current_dir(cwd).unwrap();
}
#[test]
fn recorded_directory_security() {
    let root = tempfile::Builder::new()
        .prefix("vr-directory-")
        .tempdir_in("/tmp")
        .unwrap();
    let mut matched = 0;
    for case in cases().iter().filter(|case| case["kind"] == "directory") {
        let mode = case["name"].as_str().unwrap();
        let directory = root.path().join(format!("directory-{mode}/voice"));
        let parent = directory.parent().unwrap();
        if !matches!(mode, "missing" | "create") {
            fs::DirBuilder::new().mode(0o700).create(parent).unwrap();
            match mode {
                "file" => fs::write(&directory, "keep").unwrap(),
                "symlink" => {
                    fs::DirBuilder::new()
                        .mode(0o700)
                        .create(parent.join("target"))
                        .unwrap();
                    symlink(parent.join("target"), &directory).unwrap();
                }
                _ => fs::DirBuilder::new()
                    .mode(match mode {
                        "readable" => 0o750,
                        "writable" => 0o770,
                        _ => 0o700,
                    })
                    .create(&directory)
                    .unwrap(),
            }
            if mode == "writable-ancestor" {
                fs::set_permissions(parent, fs::Permissions::from_mode(0o777)).unwrap();
            }
            if mode == "sticky-ancestor" {
                fs::set_permissions(parent, fs::Permissions::from_mode(0o1777)).unwrap();
            }
        }
        let actual = normalize(
            outcome(check_voice_directory(
                &directory,
                case["input"]["create"].as_bool().unwrap(),
            )),
            root.path(),
        );
        assert_eq!(actual, recorded(&case["expected"]), "{mode}");
        matched += 1;
    }
    assert_eq!(matched, 9);
}
#[test]
fn recorded_ownership() {
    let root = tempfile::Builder::new()
        .prefix("vr-ownership-")
        .tempdir_in("/tmp")
        .unwrap();
    let mut matched = 0;
    for case in cases().iter().filter(|case| case["kind"] == "ownership") {
        let mode = case["name"].as_str().unwrap();
        let directory = root.path().join(format!("ownership-{mode}"));
        fs::DirBuilder::new()
            .mode(0o700)
            .create(&directory)
            .unwrap();
        let lock = directory.join("control.lock");
        if mode == "file" {
            fs::write(&lock, "keep").unwrap();
        } else if mode == "symlink" {
            let target = directory.join("target");
            fs::create_dir(&target).unwrap();
            symlink(&target, &lock).unwrap();
        } else if mode != "fresh" {
            fs::DirBuilder::new()
                .mode(if mode == "nonprivate" { 0o750 } else { 0o700 })
                .create(&lock)
                .unwrap();
            let tokens = match mode {
                "live" => vec![format!("{}-.launch-test", std::process::id())],
                "dead" => vec!["2147483647-.launch-test".into()],
                "invalid-token" => vec!["invalid".into()],
                "multiple-tokens" => vec!["1-.launch-a".into(), "2-.launch-b".into()],
                _ => vec![],
            };
            for token in tokens {
                fs::write(lock.join(token), "").unwrap();
            }
        }
        let actual=outcome(claim_unix_listener(&directory).map(|claim| {
            let tokens:Vec<_>=fs::read_dir(&lock).unwrap().collect::<Result<_,_>>().unwrap();
            let mut value=json!({"claimed":true,"directoryMode":fs::symlink_metadata(&lock).unwrap().mode() & 0o777,"tokenCount":tokens.len(),"tokenMode":tokens[0].metadata().unwrap().mode() & 0o777,"tokenNamesCurrentPid":tokens[0].file_name().to_str().unwrap().starts_with(&format!("{}-.launch-",std::process::id()))});
            drop(claim);value["released"]=json!(!lock.exists());value
        }));
        let actual = normalize(actual, root.path());
        let actual = if let Some(error) = actual["error"].as_str() {
            let (before, tail) = error.split_once("/.launch-").unwrap_or((error, ""));
            if tail.is_empty() {
                actual
            } else {
                let (_, after) = tail.split_once("' -> '").unwrap();
                json!({"error":format!("{before}/.launch-$TOKEN' -> '{after}")})
            }
        } else {
            actual
        };
        assert_eq!(actual, recorded(&case["expected"]), "{mode}");
        matched += 1;
    }
    assert_eq!(matched, 9);
}
#[test]
#[cfg_attr(not(feature = "migration"), ignore = "needs the TypeScript original")]
fn recorder_reproduces_cases() {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap();
    let output = std::process::Command::new("node")
        .current_dir(repo)
        .args(["crates/felan-voice-runtime/tests/record.mjs", "--check"])
        .env("FELAN_COMPARE_SLOT", "6")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}
