use felan_session::{
    Leaf, Sources, SummaryOptions, Transcript, build_session_projection, list_sessions,
};
use serde::Serialize;
use serde_json::Value;
use std::{
    collections::VecDeque,
    fs,
    path::{Path, PathBuf},
    process::Command,
};
use tempfile::tempdir;
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name)
}
fn read(name: &str) -> Value {
    felan_json::parse(&fs::read_to_string(fixture(&format!("{name}.json"))).unwrap()).unwrap()
}
fn s(v: &Value) -> &str {
    v.as_str().unwrap()
}
fn array(v: &Value) -> &[Value] {
    v.as_array().unwrap()
}
fn check_json(actual: impl Serialize, expected: &Value) {
    assert_eq!(
        felan_json::serialize(&actual).unwrap(),
        felan_json::to_string(expected)
    );
}
fn snapshot(name: &str, m: &Transcript) {
    let expected = fs::read(fixture(&format!("{name}.jsonl"))).unwrap();
    let mut bytes = Vec::new();
    m.write_to(&mut bytes).unwrap();
    assert_eq!(
        String::from_utf8(bytes).unwrap(),
        std::str::from_utf8(&expected).unwrap(),
        "{name} write"
    );
    assert_eq!(
        fs::read(m.session_file().unwrap()).unwrap(),
        expected,
        "{name} disk"
    );
    let reference = read(name);
    check_json(m.get_tree(), &reference["tree"]);
    check_json(m.build_session_context(), &reference["context"]);
    check_json(m.build_session_projection(), &reference["projection"]);
}

#[derive(Default)]
struct Recorded {
    session_ids: VecDeque<String>,
    entry_ids: VecDeque<String>,
    times: VecDeque<i64>,
}
impl Recorded {
    fn stamp(&mut self, source: &Value) {
        let t = OffsetDateTime::parse(s(&source["timestamp"]), &Rfc3339)
            .unwrap()
            .unix_timestamp_nanos();
        self.times.push_back((t / 1_000_000) as i64);
    }
    fn header(&mut self, header: &Value) {
        self.session_ids.push_back(s(&header["id"]).into());
        self.stamp(header);
    }
    fn script(script: &Value) -> Self {
        let mut r = Self::default();
        r.header(&script["header"]);
        for op in array(&script["operations"]) {
            if let Some(h) = op.get("header") {
                r.header(h);
                for id in array(&op["labelIds"]) {
                    r.entry_ids.push_back(s(id).into());
                }
            } else if let Some(id) = op["id"].as_str() {
                r.entry_ids.push_back(id.into());
                r.stamp(op);
            }
        }
        r
    }
}
impl Sources for Recorded {
    fn session_id(&mut self) -> std::io::Result<String> {
        Ok(self.session_ids.pop_front().unwrap())
    }
    fn entry_uuid(&mut self) -> String {
        self.entry_ids.pop_front().unwrap()
    }
    fn now_ms(&mut self) -> i64 {
        self.times.pop_front().unwrap()
    }
}

fn summary_options(args: &[Value], start: usize) -> SummaryOptions {
    SummaryOptions {
        details: args.get(start).cloned(),
        from_hook: args.get(start + 1).and_then(Value::as_bool),
        usage: args.get(start + 2).cloned(),
    }
}

#[test]
fn replay_pi_operations() {
    // Pi stores a relative parentSession verbatim. Give this test its own process cwd.
    if std::env::var_os("FELAN_SESSION_REPLAY_CHILD").is_none() {
        let scratch = tempdir().unwrap();
        let output = Command::new(std::env::current_exe().unwrap())
            .current_dir(scratch.path())
            .args(["--exact", "replay_pi_operations", "--nocapture"])
            .env("FELAN_SESSION_REPLAY_CHILD", "1")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        return;
    }
    let script = read("script");
    let cwd = Path::new(s(&script["cwd"]));
    let dir = Path::new(s(&script["dir"]));
    let mut m = Transcript::create_with(
        cwd,
        dir,
        Default::default(),
        Box::new(Recorded::script(&script)),
    )
    .unwrap();
    for op in array(&script["operations"]) {
        let method = s(&op["method"]);
        if method == "snapshot" {
            snapshot(s(&op["name"]), &m);
            continue;
        }
        let args = array(&op["args"]);
        let result = match method {
            "appendMessage" => m.append_message(args[0].clone()),
            "appendModelChange" => m.append_model_change(s(&args[0]), s(&args[1])),
            "appendThinkingLevelChange" => m.append_thinking_level_change(s(&args[0])),
            "appendUsage" => m
                .append_usage(
                    s(&args[0]),
                    s(&args[1]),
                    s(&args[2]),
                    args[3].clone(),
                    args.get(4).and_then(Value::as_str),
                )
                .map(|e| s(&e["id"]).into()),
            "appendSessionInfo" => m.append_session_info(s(&args[0])),
            "appendCustomEntry" => m.append_custom_entry(s(&args[0]), args.get(1).cloned()),
            "appendCustomMessageEntry" => m.append_custom_message_entry(
                s(&args[0]),
                args[1].clone(),
                args[2].as_bool().unwrap(),
                args.get(3).cloned(),
            ),
            "appendLabelChange" => {
                m.append_label_change(s(&args[0]), args.get(1).and_then(Value::as_str))
            }
            "appendContextEdit" => m.append_context_edit(s(&args[0]), args[1].clone()),
            "branchWithSummary" => {
                m.branch_with_summary(args[0].as_str(), s(&args[1]), summary_options(args, 2))
            }
            "appendCompaction" => m.append_compaction(
                s(&args[0]),
                args[1].as_str(),
                args[2].as_u64().unwrap(),
                summary_options(args, 3),
            ),
            "branch" => {
                m.branch(s(&args[0])).unwrap();
                continue;
            }
            "createBranchedSession" => {
                m.create_branched_session(s(&args[0])).unwrap();
                check_json(m.header(), &op["header"]);
                continue;
            }
            op => panic!("unknown Pi operation {op}"),
        }
        .unwrap();
        assert_eq!(result, op["id"]);
        assert_eq!(
            m.session_file().unwrap().exists(),
            op["persisted"],
            "{method}"
        );
    }
    check_json(list_sessions(dir, Some(cwd)), &script["listed"]);
}

#[test]
fn read_and_rewrite_every_pi_file() {
    let scratch = tempdir().unwrap();
    for entry in fixture("").read_dir().unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_none_or(|x| x != "jsonl") {
            continue;
        }
        let name = path.file_stem().unwrap().to_str().unwrap();
        let local = scratch.path().join(path.file_name().unwrap());
        fs::copy(&path, &local).unwrap();
        let m = Transcript::open(&local, scratch.path()).unwrap();
        m.write_to(fs::File::create(&local).unwrap()).unwrap();
        snapshot(name, &m);
    }
}

#[test]
fn replay_pi_migrations() {
    let scratch = tempdir().unwrap();
    for name in ["v1", "v2"] {
        let script = read(&format!("{name}-script"));
        let mut input = String::new();
        for e in array(&script["lines"]) {
            input.push_str(&felan_json::to_string(e));
            input.push('\n');
        }
        let path = scratch.path().join(format!("{name}.jsonl"));
        fs::write(&path, input).unwrap();
        let recorded = Recorded {
            entry_ids: array(&script["ids"])
                .iter()
                .map(|id| s(id).into())
                .collect(),
            ..Default::default()
        };
        let m =
            Transcript::open_with(&path, None, None, scratch.path(), Box::new(recorded)).unwrap();
        snapshot(name, &m);
    }
}

#[test]
fn projection_leaf_selection_and_orphans() {
    let fixture = read("projection-edges");
    let entries = array(&fixture["entries"]);
    for case in array(&fixture["cases"]) {
        let leaf = match case.get("leaf") {
            None => Leaf::Last,
            Some(Value::Null) => Leaf::Root,
            Some(id) => Leaf::Id(s(id)),
        };
        check_json(build_session_projection(entries, leaf), &case["projection"]);
    }
    let m = Transcript::in_memory_with(
        Path::new("."),
        Default::default(),
        entries.to_vec(),
        Box::new(felan_session::SystemSources),
    )
    .unwrap();
    check_json(m.get_tree(), &fixture["tree"]);
}

#[test]
fn edits_and_navigation_reject_the_same_inputs_as_pi() {
    let scratch = tempdir().unwrap();
    let path = scratch.path().join("fork.jsonl");
    fs::copy(fixture("fork.jsonl"), &path).unwrap();
    let mut m = Transcript::open(&path, scratch.path()).unwrap();
    let e = read("errors");
    let first = s(&m.entries().next().unwrap()["id"]).to_owned();
    assert_eq!(
        m.branch("no-such-id").unwrap_err().to_string(),
        e["missing"]
    );
    assert_eq!(
        m.append_context_edit(s(&e["userId"]), serde_json::json!({"content":5}))
            .unwrap_err()
            .to_string(),
        e["badReplacement"]
    );
    assert_eq!(
        m.append_context_edit(&first, Value::Null)
            .unwrap_err()
            .to_string(),
        e["badTarget"]
    );
    assert_eq!(
        m.new_session(felan_session::SessionOptions {
            id: Some("x/../y".into()),
            parent_session: None
        })
        .unwrap_err()
        .to_string(),
        e["badId"]
    );
    m.branch(s(&e["userId"])).unwrap();
    assert_eq!(
        m.append_context_edit(s(&e["customId"]), Value::Null)
            .unwrap_err()
            .to_string(),
        e["offBranch"]
    );
    assert_eq!(
        fs::read(path).unwrap(),
        fs::read(fixture("fork.jsonl")).unwrap()
    );
}

#[test]
fn cross_project_fork_keeps_full_history() {
    let scratch = tempdir().unwrap();
    let source = scratch.path().join("main.jsonl");
    fs::copy(fixture("main.jsonl"), &source).unwrap();
    let oracle = read("cross-project");
    let mut ids = Recorded::default();
    ids.header(&oracle);
    let m = Transcript::fork_from(
        &source,
        Path::new(s(&oracle["cwd"])),
        &scratch.path().join("cross"),
        Default::default(),
        Box::new(ids),
    )
    .unwrap();
    let path = m.session_file().unwrap();
    assert_eq!(path, scratch.path().join(s(&oracle["path"])));
    assert_eq!(path.is_absolute(), oracle["absolute"]);
    let disk = fs::read_to_string(path).unwrap();
    let (header, body) = disk.split_once('\n').unwrap();
    let header = felan_json::parse(header).unwrap();
    assert_eq!(
        header["parentSession"] == source.to_str().unwrap(),
        oracle["parentIsSource"]
    );
    let golden = fs::read_to_string(fixture("cross.jsonl")).unwrap();
    assert_eq!(body, golden.split_once('\n').unwrap().1);
    let state = read("cross");
    check_json(m.get_tree(), &state["tree"]);
    check_json(m.build_session_context(), &state["context"]);
    let projects = scratch.path().join("projects");
    for (name, file, mtime) in [("one", source.as_path(), 1), ("two", path, 2)] {
        let dir = projects.join(name);
        fs::create_dir_all(&dir).unwrap();
        let target = dir.join("saved.jsonl");
        fs::copy(file, &target).unwrap();
        fs::File::options()
            .write(true)
            .open(target)
            .unwrap()
            .set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(mtime))
            .unwrap();
    }
    let mut list = felan_session::list_all_sessions(&projects);
    for info in &mut list {
        info.path = info.path.strip_prefix(&projects).unwrap().to_owned();
        if info.parent_session_path.as_deref() == source.to_str() {
            info.parent_session_path = Some("source".into());
        }
    }
    check_json(list, &read("all-projects"));
}

#[test]
fn load_repairs_only_files_with_a_session_header() {
    let scratch = tempdir().unwrap();
    let file = scratch.path().join("input.jsonl");
    for case in array(&read("repairs")) {
        fs::write(&file, s(&case["input"])).unwrap();
        check_json(
            felan_session::load_entries_from_file(&file).unwrap(),
            &case["entries"],
        );
        assert_eq!(fs::read_to_string(&file).unwrap(), case["output"]);
    }
}

#[test]
fn exclusive_first_flush_preserves_the_previous_leaf_and_existing_file() {
    let scratch = tempdir().unwrap();
    let expected = read("collision");
    let mut m = Transcript::create(scratch.path(), scratch.path()).unwrap();
    let setup = m.append_model_change("p", "m").unwrap();
    let path = m.session_file().unwrap().to_owned();
    assert_eq!(path.exists(), expected["setupOnDisk"]);
    fs::write(&path, "occupied").unwrap();
    let error = m
        .append_message(serde_json::json!({"role":"user","content":"first"}))
        .unwrap_err();
    let code = match error.kind() {
        std::io::ErrorKind::AlreadyExists => "EEXIST",
        _ => panic!("unexpected error: {error}"),
    };
    assert_eq!(code, expected["code"]);
    assert_eq!(m.leaf_id() == Some(&setup), expected["stillAtSetup"]);
    assert_eq!(serde_json::json!(m.entry_count()), expected["entryCount"]);
    assert_eq!(fs::read_to_string(&path).unwrap(), expected["bytes"]);
}

#[test]
fn opened_file_and_future_session_directory_are_independent() {
    let fixture = read("session-directories");
    for case in array(&fixture["cases"]) {
        let scratch = tempdir().unwrap();
        let root = scratch.path().canonicalize().unwrap();
        let agent = root.join("agent");
        let relative = |path: &Path| {
            path.strip_prefix(&root)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/")
        };
        let root_text = root.to_string_lossy();
        let encoded_root = root_text
            .strip_prefix(['/', '\\'])
            .unwrap_or(&root_text)
            .replace(['/', '\\', ':'], "-");
        let encoded_prefix = format!("--{encoded_root}-");
        let relative_dir = |path: &Path| relative(path).replace(&encoded_prefix, "--");
        let path = root.join(s(&case["path"]));
        fs::create_dir(root.join("external")).unwrap();
        if case["fileOnOpen"] == true {
            let mut header = fixture["header"].clone();
            header["cwd"] = serde_json::json!(root.join(s(&header["cwd"])));
            fs::write(&path, format!("{}\n", felan_json::to_string(&header))).unwrap();
        }
        let cwd = case["cwd"].as_str().map(|cwd| root.join(cwd));
        let dir = case["dir"].as_str().map(|dir| {
            root.join(dir.replacen("sessions/--", &format!("sessions/{encoded_prefix}"), 1))
        });
        let mut m = Transcript::open_with(
            &path,
            dir.as_deref(),
            cwd.as_deref(),
            &agent,
            Box::new(felan_session::SystemSources),
        )
        .unwrap();
        let selected = m.session_dir().to_owned();
        assert_eq!(relative(m.cwd()), case["effectiveCwd"]);
        assert_eq!(relative(m.session_file().unwrap()), case["openedFile"]);
        assert_eq!(relative_dir(&selected), case["sessionDir"]);
        assert_eq!(
            m.uses_default_session_dir(&agent).unwrap(),
            case["usesDefault"]
        );
        assert_eq!(selected.exists(), case["directoryOnOpen"]);
        assert_eq!(path.exists(), case["fileOnOpen"]);
        m.append_model_change("p", "m").unwrap();
        assert_eq!(selected.exists(), case["directoryAfterSetup"]);
        assert_eq!(path.exists(), case["fileAfterSetup"]);
        let leaf = m.append_message(fixture["message"].clone()).unwrap();
        assert_eq!(selected.exists(), case["directoryAfterFirstMessage"]);
        assert_eq!(path.exists(), case["fileAfterFirstMessage"]);
        let fork = m.create_branched_session(&leaf).unwrap().unwrap();
        assert_eq!(relative_dir(fork.parent().unwrap()), case["forkDirectory"]);
        assert_eq!(fork.exists(), case["forkOnDisk"]);
        let header = m.header().unwrap();
        assert_eq!(relative(Path::new(s(&header["cwd"]))), case["forkCwd"]);
        assert_eq!(
            relative(Path::new(s(&header["parentSession"]))),
            case["forkParent"]
        );
        check_json(
            m.entries().map(|entry| &entry["type"]).collect::<Vec<_>>(),
            &case["forkEntries"],
        );
    }
}
