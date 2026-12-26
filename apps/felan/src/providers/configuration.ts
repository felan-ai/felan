import { executionExtensionSettings } from './settings.js';
import { getSupportedThinkingLevels, loadSkillsFromDir, parseModelReference, validateExtensionConfigValue, type ExtensionConfigDefinition, type ExtensionConfigOverride, type ModelRuntime } from '@felan-ai/agent-core';
import { assertJson, CatalogSchema, CommandCatalogEntrySchema, ConfigValuesSchema, LIMITS, parseOperationResult, parseSchema, type OperationParams, type OperationResult, type JsonValue } from '@felan-ai/session-protocol';
import { EXECUTION_DEFAULT_KEYS, mergeDaemonGlobalSettings, readDaemonGlobalSettings, type DaemonGlobalSettingsUpdate } from './global-settings.js';
import type { HostConfiguration } from '@felan-ai/daemon/session-runtime';
import { builtinExtensionPackages, validateBuiltinExtensionKeys } from './extension-catalog.js';
import { getLocalSkillSources } from './local-resources.js';

export interface DaemonConfigurationOptions {
  agentDir: string;
  homeDir?: string;
  models?: Pick<ModelRuntime, 'getAvailableSnapshot'>;
  definitions: readonly ExtensionConfigDefinition[];
  assertCurrent(): void;
}

class ConfigurationUnavailable extends Error { readonly code = 'unavailable'; }

export class DaemonConfiguration implements HostConfiguration {
  constructor(private readonly options: DaemonConfigurationOptions) {}

  async get(scope: OperationParams<'config.get'>['scope'], model?: { provider: string; id: string }): Promise<OperationResult<'config.get'>> {
    this.options.assertCurrent();
    const settings = await readDaemonGlobalSettings(this.options.agentDir, this.options.assertCurrent);
    const values: Record<string, unknown> = {};
    const configured = settings.extensionConfig;
    if (configured !== undefined && !record(configured)) throw new Error('extensionConfig must be an object');
    const extensionConfig: Record<string, Record<string, unknown>> = {};
    const extensions = this.options.definitions.map(definition => {
      const raw = record(configured) ? configured[definition.id] : undefined;
      const stored = record(raw) ? executionExtensionSettings(definition.id, raw) : raw;
      if (stored !== undefined && !record(stored)) throw new Error(`extensionConfig.${definition.id} must be an object`);
      const fields = Object.entries(definition.fields).filter(([, field]) => !field.deprecated);
      extensionConfig[definition.id] = Object.fromEntries(fields.filter(([, field]) => !field.sensitive).flatMap(([id, field]) => {
        const value = record(stored) && Object.hasOwn(stored, id) ? stored[id] : field.default;
        return value === undefined ? [] : [[id, validateExtensionConfigValue(definition, id, value, 'daemon configuration')]];
      }));
      return { id: definition.id, title: definition.title, fields: fields.map(([id, field]) => ({
        id, label: field.label ?? id, description: field.description, type: field.type,
        ...(field.sensitive ? { sensitive: true } : {}),
        ...(!field.sensitive && field.values ? { values: field.values } : {}),
      })) };
    }).filter(extension => extension.fields.length);
    values.extensionConfig = extensionConfig;
    if (settings.codemode !== undefined && !record(settings.codemode)) throw new Error('codemode must be an object');
    values.codemode = record(settings.codemode) ? settings.codemode.mode ?? 'on' : 'on';
    if (settings.compaction !== undefined && !record(settings.compaction)) throw new Error('compaction must be an object');
    values.autoCompact = record(settings.compaction) ? settings.compaction.enabled ?? true : true;
    values.cacheWarming = settings.cacheWarming ?? 'off';
    values.skillCommands = settings.enableSkillCommands ?? true;
    values.steeringMode = settings.steeringMode ?? 'one-at-a-time';
    values.followUpMode = settings.followUpMode ?? 'one-at-a-time';
    values.transport = settings.transport ?? 'auto';
    values.httpIdleTimeoutMs = settings.httpIdleTimeoutMs ?? 300000;
    values.modelThinkingLevels = settings.modelThinkingLevels ?? {};
    if (settings.images !== undefined && !record(settings.images)) throw new Error('images must be an object');
    if (record(settings.images)) {
      if (settings.images.autoResize !== undefined) values.imageAutoResize = settings.images.autoResize;
      if (settings.images.blockImages !== undefined) values.blockImages = settings.images.blockImages;
    }
    if (settings.enabledModels !== undefined) values.scopedModels = settings.enabledModels;
    if (settings.defaultProvider !== undefined || settings.defaultModel !== undefined) {
      if (typeof settings.defaultProvider !== 'string' || typeof settings.defaultModel !== 'string') throw new Error('Incomplete configured default model.');
      values.defaultModel = `${settings.defaultProvider}/${settings.defaultModel}`;
    }
    const modelThinkingLevels = parseSchema(ConfigValuesSchema, { modelThinkingLevels: values.modelThinkingLevels }).modelThinkingLevels;
    const defaultThinking = (model ? modelThinkingLevels?.[`${model.provider}/${model.id}`] : undefined) ?? settings.defaultThinkingLevel;
    if (defaultThinking !== undefined) values.defaultThinking = defaultThinking;
    if (settings.felanClassifier !== undefined) {
      if (!record(settings.felanClassifier)) throw new Error('felanClassifier must be an object');
      if (settings.felanClassifier.model !== undefined) values.classifierModel = settings.felanClassifier.model;
    }
    const builtins = settings.builtinExtensions;
    validateBuiltinExtensionKeys(builtins);
    values.builtinExtensions = Object.fromEntries(Object.keys(builtinExtensionPackages)
      .map(name => [name, builtins?.[name as keyof typeof builtinExtensionPackages] ?? true]));
    const catalog = scope === 'global' ? this.catalog(values.skillCommands === true) : undefined;
    this.options.assertCurrent();
    return parseOperationResult('config.get', { writable: scope === 'global', values, extensions, ...(catalog ? { catalog } : {}) });
  }

  private catalog(includeSkills: boolean): NonNullable<OperationResult<'config.get'>['catalog']> {
    const models = (this.options.models?.getAvailableSnapshot() ?? []).flatMap(model => {
      try {
        return [parseSchema(CatalogSchema.properties.models.items, {
          provider: model.provider, id: model.id, label: model.name, thinking: getSupportedThinkingLevels(model),
        })];
      } catch { return []; }
    });
    const commands: NonNullable<OperationResult<'config.get'>['catalog']>['commands'] = [];
    if (includeSkills) {
      const skills = readUserSkills(this.options.homeDir);
      const names = new Set<string>();
      for (const skill of skills) {
        const name = `skill:${skill.name}`;
        if (names.has(name)) continue;
        const source = Buffer.byteLength(skill.filePath) <= LIMITS.idBytes ? skill.filePath : 'user';
        try {
          commands.push(parseSchema(CommandCatalogEntrySchema, { name, description: skill.description, source, scope: 'user', kind: 'skill' }));
          names.add(name);
        } catch { continue; }
      }
    }
    return { tools: [], commands, models };
  }

  async set(scope: OperationParams<'config.set'>['scope'], input: unknown): Promise<void> {
    await mergeDaemonGlobalSettings(this.options.agentDir, this.prepare(scope, input), this.options.assertCurrent);
  }

  sessionOverrides(input: unknown, previous: readonly ExtensionConfigOverride[] = []): ReturnType<HostConfiguration['sessionOverrides']> {
    const update = this.prepare('global', input);
    const groups = new Map<string, { extensionId: string; source: string; values: Record<string, unknown> }>(previous.map(row => [row.extensionId, { ...row, values: { ...row.values } }]));
    for (const { definition, field, value } of update.extensions) {
      const group = groups.get(definition.id) ?? { extensionId: definition.id, source: 'CLI', values: {} };
      group.values[field] = value; groups.set(definition.id, group);
    }
    return [...groups.values()].map(group => ({ ...group, values: Object.fromEntries(Object.entries(group.values).map(([field, value]) => {
      assertJson(value); return [field, value as JsonValue];
    })) }));
  }

  async sessionValues(overrides: readonly ExtensionConfigOverride[]): Promise<OperationResult<'config.get'>> {
    const result = await this.get('session');
    for (const extension of result.extensions ?? []) {
      const row = overrides.find(row => row.extensionId === extension.id);
      for (const field of extension.fields) {
        if (!field.sensitive && row && Object.hasOwn(row.values, field.id)) {
          const definition = this.options.definitions.find(item => item.id === extension.id)!;
          result.values.extensionConfig![extension.id]![field.id] = validateExtensionConfigValue(definition, field.id, row.values[field.id], 'session configuration') as JsonValue;
        }
      }
    }
    return parseOperationResult('config.get', { ...result, writable: true });
  }

  prepare(scope: OperationParams<'config.set'>['scope'], input: unknown): DaemonGlobalSettingsUpdate {
    this.options.assertCurrent();
    if (scope !== 'global') {
      throw new ConfigurationUnavailable('This configuration scope is read-only; session model and thinking use their dedicated operations.');
    }
    const values = parseSchema(ConfigValuesSchema, input);
    validateBuiltinExtensionKeys(values.builtinExtensions);
    const extensions: DaemonGlobalSettingsUpdate['extensions'][number][] = [];
    for (const [id, fields] of Object.entries(values.extensionConfig ?? {})) {
      const definition = this.options.definitions.find(item => item.id === id);
      if (!definition) throw new ConfigurationUnavailable('Extension is not available in this daemon.');
      for (const [field, value] of Object.entries(fields)) {
        const config = definition.fields[field];
        if (!config || config.sensitive || config.deprecated) throw new ConfigurationUnavailable('Configuration field is unavailable.');
        extensions.push({ definition, field, value: validateExtensionConfigValue(definition, field, value, 'daemon configuration') });
      }
    }
    if (!Object.keys(values).length) throw new Error('Empty configuration update.');
    if (values.defaultModel && (!parseModelReference(values.defaultModel) || /[\x00-\x1f\x7f]/u.test(values.defaultModel))) throw new Error('Default model must be an exact provider/model-id.');
    if (values.scopedModels?.some(value => /[\x00-\x1f\x7f]/u.test(value))) throw new Error('Invalid configured model scope.');
    return { extensions,
      ...Object.fromEntries(EXECUTION_DEFAULT_KEYS.flatMap(key => values[key] === undefined ? [] : [[key, values[key]]])),
      ...(values.imageAutoResize === undefined ? {} : { imageAutoResize: values.imageAutoResize }),
      ...(values.blockImages === undefined ? {} : { blockImages: values.blockImages }),
      ...(values.codemode === undefined ? {} : { codemode: values.codemode }),
      ...(values.scopedModels === undefined ? {} : { scopedModels: values.scopedModels }),
      ...(values.defaultModel === undefined ? {} : { defaultModel: values.defaultModel }),
      ...(values.defaultThinking === undefined ? {} : { defaultThinking: values.defaultThinking }),
      ...(values.classifierModel === undefined ? {} : { classifierModel: values.classifierModel }),
      ...(values.builtinExtensions === undefined ? {} : { builtinExtensions: values.builtinExtensions }),
    };
  }
}

function readUserSkills(homeDir: string | undefined) {
  try {
    const [source] = getLocalSkillSources(undefined, homeDir);
    return source ? loadSkillsFromDir({ dir: source.path, source: source.scope }).skills : [];
  } catch { return []; }
}

function record(value: unknown): value is Record<string, unknown> { return value !== null && typeof value === 'object' && !Array.isArray(value); }
