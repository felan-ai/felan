import type { VoiceEngineTimers } from './timers.js';

const TRANSCRIPT_QUIET_MS = 1_500;
type Timer = ReturnType<typeof setTimeout>;

export class SpeechActivity {
  userSpeaking = false;
  private voiceDetected = false;
  private playing = false;
  private streaming = false;
  private outputDetected = false;
  private suppressed = false;
  private userTimer: Timer | undefined;
  private outputTimer: Timer | undefined;

  constructor(private readonly timers: VoiceEngineTimers, private readonly suppressSpeaker: (suppressed: boolean) => void,
    private readonly changed: () => void) {}

  get speaking(): boolean {
    return this.playing || this.streaming;
  }

  input(detected = false, interrupts = true): void {
    this.userSpeaking = true;
    this.voiceDetected ||= detected;
    this.clear(this.userTimer);
    this.userTimer = this.voiceDetected ? undefined : this.timers.setTimeout(() => this.inputDone(), TRANSCRIPT_QUIET_MS);
    if (interrupts) this.interrupt();
    this.changed();
  }

  inputDone(): void {
    this.clear(this.userTimer);
    this.userTimer = undefined;
    this.userSpeaking = false;
    this.voiceDetected = false;
    this.changed();
  }

  output(newTurn: boolean, detected = false): void {
    const startsOutput = detected || !this.streaming || (newTurn && !this.outputDetected);
    this.outputDetected ||= detected;
    this.trackOutput();
    if (startsOutput) this.suppress(false);
    this.changed();
  }

  outputDone(): void {
    this.clear(this.outputTimer);
    this.outputTimer = undefined;
    this.streaming = false;
    this.outputDetected = false;
    this.changed();
  }

  playback(active: boolean): void {
    this.playing = active && !this.suppressed;
    this.changed();
  }

  interrupt(): void {
    if (!this.speaking || this.suppressed) return;
    // The interrupted turn can still emit transcript deltas after the speaker is flushed.
    if (!this.streaming) this.trackOutput();
    this.playing = false;
    this.suppress(true);
    this.changed();
  }

  close(): void {
    this.clear(this.userTimer);
    this.clear(this.outputTimer);
  }

  private trackOutput(): void {
    this.streaming = true;
    this.clear(this.outputTimer);
    this.outputTimer = this.outputDetected ? undefined : this.timers.setTimeout(() => this.outputDone(), TRANSCRIPT_QUIET_MS);
  }

  private suppress(suppressed: boolean): void {
    if (this.suppressed === suppressed) return;
    this.suppressed = suppressed;
    this.suppressSpeaker(suppressed);
  }

  private clear(timer: Timer | undefined): void {
    if (timer !== undefined) this.timers.clearTimeout(timer);
  }
}
