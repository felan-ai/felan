#![cfg(unix)]

#[path = "process_recovery/worker.rs"]
mod worker;
mod worker_support;

use std::{env, io, process::Command};

fn compare_recovery(boundary: &str) {
    let temp = tempfile::Builder::new()
        .prefix("felan-memory-crash-")
        .tempdir_in("/tmp")
        .unwrap();
    let root = temp.path().canonicalize().unwrap();
    for dir in ["home", "agent", "pi", "tmp"] {
        std::fs::create_dir(root.join(dir)).unwrap();
    }
    let result = Command::new("node")
        .arg(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/process-recovery.mjs"
        ))
        .args([root.as_os_str(), env::current_exe().unwrap().as_os_str()])
        .arg(boundary)
        .current_dir(&root)
        .env_clear()
        .env("PATH", env::var_os("PATH").unwrap_or_default())
        .env("HOME", root.join("home"))
        .env("FELAN_AGENT_DIR", root.join("agent"))
        .env("PI_CODING_AGENT_DIR", root.join("pi"))
        .env("TMPDIR", root.join("tmp"))
        .output();
    match result {
        Ok(output) if output.status.code() == Some(77) => {
            eprint!("{}", String::from_utf8_lossy(&output.stdout));
        }
        Ok(output) => assert!(
            output.status.success(),
            "{boundary}: {}\n{}\n{}",
            output.status,
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr),
        ),
        Err(error) if error.kind() == io::ErrorKind::NotFound => eprintln!("SKIP: Node is absent"),
        Err(error) => panic!("start process recovery comparison: {error}"),
    }
}

#[test]
#[cfg_attr(not(feature = "migration"), ignore = "needs the TypeScript original")]
fn sigkill_between_turns_preserves_journal_and_retries_pending_evidence() {
    compare_recovery("between-turns");
}

#[test]
#[cfg_attr(not(feature = "migration"), ignore = "needs the TypeScript original")]
fn sigkill_before_state_acknowledgement_rolls_back_publication() {
    compare_recovery("before-ack");
}

#[test]
#[cfg_attr(not(feature = "migration"), ignore = "needs the TypeScript original")]
fn sigkill_after_state_acknowledgement_keeps_publication_without_retry() {
    compare_recovery("after-ack");
}

#[test]
#[cfg_attr(not(feature = "migration"), ignore = "needs the TypeScript original")]
fn separate_workers_share_the_failure_ceiling_and_explicit_recovery() {
    compare_recovery("failure-ceiling");
}

#[tokio::test]
#[ignore = "fixture process launched by the recovery comparison"]
async fn crash_fixture_worker() {
    if env::var_os("FELAN_CRASH_ACTION").is_some() {
        worker::run().await;
    }
}
