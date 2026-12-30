import { shellExecutionMessage } from './shell-execution.js';
import type { AgentViewTranscript } from '../subagents/types.js';
import { COMPACTION_MESSAGE_TYPE, parseCompactionPresentation } from '@felan-ai/ext-session-compaction/view';
import type { Message, SessionSnapshot } from '@felan-ai/session-protocol';
import { stripVoiceRequest } from '@felan-ai/voice-app/client';
import { projectedNativeMessage, projectedStreamingContent, projectedStreamingMessage } from '../client/message-display.js';
import { uiText } from '../client/ui.js';
import type { AttachmentState } from '../client/sessions.js';
import type { PromptEcho, TranscriptNote } from './controller.js';

const promptMessages = new WeakMap<PromptEcho, AgentViewTranscript['messages'][number]>();
type NativeMessage = AgentViewTranscript['messages'][number];
const storedMessages = new WeakMap<NativeMessage, NativeMessage>();

function sanitizeStoredMessage(message: NativeMessage): NativeMessage {
  const cached = storedMessages.get(message);
  if (cached) return cached;
  let clean: NativeMessage;
  switch (message.role) {
    case 'assistant':
      clean = { ...message, content: message.content.map(part => part.type === 'text' ? { ...part, text: uiText(part.text) }
        : part.type === 'thinking' ? { ...part, thinking: uiText(part.thinking) } : { ...part, name: uiText(part.name) }),
      ...(message.errorMessage === undefined ? {} : { errorMessage: uiText(message.errorMessage) }) };
      break;
    case 'user':
      clean = { ...message, content: typeof message.content === 'string' ? uiText(message.content)
        : message.content.map(part => part.type === 'text' ? { ...part, text: uiText(part.text) } : part) };
      break;
    case 'toolResult':
      clean = { ...message, toolName: uiText(message.toolName), content: message.content.map(part => part.type === 'text' ? { ...part, text: uiText(part.text) } : part) };
      break;
    case 'bashExecution': {
      const { fullOutputPath: _, ...shell } = message;
      clean = shell;
      break;
    }
    default: clean = message;
  }
  storedMessages.set(message, clean);
  return clean;
}

const spoken = new WeakMap<Message, Message | null>();
/**
 * A message that Felan Voice sent, ready to show. A daemon that keeps prompt context returns the call note apart from the
 * text. Any other daemon leaves the note in the text, where it is taken out here.
 */
function voiceMessage(message: Message): Message | undefined {
  if (message.role !== 'user') return undefined;
  if (message.context?.from === 'voice') return message;
  let result = spoken.get(message);
  if (result === undefined) {
    let noted = false;
    const content = message.content.map(part => {
      if (part.type !== 'text') return part;
      const text = stripVoiceRequest(part.text);
      noted ||= text !== part.text;
      return { ...part, text };
    });
    // The same object on every render keeps the transcript from rebuilding the message.
    result = noted ? { ...message, content } : null;
    spoken.set(message, result);
  }
  return result ?? undefined;
}

function promptMessage(echo: PromptEcho): AgentViewTranscript['messages'][number] {
  let message = promptMessages.get(echo);
  if (!message) {
    message = { role: 'user', timestamp: echo.timestamp, content: [{ type: 'text', text: echo.text }] };
    promptMessages.set(echo, message);
  }
  return message;
}

export function projectTuiTranscript(snapshot: SessionSnapshot, history: readonly Message[], settings: AgentViewTranscript['settings'],
  transcriptNotes: readonly TranscriptNote[] = [], promptEchoes: readonly PromptEcho[] = [], stored?: AttachmentState['stored']): AgentViewTranscript {
  const messages: AgentViewTranscript['messages'] = [];
  const fallbacks: NonNullable<AgentViewTranscript['fallbacks']> = [];
  const compactions: NonNullable<AgentViewTranscript['compactions']> = [];
  const notes: NonNullable<AgentViewTranscript['notes']> = [];
  const confirmedEchoes = new Map(promptEchoes.flatMap(echo => echo.message ? [[echo.message, echo] as const] : []));
  // Notes anchored to entries outside the current branch disappear, as Pi's chat rebuild drops them.
  const placeNotes = (after?: string) => {
    for (const note of transcriptNotes) if (note.after === after) notes.push({ before: messages.length, text: uiText(note.text), level: note.level });
  };
  placeNotes();
  for (const item of history) {
    const moved = movedText(item);
    if (moved) {
      notes.push({ before: messages.length, text: moved, level: 'info' });
      placeNotes(item.id);
      continue;
    }
    try {
      const echo = confirmedEchoes.get(item.id);
      // Keeping the echoed value avoids rebuilding retained transcript components for a server timestamp change.
      const voice = voiceMessage(item);
      const message = echo && item.role === 'user' && item.content.length === 1 && item.content[0]?.type === 'text' && item.content[0].text === echo.text
        ? promptMessage(echo) : projectedNativeMessage(voice ?? item);
      if (voice && message) notes.push({ before: messages.length, text: 'From a voice call', level: 'info' });
      if (stored && message?.role === 'custom') fallbacks.push({ before: messages.length, text: messageText(item) });
      else if (message) messages.push(stored ? sanitizeStoredMessage(message) : message);
      else if (item.customType === COMPACTION_MESSAGE_TYPE) {
        const metadata = parseCompactionPresentation(item.details);
        if (metadata.method) compactions.push({ message: messages.length, method: metadata.method });
        messages.push({ role: 'compactionSummary', summary: messageText(item), tokensBefore: metadata.tokensBefore, timestamp: item.timestamp });
      } else if (['user', 'assistant', 'tool'].includes(item.role)) fallbacks.push({ before: messages.length, text: `${item.role}:\n\n${messageText(item)}` });
    } catch {
      fallbacks.push({ before: messages.length, text: `[Display metadata unavailable]\n${item.role}:\n\n${messageText(item)}` });
    }
    placeNotes(item.id);
  }
  for (const echo of promptEchoes) if (!echo.message) {
    const message = promptMessage(echo);
    messages.push(stored ? sanitizeStoredMessage(message) : message);
  }
  let streaming: AgentViewTranscript['streaming'];
  try { streaming = projectedStreamingMessage(snapshot); } catch { streaming = undefined; }
  if (stored && streaming) streaming = sanitizeStoredMessage(streaming);
  const streamingContent = streaming ? undefined : projectedStreamingContent(snapshot);
  if (stored) for (const part of streamingContent ?? []) {
    if (part.type === 'text') part.text = uiText(part.text);
    else part.thinking = uiText(part.thinking);
  }
  const runningShells: number[] = [];
  for (const item of stored ? [] : snapshot.presentation) {
    const message = shellExecutionMessage(item);
    if (!message) continue;
    runningShells.push(messages.length);
    messages.push(message);
  }
  return { agentId: snapshot.session, cwd: stored?.unavailable.includes('cwd') ? '' : snapshot.cwd,
    messages, pendingTools: snapshot.tools.filter(tool => tool.state === 'running').map(tool => tool.id),
    settings, tools: stored ? snapshot.tools.map(tool => ({ ...tool, output: uiText(tool.output) })) : snapshot.tools, fallbacks, compactions, runningShells,
    ...(notes.length ? { notes } : {}), ...(streaming ? { streaming } : {}), ...(streamingContent ? { streamingContent } : {}) };
}

export function transcriptNoteText(note: Pick<TranscriptNote, 'text' | 'level'>): string {
  return note.level === 'info' ? note.text : `${note.level === 'warning' ? 'Warning' : 'Error'}: ${note.text}`;
}

function movedText(message: Message): string | undefined {
  if (message.role !== 'custom' || message.customType !== 'felan.session-moved.v1') return undefined;
  const { details } = message;
  if (!details || typeof details !== 'object' || Array.isArray(details)) return undefined;
  const { to } = details;
  if (!to || typeof to !== 'object' || Array.isArray(to) || typeof to.cwd !== 'string') return undefined;
  const branch = typeof to.branch === 'string' && to.branch ? ` on ${to.branch}` : '';
  return uiText(`Moved to ${to.cwd}${branch}`).replace(/[\r\n\t]/gu, ' ');
}

function messageText(message: Message): string {
  return uiText(message.content.flatMap(part => part.type === 'text' || part.type === 'thinking' || part.type === 'tool_result' ? [part.text]
    : part.type === 'resource_link' ? [part.uri] : part.type === 'image' ? ['[Image]'] : []).join('\n'));
}
