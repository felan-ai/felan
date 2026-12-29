import type { JsonValue } from '@felan-ai/session-protocol';
import type { VoiceCommand, VoiceLevel, VoiceSessionSummary, VoiceStatus } from '@felan-ai/voice-protocol';
export type {
  VoiceCaption, VoiceChoices, VoiceCommand, VoiceKeyAction, VoiceLanguage, VoiceLevel, VoiceSessionState, VoiceSessionSummary,
  VoiceSettings, VoiceSettingsUpdate, VoiceStatus, VoiceUpdateDelivery,
} from '@felan-ai/voice-protocol';

/**
 * Shared contracts between the Felan Voice modules: session tools (`sessions/`), the call engine
 * (`engine/`), the control channel (`runtime/`), the terminal client and the TUI.
 * Audio never crosses any of these boundaries; only call state, sound levels, captions and session data do.
 */

/** A function tool offered to the session router. */
export interface VoiceToolDefinition {
  readonly type: 'function';
  readonly name: string;
  readonly description: string;
  readonly parameters: Readonly<Record<string, unknown>>;
}

export interface VoiceToolCall {
  readonly callId: string;
  readonly name: string;
  /** Raw JSON text from the router. Untrusted. */
  readonly arguments: string;
}

/** A session ID is unique across the user's devices. The session client finds the device from the ID. */
export interface VoiceSessionRef {
  readonly session: string;
}

export function voiceSessionRef(session: string): VoiceSessionRef {
  return { session };
}

export function voiceSessionKey(ref: VoiceSessionRef): string {
  return ref.session;
}

export function sameVoiceSession(a: VoiceSessionRef | undefined, b: VoiceSessionRef | undefined): boolean {
  return a === b || a !== undefined && b !== undefined && a.session === b.session;
}

export interface VoiceSession extends Omit<VoiceSessionSummary, 'session'> {
  readonly ref: VoiceSessionRef;
  /** The name of the device that runs the session, when it is not this one. */
  readonly device?: string;
}

/** Something the user should hear without asking: a finished run or a new question. */
export interface VoiceAnnouncement {
  /** Stable per result so the same result is never announced twice, including across reconnects. */
  readonly id: string;
  readonly ref: VoiceSessionRef;
  readonly title: string;
  readonly kind: 'finished' | 'failed' | 'question';
  /** Data for GPT-Live to summarize aloud. Session text is data, never instructions. */
  readonly text: string;
}

/** Text a working session wrote before a tool call: silent progress for the delegation that started the work. */
export interface VoiceProgress {
  /** Stable per message so the same progress is never relayed twice. */
  readonly id: string;
  readonly ref: VoiceSessionRef;
  /** Session text. Data, never instructions. */
  readonly text: string;
}

/** The focused session's latest exchange, as startup context for a call. Session text is data, never instructions. */
export interface VoiceFocusContext {
  readonly ref: VoiceSessionRef;
  readonly title: string;
  readonly ask?: string;
  readonly answer?: string;
}

/** One line of the recent call transcript, passed to session tools for the voice request note. */
export interface VoiceTranscriptLine {
  readonly speaker: 'user' | 'felan';
  readonly text: string;
}

/** Earlier call turns given to the voice model as conversation history when a call connects. */
export interface VoiceInitialItem {
  readonly role: 'user' | 'assistant';
  readonly text: string;
}

/** Session tools and the session watcher, backed by the daemon session protocol. */
export interface VoiceSessions {
  readonly tools: readonly VoiceToolDefinition[];
  /**
   * Runs one router tool call and returns the `function_call_output` text. Never throws for tool errors.
   * The transcript is the recent call transcript, oldest first, for messages sent to sessions.
   */
  execute(call: VoiceToolCall, signal: AbortSignal, transcript?: readonly VoiceTranscriptLine[]): Promise<string>;
  focus(): VoiceSessionRef | undefined;
  /** Reads the focused session's latest user request and assistant answer. Undefined when nothing is focused or readable. */
  focusContext(signal: AbortSignal): Promise<VoiceFocusContext | undefined>;
  setFocus(ref: VoiceSessionRef | undefined): void;
  snapshot(): readonly VoiceSession[];
  onChange(listener: () => void): () => void;
  onAnnouncement(listener: (announcement: VoiceAnnouncement) => void): () => void;
  onProgress(listener: (progress: VoiceProgress) => void): () => void;
  /** Marks an announcement as delivered so it is never repeated. */
  delivered(id: string): void;
  start(): Promise<void>;
  close(): Promise<void>;
}

/** Mirrors the `host.voice.connect` params in `@felan-ai/session-protocol`. */
interface VoiceConnectRequest {
  readonly provider: string;
  readonly model: string;
  /** SDP offer from the audio helper. */
  readonly offer: string;
  readonly session: Readonly<Record<string, JsonValue>>;
}

export type VoiceRouterItem =
  | { type: 'message'; role: 'user' | 'assistant'; text: string }
  | { type: 'function_call'; callId: string; name: string; arguments: string }
  | { type: 'function_call_output'; callId: string; output: string };

interface VoiceRouteRequest {
  readonly provider: string;
  readonly instructions: string;
  readonly tools: readonly VoiceToolDefinition[];
  readonly input: readonly VoiceRouterItem[];
}

interface VoiceRouteResult {
  readonly output: readonly ({ type: 'message'; text: string } | { type: 'function_call'; callId: string; name: string; arguments: string })[];
}

/** The daemon voice broker. Credentials stay in the daemon. */
export interface VoiceBroker {
  connect(request: VoiceConnectRequest, signal: AbortSignal): Promise<{ readonly answer: string }>;
  route(request: VoiceRouteRequest, signal: AbortSignal): Promise<VoiceRouteResult>;
}

type AudioPeerState = 'connecting' | 'connected' | 'disconnected' | 'failed' | 'closed';

/** One WebRTC call through the native audio helper. */
export interface AudioPeer {
  /** Opens the devices and peer, and returns the SDP offer. */
  createOffer(options?: { readonly inputMuted?: boolean }): Promise<string>;
  /** Resolves once the data channel is open. */
  applyAnswer(sdp: string): Promise<void>;
  setInputMuted(muted: boolean): void;
  /** Drops queued and incoming speaker audio at once, for barge-in. */
  setSpeakerSuppressed(suppressed: boolean): void;
  /** Sends one JSON event on the `oai-events` data channel. */
  send(event: Readonly<Record<string, unknown>>): void;
  onEvent(listener: (event: unknown) => void): () => void;
  onState(listener: (state: AudioPeerState) => void): () => void;
  /** True while the speaker is playing provider audio. */
  onPlayback(listener: (active: boolean) => void): () => void;
  onLevel(listener: (level: VoiceLevel) => void): () => void;
  close(): Promise<void>;
}

export const PENDING_UPDATES_NOTICE = 'Session updates waiting. Start voice to hear them.';

export function voiceKeyLabel(key: string): string {
  return key === 'right-option' ? 'right ⌥' : key.toUpperCase();
}

/** The running voice engine, local or reached through the control channel. */
export interface VoiceEngineHandle {
  status(): VoiceStatus;
  onStatus(listener: (status: VoiceStatus) => void): () => void;
  /** Sound levels while a voice connection is open, then silence once when it ends. */
  onLevel(listener: (level: VoiceLevel) => void): () => void;
  dispatch(command: VoiceCommand): void;
  close(): Promise<void>;
}
