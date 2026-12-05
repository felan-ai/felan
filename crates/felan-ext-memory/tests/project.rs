#![cfg(unix)]

use std::{
    collections::HashMap,
    fs,
    os::unix::fs::{MetadataExt, symlink},
    path::{Path, PathBuf},
    process::Command,
    sync::Arc,
};

use felan_ext_memory::local::{
    lease::acquire_local_memory_lease,
    project::{
        LocalMemoryProject, discover_local_memory_projects, local_memory_project_directory,
        resolve_local_memory_project,
    },
};
use felan_runtime::{AgentRuntime, HostAgentRuntime, HostAgentRuntimeOptions, PathAccess};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

fn hash(path: &str) -> String {
    hex::encode(Sha256::digest(path.as_bytes()))
}

fn project_fixture(agent: &Path, root: &Path, date: &str, test: &Value) -> PathBuf {
    let canonical_root = test["root"].as_str().unwrap();
    let key = test["key"]
        .as_str()
        .map_or_else(|| hash(canonical_root), str::to_owned);
    let directory = local_memory_project_directory(
        agent,
        &LocalMemoryProject {
            canonical_root: PathBuf::from(canonical_root),
            key: key.clone(),
        },
    );
    let target = root.join("links").join(test["name"].as_str().unwrap());
    let link = test["link"].as_str();
    let disk = if link == Some("project") {
        link_directory(&target, &directory);
        &target
    } else {
        fs::create_dir_all(&directory).unwrap();
        &directory
    };
    let metadata = disk.join("project.json");
    if let Some(data) = test.get("metadata") {
        let text = data
            .as_str()
            .map_or_else(|| felan_json::to_string(data), str::to_owned);
        fs::write(&metadata, text).unwrap();
    }
    if test["largeMetadata"] == true {
        let large = json!({"version": 1, "canonicalRoot": canonical_root, "padding": "x".repeat(64 * 1024)});
        fs::write(&metadata, felan_json::to_string(&large)).unwrap();
    }
    if link == Some("metadata") {
        let text = felan_json::to_string(&json!({"version": 1, "canonicalRoot": canonical_root}));
        link_file(&target, &metadata, &text);
    }
    let mut runs = disk.join("runs");
    if link == Some("runs") {
        link_directory(&target, &runs);
        runs = target.clone();
    }
    if let Some(entries) = test["runs"].as_array() {
        for run in entries {
            let id = run["id"].as_str().unwrap();
            let mut run_dir = runs.join(id);
            if link == Some("run") {
                link_directory(&target, &run_dir);
                run_dir = target.clone();
            } else {
                fs::create_dir_all(&run_dir).unwrap();
            }
            let path = run_dir.join("manifest.json");
            let text = if let Some(raw) = run["data"].as_str() {
                raw.to_owned()
            } else {
                let mut data = json!({
                    "version": 1, "kind": "memory", "projectRoot": canonical_root,
                    "projectKey": key, "sessionId": id, "startedAt": date,
                });
                if let Some(fields) = run["data"].as_object() {
                    data.as_object_mut().unwrap().extend(fields.clone());
                }
                if run["large"] == true {
                    data["padding"] = json!("x".repeat(1024 * 1024));
                }
                felan_json::to_string(&data)
            };
            if link == Some("manifest") {
                link_file(&target, &path, &text);
            } else {
                fs::write(&path, text).unwrap();
            }
        }
    }
    directory
}

fn link_directory(target: &Path, path: &Path) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::create_dir_all(target).unwrap();
    symlink(target, path).unwrap();
}

fn link_file(target: &Path, path: &Path, text: &str) {
    fs::create_dir_all(target.parent().unwrap()).unwrap();
    fs::write(target, text).unwrap();
    symlink(target, path).unwrap();
}

#[test]
#[cfg_attr(not(feature = "migration"), ignore = "needs the TypeScript original")]
fn typescript_project_oracle_is_current() {
    match Command::new("node")
        .arg(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/project-oracle.mjs"
        ))
        .output()
    {
        Ok(result) if result.status.code() == Some(77) => {
            eprintln!("{}", String::from_utf8_lossy(&result.stdout));
        }
        Ok(result) => assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        ),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            eprintln!("SKIP: node missing")
        }
        Err(error) => panic!("project oracle: {error}"),
    }
}

#[tokio::test]
async fn project_identity_and_discovery_match_typescript() {
    let fixture = felan_json::parse(include_str!("project.json")).unwrap();
    let test_dir = tempfile::Builder::new()
        .prefix("felan-memory-project-")
        .tempdir_in("/tmp")
        .unwrap();
    let root = test_dir.path().canonicalize().unwrap();
    let agent = root.join("agent");
    fs::create_dir_all(root.join("repo/subdir")).unwrap();
    for subdir in ["outside", "home", "tmp", "agent"] {
        fs::create_dir(root.join(subdir)).unwrap();
    }
    symlink(root.join("repo/subdir"), root.join("alias")).unwrap();
    let git = Command::new("git")
        .args(["init", "-q", "--template="])
        .arg(root.join("repo"))
        .current_dir(&root)
        .env("HOME", root.join("home"))
        .env("TMPDIR", root.join("tmp"))
        .output()
        .unwrap();
    assert!(
        git.status.success(),
        "{}",
        String::from_utf8_lossy(&git.stderr)
    );
    let mut options = HostAgentRuntimeOptions::new(root.join("session"), agent.clone());
    options.path_access = PathAccess::Host;
    let runtime: Arc<dyn AgentRuntime> =
        Arc::new(HostAgentRuntime::new(root.clone(), options).unwrap());
    let mut identity = Vec::new();
    for input in fixture["inputs"].as_array().unwrap() {
        let project =
            resolve_local_memory_project(runtime.as_ref(), &root.join(input.as_str().unwrap()))
                .await;
        let directory = local_memory_project_directory(&agent, &project);
        identity.push(json!({
            "root": project.canonical_root.strip_prefix(&root).unwrap(),
            "canonicalHash": project.key == hash(project.canonical_root.to_str().unwrap()),
            "hashedDirectory": directory == agent.join("memory/v1/projects").join(&project.key),
        }));
    }
    let empty = discover_local_memory_projects(runtime.clone(), &agent)
        .await
        .unwrap();
    let mut directories = HashMap::new();
    let mut leases = Vec::new();
    for test in fixture["cases"].as_array().unwrap() {
        let directory = project_fixture(&agent, &root, fixture["date"].as_str().unwrap(), test);
        if test["held"] == true {
            leases.push(
                acquire_local_memory_lease(runtime.clone(), &directory, Default::default())
                    .await
                    .unwrap()
                    .unwrap(),
            );
        }
        directories.insert(test["name"].as_str().unwrap(), directory);
    }
    let persisted = directories["persisted"].join("project.json");
    let before = fs::metadata(&persisted).unwrap();
    let first = discover_local_memory_projects(runtime.clone(), &agent)
        .await
        .unwrap();
    let after = fs::metadata(&persisted).unwrap();
    let contended = directories["contended"].join("project.json");
    let contended_text = match fs::read_to_string(&contended) {
        Ok(text) => Some(text),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => panic!("{error}"),
    };
    let legacy = &directories["legacy"];
    let legacy_metadata = legacy.join("project.json");
    let mut leftovers = fs::read_dir(legacy)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .filter(|name| name.ends_with(".tmp") || name.starts_with("writer.owner."))
        .collect::<Vec<_>>();
    leftovers.sort_unstable();
    fs::remove_dir_all(legacy.join("runs")).unwrap();
    for lease in &mut leases {
        lease.release().await.unwrap();
    }
    let second = discover_local_memory_projects(runtime, &agent)
        .await
        .unwrap();
    let observed = json!({
        "identity": identity,
        "empty": empty,
        "first": first,
        "persistedUnchanged": before.ino() == after.ino() && before.modified().unwrap() == after.modified().unwrap(),
        "persistedText": fs::read_to_string(&persisted).unwrap(),
        "contendedMetadata": contended_text,
        "legacyText": fs::read_to_string(&legacy_metadata).unwrap(),
        "legacyMode": fs::metadata(&legacy_metadata).unwrap().mode() & 0o777,
        "backfillLeftovers": leftovers,
        "second": second,
        "afterReleaseText": fs::read_to_string(&contended).unwrap(),
    });
    assert_eq!(observed, fixture["expected"]);
    assert_eq!(
        felan_json::to_string(&observed),
        felan_json::to_string(&fixture["expected"])
    );
}
