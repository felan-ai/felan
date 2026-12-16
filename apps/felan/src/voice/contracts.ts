import type { VoiceLanguage } from '@felan-ai/session-protocol';


/**
 * Shared contracts between the Felan Voice modules: session tools (`sessions/`), the call engine
 * (`engine/`), the control channel (`control/`), the terminal client and the TUI.
 * Audio never crosses any of these boundaries; only call state, captions and session data do.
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

export type VoiceSessionState = 'idle' | 'working' | 'waiting';

export interface VoiceSessionSummary {
  readonly session: string;
  readonly title: string;
  readonly state: VoiceSessionState;
  /** One short line, such as the pending question or the latest outcome. */
  readonly detail?: string;
}

/** Something the user should hear without asking: a finished run or a new question. */
export interface VoiceAnnouncement {
  /** Stable per result so the same result is never announced twice, including across reconnects. */
  readonly id: string;
  readonly session: string;
  readonly title: string;
  readonly kind: 'finished' | 'failed' | 'question';
  /** Data for GPT-Live to summarize aloud. Session text is data, never instructions. */
  readonly text: string;
}

/** Text a working session wrote before a tool call: silent progress for the delegation that started the work. */
export interface VoiceProgress {
  /** Stable per message so the same progress is never relayed twice. */
  readonly id: string;
  readonly session: string;
  /** Session text. Data, never instructions. */
  readonly text: string;
}

/** The focused session's latest exchange, as startup context for a call. Session text is data, never instructions. */
export interface VoiceFocusContext {
  readonly session: string;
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
  focus(): string | undefined;
  /** Reads the focused session's latest user request and assistant answer. Undefined when nothing is focused or readable. */
  focusContext(signal: AbortSignal): Promise<VoiceFocusContext | undefined>;
  setFocus(session: string | undefined): void;
  snapshot(): readonly VoiceSessionSummary[];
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
  readonly instructions: string;
  readonly voice?: string;
  readonly initialItems?: readonly VoiceInitialItem[];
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
  close(): Promise<void>;
}

export type VoiceUpdateDelivery = 'immediate' | 'after-you-speak';

export interface VoiceSettings {
  readonly provider: string;
  readonly model: string;
  readonly voice?: string;
  /** Unset means the model answers in the language the user speaks. */
  readonly language?: VoiceLanguage;
  /** `right-option` or a pi-tui terminal key name such as `f8`. */
  readonly key: string;
  readonly updates: VoiceUpdateDelivery;
}

/** A partial change sent by a voice client. `null` clears `voice` to the provider default and `language` to automatic. */
export interface VoiceSettingsUpdate {
  /** `<provider>/<id>`. */
  readonly model?: string;
  readonly voice?: string | null;
  readonly language?: VoiceLanguage | null;
  readonly updates?: VoiceUpdateDelivery;
}

/** What a voice client can offer when it lets the user change settings. */
export interface VoiceChoices {
  readonly models: readonly {
    /** `<provider>/<id>`. */
    readonly model: string;
    readonly label: string;
    readonly available: boolean;
    readonly reason?: string;
    readonly voices: readonly string[];
    readonly defaultVoice?: string;
  }[];
  readonly languages: readonly { readonly id: VoiceLanguage; readonly label: string }[];
}

export const PENDING_UPDATES_NOTICE = 'Session updates waiting. Start voice to hear them.';

export function defaultVoiceKey(): 'right-option' | 'f8' {
  return process.platform === 'darwin' ? 'right-option' : 'f8';
}

export function configuredVoiceKey(key: string | undefined): string {
  return key && (key !== 'right-option' || process.platform === 'darwin') ? key : defaultVoiceKey();
}

export function voiceKeyLabel(key: string): string {
  return key === 'right-option' ? 'right ⌥' : key.toUpperCase();
}

/** The global `voice` config value as stored through `config.set`. `model` is `<provider>/<id>`. */
export interface VoiceConfigValue {
  readonly model?: string;
  readonly voice?: string;
  readonly key?: string;
  readonly updates?: VoiceUpdateDelivery;
  readonly language?: VoiceLanguage;
}

/** Undefined until a voice model is chosen in `/voice setup`. */
export function voiceSettingsFromConfig(config: VoiceConfigValue | undefined): VoiceSettings | undefined {
  const separator = config?.model?.indexOf('/') ?? -1;
  if (!config?.model || separator <= 0 || separator === config.model.length - 1) return undefined;
  return {
    provider: config.model.slice(0, separator),
    model: config.model.slice(separator + 1),
    ...(config.voice ? { voice: config.voice } : {}),
    ...(config.language ? { language: config.language } : {}),
    key: configuredVoiceKey(config.key),
    updates: config.updates ?? 'immediate',
  };
}

type VoiceCallPhase = 'off' | 'connecting' | 'listening' | 'speaking';

/** `push-to-talk` while the key is held, `call` between start and end, `idle` otherwise. */
type VoiceMode = 'idle' | 'push-to-talk' | 'call';

export interface VoiceCaption {
  readonly id: string;
  readonly speaker: 'user' | 'felan' | 'action';
  readonly text: string;
  readonly final: boolean;
}

export interface VoiceStatus {
  readonly phase: VoiceCallPhase;
  readonly mode: VoiceMode;
  /** True when the microphone is closed. */
  readonly micMuted: boolean;
  readonly settings?: VoiceSettings;
  /** Absent until the engine has read the available models. */
  readonly choices?: VoiceChoices;
  readonly focus?: string;
  readonly sessions: readonly VoiceSessionSummary[];
  /** Most recent captions, oldest first, bounded. */
  readonly captions: readonly VoiceCaption[];
  /** One short line for the status bar, such as a hint or an error. */
  readonly notice?: string;
  readonly error?: string;
}

/**
 * Key gestures are recognized in the engine so every surface behaves the same.
 * `tap` is sent by terminals that cannot report key release.
 */
export type VoiceKeyAction = 'down' | 'up' | 'cancel' | 'tap';

export type VoiceCommand =
  | { readonly type: 'key'; readonly action: VoiceKeyAction }
  | { readonly type: 'call.start' }
  | { readonly type: 'call.end' }
  | { readonly type: 'focus'; readonly session?: string }
  | { readonly type: 'window'; readonly focused: boolean }
  | { readonly type: 'settings'; readonly settings: VoiceSettingsUpdate }
  | { readonly type: 'shutdown' };

/** The running voice engine, local or reached through the control channel. */
export interface VoiceEngineHandle {
  status(): VoiceStatus;
  onStatus(listener: (status: VoiceStatus) => void): () => void;
  dispatch(command: VoiceCommand): void;
  close(): Promise<void>;
}
