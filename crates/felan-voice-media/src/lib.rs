#![deny(unsafe_code)]

pub mod driver;

mod audio;
mod codex_audio;
mod encoder;
#[cfg(any(target_os = "macos", test))]
mod key_press;
mod keys;
mod media;
mod peer;
mod peer_events;
mod playout;
mod protocol;
mod resample;

use anyhow::{Context, Result};
use tokio::io::{AsyncRead, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::sync::mpsc;

use peer::Call;
use protocol::{Command, Event, PROTOCOL_VERSION, State, read_command};

pub async fn run_helper(
    reader: impl AsyncRead + Unpin,
    writer: impl AsyncWrite + Unpin + Send + 'static,
) -> Result<()> {
    let (events, mut rx) = mpsc::channel::<Event>(64);
    let writer = tokio::spawn(async move {
        let mut stdout = writer;
        while let Some(event) = rx.recv().await {
            let mut line = serde_json::to_vec(&event).context("could not encode voice event")?;
            line.push(b'\n');
            stdout.write_all(&line).await?;
            stdout.flush().await?;
        }
        Result::<()>::Ok(())
    });
    events
        .send(Event::Ready {
            version: PROTOCOL_VERSION,
        })
        .await?;
    let mut call = None;
    let mut lines = BufReader::new(reader);
    while let Some(command) = read_command(&mut lines).await? {
        match command {
            Ok(Command::Shutdown {}) => break,
            Ok(command) => {
                if let Err(error) = dispatch(command, &mut call, &events).await {
                    events.send(Event::error(error.to_string())).await?;
                }
            }
            Err(message) => events.send(Event::error(message)).await?,
        }
    }
    stop(&mut call, &events).await?;
    drop(events);
    writer.await??;
    Ok(())
}

async fn stop(call: &mut Option<Call>, events: &mpsc::Sender<Event>) -> Result<()> {
    if let Some(call) = call.take() {
        let closed = call.close().await;
        events.send(Event::Playback { active: false }).await?;
        events
            .send(Event::State {
                state: State::Closed,
            })
            .await?;
        closed?;
    }
    Ok(())
}

async fn dispatch(
    command: Command,
    call: &mut Option<Call>,
    events: &mpsc::Sender<Event>,
) -> Result<()> {
    match command {
        Command::ListDevices {} => {
            let (inputs, outputs) = audio::devices().context("could not list audio devices")?;
            events.send(Event::Devices { inputs, outputs }).await?;
        }
        Command::Start {
            microphone,
            speaker,
            input_muted,
        } => {
            anyhow::ensure!(call.is_none(), "voice call already started");
            events
                .send(Event::State {
                    state: State::Connecting,
                })
                .await?;
            match Call::start(
                microphone.as_deref(),
                speaker.as_deref(),
                input_muted.unwrap_or(false),
                events.clone(),
            )
            .await
            {
                Ok((active, sdp)) => {
                    *call = Some(active);
                    events.send(Event::Offer { sdp }).await?;
                }
                Err(error) => {
                    events.send(Event::error(format!("{error:#}"))).await?;
                    events
                        .send(Event::State {
                            state: State::Failed,
                        })
                        .await?;
                }
            }
        }
        Command::ApplyAnswer { sdp } => {
            call.as_ref()
                .context("no active voice call")?
                .apply_answer(sdp)
                .await?
        }
        Command::SetInputMuted { muted } => {
            call.as_ref()
                .context("no active voice call")?
                .set_input_muted(muted)
                .await?
        }
        Command::SetSpeakerSuppressed { suppressed } => {
            if let Err(error) = call
                .as_mut()
                .context("no active voice call")?
                .set_speaker_suppressed(suppressed)
                .await
            {
                events.send(Event::error(error.to_string())).await?;
                events
                    .send(Event::State {
                        state: State::Failed,
                    })
                    .await?;
            }
        }
        Command::SendData { message } => {
            call.as_ref()
                .context("no active voice call")?
                .send(message)
                .await?
        }
        Command::Stop {} => {
            stop(call, events).await?;
            events.send(Event::Stopped).await?;
        }
        Command::Shutdown {} => unreachable!(),
    }
    Ok(())
}

pub async fn run_keys(
    reader: impl AsyncRead + Unpin,
    writer: impl AsyncWrite + Unpin + Send + 'static,
) -> Result<()> {
    keys::run(reader, writer).await
}
