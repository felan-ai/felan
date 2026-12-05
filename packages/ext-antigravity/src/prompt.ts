import { createHash } from 'node:crypto';
import type { ImageContent, Message, TextContent, UserMessage } from '@felan-ai/agent-core';

type ConversationMessage = Exclude<Message, { role: 'system' }>;
type ToolResultMessage = Extract<Message, { role: 'toolResult' }>;

const MESSAGE_LIMIT = 50_000;
const HISTORY_LIMIT = 600_000;
const TOOL_RESULT_LIMIT = 200_000;
const SYSTEM_UPDATE_LIMIT = 4_000;
const SYSTEM_CONTEXT_LINES = 2;
const HISTORY_START = '<conversation_history>\nFelan replayed the conversation so far as a record of what already happened.';
const HISTORY_END = '\n</conversation_history>';
const CONTINUE = 'Continue from the conversation above.';

function textParts(content: readonly (TextContent | ImageContent)[]): string[] {
  return content.map(block => block.type === 'text' ? block.text : '[image omitted]');
}

function userText(content: UserMessage['content']): string {
  return typeof content === 'string' ? content : textParts(content).join('\n');
}

function toolOutput(message: ToolResultMessage): string {
  const parts = textParts(message.content);
  return parts.some(part => part !== '') ? parts.join('\n') : '(no output)';
}

function truncate(text: string, limit: number): string {
  if (text.length <= limit) return text;

  let omitted = text.length - limit;
  for (;;) {
    const marker = `\n[${omitted} characters omitted]\n`;
    const retained = limit - marker.length;
    const head = Math.ceil(retained / 2);
    if (text.length - retained === omitted) {
      return text.slice(0, head) + marker + text.slice(text.length - (retained - head));
    }
    omitted = text.length - retained;
  }
}

function renderMessage(message: ConversationMessage): string | undefined {
  switch (message.role) {
    case 'user':
      return `[user]\n${userText(message.content)}`;
    case 'assistant': {
      const entries: string[] = [];
      for (const block of message.content) {
        if (block.type === 'text' && block.text !== '') entries.push(`[assistant]\n${block.text}`);
        if (block.type === 'toolCall') {
          entries.push(`[assistant called tool ${block.name}]\n${JSON.stringify(block.arguments)}`);
        }
      }
      return entries.length > 0 ? entries.join('\n') : undefined;
    }
    case 'toolResult':
      return `[tool ${message.isError ? 'error' : 'result'} ${message.toolName}]\n${toolOutput(message)}`;
  }
}

function renderEntries(messages: readonly ConversationMessage[]): string[] {
  const entries: string[] = [];
  for (const message of messages) {
    const entry = renderMessage(message);
    if (entry !== undefined) entries.push(truncate(entry, MESSAGE_LIMIT));
  }
  return entries;
}

// System messages carry prompt and tool state. The provider sends that state separately from replay.
function splitConversation(messages: readonly Message[]) {
  const conversation = messages.filter(message => message.role !== 'system');
  const last = conversation.at(-1);
  return last?.role === 'user'
    ? { history: conversation.slice(0, -1), currentUser: userText(last.content) }
    : { history: conversation, currentUser: undefined };
}

function currentMessage(currentUser: string | undefined): string {
  return currentUser === undefined ? CONTINUE : `<user_message>\n${currentUser}\n</user_message>`;
}

export function renderConversation(messages: readonly Message[]): string {
  const { history, currentUser } = splitConversation(messages);
  if (history.length === 0 && currentUser !== undefined) return currentUser;

  const entries = renderEntries(history);
  let length = HISTORY_START.length + HISTORY_END.length;
  for (const entry of entries) length += 1 + entry.length;

  let omitted = 0;
  let notice = '';
  for (const entry of entries) {
    if (length + notice.length <= HISTORY_LIMIT) break;
    length -= 1 + entry.length;
    omitted++;
    notice = `\n[${omitted} earlier messages omitted]`;
  }

  const kept = entries.slice(omitted).map(entry => `\n${entry}`).join('');
  return `${HISTORY_START}${notice}${kept}${HISTORY_END}\n\n${currentMessage(currentUser)}`;
}

export function renderNewMessages(messages: readonly Message[]): string {
  const { history, currentUser } = splitConversation(messages);
  if (history.length === 0) return currentUser ?? 'Continue.';

  return [...renderEntries(history), currentMessage(currentUser)].join('\n');
}

export function toolResultText(message: ToolResultMessage): string {
  return truncate(toolOutput(message), TOOL_RESULT_LIMIT);
}

function fingerprintEntry(message: ConversationMessage): unknown[] {
  switch (message.role) {
    case 'user':
      return [message.role, userText(message.content)];
    case 'assistant': {
      const content = [];
      for (const block of message.content) {
        if (block.type === 'text') content.push([block.type, block.text]);
        if (block.type === 'toolCall') content.push([block.type, block.id, block.name, block.arguments]);
      }
      return [message.role, content];
    }
    case 'toolResult':
      return [message.role, message.toolCallId, message.toolName, message.isError, textParts(message.content).join('\n')];
  }
}

function sortObjectKeys(_key: string, value: unknown): unknown {
  if (value === null || typeof value !== 'object' || Array.isArray(value)) return value;
  const object = value as Record<string, unknown>;
  return Object.fromEntries(Object.keys(object).sort().map(key => [key, object[key]]));
}

export function transcriptFingerprint(messages: readonly Message[]): string {
  const hash = createHash('sha256');
  for (const message of messages) {
    if (message.role === 'system') continue;
    hash.update(JSON.stringify(fingerprintEntry(message), sortObjectKeys)).update('\n');
  }
  return hash.digest('hex');
}

export type SystemPromptChange =
  | { readonly kind: 'same' }
  | { readonly kind: 'update'; readonly text: string }
  | { readonly kind: 'rebuild' };

export function systemPromptChange(previous: string, current: string): SystemPromptChange {
  if (previous === current) return { kind: 'same' };

  const oldLines = previous === '' ? [] : previous.split('\n');
  const newLines = current === '' ? [] : current.split('\n');
  let start = 0;
  let oldEnd = oldLines.length;
  let newEnd = newLines.length;
  while (start < oldEnd && start < newEnd && oldLines[start] === newLines[start]) start++;
  while (oldEnd > start && newEnd > start && oldLines[oldEnd - 1] === newLines[newEnd - 1]) {
    oldEnd--;
    newEnd--;
  }

  const contextStart = Math.max(0, start - SYSTEM_CONTEXT_LINES);
  const oldRegion = oldLines.slice(contextStart, oldEnd + SYSTEM_CONTEXT_LINES).join('\n');
  const newRegion = newLines.slice(contextStart, newEnd + SYSTEM_CONTEXT_LINES).join('\n');
  if (oldRegion.length > SYSTEM_UPDATE_LIMIT || newRegion.length > SYSTEM_UPDATE_LIMIT) return { kind: 'rebuild' };

  const intro = 'Felan changed part of your system instructions.';
  if (newEnd > start) {
    return {
      kind: 'update',
      text: `${intro}\nThe following text replaces the earlier version of this section.\n<system_instructions_update>\n${newRegion}\n</system_instructions_update>`,
    };
  }

  const removed = oldLines.slice(start, oldEnd).join('\n');
  const lines = [intro, 'The following section was removed.', '<removed_system_instructions>', removed, '</removed_system_instructions>'];
  if (contextStart < start) lines.push('Unchanged lines before the removed section:', ...oldLines.slice(contextStart, start));
  if (oldEnd < oldLines.length) lines.push('Unchanged lines after the removed section:', ...oldLines.slice(oldEnd, oldEnd + SYSTEM_CONTEXT_LINES));
  return { kind: 'update', text: lines.join('\n') };
}
