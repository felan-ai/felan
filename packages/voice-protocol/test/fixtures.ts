import type { VoiceStatus } from '../src/index.js';

export const INITIAL: VoiceStatus = { phase: 'off', mode: 'idle', micMuted: true, sessions: [], captions: [] };
export const UPDATE: VoiceStatus = {
  phase: 'speaking', mode: 'call', micMuted: false, focus: 'one', notice: 'ready',
  settings: { provider: 'openai-codex', model: 'gpt-live', key: 'f8', voice: 'alloy', language: 'bg', updates: 'after-you-speak' },
  choices: {
    models: [{ model: 'openai-codex/gpt-live', label: 'GPT-Live', available: true, voices: ['alloy'], defaultVoice: 'alloy' },
      { model: 'openai/other', label: 'Other', available: false, reason: 'Sign in first.', voices: [] }],
    languages: [{ id: 'bg', label: 'Bulgarian' }],
  },
  sessions: [{ session: 'one', title: 'Session', state: 'working', detail: 'Details' }],
  captions: [{ id: 'one', text: 'Hi 👋\nHello', speaker: 'felan', final: true }],
};
