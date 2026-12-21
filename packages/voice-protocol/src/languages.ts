/** Without a pinned language, the voice model answers in the language the user speaks. */
export const VOICE_LANGUAGES = [
  { id: 'ar', label: 'Arabic' }, { id: 'bg', label: 'Bulgarian' }, { id: 'zh', label: 'Chinese (Mandarin)' },
  { id: 'nl', label: 'Dutch' }, { id: 'en', label: 'English' }, { id: 'fr', label: 'French' }, { id: 'de', label: 'German' },
  { id: 'hi', label: 'Hindi' }, { id: 'it', label: 'Italian' }, { id: 'ja', label: 'Japanese' }, { id: 'ko', label: 'Korean' },
  { id: 'pl', label: 'Polish' }, { id: 'pt', label: 'Portuguese' }, { id: 'ru', label: 'Russian' }, { id: 'es', label: 'Spanish' },
  { id: 'tr', label: 'Turkish' }, { id: 'uk', label: 'Ukrainian' },
] as const;

export type VoiceLanguage = typeof VOICE_LANGUAGES[number]['id'];
