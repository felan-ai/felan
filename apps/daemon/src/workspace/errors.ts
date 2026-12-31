import type { KnownErrorCode } from '@felan-ai/session-protocol';

export class WorkspaceError extends Error {
  constructor(readonly code: KnownErrorCode, message: string, readonly retryable = false) {
    const text = (message as string & { toWellFormed(): string }).toWellFormed().replace(/[\u0000-\u001f\u007f-\u009f]/gu, ' ');
    const bytes = Buffer.from(text);
    super(bytes.length <= 4096 ? text : bytes.subarray(0, 4093).toString('utf8'));
    this.name = 'WorkspaceError';
  }
}

export function workspaceError(code: KnownErrorCode, message: string, retryable = false): WorkspaceError {
  return new WorkspaceError(code, message, retryable);
}
