import { Type, type Static } from 'typebox';
import { LIMITS } from './limits.js';
import { DiagnosticTextSchema, IdSchema, JsonValueSchema, enumOf, text, type JsonValue } from './schema.js';

const displayText = Type.String({ ...DiagnosticTextSchema, ...text(256, 1) });
const sdp = text(65_536, 1);
const modelPart = '[^/\\s\u0000-\u001f\u007f-\u009f]+';
const toolName = Type.String({ pattern: '^[A-Za-z0-9_-]{1,64}$' });
const callId = Type.String({ ...text(256, 1), pattern: '^[^\\s\u0000-\u001f\u007f-\u009f]+$' });
const routerText = text(16_384);

export const VoiceModelSchema = Type.Object({
  provider: IdSchema, id: IdSchema, label: displayText, login: displayText, billing: enumOf(['plan', 'api'] as const),
  available: Type.Boolean(), reason: Type.Optional(DiagnosticTextSchema),
  voices: Type.Array(IdSchema, { maxItems: 32 }), defaultVoice: Type.Optional(IdSchema),
}, { additionalProperties: false });
export const HostVoiceModelsSchema = Type.Object({ models: Type.Array(VoiceModelSchema, { maxItems: 32 }) }, { additionalProperties: false });
export const VoiceToolSchema = Type.Object({
  type: Type.Literal('function'), name: toolName, description: text(4096),
  parameters: Type.Unsafe<Record<string, JsonValue>>(Type.Object({}, { additionalProperties: JsonValueSchema, 'x-maxEncodedBytes': LIMITS.structuredBytes })),
}, { additionalProperties: false });
export const VoiceInitialItemSchema = Type.Object({
  role: enumOf(['user', 'assistant'] as const), text: text(2048, 1),
}, { additionalProperties: false });
export const HostVoiceConnectParamsSchema = Type.Object({
  provider: IdSchema, model: IdSchema, offer: sdp, instructions: text(LIMITS.instructionsBytes), voice: Type.Optional(IdSchema),
  initialItems: Type.Optional(Type.Array(VoiceInitialItemSchema, { maxItems: 48 })),
}, { additionalProperties: false });
export const HostVoiceConnectResultSchema = Type.Object({ answer: sdp }, { additionalProperties: false });
const routerMessage = { type: Type.Literal('message'), text: routerText };
const routerCall = Type.Object({ type: Type.Literal('function_call'), callId, name: toolName, arguments: routerText }, { additionalProperties: false });
export const VoiceRouterItemSchema = Type.Union([
  Type.Object({ ...routerMessage, role: enumOf(['user', 'assistant'] as const) }, { additionalProperties: false }),
  routerCall,
  Type.Object({ type: Type.Literal('function_call_output'), callId, output: routerText }, { additionalProperties: false }),
]);
export const HostVoiceRouteParamsSchema = Type.Object({
  provider: IdSchema, instructions: text(32_768), tools: Type.Array(VoiceToolSchema, { maxItems: 32 }),
  input: Type.Array(VoiceRouterItemSchema, { minItems: 1, maxItems: 64 }),
}, { additionalProperties: false });
export const HostVoiceRouteResultSchema = Type.Object({
  output: Type.Array(Type.Union([Type.Object(routerMessage, { additionalProperties: false }), routerCall]), { maxItems: 16 }),
}, { additionalProperties: false });
/** Languages a voice call can be pinned to. Without one, the voice model answers in the language the user speaks. */
export const VOICE_LANGUAGES = [
  { id: 'ar', label: 'Arabic' }, { id: 'bg', label: 'Bulgarian' }, { id: 'zh', label: 'Chinese (Mandarin)' },
  { id: 'nl', label: 'Dutch' }, { id: 'en', label: 'English' }, { id: 'fr', label: 'French' }, { id: 'de', label: 'German' },
  { id: 'hi', label: 'Hindi' }, { id: 'it', label: 'Italian' }, { id: 'ja', label: 'Japanese' }, { id: 'ko', label: 'Korean' },
  { id: 'pl', label: 'Polish' }, { id: 'pt', label: 'Portuguese' }, { id: 'ru', label: 'Russian' }, { id: 'es', label: 'Spanish' },
  { id: 'tr', label: 'Turkish' }, { id: 'uk', label: 'Ukrainian' },
] as const;
export type VoiceLanguage = typeof VOICE_LANGUAGES[number]['id'];
const languageIds = VOICE_LANGUAGES.map(language => language.id) as [VoiceLanguage, ...VoiceLanguage[]];

export const VoiceConfigSchema = Type.Object({
  model: Type.Optional(Type.String({ ...text(LIMITS.idBytes * 2 + 1, 1), pattern: `^${modelPart}/${modelPart}(?:/${modelPart})*$` })),
  voice: Type.Optional(IdSchema), key: Type.Optional(text(32)),
  updates: Type.Optional(enumOf(['immediate', 'after-you-speak'] as const)),
  language: Type.Optional(enumOf(languageIds)),
}, { additionalProperties: false });

export type VoiceModel = Static<typeof VoiceModelSchema>;
export type HostVoiceModelsResult = Static<typeof HostVoiceModelsSchema>;
export type VoiceTool = Static<typeof VoiceToolSchema>;
export type VoiceInitialItem = Static<typeof VoiceInitialItemSchema>;
export type HostVoiceConnectParams = Static<typeof HostVoiceConnectParamsSchema>;
export type HostVoiceConnectResult = Static<typeof HostVoiceConnectResultSchema>;
export type VoiceRouterItem = Static<typeof VoiceRouterItemSchema>;
export type HostVoiceRouteParams = Static<typeof HostVoiceRouteParamsSchema>;
export type HostVoiceRouteResult = Static<typeof HostVoiceRouteResultSchema>;
export type VoiceConfig = Static<typeof VoiceConfigSchema>;
