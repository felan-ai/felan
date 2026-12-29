export const PROTOCOL_VERSION = 1;
export const MAX_LINE_BYTES = 512 * 1024;
export const MAX_MESSAGE_BYTES = 64 * 1024;
export const MAX_DEVICE_ID_BYTES = 512;

export type VoiceHelperState = 'connecting' | 'connected' | 'disconnected' | 'failed' | 'closed';
export type VoiceKeyAction = 'down' | 'up' | 'cancel';

type VoiceKeyUnavailableReason = 'permission' | 'unsupported' | 'failed';
export type VoiceKeyMonitorStatus =
  | { readonly available: true }
  | { readonly available: false; readonly reason: VoiceKeyUnavailableReason; readonly message: string };

export type VoiceKeyEvent =
  | { type: 'ready'; version: number }
  | { type: 'listening' }
  | { type: 'unavailable'; reason: VoiceKeyUnavailableReason; message: string }
  | { type: 'key'; action: VoiceKeyAction };

export interface VoiceHelperDevice {
  id: string;
  name: string;
  isDefault: boolean;
}

export interface VoiceHelperDevices {
  inputs: VoiceHelperDevice[];
  outputs: VoiceHelperDevice[];
}

/** Peak levels from 0 (silent, or -60 dBFS and below) to 1 (full scale). */
export interface VoiceHelperLevel {
  readonly input: number;
  readonly output: number;
}

export type Command =
  | { type: 'list_devices' | 'stop' | 'shutdown' }
  | { type: 'start'; microphone?: string; speaker?: string; input_muted?: boolean }
  | { type: 'apply_answer'; sdp: string }
  | { type: 'set_input_muted'; muted: boolean }
  | { type: 'set_speaker_suppressed'; suppressed: boolean }
  | { type: 'send_data'; message: string };

export type HelperEvent =
  | { type: 'ready'; version: number }
  | ({ type: 'devices' } & VoiceHelperDevices)
  | { type: 'offer'; sdp: string }
  | { type: 'state'; state: VoiceHelperState }
  | { type: 'data'; message: unknown }
  | { type: 'playback'; active: boolean }
  | ({ type: 'level' } & VoiceHelperLevel)
  | { type: 'error'; message: string }
  | { type: 'stopped' };

export function withinBytes(value: unknown, limit: number): value is string {
  return typeof value === 'string' && Buffer.byteLength(value) <= limit;
}

function record(value: unknown): value is Record<string, unknown> {
  return typeof value === 'object' && value !== null && !Array.isArray(value);
}

function levelValue(value: unknown): value is number {
  return typeof value === 'number' && value >= 0 && value <= 1;
}

function devices(value: unknown): VoiceHelperDevice[] {
  if (!Array.isArray(value)) throw new Error('Invalid voice helper device list');
  return value.map((device: unknown) => {
    if (!record(device) || Object.keys(device).length !== 3 || !withinBytes(device.id, MAX_DEVICE_ID_BYTES)
      || typeof device.name !== 'string' || typeof device.is_default !== 'boolean') {
      throw new Error('Invalid voice helper device');
    }
    return { id: device.id, name: device.name, isDefault: device.is_default };
  });
}

export function parseHelperEvent(line: string): HelperEvent {
  const event: unknown = JSON.parse(line);
  if (!record(event)) throw new Error('Invalid voice helper event');
  const fields = Object.keys(event).length;
  switch (event.type) {
    case 'ready':
      if (fields === 2 && typeof event.version === 'number' && Number.isSafeInteger(event.version)) {
        return { type: 'ready', version: event.version };
      }
      break;
    case 'devices':
      if (fields === 3) return { type: 'devices', inputs: devices(event.inputs), outputs: devices(event.outputs) };
      break;
    case 'offer':
      if (fields === 2 && withinBytes(event.sdp, MAX_MESSAGE_BYTES)) return { type: 'offer', sdp: event.sdp };
      break;
    case 'state': {
      const state = event.state;
      if (fields === 2 && (state === 'connecting' || state === 'connected' || state === 'disconnected'
        || state === 'failed' || state === 'closed')) return { type: 'state', state };
      break;
    }
    case 'data':
      if (fields === 2 && withinBytes(event.message, MAX_MESSAGE_BYTES)) {
        return { type: 'data', message: JSON.parse(event.message) as unknown };
      }
      break;
    case 'playback':
      if (fields === 2 && typeof event.active === 'boolean') return { type: 'playback', active: event.active };
      break;
    case 'level':
      if (fields === 3 && levelValue(event.input) && levelValue(event.output)) {
        return { type: 'level', input: event.input, output: event.output };
      }
      break;
    case 'error':
      if (fields === 2 && typeof event.message === 'string') return { type: 'error', message: event.message };
      break;
    case 'stopped':
      if (fields === 1) return { type: 'stopped' };
      break;
  }
  throw new Error('Invalid voice helper event');
}

export function parseVoiceKeyEvent(line: string): VoiceKeyEvent {
  const event: unknown = JSON.parse(line);
  if (!record(event)) throw new Error('Invalid voice key monitor event');
  const fields = Object.keys(event).length;
  switch (event.type) {
    case 'ready':
      if (fields === 2 && typeof event.version === 'number' && Number.isSafeInteger(event.version)) {
        return { type: 'ready', version: event.version };
      }
      break;
    case 'listening':
      if (fields === 1) return { type: 'listening' };
      break;
    case 'unavailable': {
      const reason = event.reason;
      if (fields === 3 && (reason === 'permission' || reason === 'unsupported' || reason === 'failed')
        && typeof event.message === 'string') return { type: 'unavailable', reason, message: event.message };
      break;
    }
    case 'key': {
      const action = event.action;
      if (fields === 2 && (action === 'down' || action === 'up' || action === 'cancel')) return { type: 'key', action };
      break;
    }
  }
  throw new Error('Invalid voice key monitor event');
}
