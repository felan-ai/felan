use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use anyhow::{Context, Result};
use tokio::sync::{Mutex, mpsc, watch};
use tokio::task::JoinSet;
use webrtc::data_channel::DataChannel;
use webrtc::peer_connection::{
    PeerConnection, PeerConnectionBuilder, RTCSessionDescription, Registry,
    register_default_interceptors,
};

use crate::audio::{self, Capture, Playback, SpeakerControl};
use crate::encoder::{DeviceEncoder, InputControl, spawn_device_encoder};
use crate::level::LevelReporter;
use crate::media::{OutputSink, create_audio_sender, media_engine};
use crate::peer_events::{PeerEvents, receive_data};
use crate::protocol::{Event, MAX_MESSAGE_BYTES};

const GATHER_TIMEOUT: Duration = Duration::from_secs(3);

pub struct Call {
    peer: Arc<dyn PeerConnection>,
    channel: Arc<dyn DataChannel>,
    data_open: Arc<AtomicBool>,
    workers: Arc<Mutex<JoinSet<()>>>,
    closing: Arc<AtomicBool>,
    encoder_task: tokio::task::JoinHandle<()>,
    input: InputControl,
    controls: watch::Sender<SpeakerControl>,
    capture: Capture,
    playback: Playback,
    events: mpsc::Sender<Event>,
}

impl Call {
    pub async fn start(
        microphone: Option<&str>,
        speaker: Option<&str>,
        muted: bool,
        events: mpsc::Sender<Event>,
    ) -> Result<(Self, String)> {
        let capture = audio::capture(microphone, muted)?;
        let playback = audio::playback(speaker, events.clone())?;
        let speaker = Arc::clone(&playback.state);
        let (controls, receiver) = watch::channel(speaker.get());
        let workers = Arc::new(Mutex::new(JoinSet::new()));
        let closing = Arc::new(AtomicBool::new(false));
        let data_open = Arc::new(AtomicBool::new(false));
        let (gather_tx, mut gather_rx) = mpsc::channel(1);
        let handler = Arc::new(PeerEvents {
            events: events.clone(),
            gather_tx,
            output: OutputSink {
                samples: Arc::clone(&playback.samples),
                sample_rate: playback.sample_rate,
            },
            speaker: Arc::clone(&speaker),
            controls: receiver,
            workers: Arc::clone(&workers),
            closing: Arc::clone(&closing),
            data_open: Arc::clone(&data_open),
        });
        let mut engine =
            media_engine().map_err(|_| anyhow::anyhow!("could not register voice codec"))?;
        let registry = register_default_interceptors(Registry::new(), &mut engine)
            .map_err(|_| anyhow::anyhow!("could not register voice RTP interceptors"))?;
        let peer: Arc<dyn PeerConnection> = Arc::new(
            PeerConnectionBuilder::new()
                .with_media_engine(engine)
                .with_interceptor_registry(registry)
                .with_handler(handler)
                .with_udp_addrs(vec!["0.0.0.0:0"])
                .build()
                .await
                .map_err(|_| anyhow::anyhow!("could not create voice peer"))?,
        );
        let setup: Result<_> = async {
            let track = create_audio_sender(&peer)
                .await
                .map_err(|_| anyhow::anyhow!("could not create voice audio track"))?;
            let channel = peer
                .create_data_channel("oai-events", None)
                .await
                .map_err(|_| anyhow::anyhow!("could not create voice data channel"))?;
            let offer = peer
                .create_offer(None)
                .await
                .map_err(|_| anyhow::anyhow!("could not create voice offer"))?;
            peer.set_local_description(offer)
                .await
                .map_err(|_| anyhow::anyhow!("could not set voice offer SDP"))?;
            tokio::time::timeout(GATHER_TIMEOUT, gather_rx.recv())
                .await
                .context("voice ICE gathering timed out")?
                .context("voice ICE gathering stopped")?;
            let sdp = peer
                .local_description()
                .await
                .context("voice offer was not created")?
                .sdp;
            anyhow::ensure!(sdp.len() <= MAX_MESSAGE_BYTES, "voice offer exceeds 64 KiB");
            Ok((track, channel, sdp))
        }
        .await;
        let (track, channel, sdp) = match setup {
            Ok(setup) => setup,
            Err(error) => {
                closing.store(true, Ordering::Release);
                let _ = peer.close().await;
                return Err(error);
            }
        };
        {
            let mut workers = workers.lock().await;
            workers.spawn(receive_data(
                Arc::clone(&channel),
                Arc::clone(&data_open),
                events.clone(),
            ));
            let levels = LevelReporter::new(
                Arc::clone(&capture.level),
                Arc::clone(&capture.generation),
                Arc::clone(&playback.level),
                Arc::clone(&speaker),
                events.clone(),
            );
            workers.spawn(levels.run());
        }
        let (input, encoder_task) = spawn_device_encoder(
            track,
            DeviceEncoder {
                frames: Arc::clone(&capture.frames),
                input_rate: capture.sample_rate,
                generation: Arc::clone(&capture.generation),
                dropped: Arc::clone(&capture.dropped),
                failed: Arc::clone(&capture.failed),
                rendered: Arc::clone(&playback.rendered),
                output_rate: playback.sample_rate,
                render_dropped: Arc::clone(&playback.render_dropped),
                speaker,
            },
            Arc::clone(&data_open),
            events.clone(),
        );
        Ok((
            Self {
                peer,
                channel,
                data_open,
                workers,
                closing,
                encoder_task,
                input,
                controls,
                capture,
                playback,
                events,
            },
            sdp,
        ))
    }

    pub async fn apply_answer(&self, sdp: String) -> Result<()> {
        let answer = RTCSessionDescription::answer(sdp)
            .map_err(|_| anyhow::anyhow!("invalid voice answer SDP"))?;
        self.peer
            .set_remote_description(answer)
            .await
            .map_err(|_| anyhow::anyhow!("could not apply voice answer SDP"))
    }

    pub async fn set_input_muted(&self, muted: bool) -> Result<()> {
        self.input.set_muted(muted).await
    }

    pub async fn set_speaker_suppressed(&mut self, suppressed: bool) -> Result<()> {
        if let Some(control) = self.playback.transition(suppressed)? {
            self.controls.send_replace(control);
            if suppressed {
                self.events.send(Event::Playback { active: false }).await?;
            }
        }
        Ok(())
    }

    pub async fn send(&self, message: String) -> Result<()> {
        anyhow::ensure!(
            self.data_open.load(Ordering::Acquire),
            "voice data channel is not open"
        );
        self.channel
            .send_text(&message)
            .await
            .map_err(|_| anyhow::anyhow!("could not send voice data"))?;
        Ok(())
    }

    pub async fn close(self) -> Result<()> {
        self.closing.store(true, Ordering::Release);
        drop(self.capture);
        drop(self.playback);
        self.encoder_task.abort();
        let _ = self.encoder_task.await;
        // Stop the consumers first so an orderly peer close does not report media failure.
        let mut workers = self.workers.lock().await;
        workers.shutdown().await;
        drop(workers);
        self.peer
            .close()
            .await
            .map_err(|_| anyhow::anyhow!("could not close voice peer"))?;
        Ok(())
    }
}
