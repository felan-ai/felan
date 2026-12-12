import type { OutputStyle } from '@felan-ai/ext-output-style';
import { VERSION as PI_VERSION } from '@earendil-works/pi-coding-agent';
import {
  SettingsManager,
  resolveExtensionConfigs,
  validateExtensionConfigValue,
  type ExtensionConfigDefinition,
  type ExtensionConfigOverride,
  type ExtensionConfigValue,
} from '@felan-ai/agent-core';
import {
  parsePiExtensionSettings,
  parseClassifierModelSetting,
  updateDaemonGlobalSettings,
  type DaemonGlobalSettings,
  type ResolvedPiExtensionSettings,
} from './global-settings.js';
import { validateBuiltinExtensionKeys, type BuiltinExtensionSettings } from './extension-catalog.js';

export type FelanSettings = DaemonGlobalSettings & {
  readonly codemode?: { readonly mode?: LocalCodemodeMode; readonly inlineBudget?: number };
  readonly builtinExtensions?: BuiltinExtensionSettings;
  readonly outputStyle?: OutputStyle;
  readonly felanThinking?: { readonly dynamic?: boolean };
  readonly felanClassifier?: { readonly model?: string };
  readonly piExtensions?: PiExtensionSettings;
  readonly extensionConfig?: Readonly<Record<string, Readonly<Record<string, unknown>>>>;
};

const LOCAL_CODEMODE_MODES = ['off', 'on', 'only'] as const;
export type LocalCodemodeMode = typeof LOCAL_CODEMODE_MODES[number];

interface PiExtensionSettings {
  readonly user?: boolean;
  readonly project?: boolean;
  readonly llamaCpp?: boolean;
}

export interface ResolvedExtensionConfigSettings {
  readonly overrides: readonly ExtensionConfigOverride[];
  readonly configs: ReadonlyMap<string, Readonly<Record<string, ExtensionConfigValue>>>;
  readonly warnings: readonly string[];
}

export function resolveExtensionConfigSettings(settings: FelanSettings, definitions: readonly ExtensionConfigDefinition[]): ResolvedExtensionConfigSettings {
  const configuredExtensions: unknown = settings.extensionConfig;
  if (configuredExtensions === undefined) return { overrides: [], configs: resolveExtensionConfigs(definitions), warnings: [] };
  if (!isRecord(configuredExtensions)) return { overrides: [], configs: resolveExtensionConfigs(definitions), warnings: ['settings.json.extensionConfig must be an object; using extension defaults.'] };
  const overrides: ExtensionConfigOverride[] = [];
  const warnings: string[] = [];
  for (const definition of definitions) {
    const configured = configuredExtensions[definition.id];
    if (configured === undefined) continue;
    const source = `settings.json.extensionConfig.${definition.id}`;
    if (!isRecord(configured)) { warnings.push(`${source} must be an object; using extension defaults.`); continue; }
    const values: Record<string, unknown> = {};
    const fields = executionExtensionSettings(definition.id, configured);
    for (const [field, value] of Object.entries(fields)) {
      if (!Object.hasOwn(definition.fields, field)) { warnings.push(`${source} contains unknown field: ${definition.id}.${field}; ignoring it.`); continue; }
      try { values[field] = validateExtensionConfigValue(definition, field, value, `${source}.${field}`); }
      catch (error) { warnings.push(`${errorMessage(error)}; using the default value.`); }
    }
    if (Object.keys(values).length > 0) overrides.push({ extensionId: definition.id, values, source });
  }
  return { overrides, configs: resolveExtensionConfigs(definitions, overrides), warnings };
}

export function executionExtensionSettings(id: string, configured: Record<string, unknown>): Record<string, unknown> {
  if (id !== 'powerline') return configured;
  const fields = { ...configured };
  if (Array.isArray(fields.lines)) {
    const segments = fields.lines.flatMap(line => isRecord(line) && isRecord(line.segments) ? [line.segments] : []);
    for (const [field, segment] of [['showWorkingTree', 'git'], ['showStashCount', 'git'], ['periodDays', 'savings'], ['maxWindows', 'subscription']] as const) {
      if (fields[field] !== undefined) continue;
      const source = segments.find(line => isRecord(line[segment]))?.[segment];
      if (isRecord(source)) {
        if (source[field] !== undefined) fields[field] = source[field];
        else if (field === 'showWorkingTree') fields[field] = false;
      }
    }
  }
  for (const key of ['style', 'charset', 'autoWrap', 'padding', 'lines']) delete fields[key];
  return fields;
}

export function createLocalSettingsManager(cwd: string, agentDir: string): SettingsManager {
  const settingsManager = SettingsManager.create(cwd, agentDir, { projectTrusted: false });
  settingsManager.isProjectTrusted = () => true;
  settingsManager.setProjectTrusted = () => {};
  const filteredResources = { packages: [], extensions: [], skills: [], prompts: [], themes: [] };
  const runtimeOverrides = { ...filteredResources, enableAnalytics: false, lastChangelogVersion: PI_VERSION };
  const reload = settingsManager.reload.bind(settingsManager);
  const getGlobalSettings = settingsManager.getGlobalSettings.bind(settingsManager);
  const getProjectSettings = settingsManager.getProjectSettings.bind(settingsManager);
  const getCacheWarmingMode = settingsManager.getCacheWarmingMode.bind(settingsManager);
  settingsManager.applyOverrides(runtimeOverrides);
  settingsManager.getCacheWarmingMode = () => (getGlobalSettings() as Record<string, unknown>).cacheWarming === undefined ? 'off' : getCacheWarmingMode();
  settingsManager.reload = async () => { await reload(); settingsManager.applyOverrides(runtimeOverrides); };
  settingsManager.getGlobalSettings = () => ({ ...getGlobalSettings(), ...filteredResources });
  settingsManager.getProjectSettings = () => ({ ...getProjectSettings(), ...filteredResources });
  return settingsManager;
}

export function getFelanSettings(settingsManager: SettingsManager): FelanSettings {
  return settingsManager.getGlobalSettings() as FelanSettings;
}

export function getLocalCodemodeMode(settingsManager: SettingsManager): LocalCodemodeMode {
  const raw = (settingsManager.getGlobalSettings() as Record<string, unknown>).codemode;
  if (raw === undefined) return 'off';
  if (!isRecord(raw)) throw new Error('codemode must be an object');
  return parseLocalCodemodeMode(raw.mode);
}

/** @internal */
export async function setLocalCodemodeMode(agentDir: string, mode: LocalCodemodeMode): Promise<void> {
  const validated = parseLocalCodemodeMode(mode);
  await updateFelanSettings(agentDir, settings => {
    const current = settings.codemode;
    if (current !== undefined && !isRecord(current)) throw new Error('codemode must be an object');
    settings.codemode = { ...(current ?? {}), mode: validated };
  });
}

export function getClassifierModelSetting(settingsManager: SettingsManager): string {
  const raw = (settingsManager.getGlobalSettings() as Record<string, unknown>).felanClassifier;
  if (raw === undefined) return 'auto';
  if (!isRecord(raw)) throw new Error('felanClassifier must be an object');
  return parseClassifierModelSetting(raw.model);
}

export function getDynamicThinkingEnabled(settingsManager: SettingsManager): boolean {
  const raw = (settingsManager.getGlobalSettings() as Record<string, unknown>).felanThinking;
  if (raw === undefined) return true;
  if (!isRecord(raw)) throw new Error('felanThinking must be an object');
  if (raw.dynamic === undefined) return true;
  if (typeof raw.dynamic !== 'boolean') throw new Error('felanThinking.dynamic must be a boolean');
  return raw.dynamic;
}

/** @internal */
export function getPiExtensionSettings(settingsManager: SettingsManager): ResolvedPiExtensionSettings {
  return parsePiExtensionSettings((settingsManager.getGlobalSettings() as Record<string, unknown>).piExtensions);
}

async function updateFelanSettings(agentDir: string, update: (settings: Record<string, unknown>) => void): Promise<void> {
  await updateDaemonGlobalSettings(agentDir, () => {}, settings => {
    update(settings);
    validateBuiltinExtensionKeys(settings.builtinExtensions);
  });
}

function parseLocalCodemodeMode(value: unknown): LocalCodemodeMode {
  if (value === undefined) return 'off';
  if (value === 'off' || value === 'on' || value === 'only') return value;
  throw new Error('codemode.mode must be "off", "on", or "only"');
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === 'object' && value !== null && !Array.isArray(value);
}

function errorMessage(error: unknown): string {
  return error instanceof Error ? error.message : String(error);
}
