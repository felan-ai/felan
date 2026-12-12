import type { FelanExtensionAPI } from '@felan-ai/agent-core';
import type { ClaudeCodeSettings } from './bridge/config.js';
import type { DetectedClaudeCodeCli } from './cli/detect.js';

export type ClaudeCodeActivation =
  | { cli?: undefined; reason: string }
  | { cli: DetectedClaudeCodeCli; modelsListed: boolean; registered: boolean; diagnostic?: string };

export function registerClaudeCodeCommand(
  pi: FelanExtensionAPI, settings: ClaudeCodeSettings, getActivation: () => ClaudeCodeActivation,
): void {
  pi.registerCommand('claude-code', {
    description: 'Inspect the Claude Code model provider',
    getArgumentCompletions: (prefix) => 'status'.startsWith(prefix.trimStart().toLowerCase())
      ? [{ value: 'status', label: 'status', description: 'Show Claude Code, provider and plan settings' }]
      : null,
    handler: async (args) => {
      const subcommand = args.trim().toLowerCase() || 'status';
      if (subcommand !== 'status') {
        await pi.ui.notify({ text: 'Usage: /claude-code [status]', level: 'warning' });
        return;
      }
      const activation = getActivation();
      const lines: string[] = [];
      let registered = false;
      if ('reason' in activation) {
        lines.push(`Claude Code: unavailable (${activation.reason})`);
      } else {
        registered = activation.registered;
        lines.push(`Claude Code: ${activation.cli.path} (${activation.cli.version})`);
        lines.push(activation.modelsListed ? 'Models: available' : activation.diagnostic
          ?? 'Claude Code is installed but did not list its models, which usually means it is not signed in. Run `claude`, sign in, then run `/reload` in Felan.');
      }
      lines.push(
        `Provider: ${registered ? 'registered' : 'not registered'}`,
        `plan=${settings.plan ?? 'pro'}`,
        `longContextExtraUsage=${settings.longContextExtraUsage ?? false}`,
        `forceTwoHundredK=${JSON.stringify(settings.forceTwoHundredK ?? [])}`,
      );
      await pi.ui.notify({ text: lines.join('\n'), level: registered ? 'info' : 'warning' });
    },
  });
}
