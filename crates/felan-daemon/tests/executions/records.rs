use super::*;
use std::{io::Write, time::Duration};

#[test]
fn pagination_keeps_its_anchor_during_updates_and_rejects_bad_cursors() {
    let fixture = felan_json::parse(include_str!("page-reference.json")).unwrap();
    let after = &fixture["expected"];
    let mut copies = 0;
    let mut list = |rows: &Value, scope, cursor: Option<String>| {
        let rows: Vec<_> = rows
            .as_array()
            .unwrap()
            .iter()
            .map(|row| {
                let mut item = row.clone();
                item["id"] = row["executionId"].clone();
                item
            })
            .collect();
        page(
            "root",
            &[42; 32],
            scope,
            &rows,
            PageOptions {
                cursor,
                limit: Some(2),
                signal: None,
            },
            |row| {
                copies += 1;
                Execution {
                    id: text(&row["id"]).into(),
                    parent: Some(text(&row["parentSessionId"]).into()),
                    created_at: Some(text(&row["createdAt"]).into()),
                    completed_at: row["completedAt"].as_str().map(str::to_owned),
                    state: if row["status"] == "completed" {
                        ExecutionState::Completed
                    } else {
                        ExecutionState::Running
                    },
                    usage: row["usage"].is_object().then(|| ExecutionUsage {
                        input: row["usage"]["input"].as_f64().unwrap(),
                        output: row["usage"]["output"].as_f64().unwrap(),
                        cache_read: 0.,
                        cache_write: 0.,
                        cache_write_1h: 0.,
                        cost: row["usage"]["cost"].as_f64().unwrap(),
                    }),
                    label: None,
                    description: None,
                    started_at: None,
                    completion_pending: None,
                    session: None,
                    model: None,
                    result: None,
                }
            },
        )
    };
    let compare = |result: SessionResult<Page<Execution>>, key| match result {
        Ok(page) => {
            let ids: Vec<_> = page.items.iter().map(|item| &item.id).collect();
            assert_eq!(
                json!({"ids":ids, "hasMore":page.next_cursor.is_some()}),
                after[key]
            );
            page.next_cursor
        }
        Err(error) => {
            let code = match error.code {
                Code::Invalid => "invalid",
                Code::Stale => "stale",
                code => panic!("Unexpected paging error: {code:?}"),
            };
            assert_eq!(json!({"error":code}), after[key]);
            None
        }
    };
    let first = compare(list(&fixture["original"], true, None), "first").unwrap();
    let second = compare(
        list(&fixture["changed"], true, Some(first.clone())),
        "second",
    );
    compare(list(&fixture["changed"], true, second), "third");
    compare(
        list(&fixture["changed"], false, Some(first.clone())),
        "wrongScope",
    );
    let (body, signature) = first.split_once('.').unwrap();
    let replacement = if signature.starts_with('A') { 'B' } else { 'A' };
    let corrupted = format!("{body}.{replacement}{}", &signature[1..]);
    compare(list(&fixture["changed"], true, Some(corrupted)), "tampered");
    let without_anchor = json!(
        fixture["changed"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|item| item["executionId"] != "b")
            .collect::<Vec<_>>()
    );
    compare(list(&without_anchor, true, Some(first)), "missing");
    assert_eq!(copies, 5, "only the returned items need a view");
}

#[test]
fn retained_summary_reads_once_per_file_and_completion_version() -> std::io::Result<()> {
    let temp = tempfile::tempdir_in("/tmp")?;
    let path = temp.path().join("child.jsonl");
    let at = "2026-08-24T00:01:00Z";
    let mut row = json!({"id":"child","execution":{"completedAt":at,"outcome":"completed"}});
    let data = [
        json!({"type":"session","version":felan_session::CURRENT_SESSION_VERSION,"id":"child"}),
        json!({"type":"message","timestamp":at,"message":{"role":"assistant","content":[{"type":"text","text":"done"}],"usage":{"input":2,"output":1,"cacheRead":0,"cacheWrite":0,"cost":{"total":0}}}}),
    ].iter().map(felan_json::to_string).collect::<Vec<_>>().join("\n") + "\n";
    fs::write(&path, &data)?;
    let cache = Summaries::default();
    let cached = |row: &Value| cache.retained(row, Some(path.clone()));
    let first = cached(&row).unwrap();
    assert_eq!(first.result.as_ref().unwrap().0, "done");
    assert_eq!(first.usage[..2], [2., 1.]);
    assert!(Arc::ptr_eq(&first, &cached(&row).unwrap()));
    assert_eq!(cache.opens(), 1);

    let time = fs::metadata(&path)?.modified()?;
    let mut f = OpenOptions::new().append(true).open(&path)?;
    f.write_all(b"\n")?;
    f.set_modified(time)?;
    assert!(cached(&row).is_some());
    assert_eq!(cache.opens(), 2, "file size alone invalidates the cache");
    f.set_modified(time + Duration::from_secs(2))?;
    assert!(cached(&row).is_some());
    assert_eq!(cache.opens(), 3, "mtime alone invalidates the cache");
    drop(f);

    row["execution"]["completedAt"] = "2026-08-24T00:00:00Z".into();
    assert!(cached(&row).unwrap().result.is_none());
    assert_eq!(
        cache.opens(),
        4,
        "completion time alone invalidates the cache"
    );
    row["execution"]["outcome"] = "cancelled".into();
    assert!(cached(&row).unwrap().result.is_none());
    assert_eq!(cache.opens(), 5, "outcome alone invalidates the cache");
    assert!(cached(&row).is_some());
    assert_eq!(cache.opens(), 5);

    fs::remove_file(&path)?;
    assert!(cached(&row).is_none());
    assert!(cache.cache.lock().unwrap().is_empty());
    fs::write(&path, data)?;
    assert!(cached(&row).is_some());
    assert_eq!(cache.opens(), 6);
    Ok(())
}
