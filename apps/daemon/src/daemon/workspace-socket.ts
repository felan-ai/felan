import { encodeWorkspaceFrame, ProtocolValidationError, WORKSPACE_LIMITS, WorkspaceFrameDecoder, WorkspaceSendWindow,
  type WorkspaceDataMessage, type WorkspaceFrame, type WorkspaceMessage, type WorkspaceRequest, type WorkspaceResponse } from '@felan-ai/session-protocol';
import { WorkspaceError } from '../workspace/errors.js';
import type { WorkspaceService, WorkspaceSubscription } from '../workspace/index.js';
import { diagnosticMessage } from './admission.js';
import { commandError } from './commands.js';
import type { HeldFrame, SessionFanout } from './fanout.js';
import type { WorkspaceCloseReason, WorkspaceLog } from './operational-log.js';

export class WorkspaceSocketChannel {
  private readonly decoder = new WorkspaceFrameDecoder();
  private readonly window = new WorkspaceSendWindow();
  private readonly subscription: WorkspaceSubscription;
  private readonly queued: Array<{ message: WorkspaceDataMessage; frame: HeldFrame }> = [];
  private nextSequence = 1;
  private ackTimer: ReturnType<typeof setTimeout> | undefined;
  private closed = false;

  constructor(private readonly channel: string, private readonly out: SessionFanout, service: WorkspaceService,
    private readonly session: string, private readonly log?: WorkspaceLog) {
    this.subscription = service.subscribe(session, event => this.send(event));
    this.log?.workspaceOpening(session, 'control', 'local');
  }

  receive(message: WorkspaceMessage): WorkspaceRequest | undefined {
    const lost = this.decoder.lostMessages;
    const now = performance.now();
    const decoded = this.decoder.push(message, now);
    if (decoded.type === 'ack') {
      if (this.window.acknowledge(decoded)) this.flush();
      return;
    }
    if (this.decoder.lostMessages !== lost) throw commandError('resync_required', 'Workspace messages were lost.');
    if (decoded.frame && decoded.frame.type !== 'request') throw commandError('invalid_request', 'Expected a workspace request.');
    if (decoded.acknowledgementDue) this.acknowledge();
    else if (!this.ackTimer) this.scheduleAcknowledgement(now + WORKSPACE_LIMITS.acknowledgementIdleMs);
    return decoded.frame;
  }

  async call({ id, method, params }: WorkspaceRequest): Promise<void> {
    const reply = { type: 'response', re: id, method } as const;
    let response: WorkspaceResponse;
    try {
      const result = await this.subscription.call(method, params, 'control');
      response = { ...reply, outcome: 'accepted', result } as WorkspaceResponse;
    } catch (error) {
      const known = error instanceof WorkspaceError || error instanceof ProtocolValidationError;
      if (!known) this.log?.workspaceFailure(method, 'unavailable');
      response = { ...reply, outcome: 'rejected', error: {
        code: known ? error.code : 'unavailable',
        message: known ? diagnosticMessage(error) : 'The workspace operation could not finish.',
        retryable: error instanceof WorkspaceError && error.retryable,
      } } as WorkspaceResponse;
    }
    this.send(response);
  }

  close(reason: WorkspaceCloseReason): void {
    if (this.closed) return;
    this.closed = true;
    this.log?.workspaceClosed(this.session, 'local', reason);
    clearTimeout(this.ackTimer);
    for (const { frame } of this.queued.splice(0)) frame.release();
    this.subscription.close();
  }

  private acknowledge(): void {
    clearTimeout(this.ackTimer);
    this.ackTimer = undefined;
    const message = this.decoder.takeAcknowledgement(performance.now());
    if (message) this.out.send({ v: 1, workspace: this.channel, message });
  }

  private scheduleAcknowledgement(deadline: number): void {
    this.ackTimer = setTimeout(() => {
      if (performance.now() < deadline) this.scheduleAcknowledgement(deadline);
      else this.acknowledge();
    }, Math.ceil(deadline - performance.now())).unref();
  }

  private send(value: WorkspaceFrame): void {
    if (this.closed) return;
    try {
      for (const message of encodeWorkspaceFrame(value, this.nextSequence)) {
        const frame = this.out.hold({ v: 1, workspace: this.channel, message });
        if (!frame) return;
        this.queued.push({ message, frame });
        this.nextSequence++;
      }
      this.flush();
    } catch { this.out.close('resync_required'); }
  }

  private flush(): void {
    while (this.queued.length) {
      const { message, frame } = this.queued[0]!;
      if (!this.window.trySend(message)) return;
      this.queued.shift();
      frame.publish();
    }
  }
}
