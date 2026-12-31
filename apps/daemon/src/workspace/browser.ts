import type { AgentRuntime, AgentRuntimeLoopbackWebSocket } from '@felan-ai/agent-core';
import { LIMITS, WORKSPACE_LIMITS, type WorkspaceBrowserEvent, type WorkspaceBrowserStatus, type WorkspaceEvent, type WorkspaceMethod } from '@felan-ai/session-protocol';
import { workspaceError } from './errors.js';
import type { WorkspaceContext, WorkspaceDispatch } from './handlers.js';

const browserMessages = new Set(['frame', 'status', 'tabs', 'url']);
const inputMessages = new Set(['input_mouse', 'input_keyboard', 'input_touch']);
const waiting = '{"type":"waiting"}';

/** Return a promise for a replaceable browser frame if the transport cannot accept the next frame yet. */
export type WorkspaceEventSink = (event: WorkspaceEvent, kind?: 'browser-frame') => unknown;

type PortListener = (port: number | undefined) => void;
interface BrowserPort {
  port: number | undefined;
  listeners: Set<PortListener>;
}
const reports = new WeakMap<AgentRuntime, Map<string, BrowserPort>>();

function portState(runtime: AgentRuntime, session: string): BrowserPort {
  const sessions = reports.get(runtime) ?? new Map<string, BrowserPort>();
  reports.set(runtime, sessions);
  const state = sessions.get(session) ?? { port: undefined, listeners: new Set<PortListener>() };
  sessions.set(session, state);
  return state;
}

function prunePort(runtime: AgentRuntime, session: string, state: BrowserPort): void {
  const sessions = reports.get(runtime);
  if (state.port === undefined && !state.listeners.size && sessions?.get(session) === state) sessions.delete(session);
}

export function reportWorkspaceBrowserPort(runtime: AgentRuntime, session: string, port?: number): void {
  if (port !== undefined && (!Number.isInteger(port) || port < 1 || port > 65_535)) {
    throw new Error('Invalid browser live view port.');
  }
  const state = portState(runtime, session);
  if (state.port !== port) {
    state.port = port;
    for (const listener of [...state.listeners]) listener(port);
  }
  prunePort(runtime, session, state);
}

function messageType(data: string): string {
  try {
    const value: unknown = JSON.parse(data);
    if (value && typeof value === 'object' && 'type' in value && typeof value.type === 'string') return value.type;
  } catch { /* An invalid stream message does not end the view. */ }
  return '';
}

type BrowserEvent = WorkspaceEvent<'browser.event'>;
type Connection = { socket?: AgentRuntimeLoopbackWebSocket; opened?: true };
type BrowserRuntime = AgentRuntime & Required<Pick<AgentRuntime, 'connectLoopbackWebSocket'>>;

class BrowserView {
  private runtime: AgentRuntime | undefined;
  private ready = false;
  private closed = false;
  private unwatch?: () => void;
  private connection: Connection | undefined;
  private latest: BrowserEvent | undefined;
  private delivering = false;

  constructor(readonly session: string, readonly id: string, private readonly sink: WorkspaceEventSink) {}

  bind(runtime: AgentRuntime | undefined): void {
    if (this.closed || (this.ready && this.runtime === runtime)) return;
    this.unwatch?.();
    delete this.unwatch;
    this.disconnect();
    this.ready = true;
    this.runtime = runtime;
    void this.emit({ id: this.id, type: 'local-mode', supported: supportsBrowser(runtime) });
    if (!supportsBrowser(runtime) || this.closed || this.runtime !== runtime) return;

    const state = portState(runtime, this.session);
    const listener: PortListener = port => this.portChanged(runtime, port);
    state.listeners.add(listener);
    this.unwatch = () => {
      state.listeners.delete(listener);
      prunePort(runtime, this.session, state);
    };
    listener(state.port);
  }

  rebind(runtime: AgentRuntime | undefined): void {
    if (this.ready) this.bind(runtime);
  }

  async send(data: string): Promise<void> {
    const socket = this.connection?.socket;
    if (!socket) throw workspaceError('unavailable', 'The workspace browser stream is not connected.');
    await socket.send(data);
  }

  close(notify: boolean): void {
    this.closed = true;
    this.unwatch?.();
    delete this.unwatch;
    this.disconnect();
    if (notify) void this.emit({ id: this.id, type: 'close' });
  }

  private portChanged(runtime: BrowserRuntime, port: number | undefined): void {
    if (this.closed || this.runtime !== runtime) return;
    this.disconnect();
    const connection: Connection | undefined = port === undefined ? undefined : {};
    this.connection = connection;
    void this.emit({ id: this.id, type: 'message', data: waiting });
    if (port !== undefined && connection && this.connection === connection) void this.connect(runtime, port, connection);
  }

  private async connect(runtime: BrowserRuntime, port: number, connection: Connection): Promise<void> {
    const open = () => {
      if (connection.opened) return;
      connection.opened = true;
      void this.emit({ id: this.id, type: 'open' });
    };
    const onClose = () => {
      if (this.connection !== connection) return;
      this.disconnect();
      void this.emit({ id: this.id, type: 'message', data: waiting });
    };
    try {
      const ws = await runtime.connectLoopbackWebSocket(`ws://127.0.0.1:${port}/?pacing=push&maxFps=${WORKSPACE_LIMITS.browserFramesPerSecond}`, {
        onMessage: data => {
          if (this.connection !== connection) return;
          const bytes = Buffer.byteLength(data);
          if (bytes > WORKSPACE_LIMITS.frameBytes) return;
          const type = messageType(data);
          if (!browserMessages.has(type)) return;
          const event = this.event({ id: this.id, type: 'message', data });
          // JSON escaping can double the stream text; check the encoded event if it may cross the wire limit.
          if (2 * bytes + 6 * LIMITS.idBytes + 128 > WORKSPACE_LIMITS.frameBytes &&
            Buffer.byteLength(JSON.stringify(event)) > WORKSPACE_LIMITS.frameBytes) return;
          open();
          if (this.connection !== connection) return;
          if (type !== 'frame') { void this.emitEvent(event); return; }
          this.latest = event;
          if (!this.delivering) void this.deliverFrames();
        },
        onClose,
      });
      if (this.connection !== connection) { ws.close(); return; }
      connection.socket = ws;
      open();
    } catch { onClose(); }
  }

  private disconnect(): void {
    const connection = this.connection;
    this.connection = undefined;
    this.latest = undefined;
    connection?.socket?.close();
  }

  private async deliverFrames(): Promise<void> {
    this.delivering = true;
    while (this.latest) {
      const frame = this.latest;
      this.latest = undefined;
      await this.emitEvent(frame, 'browser-frame');
    }
    this.delivering = false;
  }

  private event(data: WorkspaceBrowserEvent): BrowserEvent { return { type: 'event', event: 'browser.event', data }; }

  private emit(data: WorkspaceBrowserEvent): Promise<void> { return this.emitEvent(this.event(data)); }

  private async emitEvent(event: BrowserEvent, kind?: 'browser-frame'): Promise<void> {
    try { await this.sink(event, kind); } catch { /* A viewer does not own session lifetime. */ }
  }
}

function supportsBrowser(runtime: AgentRuntime | undefined): runtime is BrowserRuntime {
  return typeof runtime?.connectLoopbackWebSocket === 'function';
}

export class WorkspaceBrowserViews {
  private readonly views = new Map<object, BrowserView>();

  readonly handlers: WorkspaceDispatch<Extract<WorkspaceMethod, `browser.${string}`>> = {
    'browser.attach': (context, { id }) => this.attach(context, id),
    'browser.send': (context, { id, data }) => this.send(context.caller, id, data),
    'browser.detach': (context, { id }) => this.detach(context.caller, id),
    'browser.status': context => this.status(context),
  };

  private async attach(context: WorkspaceContext, id: string): Promise<null> {
    if (!context.browserSink) throw workspaceError('invalid_request', 'Attaching a browser requires a workspace subscription.');
    const previous = this.views.get(context.caller);
    if (previous?.id === id) return null;
    const view = new BrowserView(context.session, id, context.browserSink);
    this.views.set(context.caller, view);
    previous?.close(true);
    try {
      const target = await context.lookup();
      if (this.views.get(context.caller) === view) view.bind(target?.runtime);
    } catch (error) {
      if (this.views.get(context.caller) === view) this.detach(context.caller);
      throw error;
    }
    return null;
  }

  private async status(context: WorkspaceContext): Promise<WorkspaceBrowserStatus> {
    const runtime = (await context.lookup())?.runtime;
    if (!supportsBrowser(runtime)) return 'unsupported';
    return reports.get(runtime)?.get(context.session)?.port === undefined ? 'waiting' : 'reported';
  }

  private async send(owner: object, id: string, data: string): Promise<null> {
    if (Buffer.byteLength(data) > WORKSPACE_LIMITS.browserInputBytes || !inputMessages.has(messageType(data))) {
      throw workspaceError('invalid_request', 'Invalid workspace browser input.');
    }
    const view = this.views.get(owner);
    if (!view || view.id !== id) throw workspaceError('not_found', 'The workspace browser view is not attached.');
    await view.send(data);
    return null;
  }

  detach(owner: object, id?: string): null {
    const view = this.views.get(owner);
    if (!view || (id !== undefined && id !== view.id)) return null;
    this.views.delete(owner);
    view.close(false);
    return null;
  }

  rebind(session: string, runtime: AgentRuntime | undefined): void {
    for (const view of this.views.values()) if (view.session === session) view.rebind(runtime);
  }

  close(session?: string): void {
    for (const [owner, view] of this.views) {
      if (session !== undefined && view.session !== session) continue;
      this.views.delete(owner);
      view.close(true);
    }
  }
}
