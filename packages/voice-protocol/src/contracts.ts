import type { VoiceLanguage } from './languages.js';

export type VoiceSessionState = 'idle' | 'working' | 'waiting';

export interface VoiceSessionSummary {
  readonly session: string;
  readonly title: string;
  readonly state: VoiceSessionState;
  readonly detail?: string;
}

export type VoiceUpdateDelivery = 'immediate' | 'after-you-speak';

export interface VoiceSettings {
  readonly provider: string;
  readonly model: string;
  readonly voice?: string;
  readonly language?: VoiceLanguage;
  readonly key: string;
  readonly updates: VoiceUpdateDelivery;
}

/** Null clears voice to the provider default and language to automatic. */
export interface VoiceSettingsUpdate {
  readonly model?: string;
  readonly voice?: string | null;
  readonly key?: string;
  readonly language?: VoiceLanguage | null;
  readonly updates?: VoiceUpdateDelivery;
}

export interface VoiceChoices {
  readonly models: readonly {
    readonly model: string;
    readonly label: string;
    readonly available: boolean;
    readonly reason?: string;
    readonly voices: readonly string[];
    readonly defaultVoice?: string;
  }[];
  readonly languages: readonly { readonly id: VoiceLanguage; readonly label: string }[];
}

type VoiceCallPhase = 'off' | 'connecting' | 'listening' | 'speaking';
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
  readonly micMuted: boolean;
  readonly settings?: VoiceSettings;
  readonly choices?: VoiceChoices;
  readonly focus?: string;
  readonly sessions: readonly VoiceSessionSummary[];
  readonly captions: readonly VoiceCaption[];
  readonly notice?: string;
  readonly error?: string;
}

/** Sound levels from 0 (silent, or -60 dBFS and below) to 1 (full scale). */
export interface VoiceLevel {
  /** The microphone. 0 while it is muted. */
  readonly input: number;
  /** The audio sent to the speaker. */
  readonly output: number;
}

/** Terminals that cannot report key release send tap. The engine recognizes gestures. */
export type VoiceKeyAction = 'down' | 'up' | 'cancel' | 'tap';

export type VoiceCommand =
  | { readonly type: 'key'; readonly action: VoiceKeyAction }
  | { readonly type: 'call.start' }
  | { readonly type: 'call.end' }
  | { readonly type: 'mute'; readonly muted: boolean }
  | { readonly type: 'focus'; readonly session?: string }
  | { readonly type: 'window'; readonly focused: boolean }
  | { readonly type: 'settings'; readonly settings: VoiceSettingsUpdate }
  | { readonly type: 'shutdown' };
