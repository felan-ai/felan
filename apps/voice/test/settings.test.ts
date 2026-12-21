import type { VoiceModel } from '@felan-ai/session-protocol';
import { expect, it } from 'vitest';
import { voiceChoices } from '../src/engine/settings.js';
import { applyVoiceSettingsUpdate } from '../src/runtime/settings.js';

const live: VoiceModel = { provider: 'openai-codex', id: 'gpt-live', label: 'GPT-Live', login: 'Codex', billing: 'plan', available: true,
  voices: ['alloy', 'cove'], defaultVoice: 'alloy' };
const other: VoiceModel = { ...live, provider: 'openai', id: 'other', label: 'Other', billing: 'api', voices: ['marin'], defaultVoice: undefined };
const signedOut: VoiceModel = { ...other, id: 'signed-out', available: false, reason: 'Sign in first.' };
const models = [live, other, signedOut];

it('merges a partial change and keeps fields the client did not send', () => {
  const saved = { model: 'openai-codex/gpt-live', voice: 'cove', key: 'f9', updates: 'immediate' as const };
  expect(applyVoiceSettingsUpdate(saved, models, { language: 'bg' })).toEqual({ ...saved, language: 'bg' });
  expect(applyVoiceSettingsUpdate(saved, models, { key: 'f12' })).toEqual({ ...saved, key: 'f12' });
  expect(applyVoiceSettingsUpdate({ ...saved, language: 'bg' }, models, { language: null, voice: null, updates: 'after-you-speak' }))
    .toEqual({ model: 'openai-codex/gpt-live', key: 'f9', updates: 'after-you-speak' });
});

it('drops a voice the new model lacks and leaves the model unpinned when only the language changes', () => {
  expect(applyVoiceSettingsUpdate({ model: 'openai-codex/gpt-live', voice: 'cove' }, models, { model: 'openai/other' })).toEqual({ model: 'openai/other' });
  expect(applyVoiceSettingsUpdate(undefined, models, { language: 'de', voice: 'cove' })).toEqual({ language: 'de', voice: 'cove' });
});

it('rejects unknown and signed-out models, unknown voices and unknown languages', () => {
  expect(() => applyVoiceSettingsUpdate(undefined, models, { model: 'openai/missing' })).toThrow('Unknown voice model.');
  expect(() => applyVoiceSettingsUpdate(undefined, models, { model: 'openai/signed-out' })).toThrow('Sign in first.');
  expect(() => applyVoiceSettingsUpdate(undefined, models, { voice: 'marin' })).toThrow('Unknown voice for this model.');
  expect(() => applyVoiceSettingsUpdate(undefined, models, { language: 'xx' as never })).toThrow('Unknown voice language.');
});

it('describes models by reference with their voices, plus every language', () => {
  const choices = voiceChoices([live, signedOut]);
  expect(choices.models).toEqual([
    { model: 'openai-codex/gpt-live', label: 'GPT-Live · gpt-live — Codex · signed in · plan usage', available: true, voices: ['alloy', 'cove'], defaultVoice: 'alloy' },
    { model: 'openai/signed-out', label: 'Other · signed-out — Codex · not signed in · API billing', available: false, reason: 'Sign in first.', voices: ['marin'] },
  ]);
  expect(choices.languages).toContainEqual({ id: 'bg', label: 'Bulgarian' });
});
