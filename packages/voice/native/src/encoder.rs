use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use bytes::Bytes;
use crossbeam_queue::ArrayQueue;
use rtc::media::Sample as MediaSample;
use tokio::sync::{mpsc, oneshot};

use crate::audio::{self, SpeakerState};
use crate::codex_audio::buffers::Frame;
use crate::codex_audio::processing::{self, EncodedAudio, Processor};
use crate::media::{AudioSender, report_terminal_error, with_send_deadline};
use crate::protocol::Event;

struct InputTransition {
    generation: u64,
    done: oneshot::Sender<()>,
}

pub(crate) struct InputControl {
    generation: Arc<AtomicU64>,
    transitions: mpsc::Sender<InputTransition>,
}

pub(crate) struct DeviceEncoder {
    pub(crate) frames: Arc<ArrayQueue<Frame>>,
    pub(crate) input_rate: u32,
    pub(crate) generation: Arc<AtomicU64>,
    pub(crate) dropped: Arc<AtomicBool>,
    pub(crate) failed: Arc<AtomicBool>,
    pub(crate) rendered: Arc<ArrayQueue<Frame>>,
    pub(crate) output_rate: u32,
    pub(crate) render_dropped: Arc<AtomicBool>,
    pub(crate) speaker: Arc<SpeakerState>,
}

impl InputControl {
    pub(crate) async fn set_muted(&self, muted: bool) -> Result<()> {
        let current = self.generation.load(Ordering::Acquire);
        if (current % 2 == 1) == muted {
            return Ok(());
        }
        let next = current
            .checked_add(1)
            .context("microphone generation exhausted")?;
        self.generation.store(next, Ordering::Release);
        let (done, completed) = oneshot::channel();
        self.transitions
            .send(InputTransition {
                generation: next,
                done,
            })
            .await
            .context("realtime microphone worker stopped")?;
        completed
            .await
            .context("realtime microphone transition was not applied")
    }
}

pub(crate) fn spawn_device_encoder(
    track: Arc<AudioSender>,
    device: DeviceEncoder,
    enabled: Arc<AtomicBool>,
    events: mpsc::Sender<Event>,
) -> (InputControl, tokio::task::JoinHandle<()>) {
    let DeviceEncoder {
        frames,
        input_rate,
        generation,
        dropped,
        failed,
        rendered,
        output_rate,
        render_dropped,
        speaker,
    } = device;
    let (transitions, mut transition_rx) = mpsc::channel::<InputTransition>(4);
    let input = InputControl {
        generation: Arc::clone(&generation),
        transitions,
    };
    let task = tokio::spawn(async move {
        let mut processor = match Processor::new(input_rate, output_rate) {
            Ok(processor) => processor,
            Err(error) => {
                report_terminal_error(&events, error).await;
                return;
            }
        };
        let mut pending = VecDeque::<(u64, EncodedAudio)>::new();
        let mut ticker = tokio::time::interval(Duration::from_millis(20));
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let mut was_enabled = false;
        let mut speaker_epoch = speaker.get().epoch;
        loop {
            tokio::select! {
                biased;
                Some(transition) = transition_rx.recv() => {
                    if transition.generation != generation.load(Ordering::Acquire) {
                        report_terminal_error(&events, "microphone transition generation mismatch").await;
                        return;
                    }
                    audio::clear(&frames);
                    pending.clear();
                    if let Err(error) = processor.reset() {
                        report_terminal_error(&events, error).await;
                        return;
                    }
                    let _ = transition.done.send(());
                }
                _ = ticker.tick() => {
                    if failed.load(Ordering::Acquire) {
                        report_terminal_error(&events, "microphone stream failed").await;
                        return;
                    }
                    let active_speaker = speaker.get();
                    if active_speaker.epoch != speaker_epoch {
                        speaker_epoch = active_speaker.epoch;
                        processor.reset_render();
                        audio::clear(&rendered);
                    }
                    if render_dropped.swap(false, Ordering::AcqRel) {
                        processor.reset_render();
                        audio::clear(&rendered);
                    }
                    for _ in 0..rendered.capacity() {
                        let Some(frame) = rendered.pop() else {
                            break;
                        };
                        if frame.generation == speaker_epoch
                            && processor.render(&frame).is_err()
                        {
                            report_terminal_error(&events, "voice echo reference failed").await;
                            return;
                        }
                    }
                    let is_enabled = enabled.load(Ordering::Acquire);
                    if !is_enabled {
                        audio::clear(&frames);
                        pending.clear();
                        if was_enabled && processor.reset().is_err() {
                            report_terminal_error(&events, "failed to reset voice processing").await;
                            return;
                        }
                        was_enabled = false;
                        continue;
                    }
                    was_enabled = true;
                    let current = generation.load(Ordering::Acquire);
                    if current % 2 == 1 {
                        audio::clear(&frames);
                        pending.clear();
                        let silence = match processor.silence(Instant::now()) {
                            Ok(silence) => silence,
                            Err(error) => {
                                report_terminal_error(&events, error).await;
                                return;
                            }
                        };
                        if write_encoded(&track, silence, &events).await.is_err() {
                            return;
                        }
                        continue;
                    }
                    if dropped.swap(false, Ordering::AcqRel) {
                        audio::clear(&frames);
                        pending.clear();
                        if let Err(error) = processor.reset() {
                            report_terminal_error(&events, error).await;
                            return;
                        }
                    }
                    if pending.is_empty() {
                        for _ in 0..frames.capacity() {
                            let Some(frame) = frames.pop() else {
                                break;
                            };
                            if frame.generation != current {
                                continue;
                            }
                            match processor.capture(&frame, Instant::now) {
                                Ok(encoded) => {
                                    pending.extend(encoded.into_iter().map(|audio| (current, audio)));
                                }
                                Err(processing::PROCESSING_LATE) => {
                                    pending.clear();
                                    if let Err(error) = processor.reset() {
                                        report_terminal_error(&events, error).await;
                                        return;
                                    }
                                }
                                Err(error) => {
                                    report_terminal_error(&events, error).await;
                                    return;
                                }
                            }
                        }
                    }
                    let Some((packet_generation, packet)) = pending.pop_front() else {
                        continue;
                    };
                    if packet_generation != generation.load(Ordering::Acquire) {
                        pending.clear();
                        continue;
                    }
                    if Instant::now().saturating_duration_since(packet.at)
                        > processing::MAX_PROCESSING_DELAY
                    {
                        pending.clear();
                        if let Err(error) = processor.reset() {
                            report_terminal_error(&events, error).await;
                            return;
                        }
                        continue;
                    }
                    if write_encoded(&track, packet, &events).await.is_err() {
                        return;
                    }
                }
            }
        }
    });
    (input, task)
}

async fn write_encoded(
    track: &AudioSender,
    packet: EncodedAudio,
    events: &mpsc::Sender<Event>,
) -> Result<()> {
    let sample = MediaSample {
        data: Bytes::from(packet.data),
        duration: Duration::from_millis(20),
        ..MediaSample::new(packet.at)
    };
    let send = track.write_sample(&sample);
    let failure = match with_send_deadline(send).await {
        Ok(Ok(())) => return Ok(()),
        Ok(Err(_)) => "realtime microphone stream failed",
        Err(_) => "realtime microphone stream stalled",
    };
    report_terminal_error(events, failure).await;
    anyhow::bail!(failure)
}
