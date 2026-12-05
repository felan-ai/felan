import { createHash, randomUUID } from 'node:crypto';
import { resolve } from 'node:path';
import { contentText, createAssistantMessageEventStream, getCurrentSystemMessage, getCurrentTools } from '@felan-ai/agent-core';
import type { Api, AssistantMessage, AssistantMessageEventStream, Context, ExtensionAPI, Model, SimpleStreamOptions } from '@felan-ai/agent-core';
import { AGENT_NAME, MCP_TOOL_PREFIX, PROVIDER_ID } from './contracts.js';
import type { AgyEvent, AgyProcess, AntigravityModelEntry, ParkedCall, StartAgy, ToolBridge } from './contracts.js';
import { agyModelId } from './models.js';
import { startAgy } from './process.js';
import { renderConversation, renderNewMessages, systemPromptChange, toolResultText, transcriptFingerprint } from './prompt.js';
import { bridgeTools, removeSessionFiles, toolsFingerprint, writeSessionFiles } from './session-files.js';
import { createToolBridge } from './tool-bridge.js';

const DEFAULT_TIMINGS = { initMs: 60_000, idleMs: 600_000, silenceMs: 900_000, toolStepGraceMs: 500 };
const SECTION_ORDER = ['preamble', 'tools', 'rules', 'docs', 'addendum', 'project_context', 'skills', 'cwd'];
const ABORTED = 'Operation aborted';

type Messages = Context['messages'];
type ToolContent = Extract<AssistantMessage['content'][number], { type: 'toolCall' }>;

export interface AntigravityProviderOptions {
  readonly executable: string;
  /** Session directories live under `<agentDir>/antigravity`. */
  readonly agentDir: string;
  readonly models: readonly AntigravityModelEntry[];
  readonly startAgy?: StartAgy;
  readonly createToolBridge?: () => Promise<ToolBridge>;
  readonly nodePath?: string;
  readonly logger?: { warn(context: object, message: string): void };
  readonly onAgyEvent?: (sessionKey: string, event: AgyEvent) => void;
  readonly timings?: Partial<typeof DEFAULT_TIMINGS>;
}

export interface AntigravityProvider {
  readonly streamSimple: (model: Model<Api>, context: Context, options?: SimpleStreamOptions) => AssistantMessageEventStream;
  registerSessionHooks(pi: Pick<ExtensionAPI, 'on'>): void;
  dispose(): Promise<void>;
}

interface Phase {
  stream: AssistantMessageEventStream;
  output: AssistantMessage;
  messages: Messages;
  systemPrompt: string;
  started: boolean;
  activeTools: Set<string>;
  running?: RunningProcess;
  prompt?: string;
  pendingTool?: ParkedCall;
  textIndex?: number;
  thinkingIndex?: number;
  initTimer?: NodeJS.Timeout;
  silenceTimer?: NodeJS.Timeout;
  toolTimer?: NodeJS.Timeout;
  detachAbort?: () => void;
}

interface RunningProcess {
  child?: AgyProcess;
  model: string;
  toolsFingerprint: string;
  allowedTools: ReadonlySet<string>;
  conversationId: string | undefined;
}

interface Session {
  key: string;
  dir: string;
  isolated: boolean;
  setup: Promise<void>;
  needsRebuild: boolean;
  pendingPolicyFailure?: string;
  parked: Map<string, { messageCount: number; systemPrompt: string; detachAbort: (() => void) | undefined }>;
  bridge?: ToolBridge;
  running?: RunningProcess;
  stopping?: Promise<void>;
  idleTimer?: NodeJS.Timeout;
  phase?: Phase;
  cleanup?: Promise<void>;
  conversation?: { id: string; syncedCount: number; fingerprint: string; knownSystemPrompt: string };
}

function transcript(context: Context) {
  if (!context.messages.some(message => message.role === 'system')) {
    return { systemPrompt: context.systemPrompt ?? '', tools: context.tools ?? [], messages: context.messages };
  }
  const system = getCurrentSystemMessage(context.messages);
  const sections = new Map(Object.entries(system?.sections ?? {}));
  const parts = [contentText(system?.content ?? '')];
  for (const name of SECTION_ORDER) {
    const value = sections.get(name);
    if (value != null) parts.push(value);
    sections.delete(name);
  }
  for (const value of sections.values()) if (value !== null) parts.push(value);
  return {
    systemPrompt: parts.join('\n\n'),
    tools: getCurrentTools(context.messages),
    messages: context.messages.filter(message => message.role !== 'system'),
  };
}

function sessionFileName(id: string): string {
  return /^[a-z0-9_-]{1,120}$/.test(id) ? id : `~${createHash('sha256').update(id).digest('hex')}`;
}

function newOutput(model: Model<Api>): AssistantMessage {
  return {
    role: 'assistant', content: [], api: PROVIDER_ID, provider: PROVIDER_ID, model: model.id, stopReason: 'pending',
    usage: { input: 0, output: 0, cacheRead: 0, cacheWrite: 0, totalTokens: 0,
      cost: { input: 0, output: 0, cacheRead: 0, cacheWrite: 0, total: 0 } },
    timestamp: Date.now(),
  };
}

function appendText(phase: Phase, delta: string): void {
  const { output, stream } = phase;
  if (phase.textIndex === undefined) {
    phase.textIndex = output.content.push({ type: 'text', text: '' }) - 1;
    stream.push({ type: 'text_start', contentIndex: phase.textIndex, partial: output });
  }
  const block = output.content[phase.textIndex];
  if (block?.type !== 'text') return;
  block.text += delta;
  stream.push({ type: 'text_delta', contentIndex: phase.textIndex, delta, partial: output });
}

function appendThinking(phase: Phase, delta: string): void {
  const { output, stream } = phase;
  if (phase.thinkingIndex === undefined) {
    phase.thinkingIndex = output.content.push({ type: 'thinking', thinking: '' }) - 1;
    stream.push({ type: 'thinking_start', contentIndex: phase.thinkingIndex, partial: output });
  }
  const block = output.content[phase.thinkingIndex];
  if (block?.type !== 'thinking') return;
  block.thinking += delta;
  stream.push({ type: 'thinking_delta', contentIndex: phase.thinkingIndex, delta, partial: output });
}

function exitError(event: Extract<AgyEvent, { kind: 'exit' }>): string {
  if (/authenticat|\bauth\b|sign[\s-]*in|log[\s-]*in|logged[\s-]+in/i.test(event.stderr)) {
    return 'Antigravity is not signed in. Run `agy` and sign in, then retry.';
  }
  const detail = event.stderr.trim().slice(0, 300);
  return `Antigravity exited with code ${event.code}${event.signal ? ` (${event.signal})` : ''}${detail ? `: ${detail}` : ''}.`;
}

export function createAntigravityProvider(options: AntigravityProviderOptions): AntigravityProvider {
  const launch = options.startAgy ?? startAgy;
  const makeBridge = options.createToolBridge ?? createToolBridge;
  const timings = { ...DEFAULT_TIMINGS, ...options.timings };
  const root = resolve(options.agentDir, PROVIDER_ID);
  const sessions = new Map<string, Session>();
  const ephemeral = new Set<Session>();
  const live = new Set<string>();
  const models = new Map(options.models.map(entry => [entry.id, entry]));
  let disposing: Promise<void> | undefined;

  function stopProcess(state: Session): Promise<void> {
    clearTimeout(state.idleTimer);
    delete state.idleTimer;
    for (const { detachAbort } of state.parked.values()) detachAbort?.();
    state.parked.clear();
    const child = state.running?.child;
    delete state.running;
    if (child) state.stopping = child.stop();
    return state.stopping ?? Promise.resolve();
  }

  function retire(state: Session): Promise<void> {
    return state.cleanup ??= (async () => {
      try {
        await state.setup;
        await stopProcess(state);
      } finally {
        try {
          await state.bridge?.close();
        } finally {
          await removeSessionFiles(state.dir);
          if (state.isolated) ephemeral.delete(state);
          else if (sessions.get(state.key) === state) sessions.delete(state.key);
        }
      }
    })();
  }

  function finish(state: Session, phase: Phase, outcome: 'stop' | 'toolUse' | 'aborted' | 'error', detail?: string, call?: ParkedCall): void {
    if (state.phase !== phase) return;
    delete state.phase;
    clearTimeout(phase.initTimer);
    clearTimeout(phase.silenceTimer);
    clearTimeout(phase.toolTimer);
    if (outcome !== 'toolUse') phase.detachAbort?.();

    const { output, stream } = phase;
    output.content.forEach((block, contentIndex) => {
      if (block.type === 'text') stream.push({ type: 'text_end', contentIndex, content: block.text, partial: output });
      if (block.type === 'thinking') stream.push({ type: 'thinking_end', contentIndex, content: block.thinking, partial: output });
    });
    if (call) {
      const toolCall: ToolContent = {
        type: 'toolCall', id: call.id, name: call.tool.name,
        // The MCP bridge parsed these arguments from a JSON-RPC object.
        arguments: call.arguments as ToolContent['arguments'],
      };
      const contentIndex = output.content.push(toolCall) - 1;
      stream.push({ type: 'toolcall_start', contentIndex, partial: output });
      stream.push({ type: 'toolcall_end', contentIndex, toolCall, partial: output });
    }

    function emit(reason: typeof outcome, errorMessage?: string) {
      output.stopReason = reason;
      if (reason === 'aborted' || reason === 'error') {
        if (errorMessage !== undefined) output.errorMessage = errorMessage;
        stream.push({ type: 'error', reason, error: output });
      } else {
        stream.push({ type: 'done', reason, message: output });
      }
      stream.end();
    }

    if (!state.isolated) emit(outcome, detail);
    else void retire(state).then(() => emit(outcome, detail), () => {
      try { options.logger?.warn({}, 'Could not clean up an isolated Antigravity session.'); } catch {}
      if (outcome === 'aborted' || outcome === 'error') emit(outcome, detail);
      else emit('error', 'Could not clean up the isolated Antigravity session.');
    });
  }

  function interrupt(state: Session, detail: string, reason: 'aborted' | 'error' = 'error'): Promise<void> {
    if (state.phase || state.parked.size > 0) state.needsRebuild = true;
    const stopped = stopProcess(state);
    if (state.phase) finish(state, state.phase, reason, detail);
    return stopped;
  }

  function parkTool(state: Session, phase: Phase): void {
    const call = phase.pendingTool;
    if (!call || state.phase !== phase) return;
    state.parked.set(call.id, {
      messageCount: phase.messages.length, systemPrompt: phase.systemPrompt, detachAbort: phase.detachAbort,
    });
    finish(state, phase, 'toolUse', undefined, call);
  }

  function onToolCall(state: Session, call: ParkedCall): void {
    const running = state.running;
    if (!running) {
      state.bridge?.reply(call.id, { text: 'Antigravity has no active turn.', isError: true });
      return;
    }
    const phase = state.phase;
    if (!phase?.started || phase.pendingTool || state.isolated
      || !running.allowedTools.has(MCP_TOOL_PREFIX + call.tool.mcpName)) {
      state.needsRebuild = true;
      void interrupt(state, 'Unexpected Antigravity MCP tool call.');
      return;
    }
    phase.pendingTool = call;
    if (phase.activeTools.has(MCP_TOOL_PREFIX + call.tool.mcpName)) parkTool(state, phase);
    else phase.toolTimer = setTimeout(() => parkTool(state, phase), timings.toolStepGraceMs).unref();
  }

  function refreshSilence(state: Session, phase: Phase): void {
    clearTimeout(phase.silenceTimer);
    phase.silenceTimer = setTimeout(() => {
      void interrupt(state, 'Antigravity stopped sending events during the turn.');
    }, timings.silenceMs).unref();
  }

  function begin(state: Session, phase: Phase, running: RunningProcess): void {
    phase.running = running;
    phase.started = true;
    phase.stream.push({ type: 'start', partial: phase.output });
    refreshSilence(state, phase);
  }

  function consume(state: Session, running: RunningProcess, event: AgyEvent): void {
    if (state.running !== running) return;
    const phase = state.phase?.running === running ? state.phase : undefined;
    if (event.kind === 'exit') {
      delete state.running;
      if (phase) void interrupt(state, exitError(event));
      else {
        if (state.parked.size > 0) state.needsRebuild = true;
        void stopProcess(state);
      }
      return;
    }
    if (event.kind === 'step' && event.step.step_type === 'tool' && event.step.state === 'DONE'
      && !running.allowedTools.has(event.step.tool_name ?? '')) {
      const detail = `Antigravity completed a tool Felan does not own: ${event.step.tool_name ?? '(unknown tool)'}.`;
      if (!state.phase && state.parked.size > 0) state.pendingPolicyFailure = detail;
      state.needsRebuild = true;
      void interrupt(state, detail);
      return;
    }
    if (!phase) return;
    if (event.kind === 'init') {
      if (phase.prompt === undefined || phase.started) return;
      clearTimeout(phase.initTimer);
      if (event.agent !== AGENT_NAME) {
        void interrupt(state, `Antigravity did not select the ${AGENT_NAME} agent.`);
        return;
      }
      running.conversationId = event.conversationId ?? running.conversationId;
      begin(state, phase, running);
      running.child?.send(phase.prompt);
      delete phase.prompt;
      return;
    }
    if (!phase.started) return;
    refreshSilence(state, phase);
    if (event.kind === 'step') {
      const { step } = event;
      if (step.step_type === 'agent_response') {
        const { usage } = phase.output;
        if (step.state === 'DONE' && step.usage) {
          usage.input += step.usage.input_tokens ?? 0;
          usage.output += step.usage.output_tokens ?? 0;
          usage.cacheRead += step.usage.cache_read_tokens ?? 0;
          if (step.usage.thinking_tokens !== undefined) {
            usage.reasoning = (usage.reasoning ?? 0) + step.usage.thinking_tokens;
          }
          usage.totalTokens = usage.input + usage.output + usage.cacheRead;
        }
        if (step.thinking_delta) appendThinking(phase, step.thinking_delta);
        if (step.text_delta) appendText(phase, step.text_delta);
      } else if (step.step_type === 'tool' && step.state === 'ACTIVE' && step.tool_name) {
        phase.activeTools.add(step.tool_name);
        if (phase.pendingTool && step.tool_name === MCP_TOOL_PREFIX + phase.pendingTool.tool.mcpName) parkTool(state, phase);
      }
      return;
    }

    const { result } = event;
    if (result.status !== 'SUCCESS') {
      const detail = (result.error || result.response || '').slice(0, 500);
      void interrupt(state, `Antigravity ended with status ${result.status ?? 'unknown'}${detail ? `: ${detail}` : ''}.`);
      return;
    }
    if (phase.pendingTool) {
      void interrupt(state, 'Antigravity ended the turn while an MCP tool call was parked.');
      return;
    }
    if (phase.textIndex === undefined && result.response) appendText(phase, result.response);
    if (!state.isolated) {
      const id = result.conversation_id || running.conversationId;
      running.conversationId = id;
      if (id) {
        state.conversation = {
          id, knownSystemPrompt: phase.systemPrompt, syncedCount: phase.messages.length,
          fingerprint: transcriptFingerprint(phase.messages),
        };
      } else delete state.conversation;
      state.idleTimer = setTimeout(() => { void stopProcess(state); }, timings.idleMs).unref();
    }
    finish(state, phase, 'stop');
  }

  async function prepare(state: Session, phase: Phase, model: Model<Api>, tools: NonNullable<Context['tools']>, request?: SimpleStreamOptions) {
    if (state.phase !== phase) return;
    if (state.pendingPolicyFailure) {
      const detail = state.pendingPolicyFailure;
      delete state.pendingPolicyFailure;
      throw new Error(detail);
    }
    const entry = models.get(model.id);
    if (!entry) throw new Error(`Unknown Antigravity model: ${model.id}.`);
    const exactModel = agyModelId(entry, request?.reasoning);
    const catalog = bridgeTools(state.isolated ? [] : tools);
    const fingerprint = toolsFingerprint(catalog);
    const { messages, systemPrompt } = phase;
    const last = messages.at(-1);
    const waiting = last?.role === 'toolResult' ? state.parked.get(last.toolCallId) : undefined;
    if (waiting && last?.role === 'toolResult' && !state.needsRebuild && state.running && state.bridge
      && messages.length === waiting.messageCount + 2
      && state.bridge.reply(last.toolCallId, { text: toolResultText(last), isError: last.isError })) {
      waiting.detachAbort?.();
      state.parked.delete(last.toolCallId);
      // A tool result resumes the existing prompt, even if Felan supplied new instructions.
      phase.systemPrompt = waiting.systemPrompt;
      begin(state, phase, state.running);
      return;
    }
    if (state.parked.size > 0) state.needsRebuild = true;

    const conversation = state.conversation;
    const change = conversation && !state.needsRebuild && messages[conversation.syncedCount]?.role === 'assistant'
      && transcriptFingerprint(messages.slice(0, conversation.syncedCount)) === conversation.fingerprint
      ? systemPromptChange(conversation.knownSystemPrompt, systemPrompt)
      : { kind: 'rebuild' as const };
    const conversationId = change.kind === 'rebuild' ? undefined : conversation?.id;
    let prompt: string;
    if (conversation && conversationId !== undefined) {
      prompt = renderNewMessages(messages.slice(conversation.syncedCount + 1));
      if (change.kind === 'update') prompt = `${change.text}\n\n${prompt}`;
      const running = state.running;
      if (running?.child && running.model === exactModel && running.toolsFingerprint === fingerprint
        && running.conversationId === conversationId) {
        begin(state, phase, running);
        running.child.send(prompt);
        return;
      }
    } else {
      delete state.conversation;
      state.needsRebuild = false;
      prompt = renderConversation(messages);
    }

    await stopProcess(state);
    if (state.phase !== phase) return;
    if (!state.bridge) {
      state.bridge = await makeBridge();
      state.bridge.onCall(call => onToolCall(state, call));
    }
    if (state.phase !== phase) return;
    state.bridge.setTools(catalog);
    const files = await writeSessionFiles({
      dir: state.dir, nodePath: options.nodePath ?? process.execPath, socketPath: state.bridge.socketPath,
      tools: catalog, systemPrompt, ...(state.isolated ? { textOnly: true } : {}),
    });
    if (state.phase !== phase) return;
    const running: RunningProcess = {
      model: exactModel, toolsFingerprint: fingerprint, conversationId,
      allowedTools: new Set(catalog.map(tool => MCP_TOOL_PREFIX + tool.mcpName)),
    };
    state.running = running;
    phase.running = running;
    phase.prompt = prompt;
    phase.initTimer = setTimeout(() => {
      void interrupt(state, 'Antigravity did not initialize before the startup timeout.');
    }, timings.initMs).unref();
    running.child = launch({
      executable: options.executable, cwd: files.dir, model: exactModel, agent: AGENT_NAME, settingsJson: files.settingsJson,
      ...(conversationId === undefined ? {} : { conversationId }),
      onEvent(event) {
        const receive = () => {
          try { consume(state, running, event); } catch (error) {
            void interrupt(state, error instanceof Error ? error.message : 'Antigravity could not process a CLI event.');
          } finally {
            try { options.onAgyEvent?.(state.key, event); } catch {}
          }
        };
        if (running.child) receive();
        else queueMicrotask(receive);
      },
    });
  }

  const streamSimple: AntigravityProvider['streamSimple'] = (model, context, request) => {
    const stream = createAssistantMessageEventStream();
    const output = newOutput(model);
    const { systemPrompt, messages, tools } = transcript(context);
    const id = request?.sessionId;
    const isolated = request?.cacheRetention === 'none' || !id || id.startsWith('felan-models:')
      || (!live.has(id) && tools.length === 0 && messages.length === 1 && messages[0]?.role === 'user');
    const key = isolated ? randomUUID() : id!;
    let state = isolated ? undefined : sessions.get(key);
    if (disposing || state?.cleanup) {
      output.stopReason = 'error';
      output.errorMessage = 'The Antigravity session is shutting down.';
      stream.push({ type: 'error', reason: 'error', error: output });
      stream.end();
      return stream;
    }
    if (!state) {
      state = {
        key, dir: resolve(root, isolated ? 'ephemeral' : 'sessions', sessionFileName(key)), isolated,
        setup: Promise.resolve(), needsRebuild: false, parked: new Map(),
      };
      if (isolated) ephemeral.add(state);
      else sessions.set(key, state);
    }
    const owner = state;
    clearTimeout(owner.idleTimer);
    delete owner.idleTimer;
    if (owner.phase) void interrupt(owner, 'Another Antigravity call replaced the running phase.');
    const phase: Phase = { stream, output, messages: [...messages], systemPrompt, started: false, activeTools: new Set() };
    owner.phase = phase;
    const signal = request?.signal;
    if (signal) {
      const abort = () => {
        if (owner.phase?.stream === stream) {
          void interrupt(owner, ABORTED, 'aborted');
        } else if ([...owner.parked.values()].some(entry => entry.detachAbort === detachAbort)) {
          owner.needsRebuild = true;
          void stopProcess(owner);
        }
      };
      const detachAbort = () => signal.removeEventListener('abort', abort);
      phase.detachAbort = detachAbort;
      if (signal.aborted) abort();
      else signal.addEventListener('abort', abort, { once: true });
    }
    if (owner.phase === phase) {
      owner.setup = owner.setup.then(() => prepare(owner, phase, model, tools, request)).catch((error: unknown) => {
        if (owner.phase === phase) void interrupt(owner, error instanceof Error ? error.message : 'Antigravity setup failed.');
      });
    }
    return stream;
  };

  return {
    streamSimple,
    registerSessionHooks(pi) {
      pi.on('session_start', async (event, ctx) => {
        const id = ctx.sessionManager.getSessionId();
        if (disposing || !id || id.startsWith('felan-models:')) return;
        live.add(id);
        const state = sessions.get(id);
        if (state && (event.reason === 'new' || event.reason === 'resume' || event.reason === 'fork')) {
          state.needsRebuild = true;
          delete state.conversation;
          delete state.pendingPolicyFailure;
          await interrupt(state, 'The Antigravity session restarted.');
        }
      });
      pi.on('session_shutdown', async (_event, ctx) => {
        const id = ctx.sessionManager.getSessionId();
        live.delete(id);
        const state = sessions.get(id);
        if (!state) return;
        void interrupt(state, 'The Antigravity session shut down.');
        await retire(state);
      });
      const markRebuild = (id: string) => {
        const state = sessions.get(id);
        if (state) state.needsRebuild = true;
      };
      pi.on('session_compact', (_event, ctx) => markRebuild(ctx.sessionManager.getSessionId()));
      pi.on('session_tree', (_event, ctx) => markRebuild(ctx.sessionManager.getSessionId()));
      pi.on('model_select', async (event, ctx) => {
        if (event.model.provider === PROVIDER_ID) return;
        const state = sessions.get(ctx.sessionManager.getSessionId());
        if (state) await interrupt(state, 'The session switched away from Antigravity.');
      });
    },
    dispose() {
      if (disposing) return disposing;
      live.clear();
      const states = [...sessions.values(), ...ephemeral];
      for (const state of states) void interrupt(state, 'The Antigravity provider shut down.');
      disposing = Promise.allSettled(states.map(retire)).then(results => {
        const failure = results.find(result => result.status === 'rejected');
        if (failure) throw failure.reason;
      });
      return disposing;
    },
  };
}
