import {
  SettingsManager,
  parseModelReference,
  validateExtensionConfigValue,
  type ExtensionConfigDefinition,
} from '@felan-ai/agent-core';
import { ConfigValuesSchema, LIMITS, ThinkingSchema, VoiceConfigSchema, assertJson, parseSchema, type OperationParams, type VoiceConfig } from '@felan-ai/session-protocol';
import { readDaemonSettingsStore, updateDaemonSettingsStore, type MutableDaemonGlobalSettings } from './settings-store.js';
import { validateBuiltinExtensionKeys } from './extension-catalog.js';

export type DaemonGlobalSettings = Readonly<Record<string, unknown>>;

export interface ResolvedPiExtensionSettings {
  readonly user: boolean;
  readonly project: boolean;
  readonly llamaCpp: boolean;
}

export function createDaemonSettingsManager(cwd: string, agentDir: string): SettingsManager {
  return SettingsManager.create(cwd, agentDir, { projectTrusted: false });
}

export function parsePiExtensionSettings(raw: unknown): ResolvedPiExtensionSettings {
  if (raw === undefined) return { user: false, project: false, llamaCpp: false };
  if (!isRecord(raw)) throw new Error('piExtensions must be an object');
  return {
    user: optionalBooleanSetting(raw.user, 'piExtensions.user'),
    project: optionalBooleanSetting(raw.project, 'piExtensions.project'),
    llamaCpp: optionalBooleanSetting(raw.llamaCpp, 'piExtensions.llamaCpp'),
  };
}

export const EXECUTION_DEFAULT_KEYS = ['autoCompact', 'skillCommands', 'steeringMode', 'followUpMode', 'transport', 'cacheWarming', 'httpIdleTimeoutMs', 'modelThinkingLevels'] as const;

export interface DaemonGlobalSettingsUpdate extends Pick<OperationParams<'config.set'>['values'], typeof EXECUTION_DEFAULT_KEYS[number]> {
  readonly extensions: readonly { definition: ExtensionConfigDefinition; field: string; value: unknown }[];
  readonly scopedModels?: readonly string[];
  readonly defaultModel?: string;
  readonly defaultThinking?: string;
  readonly classifierModel?: string;
  readonly voice?: VoiceConfig;
  readonly codemode?: 'off' | 'on' | 'only';
  readonly imageAutoResize?: boolean;
  readonly blockImages?: boolean;
  readonly builtinExtensions?: Readonly<Record<string, boolean>>;
}

export function parseClassifierModelSetting(value: unknown): string {
  if (value === undefined) return 'auto';
  if (typeof value !== 'string' || /[\x00-\x1f\x7f]/u.test(value) || Buffer.byteLength(value) > LIMITS.idBytes) throw new Error('felanClassifier.model must be "auto" or an exact provider/model-id');
  const normalized = value.trim();
  if (normalized === 'auto') return normalized;
  const reference = parseModelReference(normalized);
  if (!reference) throw new Error('felanClassifier.model must be "auto" or an exact provider/model-id');
  return `${reference.provider}/${reference.id}`;
}

export async function mergeDaemonGlobalSettings(
  agentDir: string, update: DaemonGlobalSettingsUpdate, assertCurrent: () => void,
): Promise<void> {
  const extensions = update.extensions.map(({ definition, field, value }) => {
    assertJson(value, LIMITS.structuredBytes);
    const config = definition.fields[field];
    if (!config || config.sensitive) throw new Error('Configuration field is unavailable.');
    return { id: definition.id, field, value: validateExtensionConfigValue(definition, field, value, 'daemon configuration') };
  });
  const defaults: Record<string, unknown> = {};
  const execution = parseSchema(ConfigValuesSchema, Object.fromEntries(EXECUTION_DEFAULT_KEYS.flatMap(key => update[key] === undefined ? [] : [[key, update[key]]])));
  for (const key of ['steeringMode', 'followUpMode', 'transport', 'httpIdleTimeoutMs'] as const) if (execution[key] !== undefined) defaults[key] = execution[key];
  if (execution.skillCommands !== undefined) defaults.enableSkillCommands = execution.skillCommands;
  if (execution.modelThinkingLevels !== undefined) {
    if (Object.keys(execution.modelThinkingLevels).some(key => !parseModelReference(key) || /[\x00-\x1f\x7f]/u.test(key))) throw new Error('Per-model thinking requires exact provider/model-id keys.');
    defaults.modelThinkingLevels = execution.modelThinkingLevels;
  }
  const imageSettings = parseSchema(ConfigValuesSchema, {
    ...(update.imageAutoResize === undefined ? {} : { imageAutoResize: update.imageAutoResize }),
    ...(update.blockImages === undefined ? {} : { blockImages: update.blockImages }),
  });
  if (update.scopedModels !== undefined) {
    assertJson(update.scopedModels, LIMITS.structuredBytes);
    if (!Array.isArray(update.scopedModels) || update.scopedModels.length > LIMITS.catalogEntries
      || update.scopedModels.some(value => typeof value !== 'string' || !value || Buffer.byteLength(value) > LIMITS.idBytes || /[\x00-\x1f\x7f]/u.test(value))) throw new Error('Invalid configured model scope.');
    defaults.enabledModels = [...update.scopedModels];
  }
  if (update.defaultModel !== undefined) {
    if (typeof update.defaultModel !== 'string' || Buffer.byteLength(update.defaultModel) > LIMITS.idBytes || /[\x00-\x1f\x7f]/u.test(update.defaultModel)) throw new Error('Invalid configured default model.');
    const model = parseModelReference(update.defaultModel);
    if (!model) throw new Error('Default model must be an exact provider/model-id.');
    defaults.defaultProvider = model.provider; defaults.defaultModel = model.id;
  }
  if (update.defaultThinking !== undefined) defaults.defaultThinkingLevel = parseSchema(ThinkingSchema, update.defaultThinking);
  const classifierModel = update.classifierModel === undefined ? undefined : parseClassifierModelSetting(update.classifierModel);
  const voice = update.voice === undefined ? undefined : parseSchema(VoiceConfigSchema, update.voice);
  const codemode = update.codemode === undefined ? undefined : parseSchema(ConfigValuesSchema, { codemode: update.codemode }).codemode;
  const builtins = update.builtinExtensions;
  validateBuiltinExtensionKeys(builtins);
  if (!extensions.length && !Object.keys(defaults).length && !Object.keys(execution).length && !Object.keys(imageSettings).length && !builtins && classifierModel === undefined && codemode === undefined && voice === undefined) throw new Error('Empty configuration update.');
  await updateDaemonGlobalSettings(agentDir, assertCurrent, settings => {
    if (execution.autoCompact !== undefined) {
      if (settings.compaction !== undefined && !isRecord(settings.compaction)) throw new Error('compaction must be an object');
      settings.compaction = { ...settings.compaction, enabled: execution.autoCompact };
    }
    if (execution.cacheWarming !== undefined) settings.cacheWarming = execution.cacheWarming;
    if (Object.keys(imageSettings).length) {
      if (settings.images !== undefined && !isRecord(settings.images)) throw new Error('images must be an object');
      settings.images = { ...settings.images,
        ...(imageSettings.imageAutoResize === undefined ? {} : { autoResize: imageSettings.imageAutoResize }),
        ...(imageSettings.blockImages === undefined ? {} : { blockImages: imageSettings.blockImages }) };
    }
    if (codemode !== undefined) {
      if (settings.codemode !== undefined && !isRecord(settings.codemode)) throw new Error('codemode must be an object');
      settings.codemode = { ...settings.codemode, mode: codemode };
    }
    if (classifierModel !== undefined) {
      if (settings.felanClassifier !== undefined && !isRecord(settings.felanClassifier)) throw new Error('felanClassifier must be an object');
      settings.felanClassifier = { ...settings.felanClassifier, model: classifierModel };
    }
    if (voice !== undefined) {
      if (Object.keys(voice).length) settings.voice = voice;
      else delete settings.voice;
    }
    if (builtins) {
      if (settings.builtinExtensions !== undefined && !isRecord(settings.builtinExtensions)) throw new Error('builtinExtensions must be an object');
      settings.builtinExtensions = { ...settings.builtinExtensions, ...builtins };
    }
    if (extensions.length) {
      const current = settings.extensionConfig;
      if (current !== undefined && !isRecord(current)) throw new Error('extensionConfig must be an object');
      const next = { ...current };
      for (const { id, field, value } of extensions) {
        const existing = next[id];
        if (existing !== undefined && !isRecord(existing)) throw new Error(`extensionConfig.${id} must be an object`);
        next[id] = { ...existing, [field]: value };
      }
      settings.extensionConfig = next;
    }
    Object.assign(settings, defaults);
  });
}

export async function readDaemonGlobalSettings(agentDir: string, assertCurrent: () => void): Promise<DaemonGlobalSettings> {
  return readDaemonSettingsStore(agentDir, assertCurrent);
}

export async function updateDaemonGlobalSettings(
  agentDir: string,
  assertCurrent: () => void,
  update: (settings: MutableDaemonGlobalSettings) => void,
): Promise<void> {
  await updateDaemonSettingsStore(agentDir, assertCurrent, update);
}

export function isBuiltinExtensionEnabled(settings: DaemonGlobalSettings, name: string): boolean {
  const builtins = settings.builtinExtensions;
  return !isRecord(builtins) || builtins[name] !== false;
}

function optionalBooleanSetting(value: unknown, path: string): boolean {
  if (value === undefined) return false;
  if (typeof value !== 'boolean') throw new Error(`${path} must be a boolean`);
  return value;
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === 'object' && value !== null && !Array.isArray(value);
}
