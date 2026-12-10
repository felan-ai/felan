use std::{fs, future::poll_fn, os::unix::fs::PermissionsExt, task::Poll, time::Duration};

use felan_client::{DaemonTarget, SessionClient, SessionClientOptions, transport::Connection};
use felan_protocol::{ClientKind, wire};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufStream, DuplexStream},
    sync::{mpsc, oneshot},
    time::timeout,
};

use super::*;

async fn request(peer: &mut BufStream<DuplexStream>, op: Operation) -> Value {
    let mut line = String::new();
    peer.read_line(&mut line).await.unwrap();
    let request = felan_json::parse(&line).unwrap();
    assert_eq!(request["op"], op.as_str());
    request
}

async fn reply(peer: &mut BufStream<DuplexStream>, request: &Value, mut frame: Value) {
    frame["re"] = request["id"].clone();
    peer.write_all(&wire::encode_frame(&frame).unwrap())
        .await
        .unwrap();
    peer.flush().await.unwrap();
}

#[tokio::test]
async fn label_refresh_waits_for_reattach_without_resending() {
    let root = tempfile::Builder::new()
        .prefix("tui-tree-test-")
        .permissions(fs::Permissions::from_mode(0o700))
        .tempdir_in(fs::canonicalize("/tmp").unwrap())
        .unwrap();
    let mut target = DaemonTarget::isolated(root.path(), "c1-fixture");
    target.store_roots = Some(vec![root.path().into()]);
    let mut options = SessionClientOptions::new(target, "tree-test", ClientKind::Tui);
    options.reconnect_delay = Duration::ZERO;
    options.reconnect_attempts = Some(1);
    let (incoming, mut peers) = mpsc::unbounded_channel();
    options.connector = Some(std::sync::Arc::new(move |_| {
        let (client, server) = tokio::io::duplex(262144);
        incoming.send(server).unwrap();
        Box::pin(async move { Ok(Box::new(client) as Box<dyn Connection>) })
    }));
    let client = SessionClient::new(options).unwrap();
    let controller = TuiSessionController::new(client.clone());
    let recording =
        felan_json::parse(include_str!("../../felan-client/recordings/frames.json")).unwrap();
    let mut hello = recording["replies"][0][0].clone();
    hello["result"]["identity"]["agentDir"] = json!(client.target().agent_dir());
    hello["result"]["identity"]["rootSet"] = json!([client.target().directory()]);
    let attach = recording["replies"][3][0].clone();
    let snapshot = &attach["result"]["snapshot"];
    let session = snapshot["session"].as_str().unwrap();
    let entry = snapshot["branch"].as_str().unwrap();
    let label = "test label";
    let (resume, reconnect) = oneshot::channel();

    let daemon = async {
        let mut peer = BufStream::new(peers.recv().await.unwrap());
        let call = request(&mut peer, Operation::Hello).await;
        reply(&mut peer, &call, hello.clone()).await;
        let call = request(&mut peer, Operation::Attach).await;
        reply(&mut peer, &call, attach.clone()).await;
        let saved = request(&mut peer, Operation::SessionEntryLabel).await;
        reply(
            &mut peer,
            &saved,
            json!({"v":1,"outcome":"accepted","result":{}}),
        )
        .await;
        drop(peer);

        let mut peer = BufStream::new(peers.recv().await.unwrap());
        let call = request(&mut peer, Operation::Hello).await;
        reply(&mut peer, &call, hello.clone()).await;
        let call = request(&mut peer, Operation::Attach).await;
        reconnect.await.unwrap();
        let mut reattached = attach.clone();
        reattached["result"]["attachmentId"] = hello["result"]["attachmentId"].clone();
        reply(&mut peer, &call, reattached).await;
        let call = request(&mut peer, Operation::SessionTree).await;
        assert_eq!(call["session"], saved["session"]);
        assert!(call["params"].get("cursor").is_none());
        reply(&mut peer, &call, json!({"v":1,"outcome":"accepted","result":{
            "revision":snapshot["revision"], "branch":snapshot["branch"], "entries":[{
                "id":saved["params"]["entryId"], "kind":"message", "label":saved["params"]["label"],
                "summary":"fixture entry", "timestamp":0
            }]
        }})).await;
        let call = request(&mut peer, Operation::Detach).await;
        reply(
            &mut peer,
            &call,
            recording["replies"].as_array().unwrap().last().unwrap()[0].clone(),
        )
        .await;
    };
    let terminal = async {
        client.connect().await.unwrap();
        controller
            .attach(session, SessionEntry::Resume, None)
            .await
            .unwrap();
        let mut changes = client.subscribe();
        controller
            .perform(
                Operation::SessionEntryLabel,
                json!({"entryId":entry,"label":label}),
                Some(session.into()),
            )
            .await
            .unwrap();
        changes
            .wait_for(|_| client.status() == ConnectionStatus::Connecting)
            .await
            .unwrap();
        let signal = CancellationToken::new();
        let refresh = tree_after_label(&controller, session, &signal);
        tokio::pin!(refresh);
        assert!(
            poll_fn(|cx| Poll::Ready(refresh.as_mut().poll(cx)))
                .await
                .is_pending()
        );
        resume.send(()).unwrap();
        let page = refresh.await.unwrap();
        assert_eq!(page.entries[0].id, entry);
        assert_eq!(page.entries[0].label.as_deref(), Some(label));
        controller.dispose().await;
    };
    timeout(Duration::from_secs(10), async {
        tokio::join!(daemon, terminal)
    })
    .await
    .unwrap();
}
