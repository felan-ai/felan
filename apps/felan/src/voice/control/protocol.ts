import { statSync } from 'node:fs';
import type { Socket } from 'node:net';
import { fileURLToPath } from 'node:url';
import { FELAN_VERSION } from '../../version.js';
import { VOICE_LANGUAGES } from '@felan-ai/session-protocol';
import type { VoiceCommand, VoiceSettings, VoiceStatus, VoiceUpdateDelivery } from '../contracts.js';

const MAX_FRAME = 256 * 1024;
export const HANDSHAKE_TIMEOUT_MS = 10_000;
/** Client hello. Engines answer with their build so clients can replace one left over from an earlier install or rebuild. */
export const HELLO = encodeVoiceFrame({ type: 'hello', protocol: 1 });
// Packed npm files share a fixed mtime, so the version tells installs apart and the mtime tells local rebuilds apart.
const WINDOW_COMMANDS = '-window';
export const VOICE_BUILD = `${FELAN_VERSION}+${Math.trunc(statSync(fileURLToPath(import.meta.url)).mtimeMs)}${WINDOW_COMMANDS}`;
export const supportsWindowCommands = (build: string | undefined) => build?.endsWith(WINDOW_COMMANDS) === true;
export const engineHello = (build: string) => encodeVoiceFrame({ type: 'hello', protocol: 1, build });

function fields(value: unknown, ...keys: string[]): value is Record<string, unknown> {
  return value !== null && typeof value === 'object' && !Array.isArray(value)
    && Object.keys(value).every(key => keys.includes(key));
}

function optionalString(value: unknown): boolean {
  return value === undefined || typeof value === 'string';
}

const isLanguage = (value: unknown) => VOICE_LANGUAGES.some(language => language.id === value);
const isUpdates = (value: unknown) => value === 'immediate' || value === 'after-you-speak';
const strings = (value: unknown) => Array.isArray(value) && value.every(item => typeof item === 'string');

function isSettingsUpdate(value: unknown): boolean {
  return fields(value, 'model', 'voice', 'language', 'updates') && Object.keys(value).length > 0
    && optionalString(value.model) && (value.voice === null || optionalString(value.voice))
    && (value.language === undefined || value.language === null || isLanguage(value.language))
    && (value.updates === undefined || isUpdates(value.updates));
}

function isChoices(value: unknown): boolean {
  return fields(value, 'models', 'languages')
    && Array.isArray(value.models) && value.models.every(model => fields(model, 'model', 'label', 'available', 'reason', 'voices', 'defaultVoice')
      && typeof model.model === 'string' && typeof model.label === 'string' && typeof model.available === 'boolean'
      && optionalString(model.reason) && strings(model.voices) && optionalString(model.defaultVoice))
    && Array.isArray(value.languages) && value.languages.every(language => fields(language, 'id', 'label')
      && isLanguage(language.id) && typeof language.label === 'string');
}

export function readHello(value: unknown): { build?: string } | undefined {
  if (!fields(value, 'type', 'protocol', 'build') || value.type !== 'hello' || value.protocol !== 1) return undefined;
  if (value.build === undefined) return {};
  return typeof value.build === 'string' && value.build.length <= 256 ? { build: value.build } : undefined;
}

function isVoiceCommand(value: unknown): value is VoiceCommand {
  if (!fields(value, 'type', 'action', 'session', 'focused', 'settings')) return false;
  switch (value.type) {
    case 'key':
      return fields(value, 'type', 'action')
        && (value.action === 'down' || value.action === 'up' || value.action === 'tap' || value.action === 'cancel');
    case 'focus':
      return fields(value, 'type', 'session') && optionalString(value.session);
    case 'window':
      return fields(value, 'type', 'focused') && typeof value.focused === 'boolean';
    case 'settings':
      return fields(value, 'type', 'settings') && isSettingsUpdate(value.settings);
    case 'call.start':
    case 'call.end':
    case 'shutdown':
      return fields(value, 'type');
    default:
      return false;
  }
}

export function readCommand(value: unknown): VoiceCommand | undefined {
  if (fields(value, 'type', 'command') && value.type === 'command' && isVoiceCommand(value.command)) return value.command;
}

export function commandFrame(command: VoiceCommand): Buffer {
  if (!isVoiceCommand(command)) throw new Error('Invalid voice control command.');
  return encodeVoiceFrame({ type: 'command', command });
}

type WireVoiceStatus = Omit<VoiceStatus, 'settings'> & {
  readonly settings?: Omit<VoiceSettings, 'updates'> & { readonly updates?: VoiceUpdateDelivery };
};

function isVoiceStatus(value: unknown): value is WireVoiceStatus {
  return fields(value, 'phase', 'mode', 'micMuted', 'settings', 'choices', 'focus', 'sessions', 'captions', 'notice', 'error')
    && (value.phase === 'off' || value.phase === 'connecting' || value.phase === 'listening' || value.phase === 'speaking')
    && (value.mode === 'idle' || value.mode === 'push-to-talk' || value.mode === 'call')
    && typeof value.micMuted === 'boolean'
    && optionalString(value.focus) && optionalString(value.notice) && optionalString(value.error)
    && (value.settings === undefined || (fields(value.settings, 'provider', 'model', 'key', 'voice', 'language', 'updates')
      && typeof value.settings.provider === 'string' && typeof value.settings.model === 'string'
      && typeof value.settings.key === 'string' && optionalString(value.settings.voice)
      && (value.settings.language === undefined || isLanguage(value.settings.language))
      && (value.settings.updates === undefined || isUpdates(value.settings.updates))))
    && (value.choices === undefined || isChoices(value.choices))
    && Array.isArray(value.sessions) && value.sessions.every(session => fields(session, 'session', 'title', 'state', 'detail')
      && typeof session.session === 'string' && typeof session.title === 'string' && optionalString(session.detail)
      && (session.state === 'idle' || session.state === 'working' || session.state === 'waiting'))
    && Array.isArray(value.captions) && value.captions.every(caption => fields(caption, 'id', 'speaker', 'text', 'final')
      && typeof caption.id === 'string' && typeof caption.text === 'string' && typeof caption.final === 'boolean'
      && (caption.speaker === 'user' || caption.speaker === 'felan' || caption.speaker === 'action'));
}

export function readStatus(value: unknown): VoiceStatus | undefined {
  if (!fields(value, 'type', 'status') || value.type !== 'status' || !isVoiceStatus(value.status)) return undefined;
  const { settings, ...status } = value.status;
  return { ...status, ...(settings ? { settings: { ...settings, updates: settings.updates ?? 'immediate' } } : {}) };
}

export function statusFrame(status: VoiceStatus): Buffer {
  if (!isVoiceStatus(status)) throw new Error('Invalid voice control status.');
  return encodeVoiceFrame({ type: 'status', status });
}

function encodeVoiceFrame(value: unknown): Buffer {
  const json = JSON.stringify(value);
  if (Buffer.byteLength(json) >= MAX_FRAME) throw new Error('Voice control frame exceeds 256 KiB.');
  return Buffer.from(`${json}\n`);
}

export function sendVoiceFrame(socket: Socket, frame: Buffer): void {
  if (socket.destroyed) return;
  if (socket.writableLength + frame.length > 2 * MAX_FRAME) socket.destroy();
  else socket.write(frame);
}

export function receiveVoiceFrames(socket: Socket, onFrame: (value: unknown) => void): void {
  const decoder = new TextDecoder('utf-8', { fatal: true, ignoreBOM: true });
  let pending: Buffer | undefined;
  let size = 0;
  socket.on('data', (chunk: Buffer) => {
    try {
      for (let start = 0; start < chunk.length && !socket.destroyed;) {
        const newline = chunk.indexOf(10, start);
        const bytes = chunk.subarray(start, newline === -1 ? chunk.length : newline);
        const total = size + bytes.length;
        if (total >= MAX_FRAME) throw new Error('Voice control frame exceeds 256 KiB.');
        if (newline === -1) {
          pending ??= Buffer.allocUnsafe(MAX_FRAME);
          bytes.copy(pending, size);
          size = total;
          break;
        }
        let line = bytes;
        if (size && pending) {
          bytes.copy(pending, size);
          line = pending.subarray(0, total);
        }
        size = 0;
        start = newline + 1;
        onFrame(JSON.parse(decoder.decode(line)) as unknown);
      }
    } catch (error) {
      socket.destroy(new Error('Invalid voice control frame.', { cause: error }));
    }
  });
}
