use felan_ext_tasks::{data::*, graph::VIEWS, presentation as p, view::TaskView, *};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::process::Command;
fn parse(raw: &str) -> Value {
    felan_json::parse(raw).unwrap()
}
fn eq(a: &Value, b: &Value) {
    assert_eq!(felan_json::to_string(a), felan_json::to_string(b));
}
fn run_presentation(state: &TaskState) -> Value {
    let mut lists = json!({});
    for view in VIEWS {
        lists[view] = json!(p::list(state, &state.list(view), view, 1))
    }
    let map = |f: fn(&TaskState, &Value) -> String| {
        state
            .tasks()
            .iter()
            .map(|t| f(state, t))
            .collect::<Vec<_>>()
    };
    json!({"summary":p::summary(state),"context":p::context(state),"counts":state.counts(),"layers":p::layers(state).into_iter().map(|l|l.into_iter().map(|t|&t["id"]).collect::<Vec<_>>()).collect::<Vec<_>>(),"lists":lists,"details":map(p::details),"lines":map(p::line),"mutations":map(|s,t|p::mutation("Updated",s,t))})
}
#[test]
fn graph_and_presentation_trace() {
    let mut state = TaskState::default();
    for row in parse(include_str!("graph.json")).as_array().unwrap() {
        let a = &row["args"];
        let result = match row["op"].as_str().unwrap() {
            "parse" => parse_task_state(&a[0]).map(|s| s.json()),
            "presentation" => Ok(run_presentation(&state)),
            op => {
                let r = if op == "create" {
                    create_task(
                        &state,
                        &a[0],
                        a[1].as_str().unwrap(),
                        a[2].as_str().unwrap(),
                    )
                } else {
                    update_task(
                        &state,
                        &a[0],
                        a[1].as_str().unwrap(),
                        a[2].as_str().unwrap(),
                    )
                };
                r.map(|(s, t)| {
                    state = s;
                    t
                })
            }
        };
        if let Some(err) = row["error"].as_str() {
            assert_eq!(result.unwrap_err(), err, "{row}")
        } else {
            eq(&result.unwrap(), &row["ok"])
        }
    }
}
fn repository_text(path: &str) -> &'static str {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join(path);
    Box::leak(std::fs::read_to_string(path).unwrap().into_boxed_str())
}
#[test]
#[cfg_attr(not(feature = "migration"), ignore = "needs the TypeScript original")]
fn provider_request_tool_bytes() {
    let envelope = parse(
        repository_text("migration/session-cases/reference/s01/provider-requests.jsonl")
            .lines()
            .next()
            .unwrap(),
    );
    let raw = envelope["body"].as_str().unwrap();
    let body = parse(raw);
    let tools = body["tools"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|t| t["function"]["name"].as_str().unwrap().starts_with("Task"))
        .collect::<Vec<_>>();
    let actual = declarations()
        .into_iter()
        .map(|tool| json!({"type":"function","function":tool}))
        .collect::<Vec<_>>();
    assert_eq!(actual.len(), 4);
    assert_eq!(tools.len(), 4);
    for (a, b) in actual.iter().zip(tools) {
        eq(a, b);
        assert!(raw.contains(&felan_json::to_string(a)))
    }
}
#[test]
#[cfg_attr(not(feature = "migration"), ignore = "needs the TypeScript original")]
fn package_metadata_and_attribution() {
    assert_eq!(env!("CARGO_PKG_LICENSE"), "MIT");
    assert_eq!(
        env!("CARGO_PKG_REPOSITORY"),
        "https://github.com/felan-ai/felan"
    );
    assert_eq!(
        include_str!("../LICENSE"),
        repository_text("original/packages/ext-tasks/LICENSE")
    );
    assert_eq!(
        include_str!("../NOTICE"),
        repository_text("original/packages/ext-tasks/NOTICE")
    );
}
#[test]
#[cfg_attr(not(feature = "migration"), ignore = "needs the TypeScript original")]
fn recorded_navigation_parsers() {
    for line in repository_text("migration/units/data/cases.jsonl").lines() {
        let case = parse(line);
        let mut v = case["args"][0].clone();
        if v["selectedTaskId"] == json!({"$undefined":true}) {
            v.as_object_mut().unwrap().shift_remove("selectedTaskId");
        }
        let result = if case["fn"] == "parseTaskViewRequest" {
            parse_task_view_request(&v)
        } else {
            parse_task_view_action(&v)
        };
        if let Some(err) = case["error"].as_str() {
            assert_eq!(result.unwrap_err(), err)
        } else {
            eq(&result.unwrap(), &case["ok"])
        }
    }
}
#[test]
fn publications_and_detail_records() {
    let f = parse(include_str!("publication.json"));
    let state = parse_task_state(&f["state"]).unwrap();
    let p = create_task_view_publication(
        &state,
        &json!({"viewId":"view","selectedTaskId":"T-000000"}),
        10,
    )
    .unwrap();
    eq(&p.manifest, &f["publication"]["manifest"]);
    eq(&json!(p.pages), &f["publication"]["pages"]);
    let mut frames = p.pages;
    frames.push(p.manifest);
    frames.reverse();
    let a = assemble_task_view(&frames, "view").unwrap().unwrap();
    eq(
        &json!({"sequence":a.sequence,"state":a.state.json(),"selectedTaskId":a.selected_task_id}),
        &f["assembled"],
    );
    let pages = detail::pages(&state, &state.tasks()[0]).unwrap();
    for (p, e) in pages.iter().zip(f["detail"].as_array().unwrap()) {
        eq(&json!({"data":p.data,"records":p.records}), e);
        eq(&detail::read(&p.data).unwrap()["records"], &e["records"])
    }
}
#[test]
fn portable_view_navigation_bytes() {
    let f = parse(include_str!("publication.json"));
    let state = parse_task_state(&f["state"]).unwrap();
    let mut view = TaskView::new("tasks-1".into(), true);
    for row in parse(include_str!("ui.json")).as_array().unwrap() {
        if !row["actionId"].is_null() {
            let mut r = json!({"elementId":view.current["id"],"revision":view.current["revision"],"actionId":row["actionId"],"outcome":"submit","values":row["values"]});
            if let Some(id) = row.get("itemId") {
                r["itemId"] = id.clone()
            }
            view.validate(&r).unwrap();
            view.navigate(&state, &r).unwrap()
        }
        let v = view.render(&state).unwrap();
        let raw = felan_json::to_string(v);
        assert_eq!(
            Sha256::digest(raw.as_bytes())
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect::<String>(),
            row["digest"].as_str().unwrap(),
            "{} {}",
            row["actionId"],
            v["title"]
        );
        serde_json::from_value::<felan_protocol::UiActionSource>(v.clone()).unwrap();
    }
}
#[test]
#[cfg_attr(not(feature = "migration"), ignore = "needs the TypeScript original")]
fn node_oracle_is_current() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/generate.mjs");
    match Command::new("node").arg(path).status() {
        Ok(status) => assert!(status.success()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            eprintln!("SKIP: node is unavailable; using recorded TypeScript fixtures.")
        }
        Err(e) => panic!("could not run Node: {e}"),
    }
}

fn digest(value: &Value) -> String {
    Sha256::digest(felan_json::to_string(value))
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}
#[test]
fn maximum_publication_and_malformed_frames() {
    let tasks=(0..200).map(|i|json!({"id":format!("T-{i:06X}"),"title":"Repeated title","priority":2,"status":"completed","blockedBy":if i>0{vec![format!("T-{:06X}",i-1)]}else{vec![]},"createdAt":"2026-01-01","updatedAt":"2026-01-02","completedAt":"2026-01-02","result":"🦙".repeat(4000),"notes":"\"".repeat(8000),"description":"Context ".repeat(500),"acceptanceCriteria":"Verified"})).collect::<Vec<_>>();
    let state = parse_task_state(&json!({"schemaVersion":1,"revision":1,"tasks":tasks})).unwrap();
    let req = json!({"viewId":"view","selectedTaskId":"T-0000C7"});
    let p = create_task_view_publication(&state, &req, 10).unwrap();
    let expected = parse(include_str!("page-digests.json"));
    assert_eq!(
        digest(&json!({"manifest":p.manifest,"pages":p.pages})),
        expected["maxView"]["publication"]
    );
    let mut frames = p.pages;
    frames.push(p.manifest);
    frames.reverse();
    let a = assemble_task_view(&frames, "view").unwrap().unwrap();
    assert_eq!(
        digest(
            &json!({"sequence":a.sequence,"state":a.state.json(),"selectedTaskId":a.selected_task_id})
        ),
        expected["maxView"]["assembled"]
    );
    assert!(
        assemble_task_view(&frames[..frames.len() - 1], "view")
            .unwrap()
            .is_none()
    );
    let mut mixed = frames.clone();
    mixed[1]["sequence"] = json!(9);
    assert!(assemble_task_view(&mixed, "view").unwrap().is_none());
    let mut dup = frames.clone();
    dup.push(frames[1].clone());
    assert!(assemble_task_view(&dup, "view").is_err());
    assert!(assemble_task_view(&frames, "foreign").is_err());
    let mut cyclic = frames.clone();
    let summary = cyclic
        .iter_mut()
        .find(|f| f["kind"] == "summary" && f["index"] == 0)
        .unwrap();
    summary["tasks"][0]["blockedBy"] = json!(["T-000001"]);
    assert!(assemble_task_view(&cyclic, "view").is_err());
    let mut other = frames.clone();
    other[1]["taskId"] = json!("T-000000");
    assert!(assemble_task_view(&other, "view").is_err());
    let mut bad = frames.pop().unwrap();
    bad["tasks"][0]["status"] = json!("in_progress");
    assert!(parse_task_view_frame(&bad).is_err());
    assert!(create_task_view_publication(&state, &req, 1 << 53).is_err());
    assert!(
        create_task_view_publication(
            &state,
            &json!({"viewId":"view","selectedTaskId":"T-999999"}),
            1
        )
        .is_err()
    );
    assert!(parse_task_view_frame(&json!({"kind":"detail","viewId":"view","sequence":1,"index":0,"taskId":"T-000001","field":"notes","value":"x".repeat(PAGE_BYTES)})).is_err())
}
#[test]
fn escaped_markdown_large_details_and_bad_chunks() {
    let (state, _) = create_task(
        &TaskState::default(),
        &json!({"title":"<script>x</script> [x](javascript:bad)","description":"🙂".repeat(2000)}),
        "T-AAAAAA",
        "2026",
    )
    .unwrap();
    let mut v = state.json();
    v["tasks"][0]["notes"] = json!(format!("NOTE_END{}", "\u{1}".repeat(7990)));
    let mut state = parse_task_state(&v).unwrap();
    for i in 0..30 {
        state = create_task(
            &state,
            &json!({"title":format!("<{}>","x".repeat(7900)),"blockedBy":["T-AAAAAA"]}),
            &format!("T-{i:06X}"),
            "2026",
        )
        .unwrap()
        .0;
    }
    let expected = parse(include_str!("page-digests.json"));
    let pages = detail::pages(&state, &state.tasks()[0]).unwrap();
    let digests=pages.iter().map(|p|json!({"data":digest(&p.data),"records":digest(&detail::read(&p.data).unwrap()["records"])})).collect::<Vec<_>>();
    eq(&json!(digests), &expected["detailDigests"]);
    let mut view = TaskView::new("tasks-1".into(), false);
    view.render(&state).unwrap();
    view.navigate(&state, &json!({"actionId":"detail","itemId":"T-AAAAAA"}))
        .unwrap();
    let mut hashes = vec![];
    loop {
        let v = view.render(&state).unwrap();
        let _: felan_protocol::UiActionSource = serde_json::from_value(v.clone()).unwrap();
        hashes.push(digest(v));
        if !v["actions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|a| a["id"] == "next")
        {
            break;
        }
        view.navigate(&state, &json!({"actionId":"next"})).unwrap();
    }
    eq(&json!(hashes), &expected["docs"]);
    let base = json!({"taskId":"T-AAAAAA","prerequisites":0,"dependents":0});
    for (k, text) in [
        ("records1", "[]"),
        ("records0", r#"[{"field":"unknown","value":"bad"}]"#),
        (
            "records0",
            r#"[{"relation":"dependent","id":"unsafe","title":"bad","availability":"ready"}]"#,
        ),
    ] {
        let mut v = base.clone();
        v[k] = json!(text);
        assert!(detail::read(&v).is_err())
    }
    assert!(detail::read(&Value::Null).is_err())
}
