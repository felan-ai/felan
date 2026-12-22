import type { SessionUpdate } from '@agentclientprotocol/sdk/unstable';
import { COMPACTION_MESSAGE_TYPE } from '@felan-ai/ext-session-compaction/view';
import type { Message, SessionSnapshot } from '@felan-ai/session-protocol';
import { randomUUID } from 'node:crypto';

export class AcpCompaction {
  #progress = false;
  #current: { id: string; cancelled: boolean; end?: NodeJS.Timeout } | undefined;

  constructor(private readonly supported: boolean, private readonly send: (update: SessionUpdate) => void) {}

  observe(snapshot: SessionSnapshot): void {
    if (!this.supported) return;
    const progress = snapshot.presentation.some(item => item.kind === 'status' && item.id === 'compaction:progress');
    if (progress !== this.#progress) {
      this.#progress = progress;
      if (progress) {
        this.finishWithoutSummary();
        this.#current = { id: randomUUID(), cancelled: false };
        this.send({ sessionUpdate: 'compaction_update', compactionId: this.#current.id, status: 'in_progress' });
      } else if (this.#current) {
        // The daemon removes progress immediately before publishing the stored message in a separate event.
        this.#current.end = setTimeout(() => this.finishWithoutSummary(), 250).unref();
      }
    }
    if (this.#current && snapshot.run.state === 'cancelling') this.#current.cancelled = true;
  }

  message(message: Message, replay: boolean): boolean {
    if (message.customType !== COMPACTION_MESSAGE_TYPE) return false;
    if (this.supported) {
      const compactionId = (replay ? undefined : this.take()?.id) ?? message.id;
      const text = message.content.flatMap(part => part.type === 'text' ? [part.text] : []).join('\n');
      this.send({ sessionUpdate: 'compaction_update', compactionId, status: 'completed', summary: [{ type: 'text', text }] });
    }
    return true;
  }

  private take() {
    const current = this.#current;
    if (current?.end) clearTimeout(current.end);
    this.#current = undefined;
    return current;
  }

  private finishWithoutSummary(): void {
    const current = this.take();
    if (current) this.send({ sessionUpdate: 'compaction_update', compactionId: current.id, status: current.cancelled ? 'cancelled' : 'failed' });
  }
}
