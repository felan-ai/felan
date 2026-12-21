import { VOICE_LANGUAGES } from '@felan-ai/voice-protocol';
import type { VoiceModel } from '@felan-ai/session-protocol';
import { type VoiceSettings, type VoiceSettingsUpdate, type VoiceLanguage, type VoiceUpdateDelivery } from '../contracts.js';

const NO_MODEL = 'No voice model is available. Run /login and sign in to OpenAI Codex.';
const modelRef = (model: VoiceModel) => `${model.provider}/${model.id}`;

/** Saved settings win; without them, the first model the daemon can use, with the provider's default voice. */
export function resolveVoiceSettings(config: StoredVoiceSettings | undefined, models: readonly VoiceModel[]): VoiceSettings {
  const saved = voiceSettingsFromConfig(config);
  if (saved) return saved;
  const model = models.find(candidate => candidate.available);
  if (!model) throw new Error(models.find(candidate => candidate.reason)?.reason ?? NO_MODEL);
  return { provider: model.provider, model: model.id, ...(config?.language ? { language: config.language } : {}),
    key: configuredVoiceKey(config?.key), updates: config?.updates ?? 'immediate' };
}

/**
 * Switching models drops a saved voice the new model lacks.
 * Throws a message fit for the user when the change names an unknown or signed-out model, a voice or a language.
 */
export function applyVoiceSettingsUpdate(config: StoredVoiceSettings | undefined, models: readonly VoiceModel[], update: VoiceSettingsUpdate): StoredVoiceSettings {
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
    ...(update.key !== undefined ? { key: update.key } : {}),
    ...(update.updates ? { updates: update.updates } : {}),
  };
}

export function defaultVoiceKey(): 'right-option' | 'f8' {
  return process.platform === 'darwin' ? 'right-option' : 'f8';
}

export function configuredVoiceKey(key: string | undefined): string {
  return key && (key !== 'right-option' || process.platform === 'darwin') ? key : defaultVoiceKey();
}

export interface StoredVoiceSettings {
  readonly model?: string;
  readonly voice?: string;
  readonly key?: string;
  readonly updates?: VoiceUpdateDelivery;
  readonly language?: VoiceLanguage;
}

/** Undefined until a voice model is chosen in `/voice setup`. */
export function voiceSettingsFromConfig(config: StoredVoiceSettings | undefined): VoiceSettings | undefined {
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
