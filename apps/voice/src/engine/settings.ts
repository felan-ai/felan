import type { VoiceModel } from '@felan-ai/session-protocol';
import { VOICE_LANGUAGES } from '@felan-ai/voice-protocol';
import type { VoiceChoices } from '../contracts.js';

const modelRef = (model: VoiceModel) => `${model.provider}/${model.id}`;

export function voiceChoices(models: readonly VoiceModel[]): VoiceChoices {
  return {
    models: models.map(model => ({ model: modelRef(model), label: `${model.label} · ${model.id} — ${model.login} · ${model.available ? 'signed in' : 'not signed in'} · ${model.billing === 'plan' ? 'plan usage' : 'API billing'}`, available: model.available,
      ...(model.reason ? { reason: model.reason } : {}), voices: model.voices, ...(model.defaultVoice ? { defaultVoice: model.defaultVoice } : {}) })),
    languages: VOICE_LANGUAGES,
  };
}

export function voiceLanguageLabel(id: string | undefined): string | undefined {
  return VOICE_LANGUAGES.find(language => language.id === id)?.label;
}

