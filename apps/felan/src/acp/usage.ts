import type { SessionUpdate, UsageUpdate } from '@agentclientprotocol/sdk/unstable';
import type { Presentation } from '@felan-ai/session-protocol';
import type { powerlineViewData } from '../client/powerline-presenter.js';

export class AcpUsage {
  #last: UsageUpdate | undefined;
  #read: typeof powerlineViewData | undefined;
  #loading: Promise<typeof powerlineViewData> | undefined;
  #pending: Promise<void> | undefined;

  constructor(private readonly send: (update: SessionUpdate) => void) {}

  observe(presentation: readonly Presentation[]): void {
    if (this.#read) { this.update(presentation); return; }
    if (!presentation.some(item => item.kind === 'view' && item.hint?.id === 'felan.powerline' && item.hint.version === '3.0.0')) return;
    // The presenter also imports the TUI footer, so defer loading it until usage data is available.
    this.#loading ??= import('../client/powerline-presenter.js').then(module => module.powerlineViewData);
    this.#pending = this.#loading.then(read => {
      this.#read = read;
      this.update(presentation);
    }, () => {});
  }

  flush(): Promise<void> | undefined { return this.#pending; }

  private update(presentation: readonly Presentation[]): void {
    let segments;
    try { segments = this.#read?.(presentation)?.segments; } catch { return; }
    const context = segments?.find(segment => segment.name === 'context')?.values;
    const session = segments?.find(segment => segment.name === 'session')?.values;
    if (!context || context.tokens === null || context.contextWindow <= 0 || !session || session.cost < 0) return;
    const { tokens: used, contextWindow: size } = context;
    if (this.#last?.used === used && this.#last.size === size && this.#last.cost?.amount === session.cost) return;
    const usage = { used, size, cost: { amount: session.cost, currency: 'USD' } };
    this.#last = usage;
    this.send({ sessionUpdate: 'usage_update', ...usage });
  }
}
