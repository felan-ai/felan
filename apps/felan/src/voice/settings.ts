import type { VoiceConfig, VoiceModel } from '@felan-ai/session-protocol';
import { configuredVoiceKey, voiceSettingsFromConfig, type VoiceSettings } from './contracts.js';

const NO_MODEL = 'No voice model is available. Run /login and sign in to OpenAI Codex.';

/** Saved settings win; without them, the first model the daemon can use, with the provider's default voice. */
export function resolveVoiceSettings(config: VoiceConfig | undefined, models: readonly VoiceModel[]): VoiceSettings {
  const saved = voiceSettingsFromConfig(config);
  if (saved) return saved;
  const model = models.find(candidate => candidate.available);
  if (!model) throw new Error(models.find(candidate => candidate.reason)?.reason ?? NO_MODEL);
  return { provider: model.provider, model: model.id, key: configuredVoiceKey(config?.key), updates: config?.updates ?? 'immediate' };
}
