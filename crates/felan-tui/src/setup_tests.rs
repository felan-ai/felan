#![cfg(unix)]

use std::{
    fs, io,
    os::unix::fs::PermissionsExt,
    sync::{Arc, RwLock},
    time::Instant as WallInstant,
};

use felan_client::{DaemonTarget, SessionClient, SessionClientOptions, transport::Connection};
use felan_protocol::{ClientKind, wire::encode_frame};
use felan_tui_dialogs::{
    dialogs::{TuiDialogHost, TuiDialogs},
    keybindings::create_client_keybindings,
};
use felan_tui_screen::{Terminal, Tui};
use felan_tui_view::theme::{ThemeOptions, default_client_theme};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt, DuplexStream},
    sync::{Notify, mpsc},
    time::timeout,
};

use super::*;

struct TestTerminal;

impl Terminal for TestTerminal {
    fn start(&mut self) -> io::Result<()> {
        Ok(())
    }
    fn stop(&mut self) -> io::Result<()> {
        Ok(())
    }
    fn write(&mut self, _: &str) -> io::Result<()> {
        Ok(())
    }
    fn columns(&self) -> usize {
        100
    }
    fn rows(&self) -> usize {
        40
    }
}

async fn mock_setup(status: bool) -> (tempfile::TempDir, TerminalSetup, DuplexStream) {
    let root = tempfile::Builder::new()
        .prefix("tui-setup-test-")
        .permissions(fs::Permissions::from_mode(0o700))
        .tempdir_in(fs::canonicalize("/tmp").unwrap())
        .unwrap();
    let target = DaemonTarget::isolated(root.path(), "c1-fixture");
    let mut options = SessionClientOptions::new(target, "fixture", ClientKind::Tui);
    let (send, mut receive) = mpsc::unbounded_channel();
    options.connector = Some(Arc::new(move |_| {
        let (client, remote) = tokio::io::duplex(262144);
        send.send(remote).unwrap();
        Box::pin(async move { Ok(Box::new(client) as Box<dyn Connection>) })
    }));
    let client = SessionClient::new(options).unwrap();
    let (connected, socket) = tokio::join!(client.connect(), async {
        let mut socket = receive.recv().await.unwrap();
        let reference =
            felan_json::parse(include_str!("../../felan-client/recordings/frames.json")).unwrap();
        let mut hello = reference["replies"][0][0]["result"].clone();
        hello["identity"]["agentDir"] = json!(client.target().agent_dir());
        hello["identity"]["rootSet"] = json!(client.target().root_set());
        let operations = hello["operations"].as_array_mut().unwrap();
        operations.retain(|op| op != "host.setup.status");
        if status {
            operations.push(json!("host.setup.status"));
        }
        reply(&mut socket, "hello", hello).await;
        socket
    });
    connected.unwrap();
    let theme = Rc::new(
        default_client_theme(ThemeOptions {
            mode: felan_tui_core::colors::TerminalColorMode::Ansi256,
            attributes: false,
        })
        .unwrap(),
    );
    let theme: felan_tui_dialogs::dialogs::ThemeSource = Rc::new(move || theme.clone());
    let keys = Arc::new(RwLock::new(create_client_keybindings(Default::default())));
    let dialogs = LocalDialogs {
        tui: Rc::new(RefCell::new(Tui::new(TestTerminal, Default::default()))),
        dialogs: Rc::new(RefCell::new(TuiDialogs::new(theme.clone()))),
        theme: theme.clone(),
        keys: keys.clone(),
        version: "fixture".into(),
        wake: Rc::new(Notify::new()),
    };
    let ui = TerminalSetupUi::new(theme, keys, Box::new(|| true));
    let setup = TerminalSetup {
        controller: TuiSessionController::new(client),
        dialogs,
        ui,
        busy: Cell::new(false),
        signal: CancellationToken::new(),
    };
    (root, setup, socket)
}

async fn read_frame(socket: &mut DuplexStream) -> Value {
    let mut bytes = Vec::new();
    loop {
        let byte = socket.read_u8().await.unwrap();
        if byte == b'\n' {
            return felan_json::parse(std::str::from_utf8(&bytes).unwrap()).unwrap();
        }
        bytes.push(byte);
    }
}

async fn reply(socket: &mut DuplexStream, op: &str, result: Value) -> Value {
    let request = read_frame(socket).await;
    assert_eq!(request["op"], op);
    let frame =
        encode_frame(&json!({"v":1,"re":request["id"],"outcome":"accepted","result":result}))
            .unwrap();
    socket.write_all(&frame).await.unwrap();
    request["params"].clone()
}

fn catalog(installing: bool) -> Value {
    let mut row = json!({"id":"fixture","label":"Fixture","description":"","enabled":true,"available":false,"installable":true,"needsSetup":false});
    if installing {
        row["installing"] = json!(true);
    }
    json!({"providers":[],"credentials":[],"dependencies":[row]})
}

fn key(setup: &TerminalSetup, data: &str) {
    let mut tui = setup.dialogs.tui.borrow_mut();
    tui.handle_terminal_input_at(data, WallInstant::now())
        .unwrap();
    setup.dialogs.dialogs.borrow_mut().reconcile(&mut tui);
}

async fn wait_for_dialog(setup: &TerminalSetup) {
    while !setup.dialogs.tui.borrow().has_overlay() {
        setup.dialogs.wake.notified().await;
    }
}

#[tokio::test]
async fn setup_yields_to_focus_gained_while_reading_old_catalog() {
    timeout(Duration::from_secs(10), async {
        let (_root, setup, mut socket) = mock_setup(false).await;
        let (finished, ()) = tokio::join!(setup.run("dependencies", ""), async {
            let request = read_frame(&mut socket).await;
            assert_eq!(request["op"], "host.setup.catalog");
            setup
                .dialogs
                .dialogs
                .borrow_mut()
                .confirm(
                    &mut setup.dialogs.tui.borrow_mut(),
                    "Interaction",
                    "Continue?",
                    DialogOptions::default(),
                    Box::new(|_| {}),
                )
                .unwrap();
            let frame = encode_frame(
                &json!({"v":1,"re":request["id"],"outcome":"accepted","result":catalog(false)}),
            )
            .unwrap();
            socket.write_all(&frame).await.unwrap();
        });
        assert!(!finished);
        assert!(setup.dialogs.tui.borrow().has_overlay());
        key(&setup, "\x1b");
        assert!(!setup.dialogs.tui.borrow().has_overlay());
        setup.controller.client.close().await;
    })
    .await
    .expect("the legacy catalog flow did not yield to the interaction");
}

#[tokio::test]
async fn closing_add_ons_and_leaving_jobs_stops_polling() {
    timeout(Duration::from_secs(15), async {
        let (_root, setup, mut socket) = mock_setup(true).await;
        let mut running = json!({"id":"job-1","kind":"dependencies","state":"running","message":"Installing fixture"});
        let cancelled = json!({"id":"job-1","kind":"dependencies","state":"cancelled","message":"Cancelled"});
        let (finished, ()) = tokio::join!(setup.run("dependencies", ""), async {
            reply(&mut socket, "host.setup.status", catalog(true)).await;
            setup.dialogs.wake.notified().await;
            reply(&mut socket, "host.setup.status", catalog(false)).await;
            setup.dialogs.wake.notified().await;
            key(&setup, "i");
            let params = reply(&mut socket, "host.setup.start", running.clone()).await;
            assert_eq!(params["choices"][0]["id"], "fixture");
            wait_for_dialog(&setup).await;
            reply(&mut socket, "host.setup.read", running.clone()).await;
            key(&setup, "\x1b");
            reply(&mut socket, "host.setup.cancel", cancelled).await;
            reply(&mut socket, "host.setup.status", catalog(false)).await;
            wait_for_dialog(&setup).await;
            key(&setup, "i");
            reply(&mut socket, "host.setup.start", running.clone()).await;
            running["state"] = json!("completed");
            reply(&mut socket, "host.setup.read", running).await;
            reply(&mut socket, "host.setup.status", catalog(true)).await;
            wait_for_dialog(&setup).await;
            key(&setup, "\x1b");
        });
        assert!(finished);
        assert!(!setup.busy());
        assert!(
            timeout(Duration::from_millis(2200), socket.read_u8()).await.is_err(),
            "the client sent more data or closed the connection after Add-ons closed"
        );
        setup.controller.client.close().await;
    })
    .await
    .expect("the Add-ons install and cancellation flow did not finish");
}
