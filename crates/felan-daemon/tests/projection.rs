#![cfg(unix)]
#[allow(dead_code)]
mod support;
use felan_daemon::{Result, admission::StoreProtocol, projection::*};
use felan_store::{ControlStore, StoreOptions};
use regex::Regex;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    fs,
    path::Path,
    process::Command,
    sync::{Arc, LazyLock},
};
fn norm(v: &Value) -> String {
    static UUID: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new("[a-f0-9]{8}-[a-f0-9]{4}-4[a-f0-9]{3}-[89ab][a-f0-9]{3}-[a-f0-9]{12}").unwrap()
    });
    let mut ids = HashMap::new();
    UUID.replace_all(&felan_json::to_string(v), |c: &regex::Captures<'_>| {
        let n = ids.len();
        format!("<uuid:{}>", ids.entry(c[0].to_owned()).or_insert(n))
    })
    .into_owned()
}

#[test]
fn title_update_preserves_live_text_until_message_end() -> Result<()> {
    let Some(f) = support::isolated("title_update_preserves_live_text_until_message_end") else {
        return Ok(());
    };
    let owner = f.owner()?;
    let mut store = ControlStore::open(
        Arc::new(owner.clone()),
        Arc::new(StoreProtocol),
        StoreOptions::default(),
    )?;
    let id = "session";
    store.create_session(json!({"id":id,"root":id,"cwd":"/project","piPath":owner.target().directory().join("session.jsonl"),"state":"open","residency":"warm","run":{"state":"idle"},"policy":{"effective":"host-default","generation":0},"title":""}))?;
    let mut view = SessionView {
        leaf: Some("entry-a".into()),
        entries: std::sync::Arc::new(vec![
            json!({"type":"thinking_level_change","id":"entry-a","parentId":null,"thinkingLevel":"off"}).into(),
        ]),
        ..Default::default()
    };
    let mut projection = SessionProjection::new(id, &view, &mut store)?;
    let message = json!({"role":"assistant"});
    projection.receive(
        &json!({"type":"message_start","message":message}),
        &view,
        &mut store,
    )?;
    projection.delta_utf16(&mut store, 0, "assistant", "Waiting here.".encode_utf16())?;
    assert!(
        projection
            .take_frames()
            .iter()
            .any(|f| f["text"] == "Waiting here.")
    );

    view.leaf = Some("entry-b".into());
    std::sync::Arc::make_mut(&mut view.entries).push(
        json!({"type":"session_info","id":"entry-b","parentId":"entry-a","name":"New title"})
            .into(),
    );
    view.title = "New title".into();
    projection.refresh(&view, &mut store)?;
    let frames = projection.take_frames();
    assert!(frames.iter().any(|f| f["change"]["title"] == "New title"));
    assert!(
        !frames
            .iter()
            .any(|f| f["change"]["type"] == "branch.updated")
    );

    projection.receive(
        &json!({"type":"message_end","message":message}),
        &view,
        &mut store,
    )?;
    projection.refresh(&view, &mut store)?;
    assert!(
        projection
            .take_frames()
            .iter()
            .any(|f| f["change"]["branch"] == "entry-b")
    );
    Ok(())
}

#[test]
#[cfg_attr(not(feature = "migration"), ignore = "needs the TypeScript original")]
fn recorded_sequences() -> Result<()> {
    let Some(f) = support::isolated("recorded_sequences") else {
        return Ok(());
    };
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let output = f.0.join("reference.json");
    let run = Command::new("node")
        .arg(root.join("tests/projection/record.mjs"))
        .arg(&output)
        .output();
    if run
        .as_ref()
        .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
    {
        eprintln!("Skipping projection comparison: node is missing.");
        return Ok(());
    }
    let run = run?;
    if run.status.code() == Some(77) {
        eprint!("{}", String::from_utf8_lossy(&run.stderr));
        return Ok(());
    }
    assert!(
        run.status.success(),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    let data = felan_json::parse(&fs::read_to_string(output)?)?;
    let owner = f.owner()?;
    let mut store = ControlStore::open(
        Arc::new(owner.clone()),
        Arc::new(StoreProtocol),
        StoreOptions::default(),
    )?;
    for c in data["cases"].as_array().unwrap() {
        let id = c["id"].as_str().unwrap();
        let mut view = SessionView {
            model: json!({"provider":"m1","id":"script"}),
            thinking: json!("off"),
            entries: c["initial"]
                .as_array()
                .unwrap()
                .iter()
                .cloned()
                .map(Into::into)
                .collect::<Vec<_>>()
                .into(),
            ..Default::default()
        };
        view.leaf = view
            .entries
            .last()
            .map(|e| e["id"].as_str().unwrap().to_owned());
        store.create_session(json!({"id":id,"root":id,"cwd":"/project","piPath":owner.target().directory().join(format!("{id}.jsonl")),"state":"open","residency":"warm","run":{"state":"idle"},"policy":{"effective":"host-default","generation":0},"title":""}))?;
        let mut p = SessionProjection::new(id, &view, &mut store)?;
        p.set_origin(json!({"kind":"automation","source":"fixture"}));
        let mut products = vec![];
        let mut frames = vec![];
        for step in c["steps"].as_array().unwrap() {
            let x = &step[1];
            match step[0].as_str().unwrap() {
                "append" => {
                    std::sync::Arc::make_mut(&mut view.entries).push(x.clone().into());
                    view.leaf = Some(x["id"].as_str().unwrap().into());
                }
                "event" => {
                    if x["type"] == "agent_start" {
                        view.idle = false
                    }
                    if x["type"] == "agent_settled" {
                        view.idle = true
                    }
                    p.receive(x, &view, &mut store)?
                }
                "units" => p.delta_utf16(
                    &mut store,
                    x["index"].as_u64().unwrap() as usize,
                    step[2].as_str().unwrap(),
                    x["units"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .map(|u| u.as_u64().unwrap() as u16),
                )?,
                "repeat" => p.delta_utf16(
                    &mut store,
                    x.as_u64().unwrap() as usize,
                    "assistant",
                    std::iter::repeat_n(120, step[2].as_u64().unwrap() as usize),
                )?,
                "queue" => {
                    p.observe_enqueue(x, "steer", None);
                }
                "reopen" => {
                    frames.extend(p.take_frames());
                    p.dispose();
                    p = SessionProjection::new(id, &view, &mut store)?;
                }
                "origin" => p.set_origin(x.clone()),
                "held" => products.push(json!(p.held_input())),
                "hold" => {
                    p.set_manual_compaction(true);
                    let item = p.prepare_compaction_input(
                        x["kind"].as_str().unwrap(),
                        &x["prompt"],
                        &json!({"kind":"automation","source":"fixture"}),
                        "request",
                        &Value::Null,
                    )?;
                    p.enqueue_prepared(item, &view, &mut store)?;
                }
                "restore" => {
                    products.push(p.queue_restore_result("request", &Value::Null, None)?)
                }
                "take" => products.push(json!(p.take_compaction_input(&view, &mut store)?)),
                "discard" => {
                    products.push(json!(p.discard_compaction_input(&view, &mut store)?));
                    p.set_manual_compaction(false);
                }
                "title" => view.title = x.as_str().unwrap_or_default().into(),
                "selection" => {
                    view.model = x["model"].clone();
                    view.thinking = x["thinking"].clone();
                }
                "next" => {
                    let page = &products[x.as_u64().unwrap() as usize];
                    let res = p.history(
                        &view,
                        store.session_metadata(id)?["revision"].as_i64().unwrap(),
                        page["cursor"].as_str(),
                        step[2].as_u64().unwrap_or(256) as usize,
                    );
                    products.push(res.unwrap_or_else(|e| json!(e.message)));
                }
                "catalog" => {
                    let a = |k: &str| x[k].as_array().unwrap().clone();
                    let input = CatalogInputs {
                        tools: a("tools"),
                        active: a("active")
                            .iter()
                            .map(|v| v.as_str().unwrap().into())
                            .collect(),
                        provenance: a("provenance"),
                        commands: a("commands"),
                        skills: a("skills"),
                        available_models: a("available_models"),
                        scoped_models: a("scoped_models"),
                        disable_skill_commands: x["disable_skill_commands"] == true,
                    };
                    view.catalog = input.catalog(|_| step[2] == true)?.into();
                    products.extend([view.catalog.as_ref().clone(), json!(input.loaded_skills())]);
                }
                "projector" => {
                    let mode = x.clone();
                    p.set_projector(Some(Arc::new(move |e,m| {
                        let mut msg=m.clone();
                        match mode.as_str(){
                            Some("fail")=>return Err(felan_daemon::Error::new("unavailable","fixture")),
                            Some("identity")=>msg["id"]=json!("foreign"),
                            _=>{msg["customType"]=json!("fixture.projected");msg["details"]=json!({"tokensBefore":e["tokensBefore"].as_u64().unwrap_or_default()});}
                        }
                        Ok(Some(msg))
                    })));
                }
                "present" => p.set_presentation(&mut store, x)?,
                "generation" => p.set_executions_generation(&mut store, x.as_str().unwrap())?,
                "leaf" => view.leaf = x.as_str().map(str::to_owned),
                "refresh" => p.refresh(&view, &mut store)?,
                "snapshot" => products.push(p.snapshot(
                    &view,
                    &mut store,
                    &json!({"children":[],"processes":[],"interactions":[]}),
                )?),
                "page" => products.push(p.history(
                    &view,
                    store.session_metadata(id)?["revision"].as_i64().unwrap(),
                    None,
                    x.as_u64().unwrap() as usize,
                )?),
                op => panic!("unknown step {op}"),
            }
        }
        frames.extend(p.take_frames());
        let actual = norm(&json!([frames, products]));
        let expected = norm(&json!([c["frames"], c["products"]]));
        if actual != expected {
            let offset = actual
                .bytes()
                .zip(expected.bytes())
                .position(|(a, b)| a != b)
                .unwrap_or(actual.len().min(expected.len()));
            panic!(
                "{id} mismatch at byte {offset}\nactual: {}\nexpected: {}",
                near(&actual, offset),
                near(&expected, offset)
            )
        }
    }
    for c in data["bounds"].as_array().unwrap() {
        assert_eq!(
            felan_json::to_string(&bound_snapshot(
                c["v"].clone(),
                c["budget"].as_u64().unwrap() as usize
            )?),
            felan_json::to_string(&c["expected"])
        )
    }
    for c in data["messages"].as_array().unwrap() {
        assert_eq!(tool_id(&c["input"]), c["id"].as_str().unwrap());
        assert_eq!(tool_name(&c["input"]), c["name"].as_str().unwrap())
    }
    for c in data["raw"].as_array().unwrap() {
        assert_eq!(
            felan_json::to_string(&project_pi_message(&c["e"], "img", None)),
            felan_json::to_string(&c["expected"])
        )
    }
    for c in data["pure"]["messages"].as_array().unwrap() {
        assert_eq!(
            felan_json::to_string(&project_pi_message(
                &c["e"],
                c["id"].as_str().unwrap(),
                None
            )),
            felan_json::to_string(&c["expected"])
        );
    }
    for c in data["pure"]["bounds"].as_array().unwrap() {
        let r = bound_snapshot(
            c["v"].clone(),
            c["budget"].as_u64().unwrap_or_default() as usize,
        );
        if let Some(e) = c["error"].as_str() {
            assert_eq!(r.unwrap_err().message, e);
        } else {
            assert_eq!(
                hex::encode(Sha256::digest(felan_json::to_string(&r?))),
                c["digest"].as_str().unwrap()
            );
        }
    }
    let big = json!({"type":"message","id":"big","parentId":null,"timestamp":"2026-01-01T00:00:00Z","message":{"role":"assistant","content":[{"type":"toolCall","id":"call","name":"tool","arguments":{"data":"x".repeat(4000000)}},{"type":"image","mimeType":"image/png","data":"YQ=="}]}});
    assert_eq!(
        hex::encode(Sha256::digest(felan_json::to_string(&project_pi_message(
            &big, "big", None
        )))),
        data["big"].as_str().unwrap()
    );
    Ok(())
}
fn near(s: &str, n: usize) -> &str {
    &s[s.floor_char_boundary(n.saturating_sub(100))..s.floor_char_boundary((n + 250).min(s.len()))]
}
#[test]
fn recorded_transcripts_and_history_pages() -> Result<()> {
    let Some(f) = support::isolated("recorded_transcripts_and_history_pages") else {
        return Ok(());
    };
    let owner = f.owner()?;
    let mut store = ControlStore::open(
        Arc::new(owner.clone()),
        Arc::new(StoreProtocol),
        StoreOptions::default(),
    )?;
    let root =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../migration/session-cases/reference");
    for n in 1..=9 {
        let folder = root.join(format!("s{n:02}"));
        let transcript = fs::read_to_string(folder.join("transcripts/1.jsonl"))?
            .lines()
            .map(felan_json::parse)
            .collect::<std::result::Result<Vec<_>, _>>()?;
        let saved = felan_json::parse(&fs::read_to_string(folder.join("control-store.json"))?)?;
        let ids: HashMap<_, _> = saved["projections"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| felan_json::parse(r["data"].as_str().unwrap()).unwrap()["value"].clone())
            .filter(|v| v["type"] == "message")
            .map(|v| {
                (
                    v["entryId"].as_str().unwrap().to_owned(),
                    v["id"].as_str().unwrap().to_owned(),
                )
            })
            .collect();
        let session = transcript[0]["id"].as_str().unwrap();
        let server = fs::read_to_string(folder.join("server-frames.jsonl"))?;
        let mut origin = None;
        let mut page_checked = false;
        for line in server.lines() {
            let row = felan_json::parse(line)?;
            let frame = &row["frame"];
            let ch = &frame["change"];
            if ch["type"] == "run.updated" {
                origin = ch["run"].get("origin").cloned();
            }
            if ch["type"] == "message.completed" {
                let expected = &ch["message"];
                let entry = transcript
                    .iter()
                    .find(|e| e["id"] == expected["entryId"])
                    .unwrap();
                let id = &ids[entry["id"].as_str().unwrap()];
                let actual = project_pi_message(entry, id, origin.as_ref());
                assert_eq!(
                    felan_json::to_string(&actual),
                    felan_json::to_string(expected),
                    "s{n:02} {id}"
                );
            }
            let result = &frame["result"];
            if n == 7 && result.get("entries").is_some() && result.get("revision").is_some() {
                let mut view = SessionView::default();
                store.create_session(json!({"id":session,"root":session,"cwd":"/project","piPath":owner.target().directory().join("recorded.jsonl"),"state":"open","residency":"warm","run":{"state":"idle"},"policy":{"effective":"host-default","generation":0},"title":""}))?;
                let refs:Vec<_>=ids.iter().map(|(entry,id)|json!({"type":"message","id":id,"entryId":entry,"state":"observed"})).collect();
                store.project(session, &refs, false)?;
                let mut p = SessionProjection::new(session, &view, &mut store)?;
                p.set_origin(origin.clone().unwrap());
                view.leaf = result["branch"].as_str().map(str::to_owned);
                view.entries = transcript
                    .iter()
                    .skip(1)
                    .take(
                        transcript
                            .iter()
                            .position(|e| e["id"] == result["branch"])
                            .unwrap(),
                    )
                    .cloned()
                    .map(Into::into)
                    .collect::<Vec<_>>()
                    .into();
                p.refresh(&view, &mut store)?;
                assert_eq!(
                    felan_json::to_string(&p.history(
                        &view,
                        result["revision"].as_i64().unwrap(),
                        None,
                        256
                    )?),
                    felan_json::to_string(result)
                );
                page_checked = true;
            }
        }
        if n == 7 {
            assert!(page_checked)
        }
    }
    Ok(())
}
#[tokio::test]
async fn engine_binding_flushes_and_unsubscribes() -> Result<()> {
    use felan_extension::{HostActions, MessageOptions, hooks::ShutdownReason};
    use felan_models::ModelRegistry;
    use felan_runtime::{HostAgentRuntime, HostAgentRuntimeOptions};
    let Some(f) = support::isolated("engine_binding_flushes_and_unsubscribes") else {
        return Ok(());
    };
    let owner = f.owner()?;
    let mut store = ControlStore::open(
        Arc::new(owner.clone()),
        Arc::new(StoreProtocol),
        StoreOptions::default(),
    )?;
    let id = "live-session";
    store.create_session(json!({"id":id,"root":id,"cwd":"/project","piPath":owner.target().directory().join("live.jsonl"),"state":"open","residency":"warm","run":{"state":"idle"},"policy":{"effective":"host-default","generation":0},"title":""}))?;
    let cwd = f.0.join("work");
    fs::create_dir(&cwd)?;
    let agent = f.0.join("rt/agent");
    let runtime = HostAgentRuntime::new(
        &cwd,
        HostAgentRuntimeOptions::new(f.0.join("storage"), agent.clone()),
    )
    .unwrap();
    let transcript = felan_session::Transcript::create(&cwd, &f.0.join("sessions"))?;
    let opts = felan_engine::SessionOptions::new(
        Arc::new(runtime),
        transcript,
        Arc::new(ModelRegistry::load(agent)),
    );
    let handle = opts.actions.clone();
    let engine = felan_engine::AgentSession::create(opts).await.unwrap();
    let (live, mut frames) = LiveProjection::bind(
        id,
        engine.clone(),
        Arc::new(std::sync::Mutex::new(store)),
        Arc::new(|engine| {
            Ok(SessionView::from_engine(
                engine,
                SessionView::default().catalog,
            ))
        }),
    )?;
    let send = || {
        handle
            .send_message(
                serde_json::from_value(
                    json!({"customType":"fixture","display":true,"content":"visible"}),
                )
                .unwrap(),
                MessageOptions {
                    trigger_turn: Some(false),
                    deliver_as: None,
                },
            )
            .unwrap()
    };
    send();
    let frame = tokio::time::timeout(std::time::Duration::from_secs(30), frames.recv())
        .await
        .unwrap()
        .unwrap()?;
    let entry = engine.read_transcript(|t| t.entries().last().unwrap().clone());
    assert_eq!(
        frame["change"]["message"],
        project_pi_message(&entry, entry["id"].as_str().unwrap(), None)
    );
    drop(live);
    while frames.recv().await.is_some() {}
    send();
    engine.shutdown(ShutdownReason::Quit, None).await;
    Ok(())
}
