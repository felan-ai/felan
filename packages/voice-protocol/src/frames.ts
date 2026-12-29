import { Value } from 'typebox/value';
import type { VoiceChoices, VoiceCommand, VoiceLevel, VoiceSettings, VoiceStatus, VoiceUpdateDelivery } from './contracts.js';
import type { VoiceFeature } from './features.js';
import { commandFrameSchema, statusFrameSchema, VOICE_PROTOCOL_SCHEMAS } from './schemas.js';

export const MAX_VOICE_FRAME_BYTES = 256 * 1024;

type WireVoiceStatus = Omit<VoiceStatus, 'settings' | 'choices'> & {
  readonly settings?: Omit<VoiceSettings, 'updates'> & { readonly updates?: VoiceUpdateDelivery };
  readonly choices?: Omit<VoiceChoices, 'languages'> & { readonly languages?: VoiceChoices['languages'] };
};

export function statusFrame(status: VoiceStatus, features: readonly VoiceFeature[]): { readonly type: 'status'; readonly status: WireVoiceStatus } {
  if (!Value.Check(VOICE_PROTOCOL_SCHEMAS.statusFrame, { type: 'status', status })) throw new Error('Invalid voice control status.');
  const { settings, choices, ...base } = status;
  let wireSettings: WireVoiceStatus['settings'];
  let wireChoices: WireVoiceStatus['choices'];
  if (features.includes('settings') && settings) {
    const { language, updates, ...baseSettings } = settings;
    wireSettings = {
      ...baseSettings,
      ...(features.includes('language') && language !== undefined ? { language } : {}),
      ...(features.includes('updates') && updates !== undefined ? { updates } : {}),
    };
  }
  if (features.includes('settings') && choices) {
    const { languages, ...baseChoices } = choices;
    wireChoices = { ...baseChoices, ...(features.includes('language') && languages !== undefined ? { languages } : {}) };
  }
  return {
    type: 'status',
    status: { ...base, ...(wireSettings ? { settings: wireSettings } : {}), ...(wireChoices ? { choices: wireChoices } : {}) },
  };
}

export function parseStatusFrame(value: unknown, features: readonly VoiceFeature[]): VoiceStatus | undefined {
  if (!Value.Check(statusFrameSchema(features), value)) return undefined;
  const { settings, choices, ...status } = (value as { status: WireVoiceStatus }).status;
  return {
    ...status,
    ...(settings ? { settings: { ...settings, updates: settings.updates ?? 'immediate' } } : {}),
    ...(choices ? { choices: { ...choices, languages: choices.languages ?? [] } } : {}),
  };
}

/** Send this only to a peer that negotiated `levels`. */
export function levelFrame({ input, output }: VoiceLevel): { readonly type: 'level' } & VoiceLevel {
  const frame = { type: 'level', input, output } as const;
  if (!Value.Check(VOICE_PROTOCOL_SCHEMAS.levelFrame, frame)) throw new Error('Invalid voice control level.');
  return frame;
}

export function parseLevelFrame(value: unknown): VoiceLevel | undefined {
  return Value.Check(VOICE_PROTOCOL_SCHEMAS.levelFrame, value) ? { input: value.input, output: value.output } : undefined;
}

export function commandFrame(command: VoiceCommand, features: readonly VoiceFeature[]): { readonly type: 'command'; readonly command: VoiceCommand } {
  const frame = { type: 'command', command } as const;
  if (!Value.Check(VOICE_PROTOCOL_SCHEMAS.commandFrame, frame) || !validSettingsKey(command)) throw new Error('Invalid voice control command.');
  if (!Value.Check(commandFrameSchema(features), frame)) throw new Error(`The connected Felan Voice does not support this ${command.type} command.`);
  return frame;
}

export function parseCommandFrame(value: unknown, features: readonly VoiceFeature[]): VoiceCommand | undefined {
  if (Value.Check(commandFrameSchema(features), value) && validSettingsKey(value.command)) return value.command;
  return undefined;
}

const encoder = new TextEncoder();

function validSettingsKey(command: VoiceCommand): boolean {
  const key = command.type === 'settings' ? command.settings.key : undefined;
  return key === undefined || ((key as string & { isWellFormed(): boolean }).isWellFormed() && encoder.encode(key).length <= 32);
}

export function encodeVoiceFrame(value: unknown): Uint8Array {
  const json = JSON.stringify(value);
  if (json === undefined) throw new Error('Invalid voice control frame.');
  const bytes = encoder.encode(json);
  if (bytes.length >= MAX_VOICE_FRAME_BYTES) throw new Error('Voice control frame exceeds 256 KiB.');
  const frame = new Uint8Array(bytes.length + 1);
  frame.set(bytes);
  frame[bytes.length] = 10;
  return frame;
}

/** A decoding error is fatal to the connection. Discard the decoder after push throws. */
export class VoiceFrameDecoder {
  private readonly decoder = new TextDecoder('utf-8', { fatal: true, ignoreBOM: true });
  private pending: Uint8Array | undefined;
  private size = 0;

  push(chunk: Uint8Array): unknown[] {
    const frames: unknown[] = [];
    for (let start = 0; start < chunk.length;) {
      const newline = chunk.indexOf(10, start);
      const bytes = chunk.subarray(start, newline === -1 ? chunk.length : newline);
      const total = this.size + bytes.length;
      if (total >= MAX_VOICE_FRAME_BYTES) throw new Error('Voice control frame exceeds 256 KiB.');
      if (newline === -1) {
        this.pending ??= new Uint8Array(MAX_VOICE_FRAME_BYTES);
        this.pending.set(bytes, this.size);
        this.size = total;
        break;
      }
      let line = bytes;
      if (this.size && this.pending) {
        this.pending.set(bytes, this.size);
        line = this.pending.subarray(0, total);
      }
      this.size = 0;
      start = newline + 1;
      frames.push(JSON.parse(this.decoder.decode(line)) as unknown);
    }
    return frames;
  }
}
