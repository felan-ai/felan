import type { ContentBlock, SessionUpdate, ToolCallContent } from '@agentclientprotocol/sdk/unstable';
import { readMessageDisplay, type Message, type SessionSnapshot } from '@felan-ai/session-protocol';
import { EventEmitter, once } from 'node:events';
import type { AcpClientSupport } from './client-support.js';
import { AcpCompaction } from './compaction.js';
import { AcpNotices } from './notices.js';
import type { AcpOutbox } from './outbox.js';
import { AcpToolCallIdRegistry, createAcpToolCallUpdate } from './session-updates.js';
import { AcpTaskPlan } from './task-plan.js';
import { AcpUsage } from './usage.js';

const CALL_WAIT_MS = 1_000;
type ToolCall = Extract<Message['content'][number], { type: 'tool_call' }>;
type ToolResult = Extract<Message['content'][number], { type: 'tool_result' }>;
type HistoryEntry = Pick<Message, 'entryId' | 'timestamp'>;
type AgentLink = (executionId: string, toolCallId: string, content: ToolCallContent[]) => string | undefined;

interface UpdateSource {
  readonly parent?: string;
  readonly checkpoint?: HistoryEntry | undefined;
  readonly linkAgent?: AgentLink;
}

function displayToolName(message: Message): string | undefined {
  try {
    const display = readMessageDisplay(message.details);
    return display?.kind === 'tool' ? display.name : undefined;
  } catch { return undefined; }
}

export class AcpProtocolUpdates {
  readonly #messages = new Set<string>();
  readonly #streams = new Map<string, { message: string; kind: 'assistant' | 'thinking'; text: string }>();
  readonly #tools = new Map<string, string>();
  readonly #calls = new Map<string, ToolCall>();
  readonly #announced = new EventEmitter();
  readonly #finishedTools = new Set<string>();
  readonly #compaction: AcpCompaction;
  readonly #notices: AcpNotices | undefined;
  readonly #usage: AcpUsage;
  #title = '';
  #publishAbsorbedPlan = false;
  #lastEntry: HistoryEntry | undefined;
  #seenUser: boolean;
  visibleUpdates = 0;

  constructor(
    readonly sessionId: string,
    readonly cwd: string,
    readonly outbox: AcpOutbox,
    readonly ids: AcpToolCallIdRegistry,
    readonly support: AcpClientSupport,
    readonly plan = new AcpTaskPlan(support.plan, update => outbox.send(sessionId, update)),
    private readonly source: UpdateSource = {},
  ) {
    this.#lastEntry = source.checkpoint;
    this.#seenUser = source.checkpoint !== undefined;
    const send = (update: SessionUpdate) => this.send(update);
    this.#compaction = new AcpCompaction(support.compaction, send);
    this.#notices = support.notices ? new AcpNotices(send) : undefined;
    this.#usage = new AcpUsage(send);
  }

  get checkpoint(): HistoryEntry | undefined { return this.#lastEntry; }

  toolId(id: string): string {
    const key = this.source.checkpoint ? `${this.source.checkpoint.entryId}:${id}` : id;
    return this.ids.current(key) ?? this.ids.claim(key);
  }

  /** The call behind an approval. The daemon can ask for approval before it publishes the message that holds the call. */
  async pendingCall(id: string, signal: AbortSignal) {
    if (!this.#calls.has(id)) await once(this.#announced, `call:${id}`, { signal: AbortSignal.any([signal, AbortSignal.timeout(CALL_WAIT_MS)]) }).catch(() => {});
    const call = this.#calls.get(id);
    return call && { ...createAcpToolCallUpdate(this.cwd, this.toolId(id), call.name, call.arguments), name: call.name };
  }

  private newHistory(messages: readonly Message[]): readonly Message[] {
    if (!this.source.parent || !this.#lastEntry) return messages;
    const { entryId, timestamp } = this.#lastEntry;
    const index = messages.findIndex(message => message.entryId === entryId);
    return index >= 0 ? messages.slice(index + 1) : messages.filter(message => message.timestamp > timestamp);
  }

  async replay(messages: readonly Message[]): Promise<void> {
    for (const message of this.newHistory(messages)) this.message(message, 'replay');
    this.plan.publish();
    await this.flush();
  }

  absorbHistory(messages: readonly Message[]): void {
    for (const message of messages) this.message(message, 'silent');
    this.#publishAbsorbedPlan = true;
  }

  observe(snapshot: SessionSnapshot): void {
    if (this.#publishAbsorbedPlan) {
      this.#publishAbsorbedPlan = false;
      this.plan.publish();
    }
    if (snapshot.title !== this.#title) {
      this.#title = snapshot.title;
      this.send({ sessionUpdate: 'session_info_update', title: snapshot.title || null });
    }
    this.#compaction.observe(snapshot);
    for (const message of this.newHistory(snapshot.history.entries)) this.message(message, 'live');
    for (const stream of snapshot.activeStreams) {
      if (this.#messages.has(stream.message)) continue;
      const previous = this.#streams.get(stream.id)?.text ?? '';
      if (!stream.text.startsWith(previous)) continue;
      this.text(stream.kind === 'assistant' ? 'agent_message_chunk' : 'agent_thought_chunk', stream.message, stream.text.slice(previous.length));
      this.#streams.set(stream.id, { message: stream.message, kind: stream.kind, text: stream.text });
    }
    for (const tool of snapshot.tools) {
      if (this.#finishedTools.has(tool.id)) continue;
      const fingerprint = JSON.stringify(tool);
      if (this.#tools.get(tool.id) === fingerprint) continue;
      this.#tools.set(tool.id, fingerprint);
      const details = createAcpToolCallUpdate(this.cwd, this.toolId(tool.id), tool.name, this.#calls.get(tool.id)?.arguments ?? {});
      this.send({ sessionUpdate: 'tool_call_update', ...details, name: tool.name,
        status: tool.state === 'running' ? 'in_progress' : tool.state === 'completed' ? 'completed' : 'failed',
        ...(tool.output ? { content: [{ type: 'content', content: { type: 'text', text: tool.output } }] } : {}) });
    }
    this.#notices?.observe(snapshot.presentation);
    this.#usage.observe(snapshot.presentation);
  }

  private message(message: Message, mode: 'live' | 'replay' | 'silent'): void {
    if (this.#messages.has(message.id)) return;
    this.#messages.add(message.id);
    if (this.source.parent) this.#lastEntry = { entryId: message.entryId, timestamp: message.timestamp };
    if (mode !== 'silent' && this.#compaction.message(message, mode === 'replay')) return;
    if (mode !== 'silent' && message.role === 'user' && this.source.parent) {
      const delegated = !this.#seenUser || message.origin?.kind === 'automation' && message.origin.source === 'execution';
      this.#seenUser = true;
      if (delegated || !message.origin || message.origin.kind === 'automation') {
        const content = message.content.flatMap((part): ContentBlock[] => {
          switch (part.type) {
            case 'text': return [{ type: 'text', text: part.text }];
            case 'image': return [{ type: 'image', data: part.data, mimeType: part.mimeType }];
            case 'resource_link': return [{ ...part, name: part.name ?? part.uri }];
            default: return [];
          }
        });
        this.send({ sessionUpdate: 'session_message', messageId: message.id, recipientSessionId: this.sessionId,
          ...(delegated ? { senderSessionId: this.source.parent } : {}), content });
        return;
      }
    }
    const streamed = { assistant: '', thinking: '' };
    for (const stream of this.#streams.values()) if (stream.message === message.id) streamed[stream.kind] += stream.text;
    for (const part of message.content) {
      if (mode !== 'silent' && (part.type === 'text' || part.type === 'thinking')) {
        const kind = part.type === 'thinking' ? 'thinking' : 'assistant';
        let text = part.text;
        if (message.role === 'assistant' && streamed[kind]) {
          const prefix = streamed[kind];
          const count = Math.min(prefix.length, text.length);
          if (prefix.slice(0, count) === text.slice(0, count)) { text = text.slice(count); streamed[kind] = prefix.slice(count); }
        }
        if (message.role === 'assistant') this.text(part.type === 'thinking' ? 'agent_thought_chunk' : 'agent_message_chunk', message.id, text);
        else if (message.role === 'user' && part.type === 'text') this.text('user_message_chunk', message.id, text);
      } else if (mode !== 'silent' && part.type === 'resource_link' && message.role === 'user') {
        this.send({ sessionUpdate: 'user_message_chunk', messageId: message.id, content: { ...part, name: part.name ?? part.uri } });
      } else if (mode !== 'silent' && part.type === 'image' && message.role === 'user') {
        this.send({ sessionUpdate: 'user_message_chunk', messageId: message.id, content: { type: 'image', data: part.data, mimeType: part.mimeType } });
      } else if (part.type === 'tool_call') {
        this.#calls.set(part.id, part);
        this.#finishedTools.delete(part.id);
        if (mode !== 'silent') this.send({ sessionUpdate: 'tool_call', ...createAcpToolCallUpdate(this.cwd, this.toolId(part.id), part.name, part.arguments), name: part.name, status: 'pending' });
        this.#announced.emit(`call:${part.id}`);
      } else if (part.type === 'tool_result') {
        this.result(message, part, mode);
      }
    }
    for (const [id, stream] of this.#streams) if (stream.message === message.id) this.#streams.delete(id);
  }

  private result(message: Message, result: ToolResult, mode: 'live' | 'replay' | 'silent'): void {
    const call = this.#calls.get(result.id);
    this.#calls.delete(result.id);
    this.#tools.delete(result.id);
    this.#finishedTools.add(result.id);
    const changed = !result.isError && this.plan.collect(call?.name, result.details);
    if (mode === 'silent') return;
    const name = call?.name ?? displayToolName(message);
    const content: ToolCallContent[] = [{ type: 'content', content: { type: 'text', text: result.text } }];
    for (const part of message.content) if (part.type === 'image') {
      content.push({ type: 'content', content: { type: 'image', data: part.data, mimeType: part.mimeType } });
    }
    const toolCallId = this.toolId(result.id);
    const details = result.details;
    if (name === 'Agent' && !result.isError && details && typeof details === 'object' && !Array.isArray(details)
      && typeof details.agentId === 'string') {
      const child = this.source.linkAgent?.(details.agentId, toolCallId, content);
      if (child) content.push({ type: 'session', sessionId: child });
    }
    this.send({ sessionUpdate: 'tool_call_update', toolCallId, ...(name ? { name } : {}),
      status: result.isError ? 'failed' : 'completed', content });
    if (changed && mode === 'live') this.plan.publish();
  }

  private text(sessionUpdate: 'agent_message_chunk' | 'agent_thought_chunk' | 'user_message_chunk', messageId: string, text: string): void {
    // Chunk on code points so UTF-8 and surrogate pairs survive bounded notifications.
    let chunk = '';
    for (const point of text) {
      chunk += point;
      if (chunk.length >= 16_000) { this.send({ sessionUpdate, messageId, content: { type: 'text', text: chunk } }); chunk = ''; }
    }
    if (chunk) this.send({ sessionUpdate, messageId, content: { type: 'text', text: chunk } });
  }

  send(update: SessionUpdate): void {
    if (update.sessionUpdate === 'agent_message_chunk' || update.sessionUpdate === 'agent_thought_chunk'
      || update.sessionUpdate === 'tool_call' || update.sessionUpdate === 'tool_call_update'
      || update.sessionUpdate === 'compaction_update' || update.sessionUpdate === 'notice') this.visibleUpdates++;
    this.outbox.send(this.sessionId, update);
  }

  async flush(): Promise<void> { await this.#usage.flush(); await this.outbox.flush(); }
}
