import {
  PENDING_UPDATES_NOTICE, voiceKeyLabel, type AudioPeer, type VoiceAnnouncement, type VoiceBroker, type VoiceCommand, type VoiceEngineHandle,
  type VoiceKeyAction, type VoiceSessions, type VoiceSettings, type VoiceStatus,
} from '../contracts.js';
import type { VoiceKeyMonitor, VoiceKeyMonitorStatus } from '../keys.js';
import { Captions } from './captions.js';
import { Delegations } from './delegation.js';
import { holding, initialGesture, keyGesture, resetGesture } from './gesture.js';
import { announcementText, liveInstructions, routerInstructions } from './instructions.js';
import { providerEvent, safeLine, utf8Prefix } from './protocol.js';
import { SpeechActivity } from './speech.js';
import { systemTimers, type VoiceEngineTimers } from './timers.js';

export interface VoiceEngineOptions {
  readonly settings: VoiceSettings;
  readonly loadSettings?: () => Promise<VoiceSettings | undefined>;
  readonly sessions: VoiceSessions;
  readonly broker: VoiceBroker;
  readonly createPeer: () => AudioPeer | Promise<AudioPeer>;
  readonly keys?: () => VoiceKeyMonitor | Promise<VoiceKeyMonitor>;
  readonly now?: () => number;
  readonly timers?: VoiceEngineTimers;
  readonly log?: (line: string) => void;
}

const WARM_MS = 60_000;
const CONNECT_MS = 45_000;
const DROPPED = 'Voice connection dropped';
const KEY_PERMISSION = 'Right Option needs Accessibility access for your terminal app: System Settings → Privacy & Security → Accessibility.';
const MAX_ANNOUNCEMENTS = 32;
const RECENT_DELIVERIES = 256;
const CONTEXT_CHUNK_BYTES = 500;
type Timer = ReturnType<typeof setTimeout>;
type Event = NonNullable<ReturnType<typeof providerEvent>>;
type Attempt = {
  abort: AbortController;
  created: Promise<AudioPeer | undefined> | undefined;
  peer: AudioPeer | undefined;
  dispose: (() => void)[];
  connectTimer: Timer;
  ready: boolean;
  micMuted: boolean | undefined;
  speech: SpeechActivity;
  delegations: Delegations | undefined;
  earlyEvents: Event[];
};

export function createVoiceEngine(options: VoiceEngineOptions): VoiceEngineHandle {
  const { loadSettings, sessions, broker, createPeer, keys, timers = systemTimers, now = () => performance.now(), log } = options;
  const captions = new Captions();
  const listeners = new Set<(status: VoiceStatus) => void>();
  const pendingAnnouncements = new Map<string, VoiceAnnouncement>();
  const recentDeliveries = new Set<string>();
  let settings: VoiceSettings | undefined = options.settings;
  let summaries = sessions.snapshot();
  let focus = sessions.focus();
  let active: Attempt | undefined;
  let closing = Promise.resolve();
  let shutdown: Promise<void> | undefined;
  let disposed = false;
  let inCall = false;
  let gesture = initialGesture;
  let showKeyHint = false;
  let error: string | undefined;
  let windowFocused = false;
  let nativeGesture = false;
  let monitor: VoiceKeyMonitor | undefined;
  let wantsMonitor = false;
  let monitorGeneration = 0;
  let monitorTask = Promise.resolve();
  let keyNotice: string | undefined;
  let keyError: string | undefined;
  let warmTimer: Timer | undefined;
  let hintTimer: Timer | undefined;
  let statusTimer: Timer | undefined;

  const unsubscribe = [sessions.onChange(() => {
    summaries = sessions.snapshot();
    focus = sessions.focus();
    changed();
  }), sessions.onAnnouncement(queueAnnouncement)];

  void Promise.resolve().then(() => disposed ? undefined : sessions.start()).catch((cause: unknown) => {
    if (disposed) return;
    error = errorMessage(cause);
    changed();
  });
  configureMonitor(settings.key === 'right-option');

  return {
    status,
    onStatus(listener) {
      if (!disposed) listeners.add(listener);
      return () => { listeners.delete(listener); };
    },
    dispatch,
    close,
  };

  function status(): VoiceStatus {
    const statusNotice = keyNotice ?? (!active?.ready && pendingAnnouncements.size ? PENDING_UPDATES_NOTICE
      : showKeyHint && settings ? `Hold ${voiceKeyLabel(settings.key)} to talk · double-tap for a call` : undefined);
    const statusError = error ?? keyError;
    return {
      phase: !active ? 'off' : !active.ready ? 'connecting' : active.speech.speaking ? 'speaking' : 'listening',
      mode: inCall ? 'call' : holding(gesture) ? 'push-to-talk' : 'idle',
      micMuted: active?.micMuted !== false,
      ...(settings ? { settings } : {}), ...(focus !== undefined ? { focus } : {}), sessions: summaries, captions: captions.entries,
      ...(statusNotice ? { notice: statusNotice } : {}), ...(statusError ? { error: statusError } : {}),
    };
  }

  function changed(): void {
    if (statusTimer !== undefined || disposed) return;
    statusTimer = timers.setTimeout(() => {
      flushAnnouncements();
      statusTimer = undefined;
      const current = status();
      for (const listener of listeners) listener(current);
    }, 0);
  }

  function dispatch(command: VoiceCommand): void {
    if (disposed) return;
    switch (command.type) {
      case 'call.start': startCall(); break;
      case 'call.end': end(); break;
      case 'key': nativeGesture = false; key(command.action); break;
      case 'window':
        if (windowFocused === command.focused) break;
        windowFocused = command.focused;
        if (!windowFocused) cancelNativeGesture();
        if (monitor) armMonitor(monitor);
        break;
      case 'focus':
        sessions.setFocus(command.session);
        focus = sessions.focus();
        summaries = sessions.snapshot();
        changed();
        break;
      case 'shutdown':
        void close().catch(() => log?.('Could not shut down voice'));
        break;
    }
  }

  function configureMonitor(rightOption: boolean): void {
    const enabled = rightOption && process.platform === 'darwin' && keys !== undefined;
    if (enabled === wantsMonitor) return;
    wantsMonitor = enabled;
    const generation = ++monitorGeneration;
    const previous = monitor;
    monitor = undefined;
    keyNotice = keyError = undefined;
    cancelNativeGesture();
    monitorTask = monitorTask.then(async () => {
      if (previous) await previous.close();
      if (!enabled || generation !== monitorGeneration || !keys) return;
      const current = await keys();
      if (generation !== monitorGeneration) { await current.close(); return; }
      monitor = current;
      current.onKey(action => {
        if (monitor !== current || !windowFocused) return;
        nativeGesture = action !== 'cancel';
        key(action);
      });
      current.onStatus(status => { if (monitor === current) updateKeyStatus(status); });
      if (current.status) updateKeyStatus(current.status);
      armMonitor(current);
    }).catch((cause: unknown) => {
      if (enabled && generation === monitorGeneration) keyFailure(cause);
      else log?.('Could not close the voice key monitor');
    });
  }

  function armMonitor(current: VoiceKeyMonitor): void {
    try { current.arm(windowFocused); } catch (cause) { keyFailure(cause); }
  }

  function cancelNativeGesture(): void {
    if (!nativeGesture) return;
    nativeGesture = false;
    key('cancel');
  }

  function keyFailure(cause: unknown): void {
    updateKeyStatus({ available: false, reason: 'failed', message: cause instanceof Error ? cause.message : String(cause) });
  }

  function updateKeyStatus(status: VoiceKeyMonitorStatus): void {
    keyNotice = undefined;
    keyError = undefined;
    if (!status.available) {
      cancelNativeGesture();
      if (status.reason === 'permission') keyNotice = KEY_PERMISSION;
      else if (status.reason === 'failed') keyError = `Right Option monitor failed: ${safeLine(status.message, 400) || 'Unknown error'}`;
    }
    changed();
  }

  function key(action: VoiceKeyAction): void {
    const time = now();
    const next = keyGesture(gesture, action, time, inCall);
    if (next.state === gesture) return;
    gesture = next.state;
    clear(hintTimer);
    hintTimer = undefined;
    showKeyHint = false;
    if (next.toggleCall) {
      if (inCall) end(); else startCall();
      return;
    }
    if (next.interrupt) active?.speech.interrupt();
    if (!active && holding(gesture)) begin();
    if (active) syncMic(active);
    updateWarmTimer();
    if (gesture.pending?.kind === 'press') {
      hintTimer = timers.setTimeout(() => {
        hintTimer = undefined;
        showKeyHint = true;
        changed();
      }, Math.max(0, gesture.pending.until - time));
    }
    changed();
  }

  function startCall(): void {
    if (inCall) return;
    inCall = true;
    gesture = resetGesture(gesture);
    clear(hintTimer);
    hintTimer = undefined;
    showKeyHint = false;
    if (!active) begin();
    else syncMic(active);
    updateWarmTimer();
    changed();
  }

  function begin(): void {
    const abort = new AbortController();
    const attempt: Attempt = {
      abort, created: undefined,
      peer: undefined, dispose: [], ready: false, micMuted: undefined, delegations: undefined, earlyEvents: [],
      connectTimer: timers.setTimeout(() => fail(attempt, 'Voice connection timed out'), CONNECT_MS),
      speech: new SpeechActivity(timers, suppressed => {
        if (active !== attempt) return;
        try { attempt.peer?.setSpeakerSuppressed(suppressed); } catch { fail(attempt, DROPPED); }
      }, changed),
    };
    active = attempt;
    error = undefined;
    void connect(attempt);
    changed();
  }

  async function connect(attempt: Attempt): Promise<void> {
    try {
      const current = loadSettings ? await loadSettings() : settings;
      if (active !== attempt) return;
      settings = current;
      configureMonitor(current?.key === 'right-option');
      if (!current) {
        fail(attempt, 'Choose a voice model with /voice setup.');
        return;
      }
      changed();
      attempt.created = closing.then(() => attempt.abort.signal.aborted ? undefined : createPeer());
      const peer = await attempt.created;
      if (active !== attempt || !peer) return;
      attempt.peer = peer;
      const subscribe = (dispose: () => void) => {
        if (active === attempt) attempt.dispose.push(dispose); else dispose();
      };
      subscribe(peer.onEvent(raw => {
        if (active !== attempt) return;
        const event = providerEvent(raw);
        if (!event) return;
        if (attempt.ready || event.type === 'error') receive(attempt, event);
        else if (attempt.earlyEvents.length < 32) attempt.earlyEvents.push(event);
      }));
      subscribe(peer.onState(state => {
        if (state === 'disconnected' || state === 'failed' || state === 'closed') fail(attempt, DROPPED);
      }));
      subscribe(peer.onPlayback(playing => {
        if (active === attempt) attempt.speech.playback(playing);
      }));
      if (active !== attempt) return;
      // A release during offer/answer must never let a microphone open on a late connection.
      const offer = await peer.createOffer({ inputMuted: true });
      if (active !== attempt) return;
      const { provider, model, voice } = current;
      const { answer } = await broker.connect({
        provider, model, offer, instructions: liveInstructions, ...(voice ? { voice } : {}),
      }, attempt.abort.signal);
      if (active !== attempt) return;
      await peer.applyAnswer(answer);
      if (active !== attempt) return;
      const captionCursor = captions.cursor;
      attempt.delegations = new Delegations({
        broker, provider, sessions, timers, now, signal: attempt.abort.signal,
        instructions: () => routerInstructions(sessions.focus(), sessions.snapshot(), captions.after(captionCursor)),
        speak: (id, text) => {
          if (!speak(attempt, text, id) || active !== attempt) return false;
          updateWarmTimer();
          return true;
        },
        action: text => { captions.action(text); changed(); },
        failed: message => log?.(`Voice router failed: ${message}`),
      });
      clear(attempt.connectTimer);
      attempt.ready = true;
      syncMic(attempt);
      for (const event of attempt.earlyEvents.splice(0)) {
        if (active !== attempt) break;
        receive(attempt, event);
      }
      changed();
    } catch (cause) {
      fail(attempt, errorMessage(cause));
    }
  }

  function updateWarmTimer(): void {
    clear(warmTimer);
    warmTimer = undefined;
    if (active && !inCall && !holding(gesture)) warmTimer = timers.setTimeout(() => {
      if (active?.delegations?.pending) updateWarmTimer();
      else end();
    }, WARM_MS);
  }

  function syncMic(attempt: Attempt): void {
    if (!attempt.ready || active !== attempt) return;
    const muted = !inCall && !holding(gesture);
    if (muted === attempt.micMuted) return;
    try {
      attempt.peer?.setInputMuted(muted);
      attempt.micMuted = muted;
    } catch {
      fail(attempt, DROPPED);
    }
  }

  function speak(attempt: Attempt, text: string, delegationId?: string): boolean {
    let sent = false;
    for (let remaining = text; remaining;) {
      if (!attempt.ready || !attempt.peer || active !== attempt) break;
      const chunk = utf8Prefix(remaining, CONTEXT_CHUNK_BYTES);
      const context = { channel: 'speakable', content: [{ type: 'input_text', text: chunk }] };
      try {
        attempt.peer.send(delegationId
          ? { type: 'delegation.context.append', delegation_item_id: delegationId, ...context }
          : { type: 'session.context.append', ...context });
      } catch {
        fail(attempt, DROPPED);
        break;
      }
      sent = true;
      remaining = remaining.slice(chunk.length);
    }
    return sent;
  }

  function receive(attempt: Attempt, event: Event): void {
    switch (event.type) {
      case 'error':
        fail(attempt, event.message);
        break;
      case 'delta':
        if (!event.text) return;
        if (event.speaker === 'user') attempt.speech.input();
        if (active !== attempt) return;
        const newTurn = captions.delta(event.speaker, event.text, event.turnId, now());
        if (event.speaker === 'felan') attempt.speech.output(newTurn);
        changed();
        break;
      case 'turn.done':
        captions.turnDone(event.speaker, event.text);
        if (event.speaker === 'user') attempt.speech.inputDone();
        else attempt.speech.outputDone();
        break;
      case 'speech.started':
        captions.finish(event.speaker);
        if (event.speaker === 'user') attempt.speech.input(true);
        else attempt.speech.output(true, true);
        break;
      case 'delegation':
        if (attempt.delegations?.receive(event.id, event.text) === false) fail(attempt, 'Too many voice requests; start a new call.');
        break;
    }
  }

  function queueAnnouncement(announcement: VoiceAnnouncement): void {
    const { id } = announcement;
    if (disposed || recentDeliveries.has(id) || pendingAnnouncements.has(id)) return;
    const oldest = pendingAnnouncements.keys().next().value;
    if (pendingAnnouncements.size >= MAX_ANNOUNCEMENTS && oldest !== undefined) pendingAnnouncements.delete(oldest);
    pendingAnnouncements.set(id, announcement);
    changed();
  }

  function flushAnnouncements(): void {
    for (const [id, announcement] of pendingAnnouncements) {
      if (!active?.ready || holding(gesture) || active.speech.userSpeaking || active.speech.speaking) return;
      // Replaying a partially sent announcement could repeat speech after reconnecting.
      if (!speak(active, announcementText(announcement))) return;
      pendingAnnouncements.delete(id);
      const oldest = recentDeliveries.values().next().value;
      if (recentDeliveries.size >= RECENT_DELIVERIES && oldest !== undefined) recentDeliveries.delete(oldest);
      recentDeliveries.add(id);
      sessions.delivered(id);
    }
  }

  function fail(attempt: Attempt, message: string): void {
    if (active === attempt) end(message);
  }

  function end(failure?: string): void {
    const attempt = active;
    active = undefined;
    inCall = false;
    gesture = resetGesture(gesture);
    clear(hintTimer);
    clear(warmTimer);
    hintTimer = warmTimer = undefined;
    showKeyHint = false;
    error = failure;
    if (attempt) {
      if (attempt.created) {
        closing = attempt.created.then(peer => peer?.close(), () => {}).catch(() => log?.('Could not close the voice audio peer'));
      }
      clear(attempt.connectTimer);
      attempt.abort.abort();
      attempt.speech.close();
      for (const dispose of attempt.dispose) dispose();
      captions.finish('user');
      captions.finish('felan');
      if (attempt.micMuted === false) {
        try { attempt.peer?.setInputMuted(true); } catch { log?.('Could not mute the closing voice audio peer'); }
      }
    }
    changed();
  }

  function close(): Promise<void> {
    if (shutdown) return shutdown;
    disposed = true;
    for (const dispose of unsubscribe) dispose();
    pendingAnnouncements.clear();
    clear(statusTimer);
    configureMonitor(false);
    end();
    const stopped = status();
    const subscribed = [...listeners];
    listeners.clear();
    shutdown = Promise.all([closing, monitorTask, Promise.resolve().then(() => sessions.close())]).then(() => {});
    for (const listener of subscribed) listener(stopped);
    return shutdown;
  }

  function clear(timer: Timer | undefined): void {
    if (timer !== undefined) timers.clearTimeout(timer);
  }
}

function errorMessage(cause: unknown): string {
  return safeLine(cause instanceof Error ? cause.message : typeof cause === 'string' ? cause : '', 400) || 'Voice connection failed';
}
