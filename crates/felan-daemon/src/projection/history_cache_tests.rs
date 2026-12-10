use super::*;

#[test]
fn history_cache_rebuilds_without_changing_wire_bytes() -> Result<()> {
    let Some(fixture) = crate::test_support::isolated(
        "projection::history_cache_tests::history_cache_rebuilds_without_changing_wire_bytes",
    ) else {
        return Ok(());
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
    let view = SessionView {
        leaf: Some("entry-b".into()),
        entries: Arc::new(vec![
            Arc::new(json!({"type":"message","id":"entry-a","parentId":null,
                "message":{"role":"user","content":"Read this.","timestamp":1}})),
            Arc::new(json!({"type":"message","id":"entry-b","parentId":"entry-a",
                "message":{"role":"user","content":"Read this too.","timestamp":2}})),
        ]),
        ..Default::default()
    };
    let mut projection = SessionProjection::new(id, &view, &mut store)?;
    let page = projection.history(&view, 0, None, 1)?;
    let cursor = page["cursor"].as_str().unwrap();
    let older = projection.history(&view, 0, Some(cursor), 1)?;
    assert!(!projection.cache.is_empty());

    projection.clear_history_cache();
    assert_eq!(projection.cache.capacity(), 0);
    assert_eq!(projection.cache_bytes, 0);
    assert_eq!(
        to_string(&projection.history(&view, 0, None, 1)?),
        to_string(&page)
    );
    assert_eq!(
        to_string(&projection.history(&view, 0, Some(cursor), 1)?),
        to_string(&older)
    );
    assert!(projection.take_frames().is_empty());
    Ok(())
}
