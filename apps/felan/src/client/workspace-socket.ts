import { WorkspaceError, type WorkspaceTransport, type WorkspaceTransportHandlers } from '@felan-ai/session-client';
import { LIMITS, WORKSPACE_LIMITS, WorkspaceFrameDecoder, WorkspaceSendWindow, encodeWorkspaceFrame, utf8Bytes,
  type ResponseFor, type WorkspaceDataMessage, type WorkspaceMessage, type WorkspaceRequest } from '@felan-ai/session-protocol';

interface WorkspaceSocketChannel {
  send(message: WorkspaceMessage): Promise<boolean>;
  close(): void;
}

interface WorkspaceSocket {
  readonly features?: readonly string[] | undefined;
  ready(): boolean;
  subscribe(listener: () => void): () => void;
  open(bind: (channel: WorkspaceSocketChannel) => void, receive: (message: WorkspaceMessage) => void): Promise<ResponseFor<'workspace.open'>>;
}

interface QueuedRequest {
  request: WorkspaceRequest;
  signal: AbortSignal;
  bytes: number;
}

export class WorkspaceSocketTransport implements WorkspaceTransport {
  private attempt: SocketAttempt | undefined;

  constructor(private readonly socket: WorkspaceSocket) {}

  get features(): readonly string[] | undefined { return this.socket.features; }

  connect(handlers: WorkspaceTransportHandlers, signal: AbortSignal): void {
    if (signal.aborted) return;
    let wasReady: boolean | undefined;
    const update = () => {
      const ready = this.socket.ready();
      if (ready === wasReady) return;
      wasReady = ready;
      if (!ready) {
        this.retire();
        handlers.state('offline');
        return;
      }
      const attempt = new SocketAttempt(handlers, () => {
        if (this.attempt !== attempt) return;
        this.retire();
        handlers.state('offline');
      });
      this.attempt = attempt;
      handlers.state('connecting');
      if (this.attempt !== attempt) return;
      void this.socket.open(channel => {
        if (this.attempt === attempt) attempt.bind(channel);
        else channel.close();
      }, message => attempt.receive(message)).then(reply => {
        if (this.attempt !== attempt || reply.outcome === 'accepted') return;
        this.retire();
        const code = reply.error.code;
        handlers.state(code === 'unsupported_operation' ? 'unsupported'
          : code === 'forbidden' ? 'denied' : 'offline');
      }).catch(() => {
        if (this.attempt !== attempt) return;
        this.retire();
        handlers.state('offline');
      });
    };
    const unsubscribe = this.socket.subscribe(update);
    signal.addEventListener('abort', () => { unsubscribe(); this.retire(); }, { once: true });
    update();
  }

  send(request: WorkspaceRequest, signal: AbortSignal): void {
    if (!this.attempt) throw new WorkspaceError('offline', 'The workspace socket is not open.', true);
    this.attempt.send(request, signal);
  }

  private retire(): void {
    const attempt = this.attempt;
    this.attempt = undefined;
    attempt?.close();
  }
}

class SocketAttempt {
  private readonly decoder = new WorkspaceFrameDecoder();
  private readonly window = new WorkspaceSendWindow();
  private readonly queue: QueuedRequest[] = [];
  private bytes = 0;
  private messages: WorkspaceDataMessage[] = [];
  private draining = false;
  private channel: WorkspaceSocketChannel | undefined;
  private timer: ReturnType<typeof setTimeout> | undefined;

  constructor(private readonly handlers: WorkspaceTransportHandlers, private readonly lost: () => void) {}

  bind(channel: WorkspaceSocketChannel): void {
    this.channel = channel;
    this.handlers.state('ready');
  }

  send(request: WorkspaceRequest, signal: AbortSignal): void {
    if (signal.aborted) return;
    const bytes = utf8Bytes(JSON.stringify(request));
    if (bytes > WORKSPACE_LIMITS.frameBytes) throw new WorkspaceError('invalid_request', 'The workspace request is too large.', false);
    if (this.queue.length >= LIMITS.inflightRequests || this.bytes + bytes > LIMITS.unsentBytes) {
      throw new WorkspaceError('busy', 'Too many workspace requests are queued.', true);
    }
    this.queue.push({ request, signal, bytes });
    this.bytes += bytes;
    void this.drain();
  }

  receive(message: WorkspaceMessage): void {
    if (!this.channel) return;
    try {
      const now = performance.now();
      const lost = this.decoder.lostMessages;
      const decoded = this.decoder.push(message, now);
      if (decoded.type === 'ack') {
        if (this.window.acknowledge(decoded)) void this.drain();
        return;
      }
      if (this.decoder.lostMessages !== lost || decoded.frame?.type === 'request') { this.lost(); return; }
      if (decoded.acknowledgementDue) this.acknowledge();
      else if (!this.timer) this.scheduleAcknowledgement(now + WORKSPACE_LIMITS.acknowledgementIdleMs);
      if (decoded.frame) this.handlers.frame(decoded.frame);
    } catch { this.lost(); }
  }

  close(): void {
    clearTimeout(this.timer);
    const channel = this.channel;
    this.channel = undefined;
    this.queue.length = 0;
    this.messages.length = 0;
    this.bytes = 0;
    channel?.close();
  }

  private async drain(): Promise<void> {
    const channel = this.channel;
    if (!channel || this.draining) return;
    this.draining = true;
    try {
      while (this.channel === channel && this.queue.length) {
        const item = this.queue[0]!;
        if (!this.messages.length) {
          if (item.signal.aborted) { this.shift(); continue; }
          this.messages = encodeWorkspaceFrame(item.request, this.window.nextSequence);
        }
        const message = this.messages[0]!;
        if (!this.window.trySend(message)) return;
        this.messages.shift();
        if (!this.messages.length) this.shift();
        if (!await channel.send(message)) { this.lost(); return; }
      }
    } catch { this.lost(); }
    finally { this.draining = false; }
  }

  private shift(): void {
    this.bytes -= this.queue.shift()!.bytes;
  }

  private acknowledge(): void {
    clearTimeout(this.timer);
    this.timer = undefined;
    const message = this.decoder.takeAcknowledgement(performance.now());
    if (message) void this.channel?.send(message).then(sent => { if (!sent) this.lost(); }, this.lost);
  }

  private scheduleAcknowledgement(deadline: number): void {
    this.timer = setTimeout(() => {
      if (performance.now() < deadline) this.scheduleAcknowledgement(deadline);
      else this.acknowledge();
    }, Math.ceil(deadline - performance.now())).unref();
  }
}
