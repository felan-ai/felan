use super::*;
use crate::installer::Asset;
use std::sync::LazyLock;

static DATA: LazyLock<Value> =
    LazyLock::new(|| felan_json::parse(include_str!("cases.json")).unwrap());

fn fixture_asset() -> Asset {
    let a = &DATA["fixtureAsset"];
    Asset {
        name: a["name"].as_str().unwrap(),
        sha256: a["sha256"].as_str().unwrap(),
        archive_url: a["archiveUrl"].as_str().unwrap(),
        archive_sha512: a["archiveSha512"].as_str().unwrap(),
        executable_name: a["executableName"].as_str().unwrap(),
    }
}
fn normalize(value: Value) -> Value {
    let re =
        regex::Regex::new(r"[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}").unwrap();
    let mut ids = Vec::new();
    let text = felan_json::to_string(&value);
    let text = re.replace_all(&text, |captures: &regex::Captures<'_>| {
        let id = captures[0].to_owned();
        let index = match ids.iter().position(|v| v == &id) {
            Some(index) => index,
            None => {
                ids.push(id);
                ids.len() - 1
            }
        };
        format!("<id{}>", index + 1)
    });
    felan_json::parse(&text).unwrap()
}
fn files(store: &Store) -> Value {
    json!(
        store
            .files
            .lock()
            .unwrap()
            .iter()
            .map(|(path, bytes)| json!([path, STANDARD.encode(bytes)]))
            .collect::<Vec<_>>()
    )
}
#[test]
fn recorded_reviewed_assets() {
    for row in DATA["assets"].as_array().unwrap() {
        let actual = installer::reviewed_asset(
            row["platform"].as_str().unwrap(),
            row["arch"].as_str().unwrap(),
            row["musl"].as_bool().unwrap(),
        );
        assert_eq!(json!(actual.map(|a| json!({"name":a.name,"sha256":a.sha256,"archiveUrl":a.archive_url,"archiveSha512":a.archive_sha512,"executableName":a.executable_name}))), row["asset"]);
    }
}
#[tokio::test]
async fn recorded_installer_cases() {
    for row in DATA["cases"].as_array().unwrap() {
        let name = row["name"].as_str().unwrap();
        let calls = Arc::new(Mutex::new(Vec::new()));
        let marker_at_probe = Arc::new(Mutex::new(Value::Null));
        let calls_copy = calls.clone();
        let marker_copy = marker_at_probe.clone();
        let rt = Fake::new(move |rt, command, args, options| {
            let mut calls = calls_copy.lock().unwrap();
            calls.push(
                json!({"command":command,"args":args,"cwd":options.cwd,"timeout":options.timeout}),
            );
            let count = calls.iter().filter(|v| v["command"] == command).count();
            if command == "curl" {
                let platform = count == 2;
                let label = if platform { "platform" } else { "main" };
                if name == format!("{label}-download") {
                    return Ok(ExecResult {
                        code: 1,
                        stderr: format!("{label} download failed"),
                        ..ok("")
                    });
                }
                let bytes = if name == format!("{label}-digest") {
                    b"changed archive".to_vec()
                } else if name == format!("{label}-size") {
                    vec![0; 96 * 1024 * 1024 + 1]
                } else {
                    STANDARD
                        .decode(
                            DATA[if platform {
                                "platformArchive"
                            } else {
                                "mainArchive"
                            }]
                            .as_str()
                            .unwrap(),
                        )
                        .unwrap()
                };
                rt.session.put(
                    args.last().unwrap().strip_prefix("/session/").unwrap(),
                    &bytes,
                );
            } else if command == "tar" {
                let platform = count == 2;
                let label = if platform { "platform" } else { "main" };
                let dir = args[3].strip_prefix("/agent/").unwrap();
                if name == format!("{label}-extract") {
                    rt.agent.put(&format!("{dir}/partial"), b"partial");
                    return Ok(ExecResult {
                        code: 1,
                        stderr: format!("{label} extract failed"),
                        ..ok("")
                    });
                }
                if platform {
                    if name != "missing-binary" {
                        let bytes = if name == "binary-digest" {
                            b"changed binary".to_vec()
                        } else {
                            STANDARD.decode(DATA["binary"].as_str().unwrap()).unwrap()
                        };
                        rt.agent.put(&format!("{dir}/agent-browser"), &bytes);
                    }
                } else {
                    if name != "missing-package" {
                        let version = if name == "wrong-package" {
                            "0.37.1"
                        } else {
                            DATA["version"].as_str().unwrap()
                        };
                        rt.agent.put(
                            &format!("{dir}/package.json"),
                            felan_json::to_string(&json!({"version":version})).as_bytes(),
                        );
                    }
                    if name != "missing-skill" {
                        rt.agent.put(
                            &format!("{dir}/skill-data/core/SKILL.md"),
                            if name == "empty-skill" {
                                b""
                            } else {
                                b"# core"
                            },
                        );
                    }
                }
            } else if command == "chmod" {
                if name == "chmod" {
                    return Ok(ExecResult {
                        code: 1,
                        stderr: "chmod failed".into(),
                        ..ok("")
                    });
                }
            } else {
                *marker_copy.lock().unwrap() = json!(
                    rt.agent
                        .files
                        .lock()
                        .unwrap()
                        .keys()
                        .any(|path| path.ends_with(".felan-install.json"))
                );
                if name == "probe-failure" {
                    return Ok(ExecResult {
                        code: 1,
                        stderr: "probe failed".into(),
                        ..ok("")
                    });
                }
                return Ok(ok(&if name == "no-version" {
                    "other".into()
                } else {
                    format!(
                        "agent-browser {}",
                        if name == "wrong-version" {
                            "0.37.1"
                        } else {
                            DATA["version"].as_str().unwrap()
                        }
                    )
                }));
            }
            Ok(ok(""))
        });
        rt.agent.put(
            "browser/agent-browser-0.37.1/installs/previous/bin/agent-browser-darwin-arm64",
            &[7, 8, 9],
        );
        let statuses = Mutex::new(Vec::new());
        let asset = fixture_asset();
        let result = installer::install_reviewed(
            &rt,
            &|message| statuses.lock().unwrap().push(message.to_owned()),
            asset,
            DATA["mainDigest"].as_str().unwrap(),
        )
        .await;
        let detection = match result {
            Ok(invocation) => {
                let dir = invocation
                    .command
                    .strip_prefix("/agent/")
                    .unwrap()
                    .strip_suffix("/bin/agent-browser")
                    .unwrap();
                let marker_path = format!("{dir}/.felan-install.json");
                if name.starts_with("marker-") {
                    let mut marker = felan_json::parse(
                        std::str::from_utf8(
                            &rt.agent.files.lock().unwrap()[Path::new(&marker_path)],
                        )
                        .unwrap(),
                    )
                    .unwrap();
                    if name == "marker-missing-platform" {
                        marker
                            .as_object_mut()
                            .unwrap()
                            .shift_remove("platformArchiveSha512");
                    } else {
                        marker["platformArchiveSha512"] = json!("changed");
                    }
                    rt.agent
                        .put(&marker_path, felan_json::to_string(&marker).as_bytes());
                }
                match name {
                    "binary-tampered" => rt
                        .agent
                        .put(&format!("{dir}/bin/agent-browser"), b"changed binary"),
                    "binary-old-location" => {
                        let mut files = rt.agent.files.lock().unwrap();
                        let binary = files
                            .remove(Path::new(&format!("{dir}/bin/agent-browser")))
                            .unwrap();
                        files.insert(
                            format!("{dir}/bin/agent-browser-darwin-arm64").into(),
                            binary,
                        );
                    }
                    "skill-removed" => {
                        rt.agent
                            .files
                            .lock()
                            .unwrap()
                            .remove(Path::new(&format!("{dir}/skill-data/core/SKILL.md")));
                    }
                    "metadata-tampered" => rt
                        .agent
                        .put(&format!("{dir}/package.json"), br#"{"version":"0.37.1"}"#),
                    _ => {}
                }
                json!({"available":true,"invocation":{"command":invocation.command,"source":invocation.source,"version":invocation.version}})
            }
            Err(reason) => json!({"available":false,"reason":reason}),
        };
        let managed = installer::managed(&rt, asset).await.ok();
        let actual = normalize(
            json!({"detection":detection,"statuses":*statuses.lock().unwrap(),"calls":*calls.lock().unwrap(),"probeMarker":*marker_at_probe.lock().unwrap(),"managed":managed,"sessionFiles":rt.session.files.lock().unwrap().keys().collect::<Vec<_>>(),"agentFiles":files(&rt.agent)}),
        );
        assert_eq!(actual, row["expected"], "{name}");
    }
}
