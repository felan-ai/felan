#[cfg(target_os = "macos")]
// CoreGraphics event taps require an FFI callback and raw context pointers.
#[allow(unsafe_code)]
mod macos;

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncRead, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::sync::mpsc;

use crate::protocol::{PROTOCOL_VERSION, read_command_with};

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
enum Command {
    Arm { armed: bool },
    Shutdown {},
}

#[derive(Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum Event {
    Ready {
        version: u8,
    },
    #[cfg(target_os = "macos")]
    Listening,
    Unavailable {
        reason: Reason,
        message: &'static str,
    },
    #[cfg(target_os = "macos")]
    Key {
        action: crate::key_press::Action,
    },
}

#[derive(Serialize)]
#[serde(rename_all = "snake_case")]
enum Reason {
    #[cfg(target_os = "macos")]
    Permission,
    #[cfg(not(target_os = "macos"))]
    Unsupported,
    #[cfg(target_os = "macos")]
    Failed,
}

pub async fn run(
    reader: impl AsyncRead + Unpin,
    writer: impl AsyncWrite + Unpin + Send + 'static,
) -> Result<()> {
    let (events, mut rx) = mpsc::unbounded_channel::<Event>();
    events.send(Event::Ready {
        version: PROTOCOL_VERSION,
    })?;
    let writer = tokio::spawn(async move {
        let mut stdout = writer;
        while let Some(event) = rx.recv().await {
            let mut line =
                serde_json::to_vec(&event).context("could not encode voice key event")?;
            line.push(b'\n');
            stdout.write_all(&line).await?;
            stdout.flush().await?;
        }
        Result::<()>::Ok(())
    });
    #[cfg(target_os = "macos")]
    let monitor = macos::Monitor::start(events);
    #[cfg(not(target_os = "macos"))]
    events.send(Event::Unavailable {
        reason: Reason::Unsupported,
        message: "Voice key monitoring is only available on macOS.",
    })?;

    let input = read_input(reader, |armed| {
        #[cfg(target_os = "macos")]
        monitor.arm(armed);
        #[cfg(not(target_os = "macos"))]
        let _ = armed;
    })
    .await;
    #[cfg(target_os = "macos")]
    monitor.close()?;
    #[cfg(not(target_os = "macos"))]
    drop(events);
    writer.await??;
    input
}

async fn read_input(reader: impl AsyncRead + Unpin, mut arm: impl FnMut(bool)) -> Result<()> {
    let mut lines = BufReader::new(reader);
    while let Some(command) = read_command_with(&mut lines, |line| {
        serde_json::from_slice(line).map_err(|_| "invalid voice key monitor command")
    })
    .await?
    {
        match command {
            Ok(Command::Arm { armed }) => arm(armed),
            Ok(Command::Shutdown {}) => break,
            Err(message) => eprintln!("{message}"),
        }
    }
    Ok(())
}
