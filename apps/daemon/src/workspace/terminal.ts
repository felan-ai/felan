import { randomUUID } from 'node:crypto';
import { setTimeout as delay } from 'node:timers/promises';
import type { AgentRuntime, AgentRuntimeInteractiveTerminal } from '@felan-ai/agent-core';
import { WORKSPACE_LIMITS, type WorkspaceMethod, type WorkspaceParams, type WorkspaceTerminalInfo } from '@felan-ai/session-protocol';
import { workspaceError } from './errors.js';
import type { WorkspaceContext, WorkspaceDispatch } from './handlers.js';

const batchMs = 16;
// Give command echo and short gaps in output time to pass. Silence is not proof of exit.
const commandQuietMs = 400;
const commandRefreshSpacingMs = 2_000;
const { scrollbackBytes, terminalsPerSession } = WORKSPACE_LIMITS;

type TerminalMethod = Extract<WorkspaceMethod, `terminal.${string}`>;

interface Terminal {
  info: WorkspaceTerminalInfo;
  runtime: AgentRuntimeInteractiveTerminal;
  owner: AgentRuntime;
  quietTimer?: ReturnType<typeof setTimeout>;
  emit: WorkspaceContext['emit'];
  abort: AbortController;
  disposal?: Promise<void>;
  output: string;
  bytes: number;
  offset: number;
  delivered: number;
  flushAfterInput: boolean;
  timer?: ReturnType<typeof setTimeout>;
}

interface TerminalSession {
  terminals: Map<string, Terminal>;
  opening: Set<Promise<WorkspaceTerminalInfo>>;
  pendingRefreshes: Set<Terminal>;
  refreshTimer?: ReturnType<typeof setTimeout>;
  unbind?: () => void;
  closing?: Promise<void>;
}

export type BindTerminalSession = (session: string, close: () => Promise<void>) => () => void;

async function terminalTarget(context: WorkspaceContext) {
  const target = await context.lookup();
  if (!target) throw workspaceError('unavailable', 'The session folder is unavailable.');
  const terminals = target.runtime.terminals;
  if (!terminals?.startInteractive) throw workspaceError('unsupported_operation', 'Workspace terminals are unavailable.');
  return { start: terminals.startInteractive.bind(terminals), cwd: target.folder, owner: target.runtime };
}

function cutAtByte(text: string, target: number, ascii: boolean) {
  if (ascii) return { chars: target, bytes: target };
  let chars = 0;
  let bytes = 0;
  while (bytes < target) {
    const point = text.codePointAt(chars)!;
    chars += point > 0xffff ? 2 : 1;
    bytes += point < 0x80 ? 1 : point < 0x800 ? 2 : point < 0x10000 ? 3 : 4;
  }
  return { chars, bytes };
}

function flush(terminal: Terminal) {
  clearTimeout(terminal.timer);
  delete terminal.timer;
  let offset = Math.max(terminal.offset, terminal.delivered);
  let data = terminal.output.slice(offset - terminal.offset);
  let bytes = Buffer.byteLength(data);
  const ascii = bytes === data.length;
  while (bytes > 0 && !terminal.abort.signal.aborted) {
    const length = bytes > scrollbackBytes ? cutAtByte(data, ascii ? scrollbackBytes : scrollbackBytes - 3, ascii) : { chars: data.length, bytes };
    const chunk = data.slice(0, length.chars);
    terminal.delivered = offset + length.chars;
    terminal.emit({ type: 'event', event: 'terminal.data', data: { id: terminal.info.id, offset, data: chunk } });
    offset = terminal.delivered;
    data = data.slice(length.chars);
    bytes -= length.bytes;
  }
}

function append(terminal: Terminal, data: string) {
  if (!data) return;
  const flushAfterInput = terminal.flushAfterInput;
  terminal.flushAfterInput = false;
  terminal.output += data;
  terminal.bytes += Buffer.byteLength(data);
  if (terminal.bytes > scrollbackBytes) {
    const cut = cutAtByte(terminal.output, terminal.bytes - scrollbackBytes, terminal.bytes === terminal.output.length);
    if (terminal.delivered < terminal.offset + cut.chars) flush(terminal);
    terminal.output = terminal.output.slice(cut.chars);
    terminal.bytes -= cut.bytes;
    terminal.offset += cut.chars;
  }
  if (!terminal.abort.signal.aborted && terminal.delivered < terminal.offset + terminal.output.length) {
    if (flushAfterInput) flush(terminal);
    else terminal.timer ??= setTimeout(() => flush(terminal), batchMs).unref();
  }
}

function dispose(terminal: Terminal, terminate: boolean): Promise<void> {
  return terminal.disposal ??= (async () => {
    try { if (terminate) await terminal.runtime.terminate(); }
    finally { await terminal.runtime.dispose(); }
  })();
}

function stop(terminal: Terminal): Promise<void> {
  terminal.abort.abort();
  clearTimeout(terminal.timer);
  clearTimeout(terminal.quietTimer);
  return dispose(terminal, terminal.info.exitCode === undefined);
}

async function collect(terminal: Terminal, exited: () => void) {
  const { signal } = terminal.abort;
  let cursor = 0;
  let decoder = new TextDecoder('utf-8', { ignoreBOM: true });
  let exitCode: number;
  let failed = false;
  try {
    while (true) {
      const snapshot = await terminal.runtime.read(cursor, { waitMs: 1_000, signal });
      if (signal.aborted) return;
      if (!Number.isSafeInteger(snapshot.nextOffset) || snapshot.nextOffset - snapshot.output.byteLength < cursor) {
        throw new Error('Invalid runtime terminal output offset.');
      }
      if (snapshot.nextOffset - snapshot.output.byteLength > cursor) {
        flush(terminal);
        // Missing bytes cannot be counted as UTF-16. Leave an offset gap so a viewer reads a fresh snapshot.
        terminal.offset += terminal.output.length + 1;
        terminal.output = '';
        terminal.bytes = 0;
        decoder = new TextDecoder('utf-8', { ignoreBOM: true });
      }
      if (snapshot.output.byteLength || snapshot.nextOffset > cursor) terminal.quietTimer?.refresh();
      append(terminal, decoder.decode(snapshot.output, { stream: snapshot.running }));
      cursor = snapshot.nextOffset;
      if (!snapshot.running) {
        exitCode = snapshot.exitCode ?? (snapshot.signal === 'SIGTERM' ? 143 : snapshot.signal === 'SIGKILL' ? 137 : 1);
        break;
      }
      if (!snapshot.output.byteLength) await delay(batchMs, undefined, { signal, ref: false });
      if (signal.aborted) return;
    }
  } catch {
    if (signal.aborted) return;
    failed = true;
    exitCode = 1;
  }
  flush(terminal);
  if (signal.aborted) return;
  terminal.info = { ...terminal.info, exitCode };
  const disposal = dispose(terminal, failed);
  terminal.emit({ type: 'event', event: 'terminal.exit', data: terminal.info });
  exited();
  await disposal.catch(() => {});
}

export class WorkspaceTerminals {
  private readonly sessions = new Map<string, TerminalSession>();
  private readonly lastRefresh = new WeakMap<AgentRuntime, Map<string, number>>();

  constructor(private readonly bindSession?: BindTerminalSession,
    private readonly onCommandActivity?: (session: string, runtime: AgentRuntime) => void) {}

  readonly handlers: WorkspaceDispatch<TerminalMethod> = {
    'terminal.open': (context, size) => this.open(context, size),
    'terminal.list': async context => {
      await terminalTarget(context);
      return [...(this.sessions.get(context.session)?.terminals.values() ?? [])]
        .filter(terminal => !terminal.abort.signal.aborted).map(terminal => terminal.info);
    },
    'terminal.read': async (context, { id, inspectChild }) => {
      const terminal = await this.find(context, id);
      return terminal ? { ...terminal.info, output: terminal.output, offset: terminal.offset,
        ...(inspectChild && terminal.info.exitCode !== undefined ? { hasChild: false } : {}) } : null;
    },
    'terminal.write': async (context, { id, data }) => {
      const terminal = await this.find(context, id);
      if (terminal && terminal.info.exitCode === undefined) {
        if (data.length) terminal.flushAfterInput = true;
        await terminal.runtime.write(Buffer.from(data));
        const session = this.sessions.get(context.session);
        if (this.onCommandActivity && session && !session.closing && !terminal.abort.signal.aborted && /[\r\n]/.test(data)) {
          this.cancelRefresh(session, terminal);
          if (terminal.info.exitCode !== undefined) this.queueRefresh(session, terminal);
          else terminal.quietTimer = setTimeout(() => this.queueRefresh(session, terminal), commandQuietMs).unref();
        }
      }
      return null;
    },
    'terminal.resize': async (context, { id, cols, rows }) => {
      const terminal = await this.find(context, id);
      if (terminal && terminal.info.exitCode === undefined) await terminal.runtime.resize(cols, rows);
      return null;
    },
    'terminal.close': async (context, { id }) => {
      await terminalTarget(context);
      const session = this.sessions.get(context.session);
      const terminal = session?.terminals.get(id);
      if (session && terminal) {
        this.cancelRefresh(session, terminal);
        try { await stop(terminal); }
        finally { session.terminals.delete(id); this.releaseEmpty(context.session, session); }
      }
      return null;
    },
  };

  closeSession(id: string): Promise<void> {
    const session = this.sessions.get(id);
    if (!session) return Promise.resolve();
    return session.closing ??= Promise.resolve().then(async () => {
      clearTimeout(session.refreshTimer);
      session.pendingRefreshes.clear();
      const stopped = await Promise.allSettled([...session.terminals.values()].map(stop));
      await Promise.allSettled(session.opening);
      const errors = stopped.flatMap(result => result.status === 'rejected' ? [result.reason] : []);
      if (errors.length) throw new AggregateError(errors, 'Workspace terminals could not stop.');
    }).finally(() => {
      this.sessions.delete(id);
      session.unbind?.();
    });
  }

  async close(): Promise<void> {
    await Promise.allSettled([...this.sessions.keys()].map(id => this.closeSession(id)));
  }

  private cancelRefresh(session: TerminalSession, terminal: Terminal): void {
    clearTimeout(terminal.quietTimer);
    delete terminal.quietTimer;
    session.pendingRefreshes.delete(terminal);
    if (!session.pendingRefreshes.size) {
      clearTimeout(session.refreshTimer);
      delete session.refreshTimer;
    }
  }

  private queueRefresh(session: TerminalSession, terminal: Terminal): void {
    clearTimeout(terminal.quietTimer);
    delete terminal.quietTimer;
    if (session.closing || terminal.abort.signal.aborted) return;
    session.pendingRefreshes.add(terminal);
    this.flushRefresh(session);
  }

  private flushRefresh(session: TerminalSession): void {
    if (session.closing || session.refreshTimer) return;
    const [terminal] = session.pendingRefreshes;
    if (!terminal) return;
    const { owner, info: { session: id } } = terminal;
    const now = performance.now();
    const delayMs = (this.lastRefresh.get(owner)?.get(id) ?? -Infinity) + commandRefreshSpacingMs - now;
    if (delayMs > 0) {
      session.refreshTimer = setTimeout(() => {
        delete session.refreshTimer;
        this.flushRefresh(session);
      }, delayMs).unref();
      return;
    }
    session.pendingRefreshes.clear();
    const last = this.lastRefresh.get(owner) ?? new Map<string, number>();
    last.set(id, now);
    this.lastRefresh.set(owner, last);
    this.onCommandActivity?.(id, owner);
  }

  private async find(context: WorkspaceContext, id: string) {
    await terminalTarget(context);
    const terminal = this.sessions.get(context.session)?.terminals.get(id);
    return terminal?.abort.signal.aborted ? undefined : terminal;
  }

  private open(context: WorkspaceContext, size: WorkspaceParams<'terminal.open'>): Promise<WorkspaceTerminalInfo> {
    const session: TerminalSession = this.sessions.get(context.session) ?? { terminals: new Map(), opening: new Set(), pendingRefreshes: new Set() };
    if (session.closing) throw workspaceError('unavailable', 'The session terminals are closing.');
    if (session.terminals.size + session.opening.size >= terminalsPerSession) {
      throw workspaceError('request_capacity', 'Close a terminal before opening another.');
    }
    this.sessions.set(context.session, session);
    const opening = this.start(context, session, size);
    session.opening.add(opening);
    return opening.finally(() => {
      session.opening.delete(opening);
      this.releaseEmpty(context.session, session);
    });
  }

  private async start(context: WorkspaceContext, session: TerminalSession, size: WorkspaceParams<'terminal.open'>) {
    const { start, cwd, owner } = await terminalTarget(context);
    const cancelled = () => workspaceError('unavailable', 'The terminal was cancelled.');
    if (session.closing) throw cancelled();
    if (this.bindSession) session.unbind ??= this.bindSession(context.session, () => this.closeSession(context.session));
    const runtime = await start({ ...size, cwd });
    if (session.closing) {
      try { await runtime.terminate(); }
      finally { await runtime.dispose(); }
      throw cancelled();
    }
    const info = { id: randomUUID(), session: context.session };
    const terminal: Terminal = { info, runtime, owner, emit: context.emit, abort: new AbortController(), output: '', bytes: 0, offset: 0, delivered: 0, flushAfterInput: false };
    session.terminals.set(info.id, terminal);
    void collect(terminal, () => {
      if (terminal.quietTimer) this.queueRefresh(session, terminal);
    });
    return info;
  }

  private releaseEmpty(id: string, session: TerminalSession) {
    if (session.closing || session.terminals.size || session.opening.size) return;
    this.sessions.delete(id);
    session.unbind?.();
  }
}
