export const VOICE_PROTOCOL = 2;
export const VOICE_PROTOCOLS = [1, 2] as const;
export const VOICE_FEATURES = ['window', 'settings', 'language', 'updates'] as const;
export type VoiceFeature = typeof VOICE_FEATURES[number];

export function sharedFeatures(a: readonly string[], b: readonly string[]): VoiceFeature[] {
  return VOICE_FEATURES.filter(feature => a.includes(feature) && b.includes(feature));
}

/** Clients infer legacy engine features from the greeting. Engines grant legacy clients all features. */
export function legacyFeatures(build?: string): VoiceFeature[] {
  return VOICE_FEATURES.filter(feature => feature !== 'window' || build?.endsWith('-window') === true);
}
