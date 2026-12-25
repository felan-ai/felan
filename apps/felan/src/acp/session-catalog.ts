import { RequestError, type AuthAccount, type AuthStatusResponse, type ListSessionsRequest, type ListSessionsResponse, type SetSessionTitleRequest, type SetSessionTitleResponse } from '@agentclientprotocol/sdk/unstable';
import { CursorSchema, parseSchema } from '@felan-ai/session-protocol';
import { isAbsolute } from 'node:path';
import type { SessionClient } from '../client/client.js';
import { accepted, DaemonRequestError, waitForDaemonAttachment } from './daemon-session.js';
import { isSessionCwd } from './session-cwd.js';

const sessionPageSize = 50;
const attachmentWork = new WeakMap<SessionClient, Map<string, Promise<void>>>();

export async function listAcpSessions(client: SessionClient, params: ListSessionsRequest): Promise<ListSessionsResponse> {
  const { cwd } = params;
  if (cwd != null && !isAbsolute(cwd)) throw RequestError.invalidParams({ cwd }, 'cwd must be an absolute path');
  let cursor = params.cursor ?? undefined;
  if (cursor !== undefined) {
    try { parseSchema(CursorSchema, cursor); }
    catch { throw RequestError.invalidParams(undefined, 'Invalid session list cursor'); }
  }
  const sessions: ListSessionsResponse['sessions'] = [];
  do {
    const response = await client.request('sessions.list', { limit: sessionPageSize,
      ...(cwd == null ? {} : { cwd }), ...(cursor === undefined ? {} : { cursor }) });
    if (response.outcome === 'rejected' && response.error.code === 'resync_required') {
      throw RequestError.invalidParams(undefined, 'Invalid session list cursor');
    }
    const page = accepted(response);
    for (const row of page.entries) {
      if (row.parent !== undefined) continue;
      sessions.push({ sessionId: row.session, cwd: row.cwd, title: row.title.trim() ? row.title : row.preview || null,
        updatedAt: new Date(row.lastActivity).toISOString() });
    }
    cursor = page.cursor;
  } while (cursor !== undefined && sessions.length < sessionPageSize);
  return { sessions, ...(cursor === undefined ? {} : { nextCursor: cursor }) };
}

export async function setAcpSessionTitle(client: SessionClient, params: SetSessionTitleRequest): Promise<SetSessionTitleResponse> {
  const { sessionId } = params;
  const title = params.title.replace(/\s+/gu, ' ').trim();
  if (!title) throw RequestError.invalidParams(undefined, 'Session title must not be empty');
  return withSessionAttachment(client, sessionId, async () => {
    accepted(await client.request('session.rename', { name: title }, { session: sessionId }));
    return { title };
  });
}

export async function deleteAcpSession(client: SessionClient, sessionId: string): Promise<void> {
  const response = await client.request('session.delete', {}, { session: sessionId });
  if (response.outcome === 'rejected' && response.error.code === 'not_found') return;
  accepted(response);
}

export async function cloneAcpSession(client: SessionClient, params: { sessionId: string; cwd: string }): Promise<string> {
  const { sessionId, cwd } = params;
  if (!isAbsolute(cwd)) throw RequestError.invalidParams({ cwd }, 'cwd must be an absolute path');
  return withSessionAttachment(client, sessionId, async () => {
    const snapshot = await waitForDaemonAttachment(client, sessionId);
    if (!await isSessionCwd(snapshot.cwd, cwd)) throw RequestError.invalidParams({ sessionId, cwd }, 'Session cwd does not match the persisted session');
    return accepted(await client.request('session.clone', {}, { session: sessionId })).sessionId;
  });
}

export async function readAcpAuthStatus(client: SessionClient): Promise<AuthStatusResponse> {
  try {
    const { providers, credentials } = accepted(await client.request('host.setup.status', {}));
    const accounts = new Map<string, AuthAccount>();
    const add = (entry: { id: string; label: string; subscription: boolean }, type: 'oauth' | 'api_key') => {
      accounts.set(`${entry.id}:${type}`, { label: entry.label,
        description: type === 'api_key' ? 'API key' : entry.subscription ? 'Subscription' : 'OAuth' });
    };
    for (const provider of providers) if (provider.configured) add(provider, provider.status?.type ?? provider.methods[0]!);
    for (const credential of credentials) add(credential, credential.type);
    return { state: accounts.size ? 'authenticated' : 'unauthenticated', accounts: [...accounts.values()] };
  } catch { return { state: 'unknown' }; }
}

async function withSessionAttachment<T>(client: SessionClient, sessionId: string, operation: () => Promise<T>): Promise<T> {
  let pending = attachmentWork.get(client);
  if (!pending) { pending = new Map(); attachmentWork.set(client, pending); }
  const work = (pending.get(sessionId) ?? Promise.resolve()).then(async () => {
    let temporaryId: string | undefined;
    try {
      if (!client.readAttachment(sessionId)) {
        const attaching = client.attach(sessionId);
        temporaryId = client.readAttachment(sessionId)?.id;
        accepted(await attaching);
      }
      return await operation();
    } catch (error) {
      if (error instanceof DaemonRequestError && error.code === 'not_found') throw RequestError.resourceNotFound(sessionId);
      throw error;
    } finally {
      if (temporaryId !== undefined && client.readAttachment(sessionId)?.id === temporaryId) await client.detach(sessionId).catch(() => {});
    }
  });
  const settled = work.then(() => {}, () => {});
  pending.set(sessionId, settled);
  try { return await work; }
  finally { if (pending.get(sessionId) === settled) pending.delete(sessionId); }
}
