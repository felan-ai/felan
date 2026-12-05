use super::{
    MANAGED_RTK_VERSION, Status, gain, inspect, install_managed_rtk, installer, path,
    persist_recovery, rewrite, wrap_with_gain,
};
use async_trait::async_trait;
use felan_extension::automation::{SavingsMeasurement, SavingsReporter};
use felan_models::ModelReference;
use felan_runtime::{
    AgentRuntime, AgentRuntimeStorage, CancellationToken, Error, ExecOptions, ExecResult,
    FileReadOptions, FileWriteOptions, ListFilesOptions, Logger, Result, RuntimeKind, ShellOptions,
    StorageScope, create_silent_logger,
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, VecDeque},
    path::{Path, PathBuf},
    sync::{Arc, LazyLock, Mutex},
};

static CASES: LazyLock<Value> = LazyLock::new(|| {
    felan_json::parse(include_str!("../runtime-cases.json")).expect("Node recording is valid JSON")
});

struct Fake {
    root: PathBuf,
    logger: Arc<dyn Logger>,
    contents: Mutex<BTreeMap<String, Vec<u8>>>,
    calls: Mutex<Vec<Value>>,
    responses: Mutex<VecDeque<Value>>,
    installer: Option<Vec<u8>>,
    fail_write: bool,
}

impl Fake {
    fn new(root: &str, responses: impl IntoIterator<Item = Value>) -> Self {
        Self {
            root: root.into(),
            logger: create_silent_logger(),
            contents: Mutex::default(),
            calls: Mutex::default(),
            responses: Mutex::new(responses.into_iter().collect()),
            installer: None,
            fail_write: false,
        }
    }

    fn posix() -> Self {
        Self::new("/agent-storage", [])
    }

    fn calls(&self) -> Value {
        json!(*self.calls.lock().unwrap())
    }

    fn files(&self) -> Value {
        json!(self.contents.lock().unwrap().keys().collect::<Vec<_>>())
    }

    fn add_files(&self, files: &Value) {
        let mut contents = self.contents.lock().unwrap();
        for path in files.as_array().unwrap() {
            contents.insert(s(path).into(), vec![1]);
        }
    }

    fn storage_key(&self, path: &Path) -> String {
        path.strip_prefix(&self.root)
            .unwrap_or(path)
            .to_string_lossy()
            .into()
    }
}

fn s(value: &Value) -> &str {
    value.as_str().unwrap()
}

#[async_trait]
impl AgentRuntimeStorage for Fake {
    fn root(&self) -> &Path {
        &self.root
    }

    async fn read_file(&self, path: &Path, options: &FileReadOptions) -> Result<Vec<u8>> {
        let key = self.storage_key(path);
        let contents = self.contents.lock().unwrap();
        let bytes = contents
            .get(&key)
            .ok_or_else(|| Error::message(format!("Missing {key}")))?;
        if let Some(max) = options.max_bytes.filter(|max| bytes.len() > *max) {
            return Err(Error::message(format!(
                "File exceeds maximum size of {max} bytes"
            )));
        }
        Ok(bytes.clone())
    }

    async fn write_file(&self, path: &Path, bytes: &[u8]) -> Result<()> {
        self.contents
            .lock()
            .unwrap()
            .insert(self.storage_key(path), bytes.to_vec());
        if self.fail_write {
            Err(Error::message("partial write"))
        } else {
            Ok(())
        }
    }

    async fn append_file(&self, _: &Path, _: &[u8]) -> Result<()> {
        panic!("unexpected append_file")
    }

    async fn list_files(&self, path: &Path, options: &ListFilesOptions) -> Result<Vec<PathBuf>> {
        let prefix = format!("{}/", self.storage_key(path));
        Ok(self
            .contents
            .lock()
            .unwrap()
            .keys()
            .filter_map(|path| path.strip_prefix(&prefix))
            .take(options.limit.unwrap_or(usize::MAX))
            .map(PathBuf::from)
            .collect())
    }

    async fn mkdir(&self, _: &Path, _: bool) -> Result<()> {
        Ok(())
    }

    async fn remove(&self, path: &Path, _: bool) -> Result<()> {
        self.contents
            .lock()
            .unwrap()
            .remove(&self.storage_key(path));
        Ok(())
    }
}

#[async_trait]
impl AgentRuntime for Fake {
    fn kind(&self) -> RuntimeKind {
        RuntimeKind::Host
    }
    fn cwd(&self) -> &Path {
        Path::new("/workspace")
    }
    fn logger(&self) -> &dyn Logger {
        self.logger.as_ref()
    }
    fn storage(&self, _: StorageScope) -> &dyn AgentRuntimeStorage {
        self
    }

    async fn exec(
        &self,
        command: &str,
        args: &[String],
        options: &ExecOptions,
    ) -> Result<ExecResult> {
        let fixed_args = args
            .iter()
            .map(|arg| {
                if let Some((prefix, file)) = arg.split_once("/rtk-optimizer/install-")
                    && let Some(uuid) = file.strip_suffix(".sh")
                {
                    assert!(
                        uuid::Uuid::parse_str(uuid).is_ok(),
                        "invalid installer UUID: {uuid}"
                    );
                    format!("{prefix}/rtk-optimizer/install-<uuid>.sh")
                } else {
                    arg.clone()
                }
            })
            .collect::<Vec<_>>();
        let mut options_json = json!({"timeout": options.timeout});
        if let Some(cwd) = &options.cwd {
            options_json["cwd"] = json!(cwd);
        }
        if let Some(max) = options.max_output_bytes {
            options_json["maxOutputBytes"] = json!(max);
        }
        if let Some(signal) = &options.signal {
            options_json["cancelled"] = json!(signal.is_cancelled());
        }
        self.calls
            .lock()
            .unwrap()
            .push(json!({"command": command, "args": fixed_args, "options": options_json}));
        let response = self
            .responses
            .lock()
            .unwrap()
            .pop_front()
            .expect("unrecorded exec");
        if options
            .signal
            .as_ref()
            .is_some_and(CancellationToken::is_cancelled)
        {
            return Err(Error::message("Operation aborted"));
        }
        if command == "curl" {
            let bytes = self
                .installer
                .as_ref()
                .expect("download bytes are provided by the test");
            AgentRuntimeStorage::write_file(self, Path::new(args.last().unwrap()), bytes).await?;
        }
        if let Some(message) = response.as_str() {
            Err(Error::message(message))
        } else {
            Ok(serde_json::from_value(response).expect("recorded exec result"))
        }
    }

    async fn shell(&self, _: &str, _: &ShellOptions) -> Result<ExecResult> {
        panic!("unexpected shell")
    }
    async fn read_file(&self, _: &Path, _: &FileReadOptions) -> Result<Vec<u8>> {
        panic!("unexpected read_file")
    }
    async fn write_file(&self, _: &Path, _: &[u8], _: &FileWriteOptions) -> Result<()> {
        panic!("unexpected write_file")
    }
    async fn list_files(&self, _: &Path, _: &ListFilesOptions) -> Result<Vec<PathBuf>> {
        panic!("unexpected list_files")
    }
    async fn mkdir(&self, _: &Path, _: bool) -> Result<()> {
        panic!("unexpected mkdir")
    }
    async fn remove(&self, _: &Path, _: bool) -> Result<()> {
        panic!("unexpected remove")
    }
    async fn read_agent_file(&self, _: &Path) -> Result<Vec<u8>> {
        panic!("unexpected read_agent_file")
    }
    fn get_environment_variable(&self, _: &str) -> Result<Option<String>> {
        panic!("unexpected get_environment_variable")
    }
}

#[test]
fn runtime_path_matches_node() {
    for case in CASES["pathCases"].as_array().unwrap() {
        let args = |i: usize| s(&case["args"][i]);
        let actual = match s(&case["fn"]) {
            "isRuntimePathUnderRoot" => {
                json!(path::is_runtime_path_under_root(args(0), args(1), args(2)))
            }
            "normalizeRuntimePath" => json!(path::normalize_runtime_path(args(0), args(1))),
            "joinRuntimePath" => json!(path::join_runtime_path(args(0), args(1))),
            "isWindowsRuntimePath" => json!(path::is_windows_runtime_path(args(0))),
            unexpected => panic!("unknown path operation: {unexpected}"),
        };
        assert_eq!(actual, case["expected"], "{case}");
    }
}

#[tokio::test]
async fn rewrite_decisions_match_node() {
    for case in CASES["rewriteCases"].as_array().unwrap() {
        let fake = Fake::new("/agent-storage", case.get("response").cloned());
        let output = rewrite(&fake, s(&case["command"]), case["executable"].as_str()).await;
        let expected = case["warning"].as_str().map_or_else(
            || Ok(case["output"].as_str().map(str::to_owned)),
            |warning| Err(warning.to_owned()),
        );
        assert_eq!(output, expected, "{case}");
        assert_eq!(fake.calls(), case["calls"], "{case}");
    }
}

fn status_json(status: Status) -> Value {
    assert!(status.checked_at.is_some());
    let mut value = json!({"rtkAvailable": status.available, "lastCheckedAt": CASES["now"]});
    if let Some(command) = status.command {
        value["command"] = json!(command);
    }
    if let Some(source) = status.source {
        value["source"] = json!(source);
    }
    if let Some(version) = status.version {
        value["version"] = json!(version);
    }
    if let Some(error) = status.error {
        value["lastError"] = json!(error);
    }
    value
}

#[tokio::test]
async fn runtime_inspection_matches_node() {
    for case in CASES["inspectCases"].as_array().unwrap() {
        let fake = Fake::new(
            s(&case["root"]),
            case["responses"].as_array().unwrap().clone(),
        );
        assert_eq!(status_json(inspect(&fake).await), case["status"], "{case}");
        assert_eq!(fake.calls(), case["calls"], "{case}");
    }
}

fn now() -> u64 {
    CASES["now"].as_u64().unwrap()
}

fn model(value: &Value) -> ModelReference {
    serde_json::from_value(value.clone()).unwrap()
}

async fn segment(fake: &Fake, model: Option<ModelReference>) -> super::GainSegment {
    gain::create_segment_at(fake, model, now()).await.unwrap()
}

fn segment_json(segment: &super::GainSegment) -> Value {
    let mut value = json!({
        "key": segment.key, "databasePath": segment.database_path,
        "relativeDatabasePath": format!("rtk-optimizer/gain/{}.db", segment.key),
        "relativeManifestPath": segment.manifest_path,
    });
    if let Some(model) = &segment.model {
        value["model"] = json!(model);
    }
    value
}

#[tokio::test]
async fn gain_creation_and_quoting_match_node() {
    let cases = &CASES["gain"];
    let first_model = model(&cases["gainModel"]);
    let fake = Fake::new("/agent storage", []);
    let first = segment(&fake, Some(first_model.clone())).await;
    let second = segment(&fake, Some(first_model)).await;
    let other = segment(&fake, Some(model(&cases["otherModel"]))).await;
    assert_eq!(segment_json(&first), cases["first"]);
    assert_eq!(segment_json(&second), cases["second"]);
    assert_eq!(segment_json(&other), cases["other"]);
    assert_eq!(fake.contents.lock().unwrap().len(), 2);
    for entry in cases["manifests"].as_array().unwrap() {
        assert_eq!(
            fake.contents.lock().unwrap()[s(&entry[0])],
            s(&entry[1]).as_bytes()
        );
    }
    let quoted = segment(&Fake::new("/agent's storage", []), None).await;
    assert_eq!(segment_json(&quoted), cases["quoted"]);
    for (i, segment) in [first, quoted].iter().enumerate() {
        let case = &cases["commands"][i];
        assert_eq!(wrap_with_gain(s(&case[0]), segment), s(&case[1]));
    }
    let windows = Fake::new("C:\\agent-storage", []);
    assert_eq!(
        json!(
            gain::create_segment_at(&windows, None, now())
                .await
                .as_ref()
                .map(segment_json)
        ),
        cases["windows"]
    );
    assert_eq!(windows.files(), json!([]));
}

fn totals_json(totals: Option<gain::GainTotals>) -> Value {
    totals.map_or(Value::Null, |totals| json!({
        "calls": totals.calls, "inputTokens": totals.input_tokens, "outputTokens": totals.output_tokens,
    }))
}

#[test]
fn gain_summary_validation_matches_node() {
    for case in CASES["gain"]["summaries"].as_array().unwrap() {
        assert_eq!(
            totals_json(gain::parse_summary(s(&case[0]))),
            case[1],
            "{}",
            case[0]
        );
    }
}

#[tokio::test]
async fn gain_reads_and_explicit_cleanup_match_node() {
    for case in CASES["gain"]["reads"].as_array().unwrap() {
        let fake = Fake::new("/agent-storage", [case["response"].clone()]);
        let segment = segment(&fake, None).await;
        fake.add_files(&case["files"]);
        let totals = gain::read_segment(&fake, "/managed/rtk", &segment).await;
        assert_eq!(totals_json(totals), case["totals"]);
        assert_eq!(fake.calls(), case["calls"]);
        assert_eq!(fake.files(), case["remaining"]);
        gain::discard_segment(&fake, &segment).await;
        assert_eq!(fake.files(), case["afterDiscard"]);
    }
}

#[tokio::test]
async fn gain_discovery_and_pruning_match_node() {
    let cases = &CASES["gain"];
    let fake = Fake::posix();
    let segment = segment(&fake, Some(model(&cases["gainModel"]))).await;
    let discovery = &cases["discovery"];
    fake.add_files(&discovery["initial"]);
    let actual = gain::discover_segments_at(&fake, now())
        .await
        .iter()
        .map(segment_json)
        .collect::<Vec<_>>();
    assert_eq!(json!(actual), discovery["discovered"]);
    assert_eq!(fake.files(), discovery["remaining"]);
    gain::discard_segment(&fake, &segment).await;
    let actual = gain::discover_segments_at(&fake, now())
        .await
        .iter()
        .map(segment_json)
        .collect::<Vec<_>>();
    assert_eq!(json!(actual), discovery["afterDiscard"]);

    let prune = &cases["prune"];
    let fake = Fake::posix();
    fake.add_files(&prune["files"]);
    gain::create_segment_at(&fake, None, now()).await.unwrap();
    assert_eq!(fake.files(), prune["remaining"]);
}

struct Reporter {
    reports: Mutex<Vec<SavingsMeasurement>>,
    fail: bool,
}

#[async_trait]
impl SavingsReporter for Reporter {
    async fn report(&self, measurement: SavingsMeasurement) -> felan_extension::Result<()> {
        self.reports.lock().unwrap().push(measurement);
        if self.fail {
            Err("report failed".into())
        } else {
            Ok(())
        }
    }
}

#[tokio::test]
async fn flush_reports_gain_and_only_removes_processed_segments() {
    for (report, fail, remaining) in [
        (true, false, false),
        (true, true, true),
        (false, false, false),
    ] {
        let response = &CASES["gain"]["reads"][0]["response"];
        let fake = Fake::new("/agent-storage", [response.clone()]);
        let model = model(&CASES["gain"]["gainModel"]);
        super::create_segment(&fake, Some(model.clone()))
            .await
            .unwrap();
        let reporter = Reporter {
            reports: Mutex::default(),
            fail,
        };
        super::flush_segments(
            &fake,
            report.then_some(&reporter as &dyn SavingsReporter),
            "/managed/rtk",
        )
        .await;
        assert_eq!(fake.contents.lock().unwrap().len(), usize::from(remaining));
        let reports = reporter.reports.lock().unwrap();
        assert_eq!(reports.len(), usize::from(report));
        if let Some(measurement) = reports.first() {
            assert_eq!(measurement.calls, Some(2));
            assert_eq!(measurement.method, "rtk-tracking-byte4-v1");
            assert_eq!(measurement.baseline.model, Some(model.clone()));
            assert_eq!(measurement.actual.model, Some(model));
            assert_eq!(measurement.baseline.tokens.as_ref().unwrap().input, 100.0);
            assert_eq!(measurement.actual.tokens.as_ref().unwrap().input, 25.0);
        }
    }
}

#[tokio::test]
async fn installer_paths_and_refusals_match_node() {
    let cases = &CASES["installer"];
    let mut changed = Fake::new("/agent-storage", [exec_result("", 0)]);
    changed.installer = Some(b"changed".to_vec());
    let windows = Fake::new("C:\\agent-storage", []);
    assert_eq!(
        installer::managed_executable(&windows),
        s(&cases["windowsExecutable"])
    );
    assert_eq!(
        installer::managed_executable(&changed),
        s(&cases["executable"])
    );
    assert_eq!(
        installer::managed_directory(&changed),
        s(&cases["directory"])
    );
    let statuses = Mutex::new(Vec::new());
    let result = install_managed_rtk(
        &changed,
        &|message| statuses.lock().unwrap().push(message.to_owned()),
        None,
    )
    .await
    .unwrap();
    assert_eq!(status_json(result), cases["changed"]["status"]);
    assert_eq!(
        json!(*statuses.lock().unwrap()),
        cases["changed"]["statuses"]
    );
    assert_eq!(changed.calls(), cases["changed"]["calls"]);
    assert_eq!(changed.files(), cases["changed"]["remaining"]);
    let result = install_managed_rtk(&windows, &|_| panic!("unexpected status"), None)
        .await
        .unwrap();
    assert_eq!(status_json(result), cases["windows"]["status"]);
    assert_eq!(windows.calls(), cases["windows"]["calls"]);
}

fn exec_result(stdout: &str, code: i32) -> Value {
    json!({"stdout": stdout, "stderr": "", "code": code, "killed": false})
}

#[tokio::test]
async fn installer_verifies_digest_and_version_and_delegates_cancellation() {
    let installer_bytes = b"reviewed installer fixture";
    let digest = super::hex_digest(&Sha256::digest(installer_bytes));
    for (version, available) in [(MANAGED_RTK_VERSION, true), ("0.1.0", false)] {
        let mut fake = Fake::new(
            "/agent-storage",
            [
                exec_result("", 0),
                exec_result("installed", 0),
                exec_result(&format!("rtk v{version}\n"), 0),
            ],
        );
        fake.installer = Some(installer_bytes.to_vec());
        let cancel = CancellationToken::new();
        let statuses = Mutex::new(Vec::new());
        let status = installer::install_with_digest(
            &fake,
            &|message| statuses.lock().unwrap().push(message.to_owned()),
            Some(&cancel),
            &digest,
        )
        .await
        .unwrap();
        assert_eq!(status.available, available);
        assert_eq!(
            status.error,
            if available {
                None
            } else {
                Some(format!(
                    "Managed RTK reported {version} instead of {MANAGED_RTK_VERSION}."
                ))
            }
        );
        assert_eq!(status.version, available.then(|| format!("rtk v{version}")));
        assert_eq!(fake.files(), json!([]));
        assert_eq!(
            json!(*statuses.lock().unwrap()),
            json!([
                "Downloading the pinned official RTK installer...",
                format!("Installing RTK {MANAGED_RTK_VERSION} in Felan agent storage..."),
            ])
        );
        assert_eq!(
            fake.calls()[1],
            json!({
                "command": "/usr/bin/env",
                "args": [format!("RTK_VERSION=v{MANAGED_RTK_VERSION}"), "RTK_INSTALL_DIR=/agent-storage/rtk-optimizer/bin", "/bin/sh", "/agent-storage/rtk-optimizer/install-<uuid>.sh"],
                "options": {"cwd": "/workspace", "timeout": 180_000, "cancelled": false},
            })
        );
    }

    let mut fake = Fake::new("/agent-storage", [exec_result("", 0)]);
    fake.installer = Some(vec![0; 65_537]);
    let status = install_managed_rtk(&fake, &|_| {}, None).await.unwrap();
    assert_eq!(
        status.error.as_deref(),
        Some("The RTK installer exceeded 65536 bytes; refusing to execute it.")
    );
    assert_eq!(fake.calls().as_array().unwrap().len(), 1);
    assert_eq!(fake.files(), json!([]));

    let fake = Fake::new("/agent-storage", [exec_result("", 0)]);
    let cancel = CancellationToken::new();
    cancel.cancel();
    let status = install_managed_rtk(&fake, &|_| {}, Some(&cancel))
        .await
        .unwrap();
    assert_eq!(
        status.error.as_deref(),
        Some("Failed to download the official RTK installer: Operation aborted")
    );
    assert_eq!(fake.calls()[0]["options"]["cancelled"], true);
    assert_eq!(fake.files(), json!([]));
}

#[tokio::test]
async fn recovery_keeps_exact_bytes_prunes_owned_files_and_fails_open() {
    let fake = Fake::posix();
    let old = (0..64)
        .map(|i| {
            format!(
                "rtk-optimizer/recovery/1700000000{i:03}-11111111-1111-4111-8111-111111111111.txt"
            )
        })
        .collect::<Vec<_>>();
    fake.add_files(&json!(old));
    fake.add_files(&json!(["rtk-optimizer/recovery/README.txt"]));
    let exact = "original\r\n🍎\n";
    let path = persist_recovery(&fake, exact).await.unwrap();
    assert!(path.starts_with("/agent-storage/rtk-optimizer/recovery/"));
    {
        let contents = fake.contents.lock().unwrap();
        assert_eq!(
            contents[&fake.storage_key(Path::new(&path))],
            exact.as_bytes()
        );
        assert_eq!(contents.len(), 65);
        assert!(!contents.contains_key(&old[0]));
        assert!(contents.contains_key("rtk-optimizer/recovery/README.txt"));
    }
    assert!(
        persist_recovery(&fake, &"x".repeat(2 * 1024 * 1024 + 1))
            .await
            .is_none()
    );

    let mut fake = Fake::posix();
    fake.fail_write = true;
    assert!(persist_recovery(&fake, exact).await.is_none());
    assert_eq!(fake.files(), json!([]));
}
