import { RequestError, type AvailableCommand, type ContentBlock } from '@agentclientprotocol/sdk/unstable';
import type { PromptAttachment, SessionSnapshot } from '@felan-ai/session-protocol';
import type { PreparedAcpPrompt } from './prompt.js';

const COMPACT_COMMAND = {
  name: 'compact',
  description: 'Compact the session context',
  input: { hint: 'Optional compaction instructions' },
} as const;

export function availableCommands(catalog: SessionSnapshot['catalog']): AvailableCommand[] {
  const commands = catalog.commands.map(({ name: catalogName, description, kind }) => {
    const name = commandName(catalogName);
    return {
      name,
      description: description.trim() ? description : `${kind === 'skill' ? 'Run skill' : 'Run command'} /${name}`,
      input: { hint: 'Optional arguments' },
    };
  });
  if (!commands.some(command => command.name === COMPACT_COMMAND.name)) {
    commands.push({ ...COMPACT_COMMAND, input: { ...COMPACT_COMMAND.input } });
  }
  return commands;
}

export function resolveCommand(
  content: readonly ContentBlock[],
  prompt: PreparedAcpPrompt,
  catalog: SessionSnapshot['catalog'],
): { kind: 'compact'; instructions?: string }
  | { kind: 'invoke'; name: string; arguments: string; attachments?: PromptAttachment[] }
  | undefined {
  const first = content[0];
  const prefix = first?.type === 'text' ? /^\/([^/\s]+)(?=\s|$)/u.exec(first.text) : null;
  if (!prefix?.[1]) return undefined;
  const name = prefix[1];

  const target = catalog.commands.find(command => commandName(command.name) === name);
  if (!target && name !== COMPACT_COMMAND.name) return undefined;
  const args = prompt.text.slice(prefix[0].length).trim();
  const { attachments } = prompt;
  if (!target) {
    if (attachments?.length) throw RequestError.invalidParams(undefined, 'The /compact command does not accept images');
    return { kind: 'compact', ...(args ? { instructions: args } : {}) };
  }
  if (target.kind !== 'skill' && attachments?.length) {
    throw RequestError.invalidParams(undefined, 'Extension commands do not accept images');
  }
  return { kind: 'invoke', name: target.name, arguments: args, ...(attachments?.length ? { attachments } : {}) };
}

function commandName(name: string): string {
  return name.replace(/^\//u, '');
}
