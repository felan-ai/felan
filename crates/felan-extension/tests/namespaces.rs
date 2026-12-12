use felan_extension::{PendingNamespace, Registration, Runner, ToolNamespace};
use futures::FutureExt;
use serde_json::{Value, json};
use std::time::Duration;

fn namespace(name: &str, alias: Option<&str>) -> ToolNamespace {
    ToolNamespace {
        name: name.into(),
        aliases: alias.map(|s| vec![s.into()]),
        description: None,
        instructions: None,
    }
}

fn names(reg: &Registration) -> Value {
    json!(
        reg.pending_namespaces()
            .unwrap()
            .iter()
            .map(|entry| {
                let ns = &entry.namespace;
                let mut value = json!({ "name": ns.name });
                if let Some(aliases) = &ns.aliases {
                    value["aliases"] = json!(aliases);
                }
                if let Some(description) = &ns.description {
                    value["description"] = json!(description);
                }
                if let Some(instructions) = &ns.instructions {
                    value["instructions"] = json!(instructions);
                }
                value
            })
            .collect::<Vec<_>>()
    )
}

async fn outcome(entry: &PendingNamespace) -> String {
    entry.ready().await.err().unwrap_or_else(|| "ready".into())
}

#[tokio::test]
async fn pending_namespace_lifecycle_matches_pi() {
    let expected = felan_json::parse(include_str!("namespaces.json")).unwrap();
    let mut runner = Runner::default();
    let producer = runner.add_group("producer").unwrap();
    let reader = runner.add_group("reader").unwrap();
    assert_eq!(names(&reader), expected["empty"]);
    let old = producer
        .register_pending_namespace(namespace("docs", Some("old")))
        .unwrap();
    let unrelated = producer
        .register_pending_namespace(namespace("tools", None))
        .unwrap();
    let entries = reader.pending_namespaces().unwrap();
    assert_eq!(names(&reader), expected["declared"]);
    let replacement = reader
        .register_pending_namespace(ToolNamespace {
            description: Some("Docs".into()),
            instructions: Some("Read first.".into()),
            ..namespace("docs", Some("new"))
        })
        .unwrap();
    let new = producer.pending_namespaces().unwrap().remove(0);
    assert_eq!(names(&reader), expected["replaced"]);
    old.complete(Ok(()));
    assert_eq!(outcome(&entries[0]).await, expected["oldWaiter"]);
    assert_eq!(names(&reader), expected["afterOld"]);
    let cancelled = felan_agent::CancellationToken::new();
    let wait = async {
        tokio::select! {
            result = outcome(&new) => result,
            _ = cancelled.cancelled() => "cancelled".into(),
        }
    };
    tokio::pin!(wait);
    assert!(wait.as_mut().now_or_never().is_none());
    cancelled.cancel();
    assert_eq!(wait.await, expected["cancelledWaiter"]);
    let timeout = tokio::time::timeout(Duration::ZERO, outcome(&new)).await;
    assert_eq!(
        timeout.unwrap_or_else(|_| "timeout".into()),
        expected["timedOutWaiter"]
    );
    assert_eq!(names(&reader), expected["afterCancelledWaits"]);
    unrelated.complete(Ok(()));
    assert_eq!(outcome(&entries[1]).await, expected["unrelatedWaiter"]);
    assert_eq!(names(&reader), expected["afterUnrelated"]);
    replacement.complete(Err("Fixture connection failed".into()));
    assert_eq!(outcome(&new).await, expected["rejectedWaiter"]);
    assert_eq!(names(&reader), expected["afterRejected"]);
}
