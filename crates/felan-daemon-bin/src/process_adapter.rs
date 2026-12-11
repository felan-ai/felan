use async_trait::async_trait;
use felan_daemon::{
    Error, Result,
    processes::{DetachedProcess, DetachedProcessAdapter},
};
use felan_ext_background_bash::{BackgroundBashManager, valid_id};
use felan_runtime::AgentRuntime;
use std::{
    ffi::OsStr,
    path::{Component, Path},
    sync::Arc,
};

pub(crate) struct LocalProcessAdapter;

fn unavailable(message: impl Into<String>) -> Error {
    Error::new("unavailable", message)
}

#[async_trait]
impl DetachedProcessAdapter for LocalProcessAdapter {
    fn describe(
        &self,
        root: &Path,
        path: &Path,
        content: &[u8],
    ) -> Result<Option<DetachedProcess>> {
        let directory = root.join("background-bash");
        let Ok(relative) = path.strip_prefix(directory) else {
            return Ok(None);
        };
        if relative.file_name() != Some(OsStr::new("info.json")) {
            return Ok(None);
        }
        let invalid = || unavailable("Invalid background job identity.");
        let invalid_record = || unavailable("Invalid background job record.");
        if content.len() > 64 * 1024 {
            return Err(invalid_record());
        }
        let record = felan_json::parse(std::str::from_utf8(content).map_err(|_| invalid_record())?)
            .map_err(|_| invalid_record())?;
        let string = |key| record[key].as_str().ok_or_else(invalid);
        let id = string("id")?;
        let output = path.with_file_name("output.log");
        if !valid_id(id)
            || !matches!(relative.components().collect::<Vec<_>>().as_slice(),
                [Component::Normal(_), Component::Normal(jobs), Component::Normal(job), Component::Normal(_)]
                if *jobs == "jobs" && *job == id)
            || Path::new(string("infoPath")?) != path
            || path.parent() != Some(Path::new(string("jobDir")?))
            || Path::new(string("logPath")?) != output
            || Path::new(string("runnerPath")?) != path.with_file_name("runner.sh")
            || record
                .get("processToken")
                .is_some_and(|token| !token.is_string())
        {
            return Err(invalid());
        }
        let started_at = record["startedAt"]
            .as_u64()
            .filter(|value| *value <= 9_007_199_254_740_991)
            .ok_or_else(invalid)?;
        let state = match string("status")? {
            "running" => "running",
            "completed" | "failed" | "killed" => "exited",
            "unknown" => "missing",
            _ => return Err(invalid()),
        };
        let command = string("command")?;
        if matches!(record["executionMode"].as_str(), Some("attached" | "pty"))
            || record.get("foreground").is_some()
        {
            return Ok(None);
        }
        Ok(Some(DetachedProcess {
            id: id.into(),
            command: command.into(),
            started_at,
            start_identity: record["processToken"]
                .as_str()
                .filter(|s| !s.is_empty())
                .map(str::to_owned),
            state,
            output,
            exit_code: record["exitCode"].as_i64(),
            notice_pending: record["notice"] == "pending",
        }))
    }

    async fn verified(&self, runtime: Arc<dyn AgentRuntime>, id: &str) -> Result<bool> {
        BackgroundBashManager::new(runtime)
            .inspect(id)
            .await
            .map(|(_, verified)| verified)
            .map_err(|error| unavailable(error.to_string()))
    }

    async fn stop(&self, runtime: Arc<dyn AgentRuntime>, id: &str, signal: &str) -> Result<()> {
        BackgroundBashManager::new(runtime)
            .stop(id, signal)
            .await
            .map(|_| ())
            .map_err(|error| unavailable(error.to_string()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    fn job(root: &Path) -> (std::path::PathBuf, Value) {
        let id = "bash-20261203010201-abcdef";
        let dir = root.join("background-bash/work-123/jobs").join(id);
        let path = dir.join("info.json");
        let record = json!({
            "id": id, "jobDir": dir, "infoPath": path, "logPath": dir.join("output.log"),
            "runnerPath": dir.join("runner.sh"), "command": "printf ready", "startedAt": 1800000000000_u64,
            "status": "killed", "executionMode": "detached", "processToken": "a-token", "exitCode": 143,
            "notice": "pending",
        });
        (path, record)
    }

    #[test]
    fn describes_only_detached_background_jobs() {
        let root = Path::new("/tmp/example/storage");
        let (path, mut record) = job(root);
        let describe = |record: &Value| {
            LocalProcessAdapter.describe(root, &path, felan_json::to_string(record).as_bytes())
        };
        let process = describe(&record).unwrap().unwrap();
        assert_eq!(process.state, "exited");
        assert_eq!(process.exit_code, Some(143));
        assert_eq!(process.start_identity.as_deref(), Some("a-token"));
        assert_eq!(process.output, path.with_file_name("output.log"));
        assert!(process.notice_pending);
        for mode in ["pty", "attached"] {
            record["executionMode"] = mode.into();
            assert!(describe(&record).unwrap().is_none());
        }
        record["executionMode"] = "detached".into();
        record["foreground"] = "instance".into();
        assert!(describe(&record).unwrap().is_none());
    }

    #[test]
    fn rejects_wrong_job_identity_and_ignores_unrelated_storage() {
        let root = Path::new("/tmp/example/storage");
        let (path, record) = job(root);
        let external = root.join("other-extension/info.json");
        assert!(
            LocalProcessAdapter
                .describe(root, &external, b"not json")
                .unwrap()
                .is_none()
        );
        for key in ["id", "infoPath", "logPath", "runnerPath", "jobDir"] {
            let mut bad = record.clone();
            bad[key] = "/tmp/outside".into();
            let error = LocalProcessAdapter
                .describe(root, &path, felan_json::to_string(&bad).as_bytes())
                .err()
                .unwrap();
            assert_eq!(error.message, "Invalid background job identity.");
        }
    }

    #[test]
    fn ignores_job_files_left_before_rename() {
        let root = Path::new("/tmp/example/storage");
        let (path, _) = job(root);
        for name in [
            "completion.json.daemon.123.0.tmp",
            "completion.json.launch.0123456789abcdef.tmp",
            "completion.json.123.1800000000000.tmp",
            "runner-heartbeat.123.1800000000.tmp",
        ] {
            assert!(
                LocalProcessAdapter
                    .describe(root, &path.with_file_name(name), b"partial json")
                    .unwrap()
                    .is_none()
            );
        }
    }
}
