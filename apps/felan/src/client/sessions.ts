import type { StoredReaderState, WorkspaceClient } from '@felan-ai/session-client';
import type { ClientStoredHost, Operation, OperationParams, ResponseFor, WorkspaceAccess, WorkspaceCapabilities } from '@felan-ai/session-protocol';
import type { BlockedReason } from './diagnostics.js';
import type { SessionState } from './reducer.js';

export const OWN_DEVICE = "This works only on the session's own device.";

export interface AttachmentState {
  readonly id: string;
  readonly session: string;
  readonly requirePolicy?: 'acp-strict';
  readonly sessionDir?: string;
  readonly binding?: string;
  readonly state: Pick<SessionState, 'status' | 'snapshot'>;
  /** When the latest snapshot made this attachment live. */
  readonly liveSince?: number;
  /** Why the attachment last became blocked. */
  readonly blocked?: BlockedReason;
  readonly stored?: Pick<StoredReaderState, 'readOnly' | 'partial' | 'unavailable' | 'unreadable'> & {
    readonly host?: Readonly<Pick<ClientStoredHost, 'name' | 'kind' | 'status'> & { workspace?: WorkspaceCapabilities }>;
  };
}

export interface Sessions {
  attach(session: string, options?: { requirePolicy?: 'acp-strict'; sessionDir?: string }): Promise<ResponseFor<'attach'>>;
  /** Returns a disconnected workspace client. The requested access applies only to stored sessions. */
  openWorkspace(session: string, access?: WorkspaceAccess): WorkspaceClient;
  detach(session: string): Promise<ResponseFor<'detach'>>;
  retryAttach(session: string): Promise<ResponseFor<'attach'>>;
  readAttachment(session: string): AttachmentState | undefined;
  request<O extends Operation>(op: O, params: OperationParams<O>, options?: { session?: string; id?: string }): Promise<ResponseFor<O>>;
  subscribe(listener: () => void): () => void;
  operations(session: string): readonly Operation[];
}
