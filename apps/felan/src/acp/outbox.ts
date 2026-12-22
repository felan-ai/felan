import { methods, type AgentContext, type SessionUpdate } from '@agentclientprotocol/sdk/unstable';

export class AcpOutbox {
  #tail = Promise.resolve();
  #failure: { error: unknown } | undefined;

  constructor(private readonly client: AgentContext, private readonly isActive: () => boolean) {}

  send(sessionId: string, update: SessionUpdate): void {
    if (!this.isActive() || this.#failure) return;
    this.#tail = this.#tail.then(async () => {
      if (this.isActive() && !this.#failure) await this.client.notify(methods.client.session.update, { sessionId, update });
    }).catch(error => { this.#failure ??= { error }; });
  }

  async flush(): Promise<void> { await this.#tail; if (this.#failure) throw this.#failure.error; }
}
