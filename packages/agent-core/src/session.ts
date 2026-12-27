import { AsyncLocalStorage } from 'node:async_hooks';
import {
  createAgentSession,
  type AgentSession,
  type AgentSessionServices,
  type CreateAgentSessionOptions,
  type CreateAgentSessionResult,
  type CreateAgentSessionRuntimeFactory,
  type CreateAgentSessionRuntimeResult,
  type InlineExtension,
  type ModelRuntime,
  type ResourceLoader,
  type SessionManager,
  type SessionStartEvent,
  type SettingsManager,
  type Skill,
  type ToolDefinition,
} from '@earendil-works/pi-coding-agent';
import { getExecutionContribution, loadFelanSessionExtensions, type ExtensionConfigWriter, type ExtensionPackageImporter } from './extensions.js';
import { createTurnClassificationRegistry } from './classifier/turn-classification.js';
import { createDynamicThinkingSession, DYNAMIC_THINKING_PRODUCER } from './dynamic-thinking/session.js';
import { installModelSelectionPersistenceScope } from './model-selection.js';
import { formatModelReference, type ModelReference } from './model-tiers.js';
import {
  createAgentCoreResourceLoaderWithContextFiles,
  runtimeToolsExtensionName,
} from './resource-loader.js';
import type { AgentRuntime } from './runtime.js';
import { createRuntimeCodingTools } from './tools.js';
import type { ExtensionConfigOverride } from './extension-config.js';
import type { SavingsReporter, SavingsReporterProvider } from './savings.js';
import type { ExtensionUiBindingFactory } from './extension-ui.js';
import { createFelanServiceRegistry, type FelanServiceRegistry } from './services.js';

export type StreamFunction = AgentSession['agent']['streamFunction'];
const PROJECT_INSTRUCTION_FILENAMES = ['AGENTS.md', 'CLAUDE.md'] as const;
export const PROJECT_INSTRUCTIONS_CUSTOM_TYPE = 'felan-project-instructions';
const decoder = new TextDecoder();
const projectInstructionsByLoader = new WeakMap<object, ProjectInstructionsFile>();

export interface ProjectInstructionsFile {
  readonly path: string;
  readonly content: string;
}

export function getProjectInstructions(resourceLoader: object): ProjectInstructionsFile | undefined {
  return projectInstructionsByLoader.get(resourceLoader);
}

export interface CreateAgentCoreSessionOptions {
  readonly runtime: AgentRuntime;
  readonly wrapStreamFunction?: (original: StreamFunction) => StreamFunction;
  readonly extensionPackages: readonly string[];
  readonly importExtension: ExtensionPackageImporter;
  readonly extensionPaths?: readonly string[];
  readonly extensionConfigOverrides?: readonly ExtensionConfigOverride[];
  readonly modelRuntime: ModelRuntime;
  readonly settingsManager: SettingsManager;
  readonly sessionManager: SessionManager;
  readonly agentDir?: string;
  readonly model?: CreateAgentSessionOptions['model'];
  /** Resolved against the models this session offers once its extensions are loaded. Takes precedence over `model`. */
  readonly requestedModel?: ModelReference;
  readonly thinkingLevel?: CreateAgentSessionOptions['thinkingLevel'];
  readonly dynamicThinking?: boolean;
  readonly scopedModels?: CreateAgentSessionOptions['scopedModels'];
  readonly sessionStartEvent?: SessionStartEvent;
  readonly inlineExtensions?: readonly InlineExtension[];
  readonly customTools?: readonly ToolDefinition[];
  readonly skillPaths?: readonly string[];
  readonly themePaths?: readonly string[];
  readonly skills?: readonly Skill[];
  readonly appendSystemPrompt?: readonly string[];
  readonly savings?: SavingsReporterProvider;
  readonly services?: FelanServiceRegistry;
  readonly onServiceRequirementFailure?: (packageName: string, service: string) => void;
  readonly createExtensionUi?: ExtensionUiBindingFactory;
  readonly updateExtensionConfig?: ExtensionConfigWriter;
}

export class SessionModelUnavailableError extends Error {
  /** `noModels` is true when the session offers no model at all. */
  constructor(readonly model: ModelReference, readonly noModels: boolean) {
    super(`Model ${formatModelReference(model)} is not available.`);
    this.name = 'SessionModelUnavailableError';
  }
}

export async function createAgentCoreSession(
  options: CreateAgentCoreSessionOptions,
): Promise<CreateAgentSessionResult> {
  const composition = await composeAgentCoreSession(options);
  return composition.result;
}

export async function createAgentCoreSessionRuntime(
  options: CreateAgentCoreSessionOptions,
): Promise<CreateAgentSessionRuntimeResult> {
  const composition = await composeAgentCoreSession(options);
  return {
    ...composition.result,
    services: composition.services,
    diagnostics: composition.services.diagnostics,
  };
}

export type AgentCoreSessionRuntimeFactoryRequest = Parameters<CreateAgentSessionRuntimeFactory>[0];

export type AgentCoreSessionRuntimeFactoryOptions = Omit<
  CreateAgentCoreSessionOptions,
  'agentDir' | 'sessionManager' | 'sessionStartEvent'
>;

export type AgentCoreSessionRuntimeOptionsFactory = (
  request: AgentCoreSessionRuntimeFactoryRequest,
) => AgentCoreSessionRuntimeFactoryOptions | Promise<AgentCoreSessionRuntimeFactoryOptions>;

export function createAgentCoreSessionRuntimeFactory(
  createOptions: AgentCoreSessionRuntimeOptionsFactory,
): CreateAgentSessionRuntimeFactory {
  return async (request) => createAgentCoreSessionRuntime({
    ...await createOptions(request),
    agentDir: request.agentDir,
    sessionManager: request.sessionManager,
    ...(request.sessionStartEvent === undefined
      ? {}
      : { sessionStartEvent: request.sessionStartEvent }),
  });
}

interface AgentCoreSessionComposition {
  readonly result: CreateAgentSessionResult;
  readonly services: AgentSessionServices;
}

async function composeAgentCoreSession(
  options: CreateAgentCoreSessionOptions,
): Promise<AgentCoreSessionComposition> {
  const agentDir = options.agentDir ?? options.runtime.cwd;
  const diagnostics: AgentSessionServices['diagnostics'] = [];
  const modelSelectionScope = installModelSelectionPersistenceScope(options.settingsManager);
  const turnClassification = options.sessionManager.getHeader()?.parentSession === undefined && options.runtime.classifier
    ? createTurnClassificationRegistry(options.runtime.classifier, options.runtime.logger, () => modelSelectionScope.owner !== undefined)
    : undefined;
  const featureExtensions = await loadFelanSessionExtensions(
    options.extensionPackages,
    options.importExtension,
    options.runtime,
    agentDir,
    modelSelectionScope,
    options.extensionConfigOverrides,
    options.savings,
    turnClassification,
    options.services ?? createFelanServiceRegistry(),
    (packageName, service) => {
      diagnostics.push({
        type: 'warning',
        message: `Disabled Felan extension ${packageName}: required service ${service} has no configured provider.`,
      });
      options.onServiceRequirementFailure?.(packageName, service);
    },
    options.createExtensionUi,
    options.updateExtensionConfig,
  );
  const projectInstructions = await loadProjectInstructions(options.runtime);
  const dynamicThinking = options.dynamicThinking && options.runtime.classifier
    ? createDynamicThinkingSession(options.runtime,
      (model) => featureExtensions.some((extension) => getExecutionContribution(extension)?.supportsNativeThinkingUpdates?.(model) === true),
      optionalDynamicThinkingReporter(options.savings), { selectionScope: modelSelectionScope, ...(turnClassification ? { turnClassification } : {}) })
    : undefined;
  const extensionFactories = [
    {
      name: '@felan-ai/agent-core/selection-automation',
      hidden: true,
      factory: (pi) => {
        modelSelectionScope.reset();
        const manualSelection = () => {
          if (!modelSelectionScope.isAutomated()) {
            modelSelectionScope.clearOwnership();
            turnClassification?.finish();
          }
        };
        pi.on('model_select', manualSelection);
        pi.on('thinking_level_select', manualSelection);
        modelSelectionScope.onManualThinkingSelection(manualSelection);
        pi.on('session_shutdown', () => modelSelectionScope.reset());
      },
    } satisfies InlineExtension,
    ...(turnClassification === undefined ? [] : [{
      name: '@felan-ai/agent-core/turn-classification',
      hidden: true,
      factory: (pi) => {
        turnClassification.reset();
        pi.on('input', (event, ctx) => {
          if (event.streamingBehavior !== undefined) return;
          turnClassification.start({ prompt: event.text, imageCount: event.images?.length ?? 0 }, ctx);
        });
        pi.on('before_agent_start', (event, ctx) => {
          if (event.messageType !== 'user') return;
          turnClassification.start({ prompt: event.prompt, imageCount: event.images?.length ?? 0 }, ctx);
        });
        pi.on('turn_start', () => turnClassification.finish());
        pi.on('agent_settled', () => turnClassification.finish());
        pi.on('session_shutdown', () => turnClassification.dispose());
      },
    } satisfies InlineExtension]),
    ...(projectInstructions === undefined ? [] : [createProjectInstructionsExtension(projectInstructions)]),
    ...featureExtensions,
    ...(options.inlineExtensions ?? []),
    ...(dynamicThinking === undefined ? [] : [dynamicThinking]),
    createRuntimeToolsExtension(options.runtime),
  ];
  const resourceLoader = await createAgentCoreResourceLoaderWithContextFiles({
    cwd: options.runtime.cwd,
    agentDir,
    extensionFactories,
    ...(options.extensionPaths === undefined ? {} : { extensionPaths: options.extensionPaths }),
    ...(options.skillPaths === undefined ? {} : { skillPaths: options.skillPaths }),
    ...(options.themePaths === undefined ? {} : { themePaths: options.themePaths }),
    ...(options.skills === undefined ? {} : { skills: options.skills }),
    ...(options.appendSystemPrompt === undefined
      ? {}
      : { appendSystemPrompt: options.appendSystemPrompt }),
  });
  if (projectInstructions !== undefined) projectInstructionsByLoader.set(resourceLoader, projectInstructions);
  if (registerLoadedExtensionModels(resourceLoader, options.modelRuntime, diagnostics).nativeProviders) {
    // Pi marks a native provider configured right away only when it has a stored credential. An
    // ambient key, such as an environment variable, counts only after an availability pass, and model
    // selection below reads that snapshot synchronously. Pi's own service composition awaits the same
    // offline refresh after registering extension providers.
    await options.modelRuntime.refresh({ allowNetwork: false });
  }
  const model = options.requestedModel ? await resolveRequestedModel(options.modelRuntime, options.requestedModel) : options.model;
  const result = await createAgentSession({
    cwd: options.runtime.cwd,
    agentDir,
    modelRuntime: options.modelRuntime,
    noTools: 'builtin',
    ...(options.customTools === undefined ? {} : { customTools: [...options.customTools] }),
    resourceLoader,
    sessionManager: options.sessionManager,
    settingsManager: options.settingsManager,
    ...(model === undefined ? {} : { model }),
    ...(options.thinkingLevel === undefined ? {} : { thinkingLevel: options.thinkingLevel }),
    ...(options.scopedModels === undefined ? {} : { scopedModels: options.scopedModels }),
    ...(options.sessionStartEvent === undefined
      ? {}
      : { sessionStartEvent: options.sessionStartEvent }),
  });
  const modelSwitch = new AsyncLocalStorage<boolean>();
  const session = result.session;
  const setModel = session.setModel.bind(session);
  const cycleModel = session.cycleModel.bind(session);
  const setThinkingLevel = session.setThinkingLevel.bind(session);
  session.setModel = (...args) => modelSwitch.run(true, () => setModel(...args));
  session.cycleModel = (...args) => modelSwitch.run(true, () => cycleModel(...args));
  // Pi emits thinking_level_select only for changes; explicit no-ops still
  // override automation, unlike the implicit effort clamp inside model switches.
  session.setThinkingLevel = (...args) => {
    setThinkingLevel(...args);
    if (!modelSwitch.getStore() && !modelSelectionScope.isAutomated()) {
      modelSelectionScope.notifyManualThinkingSelection();
    }
  };
  try {
    for (const extension of featureExtensions) {
      const wrap = getExecutionContribution(extension)?.wrapStreamFunction;
      if (wrap) session.agent.streamFunction = wrap(session.agent.streamFunction);
    }
    if (options.wrapStreamFunction) {
      result.session.agent.streamFunction = options.wrapStreamFunction(result.session.agent.streamFunction);
    }
  } catch (error) {
    result.session.dispose();
    throw error;
  }

  return {
    result,
    services: {
      cwd: options.runtime.cwd,
      agentDir,
      modelRuntime: options.modelRuntime,
      settingsManager: options.settingsManager,
      resourceLoader,
      diagnostics,
    },
  };
}

/**
 * Pi resolves the default or restored model before it binds extensions, so a provider registered while
 * loading would otherwise miss that resolution. Pi's own service composition registers them first too.
 */
function registerLoadedExtensionModels(
  resourceLoader: ResourceLoader,
  modelRuntime: ModelRuntime,
  diagnostics: AgentSessionServices['diagnostics'],
): { nativeProviders: boolean } {
  const { runtime } = resourceLoader.getExtensions();
  const nativeProviders = runtime.pendingNativeProviderRegistrations.length > 0;
  const register = (extensionPath: string, apply: () => void) => {
    try {
      apply();
    } catch (error) {
      diagnostics.push({ type: 'error', message: `Extension "${extensionPath}" error: ${error instanceof Error ? error.message : String(error)}` });
    }
  };
  for (const { name, config, extensionPath } of runtime.pendingProviderRegistrations) {
    register(extensionPath, () => modelRuntime.registerProvider(name, config));
  }
  runtime.pendingProviderRegistrations = [];
  for (const { provider, extensionPath } of runtime.pendingNativeProviderRegistrations) {
    register(extensionPath, () => modelRuntime.registerNativeProvider(provider));
  }
  runtime.pendingNativeProviderRegistrations = [];
  for (const { definition, extensionPath } of runtime.pendingVirtualModelRegistrations) {
    register(extensionPath, () => modelRuntime.registerVirtualModel(definition));
  }
  runtime.pendingVirtualModelRegistrations = [];
  return { nativeProviders };
}

async function resolveRequestedModel(modelRuntime: ModelRuntime, requested: ModelReference) {
  const available = await modelRuntime.getAvailable();
  const model = available.find(({ provider, id }) => provider === requested.provider && id === requested.id);
  if (!model) throw new SessionModelUnavailableError(requested, available.length === 0);
  return model;
}

function optionalDynamicThinkingReporter(provider: SavingsReporterProvider | undefined): SavingsReporter | undefined {
  try {
    return provider?.createReporter(DYNAMIC_THINKING_PRODUCER);
  } catch {
    return undefined;
  }
}

async function loadProjectInstructions(runtime: AgentRuntime): Promise<ProjectInstructionsFile | undefined> {
  for (const filename of PROJECT_INSTRUCTION_FILENAMES) {
    try {
      const content = decoder.decode(await runtime.readFile(filename));
      if (content.trim().length === 0) return undefined;
      return {
        path: `${runtime.cwd.replace(/\\/g, '/').replace(/\/+$/, '')}/${filename}`,
        content,
      };
    } catch {
      continue;
    }
  }
}

function createProjectInstructionsExtension(file: ProjectInstructionsFile): InlineExtension {
  const content = `# Project instructions from ${JSON.stringify(file.path)}\n\n<INSTRUCTIONS>\n${file.content}\n</INSTRUCTIONS>`;
  const timestamp = Date.now();
  return {
    name: '@felan-ai/agent-core/project-instructions',
    hidden: true,
    factory: (pi) => {
      pi.on('context', (event) => {
        const messages = event.messages.filter((message) => (
          message.role !== 'custom' || message.customType !== PROJECT_INSTRUCTIONS_CUSTOM_TYPE
        ));
        const existing = event.messages.find((message) => (
          message.role === 'custom' && message.customType === PROJECT_INSTRUCTIONS_CUSTOM_TYPE
        ));
        if (existing && event.messages[0] === existing && messages.length === event.messages.length - 1) {
          return;
        }
        return {
          messages: [
            {
              role: 'custom',
              customType: PROJECT_INSTRUCTIONS_CUSTOM_TYPE,
              content,
              details: { path: file.path, content: file.content, contextText: content },
              display: false,
              timestamp,
            },
            ...messages,
          ],
        };
      });
    },
  };
}

function createRuntimeToolsExtension(runtime: AgentRuntime): InlineExtension {
  return {
    name: runtimeToolsExtensionName,
    hidden: true,
    factory: (pi) => {
      for (const tool of createRuntimeCodingTools(runtime)) pi.registerTool(tool);
    },
  };
}
