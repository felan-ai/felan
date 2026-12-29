import type { VoiceModel } from '@felan-ai/session-protocol';
import {
  PENDING_UPDATES_NOTICE, sameVoiceSession, voiceKeyLabel, voiceSessionKey, voiceSessionRef,
  type AudioPeer, type VoiceAnnouncement, type VoiceBroker, type VoiceChoices, type VoiceCommand,
  type VoiceEngineHandle, type VoiceCaption, type VoiceKeyAction, type VoiceLevel, type VoiceProgress, type VoiceSessions, type VoiceSettings,
  type VoiceSessionRef, type VoiceSettingsUpdate, type VoiceStatus,
} from '../contracts.js';
import type { VoiceKeyMonitor, VoiceKeyMonitorStatus } from '@felan-ai/voice';
import { voiceChoices, voiceLanguageLabel } from './settings.js';
import { Captions } from './captions.js';
import { Conversation } from './conversation.js';
import { Delegations, type Exchange } from './delegation.js';
import { holding, initialGesture, keyGesture, resetGesture } from './gesture.js';
import { callInstructions, DECLINED_DELEGATION_TEXT, initialItems, progressText, routerInstructions, updateText } from './instructions.js';
import { providerEvent, safeLine, utf8Prefix } from './protocol.js';
import { providerSession } from './provider-session.js';
import { SpeechActivity } from './speech.js';
import { systemTimers, type VoiceEngineTimers } from './timers.js';

export interface VoiceEngineOptions {
  readonly settings?: VoiceSettings;
  readonly loadSettings?: () => Promise<VoiceSettings | undefined>;
  /** Lists the voice models so clients can offer settings choices. */
  readonly voiceModels?: () => Promise<readonly VoiceModel[]>;
  /** Validates and saves a client's settings change. Throws a message fit for the user. */
  readonly saveSettings?: (update: VoiceSettingsUpdate) => Promise<void>;
  readonly sessions: VoiceSessions;
  readonly broker: VoiceBroker;
  readonly createPeer: () => AudioPeer | Promise<AudioPeer>;
  readonly keys?: () => VoiceKeyMonitor | Promise<VoiceKeyMonitor>;
  readonly now?: () => number;
  readonly timers?: VoiceEngineTimers;
  readonly log?: (line: string) => void;
  /** Connected front ends. Without one, model choices refresh only on demand, not on a timer. */
  readonly frontEnds?: { readonly count: () => number; readonly onChange: (listener: (count: number) => void) => () => void };
}

const WARM_MS = 60_000;
const CONNECT_MS = 45_000;
const REPLY_WAIT_MS = 5_000;
const SESSIONS_WAIT_MS = 5_000;
const DROPPED = 'Voice connection dropped';
const KEY_PERMISSION = 'Right Option needs Accessibility access for your terminal app: System Settings → Privacy & Security → Accessibility.';
const MAX_ANNOUNCEMENTS = 32;
const RECENT_DELIVERIES = 256;
const RECENT_TURNS = 256;
const MAX_VOICE_WORK = 64;
const CONTEXT_CHUNK_BYTES = 500;
const NEXT_CALL_NOTICE = 'Voice settings saved for the next call.';
const CHOICES_REFRESH_MS = 5_000;
const SILENCE: VoiceLevel = { input: 0, output: 0 };
type Timer = ReturnType<typeof setTimeout>;
type Event = NonNullable<ReturnType<typeof providerEvent>>;
type Speaker = 'user' | 'felan';
type Attempt = {
  abort: AbortController;
  created: Promise<AudioPeer | undefined> | undefined;
  peer: AudioPeer | undefined;
  dispose: (() => void)[];
  connectTimer: Timer;
  replyTimer: Timer | undefined;
  ready: boolean;
  micMuted: boolean | undefined;
  speech: SpeechActivity;
  userSpoke: boolean;
  inferredUserTurnEnd: boolean;
  completedTurns: Set<string>;
  delegations: Delegations | undefined;
  bindings: Map<string, string>;
  earlyEvents: Event[];
};

export function createVoiceEngine(options: VoiceEngineOptions): VoiceEngineHandle {
  const { loadSettings, voiceModels, saveSettings, sessions, broker, createPeer, keys, timers = systemTimers, now = () => performance.now(), log } = options;
  const captions = new Captions();
  const conversation = new Conversation();
  const memory: Exchange[] = [];
  const listeners = new Set<(status: VoiceStatus) => void>();
  const levelListeners = new Set<(level: VoiceLevel) => void>();
  const pendingAnnouncements = new Map<string, { announcement: VoiceAnnouncement; queuedAtTurn: number }>();
  const pendingProgress = new Map<string, { progress: VoiceProgress; queuedAtTurn: number }>();
  const recentProgress = new Set<string>();
  const voiceWork = new Set<string>();
  const recentDeliveries = new Set<string>();
  let userTurns = 0;
  let settings: VoiceSettings | undefined = options.settings;
  let choices: VoiceChoices | undefined;
  let settingsTask = Promise.resolve();
  let refreshingChoices = false;
  let choicesErrorLogged = false;
  let choicesTimer: Timer | undefined;
  let settingsNotice: string | undefined;
  let settingsError: string | undefined;
  let summaries = sessions.snapshot();
  let focus = sessions.focus();
  let active: Attempt | undefined;
  let closing = Promise.resolve();
  let shutdown: Promise<void> | undefined;
  let disposed = false;
  let inCall = false;
  let callMuted = false;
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
  }), sessions.onAnnouncement(queueAnnouncement), sessions.onProgress(queueProgress)];
  if (options.frontEnds) unsubscribe.push(options.frontEnds.onChange(count => { if (count > 0 && !choicesTimer) refreshChoices(); }));

  const sessionsStarted = Promise.resolve().then(() => disposed ? undefined : sessions.start()).catch((cause: unknown) => {
    if (disposed) return;
    error = errorMessage(cause);
    changed();
  });
  configureMonitor(settings?.key === 'right-option');
  refreshChoices();

  return {
    status,
    onStatus(listener) {
      if (!disposed) listeners.add(listener);
      return () => { listeners.delete(listener); };
    },
    onLevel(listener) {
      if (!disposed) levelListeners.add(listener);
      return () => { levelListeners.delete(listener); };
    },
    dispatch,
    close,
  };

  function status(): VoiceStatus {
    const speakablePending = [...pendingAnnouncements.values()].some(({ announcement }) => announcement.kind === 'question' || voiceWork.has(voiceSessionKey(announcement.ref)));
    const statusNotice = settingsNotice ?? keyNotice ?? (!active?.ready && speakablePending ? PENDING_UPDATES_NOTICE
      : showKeyHint && settings ? `Hold ${voiceKeyLabel(settings.key)} to talk · double-tap for a call` : undefined);
    const statusError = settingsError ?? error ?? keyError;
    return {
      phase: !active ? 'off' : !active.ready ? 'connecting' : active.speech.speaking ? 'speaking' : 'listening',
      mode: inCall ? 'call' : holding(gesture) ? 'push-to-talk' : 'idle',
      micMuted: active?.micMuted !== false,
      ...(settings ? { settings } : {}), ...(choices ? { choices } : {}), ...(focus ? { focus: focus.session } : {}),
      sessions: summaries.map(({ ref, device: _, ...summary }) => ({ session: ref.session, ...summary })), captions: captions.entries,
      ...(statusNotice ? { notice: statusNotice } : {}), ...(statusError ? { error: statusError } : {}),
    };
  }

  function changed(): void {
    if (statusTimer !== undefined || disposed) return;
    statusTimer = timers.setTimeout(() => {
      flushAnnouncements();
      flushProgress();
      statusTimer = undefined;
      const current = status();
      for (const listener of listeners) listener(current);
    }, 0);
  }

  function publishLevel(level: VoiceLevel): void {
    for (const listener of levelListeners) listener(level);
  }

  function dispatch(command: VoiceCommand): void {
    if (disposed) return;
    switch (command.type) {
      case 'call.start': startCall(); break;
      case 'call.end': end(); break;
      case 'mute': mute(command.muted); break;
      case 'key': nativeGesture = false; key(command.action); break;
      case 'window':
        if (windowFocused === command.focused) break;
        windowFocused = command.focused;
        if (!windowFocused) cancelNativeGesture();
        if (monitor) armMonitor(monitor);
        break;
      case 'focus':
        sessions.setFocus(command.session === undefined ? undefined : voiceSessionRef(command.session));
        focus = sessions.focus();
        summaries = sessions.snapshot();
        changed();
        break;
      case 'settings': updateSettings(command.settings); break;
      case 'shutdown':
        void close().catch(() => log?.('Could not shut down voice'));
        break;
    }
  }

  function refreshChoices(): void {
    if (!voiceModels || disposed || refreshingChoices) return;
    clear(choicesTimer);
    choicesTimer = undefined;
    refreshingChoices = true;
    void voiceModels().then(models => {
      if (disposed) return;
      choicesErrorLogged = false;
      const current = voiceChoices(models);
      if (JSON.stringify(current) !== JSON.stringify(choices)) { choices = current; changed(); }
    }, () => {
      if (!disposed && !choicesErrorLogged) log?.('Could not list the voice models');
      choicesErrorLogged = true;
    }).finally(() => {
      refreshingChoices = false;
      if (!disposed && (options.frontEnds?.count() ?? 1) > 0) choicesTimer = timers.setTimeout(refreshChoices, CHOICES_REFRESH_MS);
    });
  }

  function updateSettings(update: VoiceSettingsUpdate): void {
    if (!saveSettings) {
      settingsError = 'This voice engine cannot change settings.';
      settingsNotice = 'Could not save voice settings.';
      changed();
      return;
    }
    settingsTask = settingsTask.then(async () => {
      settingsNotice = settingsError = undefined;
      try {
        await saveSettings(update);
        const current = loadSettings ? await loadSettings() : settings;
        if (disposed) return;
        const before = settings;
        settings = current;
        settingsError = undefined;
        configureMonitor(current?.key === 'right-option');
        const reconnect = before?.provider !== current?.provider || before?.model !== current?.model
          || before?.voice !== current?.voice || before?.language !== current?.language;
        settingsNotice = active && reconnect ? NEXT_CALL_NOTICE : 'Voice settings saved.';
      } catch (cause) {
        if (disposed) return;
        settingsError = errorMessage(cause);
        settingsNotice = 'Could not save voice settings.';
      }
      changed();
      refreshChoices();
    });
  }

  function configureMonitor(rightOption: boolean): void {
    const enabled = rightOption && keys !== undefined;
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
    if (next.interrupt && !callMuted) active?.speech.interrupt();
    if (!active && holding(gesture)) begin();
    // Holding the key is direct evidence the user is talking, even before a transcript event arrives.
    if (active && talking()) active.userSpoke = true;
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

  /** In a muted call the key only ends the call. Holding it neither opens the microphone nor interrupts Felan. */
  function talking(): boolean {
    return holding(gesture) && !callMuted;
  }

  function mute(muted: boolean): void {
    if (!inCall) return;
    callMuted = muted;
    if (active) syncMic(active);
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
      peer: undefined, dispose: [], ready: false, micMuted: undefined, delegations: undefined, bindings: new Map(), earlyEvents: [],
      userSpoke: false, inferredUserTurnEnd: false, completedTurns: new Set(), replyTimer: undefined,
      connectTimer: timers.setTimeout(() => fail(attempt, 'Voice connection timed out'), CONNECT_MS),
      speech: new SpeechActivity(timers, suppressed => {
        if (active !== attempt) return;
        try { attempt.peer?.setSpeakerSuppressed(suppressed); } catch { fail(attempt, DROPPED); }
      }, () => speechChanged(attempt)),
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
      refreshChoices();
      if (!current) {
        fail(attempt, 'Choose a voice model with /voice setup.');
        return;
      }
      changed();
      let focusContext: Awaited<ReturnType<VoiceSessions['focusContext']>>;
      const focused = Promise.resolve().then(() => sessions.focusContext(attempt.abort.signal))
        .then(context => { focusContext = context; }, () => {});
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
        if (active !== attempt) return;
        if (playing) clearReplyWait(attempt);
        attempt.speech.playback(playing);
      }));
      subscribe(peer.onLevel(level => { if (active === attempt) publishLevel(level); }));
      if (active !== attempt) return;
      // A release during offer/answer must never let a microphone open on a late connection.
      const offer = await peer.createOffer({ inputMuted: true });
      if (active !== attempt) return;
      const { provider, model, voice } = current;
      const language = voiceLanguageLabel(current.language);
      // The startup context is only sent once, so wait briefly for its first sample.
      let waited: Timer | undefined;
      await Promise.race([Promise.all([sessionsStarted, focused]), new Promise<void>(resolve => { waited = timers.setTimeout(resolve, SESSIONS_WAIT_MS); })]);
      clear(waited);
      if (active !== attempt) return;
      const items = initialItems(conversation.entries);
      const { answer } = await broker.connect({
        provider, model, offer,
        session: providerSession({
          instructions: callInstructions({ focus: sessions.focus(), sessions: sessions.snapshot(), conversation: conversation.entries,
            ...(focusContext ? { focusContext } : {}), ...(language ? { language } : {}) }),
          ...(voice ? { voice } : {}), initialItems: items,
        }),
      }, attempt.abort.signal);
      if (active !== attempt) return;
      await peer.applyAnswer(answer);
      if (active !== attempt) return;
      attempt.delegations = new Delegations({
        broker, provider, sessions, timers, now, signal: attempt.abort.signal, memory,
        instructions: () => routerInstructions(sessions.focus(), sessions.snapshot(), conversation.entries, language),
        reply: (id, text, channel) => {
          if (!reply(attempt, text, id, channel) || active !== attempt) return false;
          updateWarmTimer();
          return true;
        },
        started: (id, ref) => {
          if (active !== attempt) return;
          const key = voiceSessionKey(ref);
          voiceWork.add(key);
          const oldest = voiceWork.values().next().value;
          if (voiceWork.size > MAX_VOICE_WORK && oldest !== undefined) voiceWork.delete(oldest);
          attempt.bindings.set(key, id);
        },
        transcript: () => conversation.entries.filter(entry => entry.kind === 'user' || entry.kind === 'felan').slice(-6)
          .map(entry => ({ speaker: entry.kind === 'user' ? 'user' : 'felan', text: entry.text })),
        action: text => {
          captions.action(text);
          conversation.add({ kind: 'action', text });
          changed();
        },
        settled: changed,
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
    const muted = inCall ? callMuted : !holding(gesture);
    if (muted === attempt.micMuted) return;
    try {
      attempt.peer?.setInputMuted(muted);
      attempt.micMuted = muted;
    } catch {
      fail(attempt, DROPPED);
    }
  }

  function appendContext(attempt: Attempt, text: string, channel: 'speakable' | 'commentary', delegationId?: string): boolean {
    if (!attempt.ready || !attempt.peer || active !== attempt) return false;
    const context = { channel, content: [{ type: 'input_text', text }] };
    try {
      attempt.peer.send(delegationId
        ? { type: 'delegation.context.append', delegation_item_id: delegationId, ...context }
        : { type: 'session.context.append', ...context });
      return true;
    } catch {
      fail(attempt, DROPPED);
      return false;
    }
  }

  function reply(attempt: Attempt, text: string, delegationId: string, channel: 'speakable' | 'commentary'): boolean {
    let sent = false;
    for (let remaining = text; remaining;) {
      const chunk = utf8Prefix(remaining, CONTEXT_CHUNK_BYTES);
      if (!appendContext(attempt, chunk, channel, delegationId)) break;
      sent = true;
      remaining = remaining.slice(chunk.length);
    }
    return sent;
  }

  function recordTurns(speaker: Speaker, before: readonly VoiceCaption[], final?: { text: string; folded: boolean }): boolean {
    if (before === captions.entries) return false;
    // A final transcript can replace several captions that were already finalized after a pause.
    if (final?.folded) {
      for (const caption of before) {
        if (caption.speaker === speaker && !captions.entries.some(next => next.id === caption.id)) conversation.remove(caption.id);
      }
    }
    let finished = false;
    for (const caption of captions.entries) {
      if (caption.speaker !== speaker || !caption.final) continue;
      const previous = before.find(old => old.id === caption.id);
      if (previous === caption || (final && caption.text !== final.text)) continue;
      conversation.add({ kind: speaker, text: caption.text }, caption.id);
      finished ||= !previous?.final;
    }
    return finished;
  }

  function finishCaption(speaker: Speaker): boolean {
    const before = captions.entries;
    captions.finish(speaker);
    return recordTurns(speaker, before);
  }

  function clearReplyWait(attempt: Attempt): void {
    clear(attempt.replyTimer);
    attempt.replyTimer = undefined;
  }

  function finishUserTurn(attempt: Attempt): void {
    userTurns++;
    clearReplyWait(attempt);
    if (!attempt.speech.speaking) attempt.replyTimer = timers.setTimeout(() => {
      attempt.replyTimer = undefined;
      if (active === attempt) changed();
    }, REPLY_WAIT_MS);
  }

  function speechChanged(attempt: Attempt): void {
    if (active !== attempt) return;
    if (!attempt.speech.userSpeaking && finishCaption('user')) {
      attempt.inferredUserTurnEnd = true;
      finishUserTurn(attempt);
    }
    if (!attempt.speech.speaking) finishCaption('felan');
    changed();
  }

  function receive(attempt: Attempt, event: Event): void {
    switch (event.type) {
      case 'error':
        fail(attempt, event.message);
        break;
      case 'delta': {
        if (!event.text) return;
        if (event.speaker === 'user') {
          attempt.userSpoke = true;
          // Words that arrive while muted were spoken before the mute. They are a request, but not an interruption.
          attempt.speech.input(false, !callMuted);
        }
        if (active !== attempt) return;
        const before = captions.entries;
        const newTurn = captions.delta(event.speaker, event.text, event.turnId, now());
        const finished = recordTurns(event.speaker, before);
        if (event.speaker === 'user') {
          if (finished) finishUserTurn(attempt);
          attempt.inferredUserTurnEnd = false;
        } else {
          clearReplyWait(attempt);
          attempt.speech.output(newTurn);
        }
        changed();
        break;
      }
      case 'turn.done': {
        if (event.turnId) {
          const key = `${event.speaker}:${event.turnId}`;
          if (attempt.completedTurns.has(key)) return;
          attempt.completedTurns.add(key);
          const oldest = attempt.completedTurns.values().next().value;
          if (attempt.completedTurns.size > RECENT_TURNS && oldest !== undefined) attempt.completedTurns.delete(oldest);
        }
        const before = captions.entries;
        const cursor = captions.cursor;
        captions.turnDone(event.speaker, event.text);
        const finished = recordTurns(event.speaker, before, event.text ? { text: event.text, folded: captions.cursor === cursor } : undefined);
        if (event.speaker === 'user') {
          if (event.text || !callMuted) attempt.userSpoke = true;
          if (finished || !attempt.inferredUserTurnEnd) finishUserTurn(attempt);
          attempt.inferredUserTurnEnd = false;
          attempt.speech.inputDone();
        } else {
          clearReplyWait(attempt);
          attempt.speech.outputDone();
        }
        break;
      }
      case 'speech.started':
        if (event.speaker === 'user') {
          // The provider hears only silence from a muted call.
          if (callMuted) break;
          attempt.userSpoke = true;
          if (finishCaption('user')) finishUserTurn(attempt);
          attempt.inferredUserTurnEnd = false;
          attempt.speech.input(true);
        } else {
          finishCaption('felan');
          clearReplyWait(attempt);
          attempt.speech.output(true, true);
        }
        break;
      case 'delegation':
        if (attempt.delegations?.receive(event.id, event.text, attempt.userSpoke ? undefined : () => {
          log?.('Voice delegation declined without user speech');
          appendContext(attempt, DECLINED_DELEGATION_TEXT, 'commentary', event.id);
        }) === false) fail(attempt, 'Too many voice requests; start a new call.');
        break;
    }
  }

  function queueAnnouncement(announcement: VoiceAnnouncement): void {
    const key = sessionEventKey(announcement.ref, announcement.id);
    if (disposed || recentDeliveries.has(key) || pendingAnnouncements.has(key)) return;
    const oldest = pendingAnnouncements.keys().next().value;
    if (pendingAnnouncements.size >= MAX_ANNOUNCEMENTS && oldest !== undefined) pendingAnnouncements.delete(oldest);
    pendingAnnouncements.set(key, { announcement, queuedAtTurn: userTurns });
    changed();
  }

  function flushAnnouncements(): void {
    for (const [key, { announcement, queuedAtTurn }] of pendingAnnouncements) {
      const attempt = active;
      if (!canFlush(attempt)) return;
      if (settings?.updates === 'after-you-speak' && userTurns === queuedAtTurn) return;
      const sessionKey = voiceSessionKey(announcement.ref);
      const origin = voiceWork.has(sessionKey) ? 'voice' : 'ambient';
      const channel = origin === 'voice' || announcement.kind === 'question' ? 'speakable' : 'commentary';
      const binding = origin === 'voice' ? attempt.bindings.get(sessionKey) : undefined;
      if (!appendContext(attempt, updateText(announcement, origin), channel, binding)) return;
      if (origin === 'voice' && announcement.kind !== 'question') {
        voiceWork.delete(sessionKey);
        attempt.bindings.delete(sessionKey);
      }
      attempt.userSpoke = false;
      conversation.add({ kind: 'update', update: announcement.kind, origin, title: announcement.title, text: announcement.text });
      pendingAnnouncements.delete(key);
      const oldest = recentDeliveries.values().next().value;
      if (recentDeliveries.size >= RECENT_DELIVERIES && oldest !== undefined) recentDeliveries.delete(oldest);
      recentDeliveries.add(key);
      sessions.delivered(announcement.id);
    }
  }

  function queueProgress(progress: VoiceProgress): void {
    const key = sessionEventKey(progress.ref, progress.id);
    if (disposed || recentProgress.has(key)) return;
    recentProgress.add(key);
    const oldest = recentProgress.values().next().value;
    if (recentProgress.size > RECENT_DELIVERIES && oldest !== undefined) recentProgress.delete(oldest);
    pendingProgress.set(voiceSessionKey(progress.ref), { progress, queuedAtTurn: userTurns });
    changed();
  }

  function flushProgress(): void {
    const attempt = active;
    for (const [key, { progress, queuedAtTurn }] of pendingProgress) {
      const binding = attempt?.bindings.get(key);
      if (!binding) { pendingProgress.delete(key); continue; }
      if (!canFlush(attempt)) return;
      if (settings?.updates === 'after-you-speak' && userTurns === queuedAtTurn) return;
      const title = summaries.find(summary => sameVoiceSession(summary.ref, progress.ref))?.title ?? 'the session';
      if (!appendContext(attempt, progressText(title, progress.text), 'commentary', binding)) return;
      attempt.userSpoke = false;
      pendingProgress.delete(key);
    }
  }

  function canFlush(attempt: Attempt | undefined): attempt is Attempt {
    return !!attempt?.ready && !talking() && !attempt.speech.userSpeaking && !attempt.speech.speaking
      && !attempt.delegations?.pending && attempt.replyTimer === undefined;
  }

  function fail(attempt: Attempt, message: string): void {
    if (active === attempt) end(message);
  }

  function end(failure?: string): void {
    const attempt = active;
    active = undefined;
    pendingProgress.clear();
    inCall = callMuted = false;
    gesture = resetGesture(gesture);
    clear(hintTimer);
    clear(warmTimer);
    hintTimer = warmTimer = undefined;
    showKeyHint = false;
    error = failure;
    settingsNotice = settingsError = undefined;
    if (attempt) {
      if (attempt.created) {
        closing = attempt.created.then(peer => peer?.close(), () => {}).catch(() => log?.('Could not close the voice audio peer'));
      }
      clear(attempt.connectTimer);
      clearReplyWait(attempt);
      attempt.abort.abort();
      attempt.speech.close();
      for (const dispose of attempt.dispose) dispose();
      finishCaption('user');
      finishCaption('felan');
      // The next peer cannot finalize any captions from this peer.
      captions.turnDone('user', undefined);
      captions.turnDone('felan', undefined);
      if (attempt.micMuted === false) {
        try { attempt.peer?.setInputMuted(true); } catch { log?.('Could not mute the closing voice audio peer'); }
      }
      publishLevel(SILENCE);
    }
    changed();
  }

  function close(): Promise<void> {
    if (shutdown) return shutdown;
    disposed = true;
    for (const dispose of unsubscribe) dispose();
    pendingAnnouncements.clear();
    clear(choicesTimer);
    clear(statusTimer);
    configureMonitor(false);
    end();
    levelListeners.clear();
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

function sessionEventKey(ref: VoiceSessionRef, id: string): string {
  return JSON.stringify([voiceSessionKey(ref), id]);
}
