import type { Operation, OperationParams, ResponseFor, WorkspaceAccess } from '@felan-ai/session-protocol';
import type { Sessions } from './sessions.js';

export class RoutedSessions implements Sessions {
  private readonly attaching = new Set<string>();

  constructor(private readonly local: Sessions, private readonly stored?: Sessions, private readonly localReady = () => true) {}

  async attach(session: string, options?: Parameters<Sessions['attach']>[1] & { onStored?: () => void }): Promise<ResponseFor<'attach'>> {
    if (this.attaching.has(session) || this.stored?.readAttachment(session)) throw new Error('Session already attached');
    this.attaching.add(session);
    try {
      const { onStored, ...localOptions } = options ?? {};
      const fallback = options?.sessionDir === undefined && options?.requirePolicy === undefined ? this.stored : undefined;
      if (fallback && onStored && !this.localReady()) { onStored(); return await fallback.attach(session); }
      const local = await (Object.keys(localOptions).length ? this.local.attach(session, localOptions) : this.local.attach(session));
      if (!fallback || local.outcome !== 'rejected' || local.error.code !== 'not_found') return local;
      onStored?.();
      const stored = await fallback.attach(session);
      return stored.outcome === 'rejected' && stored.error.code === 'not_found' ? local : stored;
    } finally { this.attaching.delete(session); }
  }

  openWorkspace(session: string, access: WorkspaceAccess = 'view') { return this.source(session).openWorkspace(session, access); }
  detach(session: string) { return this.source(session).detach(session); }
  retryAttach(session: string) { return this.source(session).retryAttach(session); }
  readAttachment(session: string) { return this.stored?.readAttachment(session) ?? this.local.readAttachment(session); }
  operations(session: string) { return this.source(session).operations(session); }

  request<O extends Operation>(op: O, params: OperationParams<O>, options?: { session?: string; id?: string }): Promise<ResponseFor<O>> {
    const source = options?.session === undefined ? this.local : this.source(options.session);
    return source.request(op, params, options);
  }

  subscribe(listener: () => void): () => void {
    const local = this.local.subscribe(listener);
    const stored = this.stored?.subscribe(listener);
    return () => { try { local(); } finally { stored?.(); } };
  }

  private source(session: string): Sessions {
    return this.stored?.readAttachment(session) ? this.stored : this.local;
  }
}
