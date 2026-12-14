use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll, Waker};
use std::time::{Duration, Instant as StdInstant};

use anyhow::{Context as _, Result};
use crossbeam_queue::ArrayQueue;
use rtc::media::Sample;
use rtc::peer_connection::configuration::media_engine::MIME_TYPE_OPUS;
use rtc::rtp_transceiver::rtp_sender::{
    RTCRtpCodec, RTCRtpCodecParameters, RTCRtpCodingParameters, RTCRtpEncodingParameters,
    RtpCodecKind,
};
use tokio::sync::{mpsc, watch};
use tokio::time::Instant;
use webrtc::media_stream::MediaStreamTrack;
use webrtc::media_stream::track_local::TrackLocal;
use webrtc::media_stream::track_local::static_sample::TrackLocalStaticSample;
use webrtc::media_stream::track_remote::{TrackRemote, TrackRemoteEvent};
use webrtc::peer_connection::{MediaEngine, PeerConnection};
use webrtc::rtp_transceiver::RtpSender;

use crate::audio::{self, PlaybackSample, SpeakerControl, SpeakerState};
use crate::playout::{PacketPlayout, PlayoutClock, PlayoutFrame};
use crate::protocol::{Event, State};
use crate::resample::LinearResampler;

const OPUS_RATE: u32 = 48_000;
const OPUS_FRAME_SAMPLES: usize = 960;
const SEND_TIMEOUT: Duration = Duration::from_millis(100);
const TRANSITION_DRAIN_PACKET_BUDGET: usize = 256;

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum ReadyDrain<E> {
    Pending,
    ReadFailed(E),
    Exhausted,
}

pub(crate) fn drain_ready_packets<F, T, E, N>(read: &mut Pin<Box<F>>, mut next: N) -> ReadyDrain<E>
where
    F: Future<Output = std::result::Result<T, E>>,
    N: FnMut() -> Pin<Box<F>>,
{
    for _ in 0..TRANSITION_DRAIN_PACKET_BUDGET {
        match poll_once(read.as_mut()) {
            Poll::Ready(Ok(_)) => *read = next(),
            Poll::Ready(Err(error)) => return ReadyDrain::ReadFailed(error),
            Poll::Pending => return ReadyDrain::Pending,
        }
    }
    match poll_once(read.as_mut()) {
        Poll::Ready(Ok(_)) => ReadyDrain::Exhausted,
        Poll::Ready(Err(error)) => ReadyDrain::ReadFailed(error),
        Poll::Pending => ReadyDrain::Pending,
    }
}

fn poll_once<F: Future + ?Sized>(read: Pin<&mut F>) -> Poll<F::Output> {
    let mut context = Context::from_waker(Waker::noop());
    read.poll(&mut context)
}

pub(crate) async fn with_send_deadline<F: Future>(
    send: F,
) -> Result<F::Output, tokio::time::error::Elapsed> {
    tokio::time::timeout(SEND_TIMEOUT, send).await
}

pub(crate) async fn report_terminal_error(events: &mpsc::Sender<Event>, message: &str) {
    eprintln!("{message}");
    let _ = with_send_deadline(events.send(Event::error(message))).await;
    let _ = with_send_deadline(events.send(Event::State {
        state: State::Failed,
    }))
    .await;
}

#[derive(Clone)]
pub struct OutputSink {
    pub samples: Arc<ArrayQueue<PlaybackSample>>,
    pub sample_rate: u32,
}

pub fn media_engine() -> Result<MediaEngine> {
    let mut engine = MediaEngine::default();
    engine.register_codec(
        RTCRtpCodecParameters {
            rtp_codec: RTCRtpCodec {
                mime_type: MIME_TYPE_OPUS.into(),
                clock_rate: OPUS_RATE,
                channels: 2,
                sdp_fmtp_line: "minptime=10;useinbandfec=1".into(),
                ..Default::default()
            },
            payload_type: 111,
            ..Default::default()
        },
        RtpCodecKind::Audio,
    )?;
    Ok(engine)
}

pub(crate) struct AudioSender {
    track: Arc<TrackLocalStaticSample>,
    sender: Arc<dyn RtpSender>,
    ssrc: u32,
}

impl AudioSender {
    pub(super) async fn write_sample(&self, sample: &Sample) -> Result<()> {
        // Payload IDs belong to the negotiated sender, not the local offer.
        let parameters = self.sender.get_parameters().await?;
        let payload_type = parameters
            .rtp_parameters
            .codecs
            .iter()
            .find(|codec| {
                codec
                    .rtp_codec
                    .mime_type
                    .eq_ignore_ascii_case(MIME_TYPE_OPUS)
            })
            .context("realtime sender did not negotiate Opus")?
            .payload_type;
        self.track
            .write_sample(self.ssrc, payload_type, sample, &[])
            .await?;
        Ok(())
    }
}

pub async fn create_audio_sender(peer: &Arc<dyn PeerConnection>) -> Result<Arc<AudioSender>> {
    let ssrc = rand::random::<u32>();
    let track = Arc::new(TrackLocalStaticSample::new(
        StdInstant::now(),
        MediaStreamTrack::new(
            "felan".to_owned(),
            "audio".to_owned(),
            "audio".to_owned(),
            RtpCodecKind::Audio,
            vec![RTCRtpEncodingParameters {
                rtp_coding_parameters: RTCRtpCodingParameters {
                    ssrc: Some(ssrc),
                    ..Default::default()
                },
                codec: RTCRtpCodec {
                    mime_type: MIME_TYPE_OPUS.to_owned(),
                    clock_rate: OPUS_RATE,
                    channels: 2,
                    ..Default::default()
                },
                ..Default::default()
            }],
        ),
    )?);
    let sender = peer
        .add_track(Arc::clone(&track) as Arc<dyn TrackLocal>)
        .await?;
    // The Sans-I/O driver's default interceptors consume RTCP internally.
    Ok(Arc::new(AudioSender {
        track,
        sender,
        ssrc,
    }))
}

pub async fn play_remote_track(
    remote: Arc<dyn TrackRemote>,
    output: OutputSink,
    events: mpsc::Sender<Event>,
    speaker: Arc<SpeakerState>,
    mut controls: watch::Receiver<SpeakerControl>,
) {
    if let Err(error) = play(&remote, output, speaker, &mut controls).await {
        report_terminal_error(&events, error).await;
    }
}

async fn play(
    remote: &Arc<dyn TrackRemote>,
    output: OutputSink,
    speaker: Arc<SpeakerState>,
    controls: &mut watch::Receiver<SpeakerControl>,
) -> std::result::Result<(), &'static str> {
    let new_decoder = || {
        opus::Decoder::new(OPUS_RATE, opus::Channels::Stereo)
            .map_err(|_| "could not start realtime audio decoder")
    };
    let mut decoder = new_decoder()?;
    let mut resampler = LinearResampler::new(OPUS_RATE, output.sample_rate)
        .map_err(|_| "invalid realtime speaker sample rate")?;
    let mut control = *controls.borrow_and_update();
    let mut playout = PacketPlayout::new();
    let mut clock = PlayoutClock::new();
    let mut decoded = vec![0.0; OPUS_FRAME_SAMPLES * 2 * 6];
    let mut mono = Vec::new();
    let mut converted = Vec::new();
    let mut last_samples = OPUS_FRAME_SAMPLES;
    let mut last_config = None;
    // Keep the RTP read alive across select and the suppression boundary probe.
    let mut read = Box::pin(read_rtp(remote));
    loop {
        tokio::select! {
            biased;
            changed = controls.changed() => {
                if changed.is_err() { return Ok(()); }
                // Queued RTP is not tagged with a speaker epoch, including on release.
                match drain_ready_packets(&mut read, || Box::pin(read_rtp(remote))) {
                    ReadyDrain::Pending => {},
                    ReadyDrain::ReadFailed(_) => return Err("realtime speaker stream ended"),
                    ReadyDrain::Exhausted => return Err("realtime speaker queue did not drain"),
                }
                control = *controls.borrow_and_update();
                playout.reset();
                clock.stop();
                resampler.reset();
                last_samples = OPUS_FRAME_SAMPLES;
                last_config = None;
                decoder = new_decoder()?;
            }
            packet = &mut read => {
                let packet = packet.map_err(|_| "realtime speaker stream ended")?;
                read = Box::pin(read_rtp(remote));
                if control.accepts_packet(speaker.get()) {
                    playout.push(packet.header.sequence_number, packet.payload);
                    if playout.ready() { clock.start(Instant::now()); }
                }
            }
            _ = wait_for_playout(clock.deadline().or_else(|| playout.buffering_deadline())) => {
                if !control.accepts_packet(speaker.get()) {
                    playout.reset();
                    clock.stop();
                    continue;
                }
                let (payload, received, frame) = match playout.next() {
                    PlayoutFrame::Buffering => {
                        clock.stop();
                        continue;
                    }
                    PlayoutFrame::Packet(payload) => (payload, true, &mut decoded[..]),
                    PlayoutFrame::Missing { successor } => (successor.unwrap_or_default(), false, &mut decoded[..last_samples * 2]),
                };
                clock.start(Instant::now());
                let result = if received {
                    decoder.decode_float(&payload, frame, false)
                } else {
                    decode_missing_frame(&mut decoder, last_config, &payload, frame)
                };
                let Ok(samples) = result else {
                    clock.advance(last_samples, OPUS_RATE);
                    continue;
                };
                last_samples = samples;
                if received { last_config = payload.first().map(|toc| toc & 0xfc); }
                clock.advance(samples, OPUS_RATE);
                mono.clear();
                mono.extend(frame[..samples * 2].as_chunks::<2>().0.iter().map(|pair| (pair[0] + pair[1]) * 0.5));
                converted.clear();
                resampler.process(&mono, &mut converted);
                if control.accepts_packet(speaker.get()) {
                    for &value in &converted {
                        audio::push_latest(&output.samples, PlaybackSample { value, epoch: control.epoch });
                    }
                }
            }
        }
    }
}

fn decode_missing_frame(
    decoder: &mut opus::Decoder,
    previous_config: Option<u8>,
    successor: &[u8],
    output: &mut [f32],
) -> Result<usize, opus::Error> {
    let samples = output.len() / 2;
    // Match the prior mode/bandwidth/frame size/channels (TOC without framing).
    // Only a matching single 10/20ms frame can safely repair this slot.
    // No FEC in the successor is normal: libopus performs PLC instead.
    if matches!(samples, 480 | 960)
        && previous_config.is_some()
        && successor.first().map(|toc| toc & 0xfc) == previous_config
        && matches!(opus::packet::get_nb_frames(successor), Ok(1))
        && opus::packet::get_nb_samples(successor, OPUS_RATE).is_ok_and(|count| count == samples)
        && let Ok(samples) = decoder.decode_float(successor, output, true)
    {
        return Ok(samples);
    }
    decoder.decode_float(&[], output, false)
}

async fn read_rtp(remote: &Arc<dyn TrackRemote>) -> Result<rtc::rtp::Packet> {
    while let Some(event) = remote.poll().await {
        match event {
            TrackRemoteEvent::OnRtpPacket(packet) => return Ok(packet),
            TrackRemoteEvent::OnError => anyhow::bail!("remote audio track failed"),
            TrackRemoteEvent::OnEnded => break,
            _ => {}
        }
    }
    anyhow::bail!("remote audio track ended")
}

async fn wait_for_playout(deadline: Option<Instant>) {
    match deadline {
        Some(deadline) => tokio::time::sleep_until(deadline).await,
        None => std::future::pending().await,
    }
}
