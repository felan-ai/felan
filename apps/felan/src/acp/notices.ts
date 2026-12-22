import type { SessionUpdate } from '@agentclientprotocol/sdk/unstable';
import type { Presentation } from '@felan-ai/session-protocol';

type Notification = Extract<Presentation, { kind: 'notification' }>;

export class AcpNotices {
  #previous: Map<string, Notification> | undefined;

  constructor(private readonly send: (update: SessionUpdate) => void) {}

  observe(presentation: readonly Presentation[]): void {
    const current = new Map(presentation.flatMap(item => item.kind === 'notification' ? [[item.id, item] as const] : []));
    const previous = this.#previous;
    this.#previous = current;
    if (!previous) return;
    for (const [id, { level, text }] of current) {
      const last = previous.get(id);
      if (last?.level === level && last.text === text) continue;
      const [first, ...rest] = text.split(/\r\n?|\n/u);
      const description = rest.join('\n');
      this.send({ sessionUpdate: 'notice', severity: level, title: first?.trim() || 'Notification', ...(description ? { description } : {}) });
    }
  }
}
