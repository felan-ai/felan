import { associateExtensionConfig } from '@felan-ai/agent-core';
import type { FelanExtension, InlineExtension, Logger } from '@felan-ai/agent-core';
import { agyVersion, findAgy, isSupportedAgyVersion, listAgyModels } from './cli.js';
import { ANTIGRAVITY_CONFIG, antigravitySettingsFromConfig } from './config.js';
import type { AntigravitySettings } from './config.js';
import { PROVIDER_ID } from './contracts.js';
import type { AntigravityModelEntry } from './contracts.js';
import { groupModels, toProviderModels } from './models.js';
import { createAntigravityProvider } from './provider.js';
import type { AntigravityProvider } from './provider.js';

export interface AntigravityExtensionDeps {
  readonly findAgy?: typeof findAgy;
  readonly agyVersion?: typeof agyVersion;
  readonly listAgyModels?: typeof listAgyModels;
  readonly createAntigravityProvider?: typeof createAntigravityProvider;
}

type NoticeLogger = Pick<Logger, 'warn' | 'debug'>;

class NotRegistered extends Error {
  /**
   * The provider is on unless a setting turns it off, so most hosts reach a state that needs no attention, such as a
   * machine without agy. Those states log at `debug` to keep a warning out of every session.
   */
  constructor(message: string, readonly level: keyof NoticeLogger = 'warn') {
    super(message);
  }
}

// A failed listing is kept this long, so a signed-out or offline agy delays one session and not each new one.
const LISTING_RETRY_MS = 60_000;

// These maps live for the process: a daemon serves many sessions, and each activation would otherwise run agy again.
const supportedVersions = new Map<string, Promise<void>>();
const modelLists = new Map<string, { readonly result: Promise<AntigravityModelEntry[]>; failedAt?: number }>();
const providers = new Map<string, AntigravityProvider>();

function supportedVersion(executable: string, deps: AntigravityExtensionDeps): Promise<void> {
  const existing = supportedVersions.get(executable);
  if (existing) return existing;
  const pending = Promise.resolve().then(async () => {
    const version = await (deps.agyVersion ?? agyVersion)(executable);
    if (!version) throw new NotRegistered('could not determine the agy version');
    if (!isSupportedAgyVersion(version)) throw new NotRegistered('agy 1.5.0 or newer is required');
  }).catch((error: unknown) => {
    supportedVersions.delete(executable);
    throw error;
  });
  supportedVersions.set(executable, pending);
  return pending;
}

function offeredModels(executable: string, deps: AntigravityExtensionDeps): Promise<AntigravityModelEntry[]> {
  const existing = modelLists.get(executable);
  if (existing && (existing.failedAt === undefined || Date.now() - existing.failedAt < LISTING_RETRY_MS)) {
    return existing.result;
  }
  const listing: { result: Promise<AntigravityModelEntry[]>; failedAt?: number } = {
    result: Promise.resolve().then(async () => {
      const rows = await (deps.listAgyModels ?? listAgyModels)(executable).catch((error: unknown) => {
        throw new NotRegistered(`could not list agy models: ${error instanceof Error ? error.message : 'unknown error'}`);
      });
      const models = groupModels(rows);
      if (models.length === 0) throw new NotRegistered('could not list agy models: agy listed none');
      return models;
    }).catch((error: unknown) => {
      listing.failedAt = Date.now();
      throw error;
    }),
  };
  modelLists.set(executable, listing);
  return listing.result;
}

/**
 * Runs the checks that need no network: settings, platform, executable and version. Resolves to undefined when a
 * setting turns the provider off, and throws NotRegistered when it is on but cannot work.
 */
async function locate(
  config: Readonly<Record<string, unknown>>, deps: AntigravityExtensionDeps,
): Promise<{ readonly settings: AntigravitySettings; readonly executable: string } | undefined> {
  let settings;
  try {
    settings = antigravitySettingsFromConfig(config);
  } catch {
    throw new NotRegistered('invalid extension settings');
  }
  if (!settings.enabled) return undefined;
  if (process.platform !== 'darwin' && process.platform !== 'linux') {
    throw new NotRegistered('agy integration requires macOS or Linux', 'debug');
  }
  // Every agy model call needs the network, and so does the model list that registration depends on.
  if (process.env.PI_OFFLINE) throw new NotRegistered('PI_OFFLINE is set', 'debug');
  const executable = await (deps.findAgy ?? findAgy)(settings.pathToAgyExecutable);
  if (!executable) {
    if (settings.pathToAgyExecutable === undefined) throw new NotRegistered('could not find agy on PATH', 'debug');
    throw new NotRegistered('pathToAgyExecutable is not an executable file');
  }
  await supportedVersion(executable, deps);
  return { settings, executable };
}

function notRegistered(error: unknown): { readonly level: keyof NoticeLogger; readonly message: string } {
  const reason = error instanceof NotRegistered ? error.message : 'could not activate the bridge';
  return {
    level: error instanceof NotRegistered ? error.level : 'warn',
    message: `Antigravity provider not registered: ${reason.replace(/\.$/, '')}.`,
  };
}

let lastNotReady: string | undefined;

/**
 * Reports whether the provider is on and has a usable agy. The host asks before it creates a session, because a host
 * whose only provider is Antigravity has no model until a session activates this extension. The daemon also awaits
 * this while it answers a status request, so it runs the local checks only and never lists models. A repeated failure
 * logs once.
 */
export async function isAntigravityReady(
  config: Readonly<Record<string, unknown>>, logger: NoticeLogger, deps: AntigravityExtensionDeps = {},
): Promise<boolean> {
  try {
    const ready = await locate(config, deps) !== undefined;
    lastNotReady = undefined;
    return ready;
  } catch (error) {
    const { level, message } = notRegistered(error);
    if (message !== lastNotReady) {
      lastNotReady = message;
      try { logger[level]({}, message); } catch {}
    }
    return false;
  }
}

export function createAntigravityExtension(deps: AntigravityExtensionDeps = {}): FelanExtension {
  return async pi => {
    try {
      const located = await locate(pi.config ?? {}, deps);
      if (!located) return;
      const { settings, executable } = located;
      const entries = await offeredModels(executable, deps);
      const models = toProviderModels(entries, settings.contextWindow === undefined ? undefined : {
        contextWindow: settings.contextWindow,
      });
      const key = `${pi.agentDir}\0${executable}`;
      let provider = providers.get(key);
      if (!provider) {
        const { logger } = pi.runtime;
        provider = (deps.createAntigravityProvider ?? createAntigravityProvider)({
          executable, agentDir: pi.agentDir, models: entries,
          logger: { warn: (context, message) => logger.warn({ ...context }, message) },
        });
        providers.set(key, provider);
      }
      provider.registerSessionHooks(pi);
      pi.registerProvider(PROVIDER_ID, {
        baseUrl: PROVIDER_ID, apiKey: 'not-used', api: PROVIDER_ID, models, streamSimple: provider.streamSimple,
      });
    } catch (error) {
      const { level, message } = notRegistered(error);
      try { pi.runtime.logger[level]({}, message); } catch {}
    }
  };
}

const extension = createAntigravityExtension();
associateExtensionConfig(extension, ANTIGRAVITY_CONFIG);
export default extension;

export const antigravityWorkerExtension: InlineExtension = {
  name: '@felan-ai/ext-antigravity/worker-session',
  hidden: true,
  factory: (pi) => {
    for (const provider of providers.values()) provider.registerSessionHooks(pi);
  },
};

export { agyVersion, findAgy, isSupportedAgyVersion, listAgyModels } from './cli.js';
export { ANTIGRAVITY_CONFIG, antigravitySettingsFromConfig } from './config.js';
export * from './contracts.js';
export { groupModels, toProviderModels } from './models.js';
export { createAntigravityProvider } from './provider.js';
export type { AntigravitySettings } from './config.js';
export type { AntigravityProviderModel } from './models.js';
export type { AntigravityProvider, AntigravityProviderOptions } from './provider.js';
