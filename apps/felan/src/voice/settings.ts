import { VOICE_LANGUAGES, type VoiceConfig, type VoiceModel } from '@felan-ai/session-protocol';
import { configuredVoiceKey, voiceSettingsFromConfig, type VoiceChoices, type VoiceSettings, type VoiceSettingsUpdate } from './contracts.js';

const NO_MODEL = 'No voice model is available. Run /login and sign in to OpenAI Codex.';
const modelRef = (model: VoiceModel) => `${model.provider}/${model.id}`;

/** Saved settings win; without them, the first model the daemon can use, with the provider's default voice. */
export function resolveVoiceSettings(config: VoiceConfig | undefined, models: readonly VoiceModel[]): VoiceSettings {
  const saved = voiceSettingsFromConfig(config);
  if (saved) return saved;
  const model = models.find(candidate => candidate.available);
  if (!model) throw new Error(models.find(candidate => candidate.reason)?.reason ?? NO_MODEL);
  return { provider: model.provider, model: model.id, ...(config?.language ? { language: config.language } : {}),
    key: configuredVoiceKey(config?.key), updates: config?.updates ?? 'immediate' };
}

export function voiceChoices(models: readonly VoiceModel[]): VoiceChoices {
  return {
    models: models.map(model => ({ model: modelRef(model), label: model.label, available: model.available,
      ...(model.reason ? { reason: model.reason } : {}), voices: model.voices, ...(model.defaultVoice ? { defaultVoice: model.defaultVoice } : {}) })),
    languages: VOICE_LANGUAGES,
  };
}

export function voiceLanguageLabel(id: string | undefined): string | undefined {
  return VOICE_LANGUAGES.find(language => language.id === id)?.label;
}

/**
 * Applies a client's change to the saved `voice` config. Switching models drops a voice the new model lacks.
 * Throws a message fit for the user when the change names an unknown or signed-out model, a voice or a language.
 */
export function applyVoiceSettingsUpdate(config: VoiceConfig | undefined, models: readonly VoiceModel[], update: VoiceSettingsUpdate): VoiceConfig {
  const ref = update.model ?? config?.model;
  // Without a saved model, calls use the first available one, so voices are checked against it.
  const model = ref ? models.find(candidate => modelRef(candidate) === ref) : models.find(candidate => candidate.available);
  if (update.model !== undefined && !model) throw new Error('Unknown voice model.');
  if (update.model !== undefined && update.model !== config?.model && !model!.available) {
    throw new Error(model!.reason ?? 'This voice model is unavailable. Check /login.');
  }
  const { voice: savedVoice, language: savedLanguage, ...rest } = config ?? {};
  let voice = update.voice === undefined ? savedVoice : update.voice ?? undefined;
  if (voice !== undefined && !model?.voices.includes(voice)) {
    if (update.voice) throw new Error('Unknown voice for this model.');
    voice = undefined;
  }
  const language = update.language === undefined ? savedLanguage : update.language ?? undefined;
  if (language !== undefined && !VOICE_LANGUAGES.some(candidate => candidate.id === language)) throw new Error('Unknown voice language.');
  return {
    ...rest, ...(ref ? { model: ref } : {}), ...(voice ? { voice } : {}), ...(language ? { language } : {}),
    ...(update.updates ? { updates: update.updates } : {}),
  };
}
