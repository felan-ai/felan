use super::*;
use std::collections::HashSet;

const RECORDINGS: &str = include_str!("recorded.jsonl");
const PREVIOUS: &str = "11111111-2222-4333-8444-555555555555";

fn cases(kind: &str) -> impl Iterator<Item = Value> {
    RECORDINGS
        .lines()
        .map(|line| felan_json::parse(line).unwrap())
        .filter(move |case| case["kind"] == kind)
}

fn scratch() -> tempfile::TempDir {
    #[cfg(unix)]
    let parent = PathBuf::from("/tmp");
    #[cfg(not(unix))]
    let parent = std::env::temp_dir();
    tempfile::Builder::new()
        .prefix("cc-rebuild-")
        .tempdir_in(parent)
        .unwrap()
}

fn normalize_paths(text: &str, base: &Path) -> String {
    let normalized = text.replace(&*base.to_string_lossy(), "<ROOT>");
    #[cfg(windows)]
    let normalized = normalized.replace(r"<ROOT>\", "<ROOT>/").replace('\\', "/");
    normalized
}

fn normalize_text(text: &str, base: &Path, id: &str) -> String {
    normalize_paths(text, base)
        .replace(
            id,
            if id == PREVIOUS {
                "<PREVIOUS>"
            } else {
                "<FRESH>"
            },
        )
        .replace(PREVIOUS, "<PREVIOUS>")
}

fn check_v4(id: &str) {
    let uuid = Uuid::try_parse(id).unwrap();
    assert_eq!(uuid.get_version_num(), 4, "{id}");
    assert_eq!(uuid.get_variant(), uuid::Variant::RFC4122, "{id}");
    assert_eq!(uuid.to_string(), id);
}

fn check_synthetic(id: &Value, prefix: &str) {
    let suffix = id.as_str().unwrap().strip_prefix(prefix).unwrap();
    assert_eq!(suffix.len(), 24, "{id}");
    assert!(
        suffix
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    );
}

fn snapshot_records(path: &Path, base: &Path, id: &str) -> Vec<String> {
    let content = fs::read_to_string(path).unwrap();
    assert!(content.ends_with('\n'));
    let mut parent = Value::Null;
    let mut ids = HashSet::new();
    let mut slug = None;
    content
        .lines()
        .enumerate()
        .map(|(index, line)| {
            let mut record = felan_json::parse(line).unwrap();
            assert_eq!(felan_json::to_string(&record), line);
            assert_eq!(record["parentUuid"], parent);
            assert_eq!(record["sessionId"], id);
            check_v4(record["uuid"].as_str().unwrap());
            parent = record["uuid"].clone();
            assert!(ids.insert(parent.as_str().unwrap().to_owned()));
            let this_slug = record["slug"].as_str().unwrap();
            assert_eq!(
                slug.get_or_insert_with(|| this_slug.to_owned()).as_str(),
                this_slug
            );
            assert_eq!(this_slug.split('-').count(), 3);
            assert!(
                this_slug
                    .split('-')
                    .all(|word| !word.is_empty() && word.bytes().all(|b| b.is_ascii_lowercase()))
            );
            record["slug"] = json!("<SLUG>");
            record["parentUuid"] = index
                .checked_sub(1)
                .map_or(Value::Null, |parent| json!(format!("<RECORD {parent}>")));
            record["uuid"] = json!(format!("<RECORD {index}>"));
            record["sessionId"] = json!(normalize_text(id, base, id));
            record["cwd"] = json!(normalize_text(record["cwd"].as_str().unwrap(), base, id));
            if record["type"] == "assistant" {
                check_synthetic(&record["requestId"], "req_syn_");
                check_synthetic(&record["message"]["id"], "msg_syn_");
                record["requestId"] = json!("<REQUEST>");
                record["message"]["id"] = json!("<MESSAGE>");
            }
            felan_json::to_string(&record)
        })
        .collect()
}

fn replay_rebuild(case: &Value) {
    let dir = scratch();
    let base = fs::canonicalize(dir.path()).unwrap();
    let input = &case["input"];
    let expected = &case["expected"];
    let cwd = Path::new(input["cwd"].as_str().unwrap());
    let cwd = if let Some(target) = input["alias"].as_str() {
        #[cfg(unix)]
        {
            let actual = base.join(target);
            fs::create_dir(&actual).unwrap();
            std::os::unix::fs::symlink(actual, base.join(cwd)).unwrap();
            base.join(cwd)
        }
        #[cfg(not(unix))]
        {
            let _ = target;
            return;
        }
    } else {
        cwd.to_path_buf()
    };
    let claude_dir = base.join("claude");
    let hash: String = base
        .to_string_lossy()
        .encode_utf16()
        .map(|unit| {
            if unit < 128 && (unit as u8).is_ascii_alphanumeric() {
                char::from(unit as u8)
            } else {
                '-'
            }
        })
        .collect();
    let expected_directory =
        claude_dir.join(input["seedDir"].as_str().unwrap().replace("<HASH>", &hash));
    let before = expected_directory.join(format!("{PREVIOUS}.jsonl"));
    let accompanying = expected_directory.join(PREVIOUS);
    let seeded = input["seed"].as_array().map(|records| {
        let mut data = records
            .iter()
            .map(|r| format!("{}\n", felan_json::to_string(r)))
            .collect::<String>();
        data.push_str(input["tail"].as_str().unwrap_or_default());
        fs::create_dir_all(&expected_directory).unwrap();
        fs::write(&before, &data).unwrap();
        data
    });
    if input["companion"] == true {
        fs::create_dir_all(&accompanying).unwrap();
        fs::write(accompanying.join("old-state"), "companion").unwrap();
    }
    let outcome = rebuild_with_clock(
        input["messages"].as_array().unwrap().clone(),
        &cwd,
        input["model"].as_str(),
        input["previous"].as_str(),
        input["rotate"] == true,
        Some(&claude_dir),
        || case["now"].as_u64().unwrap(),
    )
    .unwrap_or_else(|error| panic!("{}: {error}", case["name"]));
    let id = outcome.resume.unwrap();
    check_v4(&id);
    let path = expected_directory.join(format!("{id}.jsonl"));
    let warnings: Vec<_> = outcome
        .integrity_warnings
        .into_iter()
        .map(|warning| {
            assert_eq!(warning.path, path);
            normalize_text(&warning.message, &base, &id)
        })
        .collect();
    let entries = match fs::read_dir(&expected_directory) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            assert_eq!(expected["entries"], json!([]));
            assert_eq!(expected["warnings"], json!(warnings));
            assert_eq!(expected["id"], json!(normalize_text(&id, &base, &id)));
            assert!(
                !claude_dir.exists(),
                "Rebuild used a different Claude project key in {}",
                case["name"]
            );
            return;
        }
        Err(error) => panic!("{}: {error}", case["name"]),
    };
    let mut entries: Vec<_> = entries
        .map(|entry| {
            let name = entry.unwrap().file_name();
            normalize_text(&name.to_string_lossy(), &base, &id)
        })
        .collect();
    entries.sort();
    let records = if path.exists() {
        snapshot_records(&path, &base, &id)
    } else {
        Vec::new()
    };
    let actual = json!({"id":normalize_text(&id, &base, &id), "entries":entries, "records":records, "warnings":warnings});
    assert_eq!(&actual, expected, "{}", case["name"]);
    if id != PREVIOUS
        && let Some(data) = seeded
    {
        assert_eq!(fs::read_to_string(before).unwrap(), data);
        if input["companion"] == true {
            assert_eq!(
                fs::read_to_string(accompanying.join("old-state")).unwrap(),
                "companion"
            );
        }
    }
}

#[test]
fn original_transcript_rebuild() {
    for case in cases("rebuild") {
        replay_rebuild(&case);
    }
}

#[test]
fn original_transcript_verification() {
    let dir = scratch();
    let base = dir.path();
    for (index, case) in cases("verify").enumerate() {
        let path = base.join(format!("{index}")).join("verify.jsonl");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        if let Some(text) = case["text"].as_str() {
            fs::write(&path, text).unwrap();
        } else if case["directory"] == true {
            #[cfg(not(unix))]
            continue;
            #[cfg(unix)]
            fs::create_dir(&path).unwrap();
        }
        let warnings: Vec<_> =
            verify_written_session(&path, "same", case["count"].as_u64().unwrap() as usize)
                .into_iter()
                .map(|warning| {
                    assert_eq!(warning.path, path);
                    let mut message = normalize_paths(&warning.message, path.parent().unwrap());
                    if case["directory"] == true {
                        message = message.replace(
                            &format!("size={}", fs::metadata(&path).unwrap().len()),
                            "size=<SIZE>",
                        );
                    }
                    message
                })
                .collect();
        assert_eq!(json!(warnings), case["expected"], "{}", case["name"]);
    }
}

#[test]
fn original_project_normalization() {
    for case in cases("normalize") {
        let actual = case["input"]
            .as_array()
            .unwrap()
            .iter()
            .map(|value| normalize_nfc(value.as_str().unwrap()))
            .collect::<Vec<_>>();
        assert_eq!(json!(actual), case["expected"], "{}", case["name"]);
    }
}

#[test]
fn invalid_previous_id_cannot_be_used_as_a_path() {
    let root = scratch();
    let claude_dir = root.path().join("claude");
    let cwd = Path::new("missing-cwd");
    let project = claude_dir.join("projects/missing-cwd");
    fs::create_dir_all(&project).unwrap();
    let unrelated = claude_dir.join("projects/fixture.jsonl");
    let contents = "unrelated transcript";
    fs::write(&unrelated, contents).unwrap();
    let outcome = rebuild(
        vec![json!({"role":"user","content":"hello"})],
        cwd,
        None,
        Some("../fixture"),
        false,
        Some(&claude_dir),
    )
    .unwrap();
    let id = outcome.resume.unwrap();
    check_v4(&id);
    let written = project.join(format!("{id}.jsonl"));
    assert!(written.is_file());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            fs::metadata(written).unwrap().permissions().mode() & 0o077,
            0
        );
    }
    assert_eq!(fs::read_to_string(unrelated).unwrap(), contents);
}
