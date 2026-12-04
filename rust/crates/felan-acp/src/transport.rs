use std::{cell::RefCell, future::pending, io, rc::Rc};

use felan_client::watch_daemon_build_mismatch;
use futures::{StreamExt, stream::FuturesUnordered};
use serde_json::Value;
use tokio::{
    io::{AsyncBufRead, AsyncBufReadExt, AsyncWrite, AsyncWriteExt},
    sync::{mpsc, watch},
};

use crate::{
    ServeOptions,
    interactions::Editor,
    registry::{Job, Registry, Shared, dispatch},
    rpc::{Frame, RpcError, js_trim, text},
};

pub async fn serve(
    options: ServeOptions,
    mut input: impl AsyncBufRead + Unpin,
    mut output: impl AsyncWrite + Unpin,
) -> io::Result<()> {
    let (writer, mut frames) = mpsc::unbounded_channel();
    let editor = Editor::new(writer);
    let shutdown = options.shutdown.clone();
    let state = Rc::new(RefCell::new(Registry::new(options, editor.clone())));
    let mut jobs = FuturesUnordered::<Job>::new();
    let mut buffer = Vec::new();
    let mut changes = None;
    let result = loop {
        if changes.is_none() {
            let registry = state.borrow();
            if let Some(client) = &registry.client {
                changes = Some(client.subscribe());
                let client = client.clone();
                let recovery = recovery_text(&registry.options.runtime.to_string_lossy());
                let registry = Rc::clone(&state);
                jobs.push(Box::pin(async move {
                    watch_daemon_build_mismatch(&client, &recovery, |message| {
                        registry.borrow().report(message)
                    })
                    .await;
                }));
            }
        }
        tokio::select! {
            biased;
            () = shutdown.cancelled() => break Ok(()),
            Some(frame) = frames.recv() => {
                if let Err(error) = write_frame(&mut output, frame).await { break Err(error); }
            }
            () = changed(&mut changes) => {
                for job in Registry::observe(&state) { jobs.push(job); }
            }
            Some(()) = jobs.next(), if !jobs.is_empty() => {
                for job in Registry::observe(&state) { jobs.push(job); }
            }
            line = input.read_until(b'\n', &mut buffer) => {
                match line {
                    Ok(0) if buffer.is_empty() => break Ok(()),
                    Err(error) => break Err(error),
                    Ok(_) => match receive(&buffer, &state, &editor) {
                        Ok(Some(job)) => jobs.push(job),
                        Ok(None) => {},
                        Err(error) => break Err(error),
                    }
                }
                buffer.clear();
            }
        }
    };
    drop(jobs);
    let client = state.borrow_mut().shutdown();
    if let Some(client) = client {
        client.close().await;
    }
    result
}

async fn changed(changes: &mut Option<watch::Receiver<u64>>) {
    if let Some(changes) = changes
        && changes.changed().await.is_ok()
    {
        return;
    }
    pending::<()>().await;
}

async fn write_frame(output: &mut (impl AsyncWrite + Unpin), frame: Frame) -> io::Result<()> {
    let mut json = felan_json::to_string(&frame.into_json());
    json.push('\n');
    output.write_all(json.as_bytes()).await?;
    output.flush().await
}

fn receive(line: &[u8], state: &Shared, editor: &Editor) -> io::Result<Option<Job>> {
    let line = String::from_utf8_lossy(line);
    let line = js_trim(&line);
    if line.is_empty() {
        return Ok(None);
    }
    let mut message = match felan_json::parse(line) {
        Ok(value) => value,
        Err(_) => {
            editor.send(Frame::response(Value::Null, Err(RpcError::parse())));
            return Ok(None);
        }
    };
    if message.is_array() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "JSON-RPC batches are not supported on this connection",
        ));
    }
    if message["jsonrpc"] != "2.0"
        || (!message["method"].is_string()
            && !(message.get("id").is_some()
                && (message.get("result").is_some() || message.get("error").is_some())))
    {
        editor.send(Frame::response(
            Value::Null,
            Err(RpcError::invalid_request("", Some(message))),
        ));
        return Ok(None);
    }
    if let Some(method) = message["method"].as_str() {
        let has_id = message.get("id").is_some();
        if !has_id && method != "session/cancel" {
            return Ok(None);
        }
        if has_id
            && !matches!(
                message["id"],
                Value::Null | Value::String(_) | Value::Number(_)
            )
        {
            editor.send(Frame::response(
                Value::Null,
                Err(RpcError::invalid_request("", Some(message))),
            ));
            return Ok(None);
        }
        let state = Rc::clone(state);
        let editor = editor.clone();
        Ok(Some(Box::pin(async move {
            let method = text(&message["method"]);
            let result = if has_id && method == "session/cancel" {
                Err(RpcError::missing(method))
            } else {
                dispatch(&state, method, &message["params"]).await
            };
            if has_id {
                editor.send(Frame::response(message["id"].take(), result));
            }
        })))
    } else {
        if let Some(id) = message["id"].as_u64() {
            editor.reply(id, message);
        }
        Ok(None)
    }
}

fn recovery_text(runtime: &str) -> String {
    let quoted = if runtime
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b"_-./~:@".contains(&b))
    {
        runtime.into()
    } else {
        format!("'{}'", runtime.replace('\'', "'\\''"))
    };
    format!("Run felan daemon restart --daemon-runtime {quoted} to apply the new build.")
}
