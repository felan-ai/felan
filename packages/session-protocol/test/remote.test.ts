import { describe, expect, expectTypeOf, it, vi } from 'vitest';
import { Value } from 'typebox/value';
import {
  HostProjectSchema, HostTokenRequestSchema, LIMITS, MachineCredentialSchema, OPERATION_CATALOG, ProtocolValidationError, RemoteConfigureParamsSchema, RemoteStatusSchema, ResponseSchema,
  canonicalRequestPayload, compareRequestPayload, parseClientEnvelope, parseOperationResult, parseRemoteConfigureParams,
  parseRemoteStatus, parseSchema, parseServerEnvelope, parseStoredRequestRecord, requestRetainUntil, type HostProject,
  type RemoteConfigureParams, type RemoteStatus,
} from '../src/index.js';
import { now, remoteStatus, request } from './fixtures.js';

const login = { action: 'login', apiUrl: 'https://app.felan.ai', credential: 'fln_pat_SYNTHETIC_SECRET' } as const;

describe('remote operation schemas', () => {
  it('uses host-local connection storage for configuration and durable session sharing', () => {
    expect(OPERATION_CATALOG['remote.status']).toEqual({ scope: 'host', mutation: false, storage: 'none' });
    expect(OPERATION_CATALOG['remote.configure']).toEqual({ scope: 'host', mutation: true, storage: 'connection' });
    expect(OPERATION_CATALOG['session.remote']).toEqual({ scope: 'session', mutation: true, storage: 'durable' });
    for (const op of ['remote.status', 'remote.configure'] as const) {
      expect(() => parseClientEnvelope({ ...request(op), session: 'session' })).toThrowError(ProtocolValidationError);
    }
    expect(() => parseClientEnvelope({ ...request('remote.configure'), id: 'not-a-uuid' })).toThrow();
    expect(parseClientEnvelope({ ...request('remote.status'), id: 'read-id' }).op).toBe('remote.status');
    expect(() => parseClientEnvelope({ ...request('session.remote'), session: undefined })).toThrow();
    expect(() => parseClientEnvelope(request('session.remote', { shared: 'true' }))).toThrow();
    expect(parseOperationResult('session.remote', {})).toEqual({});
  });

  it.each<RemoteConfigureParams>([
    login,
    { action: 'logout' }, { action: 'share', share: 'all' }, { action: 'share', share: 'on-request' },
    { action: 'open_project', path: '/fixture', name: 'Fixture' },
    { action: 'open_project', path: 'C:\\fixture' },
    { action: 'close_project', id: 'project' },
  ])('accepts configuration %j', params => {
    expect(Value.Check(RemoteConfigureParamsSchema, params)).toBe(true);
    expect(parseRemoteConfigureParams(params)).toEqual(params);
    expect(parseClientEnvelope(request('remote.configure', params)).params).toEqual(params);
  });

  it('requires both the API URL and the machine credential and strips unknown login keys', () => {
    for (const params of [
      { action: 'login' }, { action: 'login', apiUrl: login.apiUrl }, { action: 'login', credential: login.credential },
    ]) {
      expect(() => parseRemoteConfigureParams(params)).toThrowError(ProtocolValidationError);
      expect(() => parseClientEnvelope(request('remote.configure', params))).toThrowError(ProtocolValidationError);
    }
    expect(parseRemoteConfigureParams({ ...login, token: login.credential })).toEqual(login);
  });

  it('accepts only nonempty machine credentials with the right prefix, alphabet and byte limit', () => {
    const max = 'fln_pat_' + 'a'.repeat(504);
    for (const credential of [login.credential, 'fln_pat_A1_-', max]) {
      expect(parseSchema(MachineCredentialSchema, credential)).toBe(credential);
      expect(parseRemoteConfigureParams({ ...login, credential })).toEqual({ ...login, credential });
    }
    for (const credential of ['', 'fln_pat_', 'pat_test', 'fln_pat_a.b', 'fln_pat_é', 'fln_pat_a\n', max + 'a']) {
      expect(() => parseSchema(MachineCredentialSchema, credential)).toThrowError(ProtocolValidationError);
      expect(() => parseClientEnvelope(request('remote.configure', { ...login, credential }))).toThrowError(ProtocolValidationError);
    }
  });

  it.each([
    {}, { action: 'unknown' }, { action: 'cancel_pairing' }, { action: 'share', share: 'local' }, { action: 'open_project' },
    { action: 'open_project', path: 'relative' }, { action: 'open_project', path: '/fixture\0escape' },
    { action: 'open_project', path: '/fixture', name: '' }, { action: 'open_project', path: '/fixture', name: '😀'.repeat(65) },
    { action: 'close_project', id: '' },
  ])('rejects invalid configuration %j', params => {
    expect(() => parseRemoteConfigureParams(params)).toThrowError(ProtocolValidationError);
    expect(() => parseClientEnvelope(request('remote.configure', params))).toThrowError(ProtocolValidationError);
  });

  it.each(['https://app.felan.ai', 'http://localhost:3000', 'http://[::1]:3000', 'https://example.com/base?option=1'])('accepts an HTTP API URL %s', apiUrl => {
    expect(parseRemoteConfigureParams({ ...login, apiUrl })).toMatchObject({ apiUrl });
  });

  it.each(['', 'example.com', '/relative', 'ftp://example.com', 'https://', 'https://example.com:99999',
    'https://user:secret@example.com', 'https://secret@example.com', 'https://example.com/a b', 'https://example.com/\n',
    'https://example.com/\\secret', 'https://example.com/' + 'x'.repeat(2048), 'https://example.com/' + '😀'.repeat(508)])(
    'rejects an invalid or credential-bearing API URL %j', apiUrl => {
      expect(() => parseClientEnvelope(request('remote.configure', { ...login, apiUrl }))).toThrowError(ProtocolValidationError);
    },
  );

  it('enforces the API URL UTF-8 byte boundary', () => {
    const apiUrl = 'https://example.com/' + 'x'.repeat(2048 - 'https://example.com/'.length);
    expect(parseRemoteConfigureParams({ ...login, apiUrl })).toMatchObject({ apiUrl });
    expect(() => parseRemoteConfigureParams({ ...login, apiUrl: apiUrl + 'x' })).toThrow();
  });

  it('never accepts connection-local configuration as durable request records or leaks secrets in validation errors', () => {
    const token = login.credential;
    const input = request('remote.configure', login);
    const record = { schemaVersion: 1, id: input.id, owner: 'owner', admittedAt: now,
      retainUntil: requestRetainUntil(input.id, now), payload: canonicalRequestPayload(input), state: { phase: 'intent' } };
    expect(() => parseStoredRequestRecord(record)).toThrowError(/Invalid durable command identity/);
    const error = (() => {
      try { parseClientEnvelope(request('remote.configure', { ...login, apiUrl: `https://${token}@example.com` })); }
      catch (error) { return error; }
      throw new Error('Expected validation failure');
    })();
    expect(JSON.stringify(error)).not.toContain(token);
    expect(String(error)).not.toContain(token);
    expect(compareRequestPayload(input, request('remote.configure', { ...login, credential: 'fln_pat_OTHER' }))).toBe('conflict');
    expect(parseRemoteConfigureParams({ action: 'logout', token })).toEqual({ action: 'logout' });
  });

  it('retains durable sharing requests without configuration credentials', () => {
    const input = request('session.remote');
    const record = { schemaVersion: 1, id: input.id, owner: 'owner', session: input.session, admittedAt: now,
      retainUntil: requestRetainUntil(input.id, now), payload: canonicalRequestPayload(input),
      state: { phase: 'terminal', response: { v: 1, re: input.id, outcome: 'accepted', result: {} } } };
    expect(parseStoredRequestRecord(record)).toEqual(record);
  });

});

describe('remote status', () => {
  const status: RemoteStatus = { ...remoteStatus, configured: true, share: 'all', state: 'stopped', reason: 'unsupported_schema',
    message: 'Update required', host: { id: '12345678-1234-5678-9012-123456789012' },
    projects: [{ id: 'project', name: 'Fixture', path: '/fixture' }], pending: 12, sessions: 1,
    supported: { protocol: [1], rowSchemaVersion: [1, 2] } };

  it('keeps project schema structure and accepted values aligned with publication', () => {
    const projectSchema = RemoteStatusSchema.properties.projects.items;
    expect(projectSchema).toEqual(HostProjectSchema);
    expectTypeOf<RemoteStatus['projects'][number]>().toEqualTypeOf<HostProject>();
    for (const project of [
      { id: 'project', name: 'Fixture', path: '/fixture' },
      { id: 'p'.repeat(LIMITS.idBytes), name: '😀'.repeat(64), path: 'x'.repeat(LIMITS.pathBytes) },
    ]) {
      expect(Value.Check(HostProjectSchema, project)).toBe(true);
      expect(Value.Check(projectSchema, project)).toBe(true);
      expect(parseSchema(projectSchema, project)).toEqual(parseSchema(HostProjectSchema, project));
      expect(parseRemoteStatus({ ...remoteStatus, projects: [project] }).projects).toEqual([project]);
    }
  });

  it('validates correlated results', () => {
    expect(Value.Check(RemoteStatusSchema, status)).toBe(true);
    expect(Value.Check(ResponseSchema, { v: 1, re: 'status', outcome: 'accepted', result: null })).toBe(false);
    expect(parseRemoteStatus(status)).toEqual(status);
    for (const op of ['remote.status', 'remote.configure'] as const) {
      expect(parseOperationResult(op, status)).toEqual(status);
      expect(parseServerEnvelope({ v: 1, re: 'status', outcome: 'accepted', result: status }, op)).toMatchObject({ result: status });
    }
  });

  it('strips unknown status keys, so a status never carries a credential or the removed pairing field', () => {
    const credential = login.credential;
    const input = { ...remoteStatus, credential, pairing: { userCode: 'BCDF-GHJK' } };
    expect(parseRemoteStatus(input)).toEqual(remoteStatus);
    expect(parseOperationResult('remote.status', input)).toEqual(remoteStatus);
    expect(parseRemoteStatus({ ...remoteStatus, registration: { ...remoteStatus.registration, credential } })).toEqual(remoteStatus);
  });

  it.each([
    { state: 'off' }, { state: 'connecting' }, { state: 'connected' }, { state: 'offline' }, { state: 'stopped' },
    { reason: 'invalid_pat' }, { reason: 'not_a_member' }, { reason: 'host_revoked' }, { reason: 'unsupported_schema' },
    { reason: 'rate_limited' }, { reason: 'unavailable' },
  ])('accepts connection status %j', fields => {
    expect(parseRemoteStatus({ ...remoteStatus, ...fields })).toEqual({ ...remoteStatus, ...fields });
  });

  it('requires the same registration as the host token exchange', () => {
    const { registration, ...withoutRegistration } = remoteStatus;
    expect(RemoteStatusSchema.properties.registration).toBe(HostTokenRequestSchema);
    expect(parseRemoteStatus(remoteStatus).registration).toEqual(registration);
    expect(() => parseRemoteStatus(withoutRegistration)).toThrowError(ProtocolValidationError);
    for (const op of ['remote.status', 'remote.configure'] as const) {
      expect(() => parseOperationResult(op, withoutRegistration)).toThrowError(ProtocolValidationError);
    }
  });

  it.each([
    { configured: 'true' }, { share: 'none' }, { state: 'starting' }, { reason: 'unknown' }, { host: { id: 'not-uuid' } },
    { pending: -1 }, { pending: 1.5 }, { sessions: Number.MAX_SAFE_INTEGER + 1 }, { message: '\u001b[31m' }, { message: '😀'.repeat(1025) },
    { projects: [{ id: 'project', name: '', path: '/fixture' }] }, { supported: { protocol: [-1], rowSchemaVersion: [1] } },
    { supported: { protocol: [1], rowSchemaVersion: [0.1] } },
    { apiUrl: 'https://user:secret@example.com' }, { apiUrl: 'https://example.com/' },
    { apiUrl: 'https://example.com/path' }, { apiUrl: 'https://example.com?secret=value' }, { apiUrl: 'https://example.com#secret' },
    { registration: {} }, { registration: { ...remoteStatus.registration, installId: 'not-uuid' } },
    { registration: { ...remoteStatus.registration, name: 'é'.repeat(65) } },
    { registration: { ...remoteStatus.registration, daemonVersion: '' } },
    { registration: { ...remoteStatus.registration, protocol: 2 } },
    { registration: { ...remoteStatus.registration, rowSchemaVersion: -1 } },
    { reason: 'pairing_denied' }, { reason: 'pairing_expired' },
  ])('rejects invalid status fields %j', fields => {
    expect(() => parseRemoteStatus({ ...remoteStatus, ...fields })).toThrowError(ProtocolValidationError);
    expect(() => parseOperationResult('remote.status', { ...remoteStatus, ...fields })).toThrowError(ProtocolValidationError);
  });
});

describe('module initialization', () => {
  const modules = {
    'client-api': () => import('../src/client-api.js'),
    commands: () => import('../src/commands.js'),
    envelopes: () => import('../src/envelopes.js'),
    publication: () => import('../src/publication.js'),
    remote: () => import('../src/remote.js'),
  };
  it.each(Object.keys(modules) as (keyof typeof modules)[])('initializes schemas when %s is imported first', async module => {
    vi.resetModules();
    await modules[module]();
    const protocol = await import('../src/index.js');
    expect(protocol.RemoteStatusSchema.properties.projects.items).toEqual(protocol.HostProjectSchema);
    expect(protocol.RemoteStatusSchema.properties.registration).toBe(protocol.HostTokenRequestSchema);
    expect(protocol.parseOperationResult('remote.status', remoteStatus)).toEqual(remoteStatus);
    expect(Value.Check(protocol.ResponseSchema, { v: 1, re: 'status', outcome: 'accepted', result: remoteStatus })).toBe(true);
    expect(Value.Check(protocol.ResponseSchema, { v: 1, re: 'status', outcome: 'accepted', result: null })).toBe(false);
  });
});
