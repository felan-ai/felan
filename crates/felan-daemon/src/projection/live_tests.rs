use super::*;
use felan_models::{AssistantMessageEvent, AssistantMessageSnapshot, Usage};
use std::{sync::mpsc, thread};

fn fixture(name: &str) -> Result<Option<(SessionProjection, Mutex<ControlStore>)>> {
    let Some(fixture) = crate::test_support::isolated(name) else {
        return Ok(None);
    };
    let owner = Arc::new(fixture.owner()?);
    let path = owner.target().directory().join("session.jsonl");
    let mut store = ControlStore::open(
        owner,
        Arc::new(crate::admission::StoreProtocol),
        Default::default(),
    )?;
    let id = "session";
    store.create_session(json!({
        "id":id,"root":id,"cwd":"/project","piPath":path,"state":"open","residency":"warm",
        "run":{"state":"idle"},"policy":{"effective":"host-default","generation":0},"title":""
    }))?;
    let view = SessionView::default();
    let mut projection = SessionProjection::new(id, &view, &mut store)?;
    projection.receive(
        &json!({"type":"message_start","message":message()}),
        &view,
        &mut store,
    )?;
    projection.take_frames();
    Ok(Some((projection, Mutex::new(store))))
}

fn message() -> AssistantMessageSnapshot {
    serde_json::from_value(json!({
        "role":"assistant","content":[],"api":"openai-completions","provider":"m1",
        "model":"script","usage":Usage::default(),"stopReason":"pending","timestamp":0
    }))
    .unwrap()
}

fn text(content_index: usize, delta: impl Into<String>) -> AssistantMessageEvent {
    AssistantMessageEvent::TextDelta {
        content_index,
        delta: delta.into(),
        partial: message(),
    }
}

#[test]
fn message_deltas_do_not_wait_for_control_store() -> Result<()> {
    let Some((mut projection, store)) = fixture(
        concat!(
            module_path!(),
            "::message_deltas_do_not_wait_for_control_store"
        )
        .trim_start_matches("felan_daemon::"),
    )?
    else {
        return Ok(());
    };
    let guard = store.lock().unwrap();
    let (send, receive) = mpsc::channel();
    let result = thread::scope(|scope| {
        let store = &store;
        scope.spawn(move || {
            let message = message();
            let thinking = AssistantMessageEvent::ThinkingDelta {
                content_index: 1,
                delta: "thinking".into(),
                partial: message.clone(),
            };
            let tool = AssistantMessageEvent::ToolcallDelta {
                content_index: 2,
                delta: "{}".into(),
                partial: message.clone(),
            };
            let result = [text(0, "hello"), thinking, tool]
                .iter()
                .try_for_each(|event| projection.receive_update(&message, event, store));
            let _ = send.send(result.map(|()| projection.take_frames()));
        });
        let result = receive.recv_timeout(Duration::from_secs(5));
        drop(guard);
        result
    });
    let frames = result
        .expect("message deltas blocked while another thread held the control-store mutex")?;
    let text: Vec<_> = frames.iter().map(|f| f["text"].as_str().unwrap()).collect();
    assert_eq!(text, ["hello", "thinking"]);
    Ok(())
}

#[test]
fn completion_only_marker_stays_between_deltas() -> Result<()> {
    let Some((mut projection, store)) = fixture(
        concat!(
            module_path!(),
            "::completion_only_marker_stays_between_deltas"
        )
        .trim_start_matches("felan_daemon::"),
    )?
    else {
        return Ok(());
    };
    let message = message();
    let full = "x".repeat(limits::ACTIVE_STREAM_BYTES);
    for event in [
        text(0, &full),
        text(0, "over"),
        text(0, "omitted"),
        text(1, "after"),
    ] {
        projection.receive_update(&message, &event, &store)?;
    }
    let frames = projection.take_frames();
    let [first, marker, later] = frames.as_slice() else {
        panic!(
            "expected a delta, the completion-only marker and the next stream's delta, got {} frames",
            frames.len()
        );
    };
    assert_eq!(first["text"], full);
    assert_eq!(marker["change"]["type"], "stream.completion_only");
    assert_eq!(marker["change"]["stream"]["id"], first["stream"]["id"]);
    assert_eq!(marker["change"]["stream"]["reason"], "limit");
    assert_eq!(later["text"], "after");
    Ok(())
}

#[test]
fn prepared_catalog_error_follows_earlier_refresh_changes() -> Result<()> {
    let Some((mut projection, store)) =
        fixture("projection::live_tests::prepared_catalog_error_follows_earlier_refresh_changes")?
    else {
        return Ok(());
    };
    let view = SessionView {
        title: "Updated title".into(),
        catalog: Arc::new(json!({"tools":0})),
        ..Default::default()
    };
    let catalog = SessionProjection::prepare_catalog(&view.catalog);
    assert!(catalog.is_err());
    let mut store = store.lock().unwrap();
    assert!(
        projection
            .refresh_with_catalog(&view, &mut store, Some(catalog))
            .is_err()
    );
    assert_eq!(store.session_metadata("session")?["title"], view.title);
    assert!(projection.take_frames().iter().any(|frame| {
        frame["change"]["type"] == "metadata.updated" && frame["change"]["title"] == view.title
    }));
    Ok(())
}
