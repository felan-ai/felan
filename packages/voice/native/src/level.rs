//! Sound levels of a call. Audio callbacks hold the peak; a task reports it.

use std::sync::Arc;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::time::Duration;

use tokio::sync::mpsc;
use tokio::time::MissedTickBehavior;

use crate::audio::SpeakerState;
use crate::protocol::Event;

const REPORT_INTERVAL: Duration = Duration::from_millis(100);
const FLOOR_DB: f32 = -60.0;

/// Holds the highest sample magnitude since the last read. Recording is safe in an audio callback.
#[derive(Default)]
pub struct PeakMeter {
    bits: AtomicU32,
}

impl PeakMeter {
    pub fn record(&self, samples: &[f32]) {
        // f32::max skips NaN, so the held peak is always a non-negative number.
        let peak = samples
            .iter()
            .fold(0.0_f32, |peak, sample| peak.max(sample.abs()));
        // Non-negative floats have the same order as their bits.
        self.bits.fetch_max(peak.to_bits(), Ordering::Relaxed);
    }

    fn take(&self) -> f32 {
        f32::from_bits(self.bits.swap(0, Ordering::Relaxed))
    }
}

/// Maps a peak from -60..0 dBFS to 0..1.
fn level(peak: f32) -> f32 {
    (1.0 - 20.0 * peak.log10() / FLOOR_DB).clamp(0.0, 1.0)
}

pub struct LevelReporter {
    input: Arc<PeakMeter>,
    /// Odd while the microphone is muted.
    input_generation: Arc<AtomicU64>,
    output: Arc<PeakMeter>,
    speaker: Arc<SpeakerState>,
    events: mpsc::Sender<Event>,
    silent: bool,
}

impl LevelReporter {
    pub fn new(
        input: Arc<PeakMeter>,
        input_generation: Arc<AtomicU64>,
        output: Arc<PeakMeter>,
        speaker: Arc<SpeakerState>,
        events: mpsc::Sender<Event>,
    ) -> Self {
        Self {
            input,
            input_generation,
            output,
            speaker,
            events,
            silent: true,
        }
    }

    pub async fn run(mut self) {
        let mut ticker = tokio::time::interval(REPORT_INTERVAL);
        ticker.set_missed_tick_behavior(MissedTickBehavior::Skip);
        loop {
            ticker.tick().await;
            self.report();
        }
    }

    fn report(&mut self) {
        let mut input = level(self.input.take());
        let mut output = level(self.output.take());
        // The interval can still hold a peak from before the mute or the suppression.
        if self.input_generation.load(Ordering::Acquire) % 2 == 1 {
            input = 0.0;
        }
        if self.speaker.get().suppressed {
            output = 0.0;
        }
        let silent = input == 0.0 && output == 0.0;
        if silent && self.silent {
            return;
        }
        // A full queue drops the level, so it never waits in front of audio or data events.
        if self.events.try_send(Event::Level { input, output }).is_ok() {
            self.silent = silent;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fixture {
        reporter: LevelReporter,
        generation: Arc<AtomicU64>,
        events: mpsc::Receiver<Event>,
    }

    fn fixture(capacity: usize) -> Fixture {
        let (sender, events) = mpsc::channel(capacity);
        let generation = Arc::new(AtomicU64::new(0));
        let reporter = LevelReporter::new(
            Arc::new(PeakMeter::default()),
            Arc::clone(&generation),
            Arc::new(PeakMeter::default()),
            Arc::new(SpeakerState::new()),
            sender,
        );
        Fixture {
            reporter,
            generation,
            events,
        }
    }

    impl Fixture {
        fn report(&mut self, input: f32, output: f32) -> Option<(f32, f32)> {
            self.reporter.input.record(&[input]);
            self.reporter.output.record(&[output]);
            self.reporter.report();
            self.next()
        }

        fn next(&mut self) -> Option<(f32, f32)> {
            match self.events.try_recv() {
                Ok(Event::Level { input, output }) => Some((input, output)),
                Ok(_) => panic!("unexpected event"),
                Err(_) => None,
            }
        }
    }

    #[test]
    fn maps_minus_sixty_to_zero_decibels_linearly_and_clamps() {
        for (peak, expected) in [
            (0.0, 0.0),
            (0.0001, 0.0),
            (0.001, 0.0),
            (0.01, 1.0 / 3.0),
            (0.1, 2.0 / 3.0),
            (1.0, 1.0),
            (4.0, 1.0),
            (f32::INFINITY, 1.0),
        ] {
            let actual = level(peak);
            assert!((actual - expected).abs() < 1e-5, "{peak} gave {actual}");
        }
    }

    #[test]
    fn holds_the_peak_magnitude_until_it_is_read_and_ignores_nan() {
        let meter = PeakMeter::default();
        meter.record(&[0.1, -0.5, f32::NAN]);
        meter.record(&[0.2]);
        meter.record(&[f32::NAN]);
        meter.record(&[]);
        assert_eq!(meter.take(), 0.5);
        assert_eq!(meter.take(), 0.0);
    }

    #[test]
    fn reports_silence_once_after_sound() {
        let mut call = fixture(4);
        assert_eq!(call.report(0.0, 0.0), None);
        assert_eq!(call.report(1.0, 0.0), Some((1.0, 0.0)));
        assert_eq!(call.report(0.0, 1.0), Some((0.0, 1.0)));
        assert_eq!(call.report(0.0, 0.0), Some((0.0, 0.0)));
        assert_eq!(call.report(0.0, 0.0), None);
        assert_eq!(call.report(1.0, 1.0), Some((1.0, 1.0)));
    }

    #[test]
    fn a_muted_microphone_and_a_suppressed_speaker_report_zero() {
        let mut call = fixture(4);
        call.generation.store(1, Ordering::Release);
        assert_eq!(call.report(1.0, 1.0), Some((0.0, 1.0)));
        call.generation.store(2, Ordering::Release);
        call.reporter.speaker.transition(true);
        assert_eq!(call.report(1.0, 1.0), Some((1.0, 0.0)));
        call.generation.store(3, Ordering::Release);
        assert_eq!(call.report(1.0, 1.0), Some((0.0, 0.0)));
        assert_eq!(call.report(1.0, 1.0), None);
    }

    #[test]
    fn a_full_queue_drops_the_level_and_the_final_silence_is_sent_later() {
        let mut call = fixture(1);
        call.reporter.input.record(&[1.0]);
        call.reporter.report();
        call.reporter.input.record(&[0.1]);
        call.reporter.report();
        call.reporter.report();
        assert_eq!(call.next(), Some((1.0, 0.0)));
        assert_eq!(call.next(), None);
        assert_eq!(call.report(0.0, 0.0), Some((0.0, 0.0)));
        assert_eq!(call.report(0.0, 0.0), None);
    }
}
