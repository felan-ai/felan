import type { Logger } from '@felan-ai/agent-core';
import type { SetupDependency } from '@felan-ai/daemon/session-runtime';
import { ANTIGRAVITY_CONFIG, isAntigravityReady } from '@felan-ai/ext-antigravity';
import { inspectBackgroundBashRuntime } from '@felan-ai/ext-background-bash';
import { inspectAgentBrowserRuntime, installManagedAgentBrowser, MANAGED_AGENT_BROWSER_VERSION } from '@felan-ai/ext-browser';
import { CLAUDE_CODE_CONFIG, claudeCodeSettingsFromConfig, inspectClaudeCodeCli } from '@felan-ai/ext-claude-code';
import { detectMarkitdown, installManagedMarkitdown } from '@felan-ai/ext-markitdown';
import { inspectRtkRuntime, installManagedRtk, MANAGED_RTK_VERSION } from '@felan-ai/ext-rtk-optimizer';
import type { DaemonGlobalSettings } from './global-settings.js';
import { resolveExtensionConfigSettings, type FelanSettings } from './settings.js';

/**
 * Antigravity drives the agy CLI the user installed, so it has nothing to install and no row in the dependency
 * catalog. It still counts as a model provider unless the user turns it off in its extension settings.
 * The check takes its own logger because the host setup runtime logs nowhere, and a failed check is the only place
 * that can say why no session starts.
 */
export function antigravityModelProvider(
  readSettings: () => Promise<DaemonGlobalSettings>, logger: Pick<Logger, 'warn' | 'debug'>,
): Pick<SetupDependency, 'extension' | 'check'> {
  return { extension: 'antigravity', check: async () => {
    const settings = await readSettings() as FelanSettings;
    const config = resolveExtensionConfigSettings(settings, [ANTIGRAVITY_CONFIG]).configs.get(ANTIGRAVITY_CONFIG.id);
    return { available: await isAntigravityReady(config ?? {}, logger) };
  } };
}

export const setupDependencies = (readSettings: () => Promise<DaemonGlobalSettings>): readonly SetupDependency[] => [
  { id: 'background-bash', extension: 'backgroundBash', label: 'Background processes', purpose: 'Background processes',
    description: 'Detached processes require standard POSIX shell and process utilities. No OS utilities will be installed.',
    check: async runtime => { const result = await inspectBackgroundBashRuntime(runtime); return result.available ? { available: true } : { available: false, reason: result.reason }; } },
  { id: 'agent-browser', extension: 'browser', label: 'agent-browser', purpose: 'Browser control', timing: 'first-use',
    description: `Download and verify reviewed agent-browser ${MANAGED_AGENT_BROWSER_VERSION} in Felan agent storage.`,
    check: async runtime => { const result = await inspectAgentBrowserRuntime(runtime); return result.available ? { available: true, version: result.invocation.version, source: result.invocation.source } : { available: false, reason: result.reason }; },
    install: installManagedAgentBrowser },
  { id: 'claude-code', extension: 'claudeCode', label: 'Claude Code', purpose: 'Claude models', providesModels: true,
    description: 'Felan uses the Claude Code CLI already installed on this machine and installs nothing.',
    check: async runtime => {
      const settings = await readSettings() as FelanSettings;
      const config = resolveExtensionConfigSettings(settings, [CLAUDE_CODE_CONFIG]).configs.get(CLAUDE_CODE_CONFIG.id);
      const result = await inspectClaudeCodeCli(runtime, claudeCodeSettingsFromConfig(config ?? {}));
      return result.available ? { available: true, version: result.version, source: 'path' } : { available: false, reason: result.reason };
    } },
  { id: 'markitdown', extension: 'markitdown', label: 'MarkItDown', purpose: 'Read PDF and Office files', timing: 'first-use',
    description: 'Create a private Python environment and install the pinned MarkItDown 0.1.7 document extras.',
    check: async runtime => { const result = await detectMarkitdown(runtime); return result.available ? { available: true, version: result.invocation.version, source: result.invocation.source } : { available: false, reason: result.reason }; },
    install: installManagedMarkitdown },
  { id: 'rtk', extension: 'rtkOptimizer', label: 'RTK', purpose: 'Shorter command output', timing: 'start',
    description: `Verify the pinned official installer and install RTK ${MANAGED_RTK_VERSION} in agent storage.`,
    check: async runtime => { const result = await inspectRtkRuntime(runtime); return { available: result.rtkAvailable,
      ...(result.version === undefined ? {} : { version: result.version }), ...(result.lastError === undefined ? {} : { reason: result.lastError }),
      ...(result.source === undefined ? {} : { source: result.source }) }; },
    install: installManagedRtk },
];
