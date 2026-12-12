import type { FelanExtensionAPI } from '@felan-ai/agent-core';
import { describe, expect, it, vi } from 'vitest';
import { registerClaudeCodeCommand, type ClaudeCodeActivation } from '../src/command.js';

type Command = Parameters<FelanExtensionAPI['registerCommand']>[1];

function fixture(activation: ClaudeCodeActivation = { reason: 'Claude Code was not found on PATH.' }) {
  const notify = vi.fn();
  const getActivation = vi.fn(() => activation);
  let command!: Command;
  registerClaudeCodeCommand({
    ui: { notify },
    registerCommand: (name: string, value: Command) => {
      expect(name).toBe('claude-code');
      command = value;
    },
  } as unknown as FelanExtensionAPI, { plan: 'max', longContextExtraUsage: true, forceTwoHundredK: ['claude-opus-4-6'] }, getActivation);
  return {
    command, notify, getActivation,
    run: (args: string) => command.handler(args, {} as Parameters<Command['handler']>[1]),
  };
}

describe('/claude-code', () => {
  it.each(['', ' STATUS '])('reports missing CLI, provider state and plan settings for %j', async (args) => {
    const h = fixture();
    await h.run(args);
    expect(h.notify).toHaveBeenLastCalledWith({
      text: [
        'Claude Code: unavailable (Claude Code was not found on PATH.)', 'Provider: not registered',
        'plan=max', 'longContextExtraUsage=true', 'forceTwoHundredK=["claude-opus-4-6"]',
      ].join('\n'),
      level: 'warning',
    });
  });

  it('distinguishes model availability from successful provider registration', async () => {
    const h = fixture({ cli: { available: true, path: '/opt/bin/claude', version: '2.1.322' }, modelsListed: true, registered: false });
    await h.run('status');
    expect(h.notify).toHaveBeenLastCalledWith({
      text: expect.stringContaining('Claude Code: /opt/bin/claude (2.1.322)\nModels: available\nProvider: not registered'),
      level: 'warning',
    });
  });

  it.each(['install', 'help', 'status extra', 'unknown'])('shows usage for %j without inspecting anything', async (args) => {
    const h = fixture();
    await h.run(args);
    expect(h.notify).toHaveBeenLastCalledWith({ text: 'Usage: /claude-code [status]', level: 'warning' });
    expect(h.getActivation).not.toHaveBeenCalled();
  });

  it('completes only status', async () => {
    const h = fixture();
    expect((await h.command.getArgumentCompletions!(''))?.map(({ value }) => value)).toEqual(['status']);
    expect((await h.command.getArgumentCompletions!(' STA'))?.map(({ value }) => value)).toEqual(['status']);
    expect(await h.command.getArgumentCompletions!('install')).toBeNull();
    expect(await h.command.getArgumentCompletions!('status extra')).toBeNull();
  });
});
