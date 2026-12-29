mod capture;
mod playback;

pub use capture::capture;
pub use playback::playback;

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use anyhow::Result;
use cpal::traits::{DeviceTrait, HostTrait};
use cpal::{Device, Stream, SupportedStreamConfig};
use crossbeam_queue::ArrayQueue;
use tokio::sync::mpsc;

use crate::codex_audio::buffers::Frame;
use crate::level::PeakMeter;
use crate::protocol::{AudioDevice, Event, MAX_DEVICE_BYTES, MAX_DEVICES};

pub struct Capture {
    _stream: Stream,
    pub frames: Arc<ArrayQueue<Frame>>,
    pub sample_rate: u32,
    pub generation: Arc<AtomicU64>,
    pub dropped: Arc<AtomicBool>,
    pub failed: Arc<AtomicBool>,
    pub level: Arc<PeakMeter>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SpeakerControl {
    pub epoch: u64,
    pub suppressed: bool,
}

impl SpeakerControl {
    pub fn accepts_packet(self, desired: Self) -> bool {
        !self.suppressed && self == desired
    }
}

pub struct SpeakerState {
    packed: AtomicU64,
}

impl SpeakerState {
    pub fn new() -> Self {
        Self {
            packed: AtomicU64::new(0),
        }
    }

    pub fn get(&self) -> SpeakerControl {
        let packed = self.packed.load(Ordering::Acquire);
        SpeakerControl {
            epoch: packed >> 1,
            suppressed: packed & 1 == 1,
        }
    }

    pub fn transition(&self, suppressed: bool) -> Option<SpeakerControl> {
        let current = self.get();
        if suppressed == current.suppressed {
            return None;
        }
        let epoch = current.epoch + 1;
        self.packed
            .store((epoch << 1) | u64::from(suppressed), Ordering::Release);
        Some(SpeakerControl { epoch, suppressed })
    }
}

#[derive(Clone, Copy)]
pub struct PlaybackSample {
    pub value: f32,
    pub epoch: u64,
}

pub struct Playback {
    stream: Option<Stream>,
    device: Device,
    supported: SupportedStreamConfig,
    events: mpsc::Sender<Event>,
    pub samples: Arc<ArrayQueue<PlaybackSample>>,
    pub rendered: Arc<ArrayQueue<Frame>>,
    pub render_dropped: Arc<AtomicBool>,
    pub sample_rate: u32,
    pub state: Arc<SpeakerState>,
    pub level: Arc<PeakMeter>,
}

pub fn devices() -> Result<(Vec<AudioDevice>, Vec<AudioDevice>)> {
    let host = cpal::default_host();
    let default_input_id = host
        .default_input_device()
        .and_then(|device| device.id().ok());
    let default_output_id = host
        .default_output_device()
        .and_then(|device| device.id().ok());
    let inputs = host
        .input_devices()?
        .filter_map(|device| describe_device(device, default_input_id.as_ref()))
        .take(MAX_DEVICES)
        .collect();
    let outputs = host
        .output_devices()?
        .filter_map(|device| describe_device(device, default_output_id.as_ref()))
        .take(MAX_DEVICES)
        .collect();
    Ok((inputs, outputs))
}

fn describe_device(device: Device, default_id: Option<&cpal::DeviceId>) -> Option<AudioDevice> {
    let id = device.id().ok()?;
    let id = id.to_string();
    if id.len() > MAX_DEVICE_BYTES {
        return None;
    }
    let mut name = device
        .description()
        .map(|description| description.name().to_owned())
        .unwrap_or_else(|_| id.clone());
    while name.len() > MAX_DEVICE_BYTES {
        name.pop();
    }
    Some(AudioDevice {
        is_default: default_id.is_some_and(|candidate| candidate.to_string() == id),
        name,
        id,
    })
}

fn validate_config(config: &SupportedStreamConfig) -> Result<()> {
    if config.channels() == 0 || !(8_000..=384_000).contains(&config.sample_rate()) {
        anyhow::bail!("unsupported audio device configuration");
    }
    Ok(())
}

pub fn push_latest<T>(queue: &ArrayQueue<T>, value: T) {
    if let Err(value) = queue.push(value) {
        let _ = queue.pop();
        let _ = queue.push(value);
    }
}

pub fn clear<T>(queue: &ArrayQueue<T>) {
    for _ in 0..queue.capacity() {
        if queue.pop().is_none() {
            break;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn suppression_rejects_audio_from_previous_epochs() {
        let state = SpeakerState::new();
        let initial = state.get();
        assert!(initial.accepts_packet(initial));
        let suppressed = state.transition(true).unwrap();
        assert!(state.transition(true).is_none());
        assert!(!suppressed.accepts_packet(suppressed));
        let resumed = state.transition(false).unwrap();
        assert!(!initial.accepts_packet(resumed));
        assert!(resumed.accepts_packet(resumed));
    }
}
