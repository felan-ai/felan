use std::time::Duration;

const QUIET: Duration = Duration::from_millis(1_500);

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct SpeechEffects {
    pub suppression: Option<bool>,
    pub changed: usize,
}

#[derive(Debug, Default)]
pub struct SpeechActivity {
    pub user_speaking: bool,
    voice_detected: bool,
    playing: bool,
    streaming: bool,
    output_detected: bool,
    suppressed: bool,
    user_deadline: Option<Duration>,
    output_deadline: Option<Duration>,
    pending_suppression: Option<bool>,
}

impl SpeechActivity {
    pub fn speaking(&self) -> bool {
        self.playing || self.streaming
    }
    pub fn user_speaking(&self) -> bool {
        self.user_speaking
    }
    pub fn next_deadline(&self) -> Option<Duration> {
        self.user_deadline
            .into_iter()
            .chain(self.output_deadline)
            .min()
    }
    pub fn deadline(&self) -> Option<Duration> {
        self.next_deadline()
    }
    pub fn take_suppression(&mut self) -> Option<bool> {
        self.pending_suppression.take()
    }

    pub fn input(&mut self, detected: bool, now: Duration) -> SpeechEffects {
        self.user_speaking = true;
        self.voice_detected |= detected;
        self.user_deadline = (!self.voice_detected).then_some(now + QUIET);
        let mut effects = self.interrupt(now);
        effects.changed += 1;
        effects
    }
    pub fn input_done(&mut self) -> SpeechEffects {
        self.user_deadline = None;
        self.user_speaking = false;
        self.voice_detected = false;
        SpeechEffects {
            changed: 1,
            ..SpeechEffects::default()
        }
    }
    pub fn output(&mut self, new_turn: bool, detected: bool, now: Duration) -> SpeechEffects {
        let starts = detected || !self.streaming || (new_turn && !self.output_detected);
        self.output_detected |= detected;
        self.track_output(now);
        let suppression = if starts { self.suppress(false) } else { None };
        SpeechEffects {
            suppression,
            changed: 1,
        }
    }
    pub fn output_done(&mut self) -> SpeechEffects {
        self.output_deadline = None;
        self.streaming = false;
        self.output_detected = false;
        SpeechEffects {
            changed: 1,
            ..SpeechEffects::default()
        }
    }
    pub fn playback(&mut self, active: bool) -> SpeechEffects {
        self.playing = active && !self.suppressed;
        SpeechEffects {
            changed: 1,
            ..SpeechEffects::default()
        }
    }
    pub fn interrupt(&mut self, now: Duration) -> SpeechEffects {
        if !self.speaking() || self.suppressed {
            return SpeechEffects::default();
        }
        if !self.streaming {
            self.track_output(now);
        }
        self.playing = false;
        SpeechEffects {
            suppression: self.suppress(true),
            changed: 1,
        }
    }
    pub fn advance(&mut self, now: Duration) -> SpeechEffects {
        let mut effects = SpeechEffects::default();
        if self.user_deadline.is_some_and(|deadline| deadline <= now) {
            effects.changed += self.input_done().changed;
        }
        if self.output_deadline.is_some_and(|deadline| deadline <= now) {
            effects.changed += self.output_done().changed;
        }
        effects
    }
    pub fn tick(&mut self, now: Duration) -> SpeechEffects {
        self.advance(now)
    }
    pub fn close(&mut self) {
        self.user_deadline = None;
        self.output_deadline = None;
    }
    fn track_output(&mut self, now: Duration) {
        self.streaming = true;
        self.output_deadline = (!self.output_detected).then_some(now + QUIET);
    }
    fn suppress(&mut self, suppressed: bool) -> Option<bool> {
        if self.suppressed == suppressed {
            return None;
        }
        self.suppressed = suppressed;
        self.pending_suppression = Some(suppressed);
        Some(suppressed)
    }
}
