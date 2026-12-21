import { utf8Length } from '../utf8.js';
import { sameVoiceSession, type VoiceBroker, type VoiceRouterItem, type VoiceSessionRef, type VoiceSessions, type VoiceToolCall, type VoiceTranscriptLine } from '../contracts.js';
import { routerSessionRef } from '../sessions/tools.js';
import { DELEGATION_TEXT_BYTES, identifier, record, safeLine, utf8Prefix } from './protocol.js';
import type { VoiceEngineTimers } from './timers.js';

const MAX_QUEUED = 8;
const MAX_IDENTITIES = 4_096;
const MEMORY_EXCHANGES = 4;
const MAX_STEPS = 6;
const MAX_INPUT_ITEMS = 64;
const DELEGATION_TIMEOUT = 60_000;
const TOOL_TIMEOUT = 30_000;
const TOO_LONG = 'That took too long, so I stopped.';
const ROUTER_FAILED = "I couldn't do that: the session router failed.";
const STEP_LIMIT = "I couldn't do that: the request needed too many steps.";
const TIMED_OUT = '{"error":"timed out"}';
const TOOL_FAILED = '{"error":"session tool failed; do not retry an uncertain action"}';
const TOOL_TOO_LARGE = '{"error":"session tool output exceeded the limit; the action may have occurred"}';

type Delegation = { id: string; text: string; deadline: number; startedWork: boolean };
export type Exchange = { user: string; assistant: string };

interface DelegationOptions {
  broker: VoiceBroker;
  provider: string;
  sessions: VoiceSessions;
  timers: VoiceEngineTimers;
  now: () => number;
  signal: AbortSignal;
  memory: Exchange[];
  instructions: () => string;
  reply: (id: string, text: string, channel: 'speakable' | 'commentary') => boolean;
  started: (id: string, ref: VoiceSessionRef) => void;
  transcript: () => readonly VoiceTranscriptLine[];
  action: (text: string) => void;
  settled: () => void;
  /** Receives the daemon's already-sanitized failure, which is logged but never spoken. */
  failed?: (message: string) => void;
}

export class Delegations {
  private readonly queue: Delegation[] = [];
  private readonly seen = new Set<string>();
  private running = false;

  constructor(private readonly options: DelegationOptions) {}

  get pending(): boolean {
    return this.running;
  }

  receive(id: string, text: string, decline?: () => void): boolean {
    if (this.options.signal.aborted || this.seen.has(id)) return true;
    if (this.seen.size >= MAX_IDENTITIES || (!decline && this.queue.length >= MAX_QUEUED)) return false;
    this.seen.add(id);
    if (decline) {
      decline();
      return true;
    }
    this.queue.push({ id, text, deadline: this.options.now() + DELEGATION_TIMEOUT, startedWork: false });
    if (!this.running) void this.drain();
    return true;
  }

  private async drain(): Promise<void> {
    const { signal, reply, memory, settled } = this.options;
    this.running = true;
    try {
      while (!signal.aborted) {
        const request = this.queue.shift();
        if (!request) return;
        const answer = await this.answer(request);
        if (signal.aborted || !reply(request.id, answer, request.startedWork ? 'commentary' : 'speakable')) return;
        memory.push({ user: request.text, assistant: answer });
        if (memory.length > MEMORY_EXCHANGES) memory.shift();
      }
    } finally {
      this.queue.length = 0;
      this.running = false;
      if (!signal.aborted) settled();
    }
  }

  private async answer(request: Delegation): Promise<string> {
    const { now, timers, signal: lifetime } = this.options;
    const remaining = request.deadline - now();
    if (remaining <= 0) return TOO_LONG;
    const timeout = new AbortController();
    const signal = AbortSignal.any([lifetime, timeout.signal]);
    const timer = timers.setTimeout(() => timeout.abort(), remaining);
    try {
      return await this.route(request, signal);
    } catch (error) {
      if (timeout.signal.aborted) return TOO_LONG;
      if (!lifetime.aborted) this.options.failed?.(safeLine(error instanceof Error ? error.message : String(error), 400));
      // Broker errors can contain private provider diagnostics. Keep them out of speech.
      return ROUTER_FAILED;
    } finally {
      timers.clearTimeout(timer);
    }
  }

  private async route(request: Delegation, signal: AbortSignal): Promise<string> {
    const { broker, provider, instructions, sessions, timers, action, memory, started, transcript } = this.options;
    let input: VoiceRouterItem[] = [];
    for (const { user, assistant } of memory) {
      input.push({ type: 'message', role: 'user', text: user }, { type: 'message', role: 'assistant', text: assistant });
    }
    input.push({ type: 'message', role: 'user', text: request.text });
    const seenCalls = new Set<string>();
    for (let step = 0; step < MAX_STEPS; step++) {
      const { output } = await abortable(signal, () => broker.route({ provider, instructions: instructions(), tools: sessions.tools, input }, signal));
      signal.throwIfAborted();
      const calls = output.filter(item => item.type === 'function_call');
      if (!calls.length) {
        const reply = utf8Prefix(output.flatMap(item => item.type === 'message' ? [item.text.trim()] : []).filter(Boolean).join(' '), DELEGATION_TEXT_BYTES).trim();
        return reply || "I couldn't do that: the session router did not return an answer.";
      }
      if (input.length + 2 * calls.length > MAX_INPUT_ITEMS) return STEP_LIMIT;
      const next = [...input];
      for (const { type, ...call } of calls) {
        if (seenCalls.has(call.callId)) continue;
        signal.throwIfAborted();
        seenCalls.add(call.callId);
        const caption = toolCaption(call, sessions);
        const result = sessions.tools.some(tool => tool.name === call.name)
          ? await executeTool(sessions, timers, call, signal, transcript()) : '{"error":"unknown session tool"}';
        signal.throwIfAborted();
        if (call.name === 'send_message' || call.name === 'create_session' || call.name === 'answer_question') {
          const output = jsonRecord(result);
          if (output && !('error' in output) && typeof output['session_id'] === 'string') {
            request.startedWork = true;
            started(request.id, routerSessionRef(output['session_id']));
          }
        }
        action(caption(result));
        next.push({ type, ...call }, { type: 'function_call_output', callId: call.callId, output: result });
      }
      if (next.length === input.length) return ROUTER_FAILED;
      input = next;
    }
    return STEP_LIMIT;
  }
}

async function executeTool(sessions: VoiceSessions, timers: VoiceEngineTimers, call: VoiceToolCall, delegation: AbortSignal,
  transcript: readonly VoiceTranscriptLine[]): Promise<string> {
  const timeout = new AbortController();
  const signal = AbortSignal.any([delegation, timeout.signal]);
  const timer = timers.setTimeout(() => timeout.abort(), TOOL_TIMEOUT);
  try {
    const output = await abortable(signal, () => sessions.execute(call, signal, transcript));
    return typeof output !== 'string' ? TOOL_FAILED : utf8Length(output) > 16_384 ? TOOL_TOO_LARGE : output;
  } catch {
    delegation.throwIfAborted();
    return timeout.signal.aborted ? TIMED_OUT : TOOL_FAILED;
  } finally {
    timers.clearTimeout(timer);
  }
}

function abortable<T>(signal: AbortSignal, run: () => Promise<T>): Promise<T> {
  return new Promise((resolve, reject) => {
    signal.throwIfAborted();
    // Let cancellation unblock the queue even if the underlying I/O does not stop.
    const onAbort = () => reject(signal.reason);
    signal.addEventListener('abort', onAbort, { once: true });
    void Promise.resolve().then(() => { signal.throwIfAborted(); return run(); }).then(resolve, reject)
      .finally(() => signal.removeEventListener('abort', onAbort));
  });
}

function jsonRecord(value: string): Record<string, unknown> | undefined {
  try { return record(JSON.parse(value)); } catch { return undefined; }
}

function toolCaption(call: VoiceToolCall, sessions: VoiceSessions): (output: string) => string {
  const args = jsonRecord(call.arguments);
  const id = identifier(args?.['session_id']);
  const ref = id === undefined ? sessions.focus() : routerSessionRef(id);
  const summary = sessions.snapshot().find(session => sameVoiceSession(session.ref, ref));
  const target = (summary && safeLine(summary.title, 80)) || 'the session';
  return output => {
    const result = jsonRecord(output);
    const failed = Boolean(result?.['error']);
    switch (call.name) {
      case 'list_sessions': return failed ? 'Could not list sessions' : 'Listed sessions';
      case 'read_session': return failed ? `Could not read ${target}` : `Read ${target}`;
      case 'create_session': return failed ? 'Could not start a session' : 'Started a session';
      case 'send_message': {
        const delivery = result?.['delivery'] ?? args?.['delivery'] ?? (summary?.state === 'working' ? 'steer' : undefined);
        return delivery === 'steer' ? (failed ? `Could not steer ${target}` : `Steered ${target}`)
          : (failed ? `Could not send a message to ${target}` : `Sent a message to ${target}`);
      }
      case 'read_question': return failed ? `Could not read the question in ${target}` : `Read the question in ${target}`;
      case 'answer_question': return failed ? `Could not answer ${target}` : `Answered ${target}`;
      case 'cancel_run': return failed ? `Could not cancel the run in ${target}` : `Cancelled the run in ${target}`;
      case 'switch_model': return failed ? `Could not switch the model in ${target}` : `Switched the model in ${target}`;
      case 'focus_session': return failed ? `Could not focus ${target}` : `Focused ${target}`;
      default: return failed ? 'Could not run a session action' : 'Ran a session action';
    }
  };
}
