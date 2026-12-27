import {
  associateExtensionConfig,
  type ConfiguredFelanExtension,
  type FelanExtension,
  type InlineExtension,
} from '@felan-ai/agent-core';
import {
  activateClaudeCodeBridge,
  claudeCodeSupportedModels,
  registerClaudeCodeWorkerHooks,
  supportsPerTurnEffort,
} from './bridge/index.js';
import { inspectClaudeCodeCli } from './cli/detect.js';
import { ClaudeCodeSignedOutError } from './cli/login.js';
import { ClaudeCliOptionsError } from './cli/query.js';
import { registerClaudeCodeCommand, type ClaudeCodeActivation } from './command.js';
import { CLAUDE_CODE_CONFIG, claudeCodeSettingsFromConfig } from './config.js';
import { ensureClaudeCodeLocalWorkspace } from './cli/workspace.js';

const claudeCodeExtension: FelanExtension = async (pi) => {
  const settings = claudeCodeSettingsFromConfig(pi.config ?? {});
  let activation: ClaudeCodeActivation = { reason: 'Checking Claude Code.' };
  registerClaudeCodeCommand(pi, settings, () => activation);
  try {
    const cli = await inspectClaudeCodeCli(pi.runtime, settings);
    if (cli.available === false) {
      activation = { reason: cli.reason };
      const level = cli.reason.startsWith('Claude Code was not found') ? 'debug' : 'warn';
      pi.runtime.logger[level]({ reason: cli.reason }, 'Claude Code provider not registered: CLI unavailable');
      return;
    }
    let supportedModels;
    try {
      supportedModels = await claudeCodeSupportedModels(settings, cli);
    } catch (error) {
      activation = { cli, modelsListed: false, registered: false,
        diagnostic: error instanceof ClaudeCliOptionsError || error instanceof ClaudeCodeSignedOutError ? error.message : undefined };
      pi.runtime.logger.warn(
        { error: errorMessage(error) },
        'Claude Code provider not registered: Claude Code did not list its models',
      );
      return;
    }
    activation = { cli, modelsListed: true, registered: false };
    const sessionCwd = pi.runtime.kind === 'host' ? undefined : await ensureClaudeCodeLocalWorkspace(pi.runtime);
    activateClaudeCodeBridge(pi, {
      settings,
      agentDir: pi.agentDir,
      supportedModels,
      cli,
      ...(sessionCwd ? { sessionCwd } : {}),
    });
    activation.registered = true;
  } catch (error) {
    pi.runtime.logger.error(
      { error: errorMessage(error), runtime: pi.runtime.kind },
      'Claude Code provider not registered: could not activate the bridge',
    );
  }
};

function errorMessage(error: unknown): string {
  return error instanceof Error ? error.message : String(error);
}

export default Object.assign(claudeCodeExtension, {
  execution: (() => ({
    supportsNativeThinkingUpdates: supportsPerTurnEffort,
  })) satisfies NonNullable<ConfiguredFelanExtension['execution']>,
});
associateExtensionConfig(claudeCodeExtension, CLAUDE_CODE_CONFIG);

export const claudeCodeWorkerExtension: InlineExtension = {
  name: '@felan-ai/ext-claude-code/worker-session',
  hidden: true,
  factory: (pi) => registerClaudeCodeWorkerHooks(pi),
};

export { activateClaudeCodeBridge, claudeCodeSupportedModels } from './bridge/index.js';
export type { ClaudeCodeSettings } from './bridge/config.js';
export { CLAUDE_CODE_CONFIG, claudeCodeSettingsFromConfig } from './config.js';
export { inspectClaudeCodeCli, MINIMUM_CLAUDE_CODE_VERSION } from './cli/detect.js';
