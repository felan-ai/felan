import { describe, expect, expectTypeOf, it } from 'vitest';
import * as protocol from '../src/index.js';
import { remoteStatus } from './fixtures.js';

const sessionId = '0199e6a4-8c1a-7c3e-9b1d-2f4a5b6c7d8e';
const hostId = '5b1f7c2e-3d4a-4b5c-8d6e-7f8091a2b3c4';
const deviceId = '6b1f7c2e-3d4a-4b5c-8d6e-7f8091a2b3c4';
const teamId = '7b1f7c2e-3d4a-4b5c-8d6e-7f8091a2b3c4';
const userId = '8b1f7c2e-3d4a-4b5c-8d6e-7f8091a2b3c4';
const uuid = (index: number) => `00000000-0000-0000-0000-${index.toString(16).padStart(12, '0')}`;
const startRequest: protocol.ClientSignInStartRequest = {
  protocol: protocol.PROTOCOL_VERSION, device: { id: deviceId, name: 'MacBook' },
  client: { kind: 'tui', version: '0.1.0' },
};
const startResponse: protocol.ClientSignInStartResponse = {
  deviceCode: 'd'.repeat(43), userCode: 'BCDF-GHJK', verificationUri: 'https://app.felan.ai/connect',
  verificationUriComplete: 'https://app.felan.ai/connect?code=BCDF-GHJK', interval: 5, expiresAt: 1_700_000_000_000,
};
const pollRequest: protocol.ClientSignInPollRequest = { deviceCode: startResponse.deviceCode };
const tokenRequest: protocol.ClientTokenRefreshRequest = { refreshToken: 'test-refresh-token' };
const tokenResponse: protocol.ClientTokenResponse = { accessToken: 'test-access-token', expiresAt: 1_700_000_000_000, ...tokenRequest };
const grant: protocol.ClientSignInGrant = { ...tokenResponse, user: { id: userId }, device: { id: deviceId } };
const machine: NonNullable<protocol.ClientSignInGrant['machine']> = {
  credential: 'fln_pat_SYNTHETIC_SECRET', host: { id: hostId, teamId },
};
const signInError: protocol.ClientSignInError = { code: 'authorization_pending', message: 'Approval is pending.' };
const tokenError: protocol.ClientTokenError = { code: 'invalid_grant', message: 'Sign in again.' };
const signOutRequest: protocol.ClientSignOutRequest = tokenRequest;
const apiError: protocol.ClientApiError = { code: 'unavailable', message: 'Try again later.' };
const summary: protocol.ClientSessionSummary = {
  session: sessionId, host: { id: hostId, name: 'MacBook', kind: 'workstation', teamId }, title: 'Fix login',
  directory: 'felan', state: 'open', runState: 'idle', updatedAt: 1_700_000_000_000,
};
const sessionsPage: protocol.ClientSessionsPage = { sessions: [summary] };
const device: protocol.ClientDevice = {
  id: deviceId, name: 'MacBook', current: true, signIn: { client: 'tui', createdAt: 1_700_000_000_000 },
};
const pairing: NonNullable<protocol.ClientDevice['pairing']> = {
  host: { id: hostId, name: 'MacBook', teamId }, pairedAt: 1_700_000_000_000,
};
const devicesPage: protocol.ClientDevicesPage = { devices: [device] };

describe('client API paths', () => {
  it('exports frozen origin-relative paths and a validated device path', () => {
    expect(protocol.CLIENT_API_PATHS).toEqual({
      signInStart: '/api/v1/clients/sign-ins', signInPoll: '/api/v1/clients/sign-ins/poll', token: '/api/v1/clients/tokens',
      signOut: '/api/v1/clients/sign-out', sessions: '/api/v1/me/sessions', devices: '/api/v1/me/devices',
      device: '/api/v1/me/devices/{id}',
    });
    expect(Object.isFrozen(protocol.CLIENT_API_PATHS)).toBe(true);
    for (const id of [deviceId, deviceId.toUpperCase()]) expect(protocol.clientDevicePath(id)).toBe(`/api/v1/me/devices/${id}`);
    for (const id of ['', 'not-a-uuid', '../devices', `${deviceId}/..`, `${deviceId}?all=true`, `${deviceId}\n`]) {
      expect(() => protocol.clientDevicePath(id)).toThrow(protocol.ProtocolValidationError);
    }
  });
});

describe('client API boundary exports', () => {
  it.each([
    ['ClientSignInStartRequest', protocol.ClientSignInStartRequestSchema, protocol.parseClientSignInStartRequest, startRequest],
    ['ClientSignInStartResponse', protocol.ClientSignInStartResponseSchema, protocol.parseClientSignInStartResponse, startResponse],
    ['ClientSignInPollRequest', protocol.ClientSignInPollRequestSchema, protocol.parseClientSignInPollRequest, pollRequest],
    ['ClientSignInGrant', protocol.ClientSignInGrantSchema, protocol.parseClientSignInGrant, grant],
    ['ClientSignInError', protocol.ClientSignInErrorSchema, protocol.parseClientSignInError, signInError],
    ['ClientTokenRefreshRequest', protocol.ClientTokenRefreshRequestSchema, protocol.parseClientTokenRefreshRequest, tokenRequest],
    ['ClientTokenResponse', protocol.ClientTokenResponseSchema, protocol.parseClientTokenResponse, tokenResponse],
    ['ClientTokenError', protocol.ClientTokenErrorSchema, protocol.parseClientTokenError, tokenError],
    ['ClientSignOutRequest', protocol.ClientSignOutRequestSchema, protocol.parseClientSignOutRequest, signOutRequest],
    ['ClientApiError', protocol.ClientApiErrorSchema, protocol.parseClientApiError, apiError],
    ['ClientSessionSummary', protocol.ClientSessionSummarySchema, protocol.parseClientSessionSummary, summary],
    ['ClientSessionsPage', protocol.ClientSessionsPageSchema, protocol.parseClientSessionsPage, sessionsPage],
    ['ClientDevice', protocol.ClientDeviceSchema, protocol.parseClientDevice, device],
    ['ClientDevicesPage', protocol.ClientDevicesPageSchema, protocol.parseClientDevicesPage, devicesPage],
  ] as const)('parses valid %s data and rejects malformed JSON', (_name, schema, parse, value) => {
    expect(protocol.parseSchema(schema, value)).toEqual(value);
    const additive = { ...value, futureField: true };
    expect(parse(additive)).toEqual(value);
    expect(additive).toHaveProperty('futureField', true);
    for (const invalid of [{}, null, [], 'invalid', { ...value, futureField: () => 'not JSON' }]) {
      expect(() => parse(invalid)).toThrow(protocol.ProtocolValidationError);
    }
  });
});

describe('client sign-in device flow', () => {
  it('accepts each client kind with or without machine registration', () => {
    for (const kind of ['tui', 'voice', 'desktop'] as const) {
      const request = { ...startRequest, client: { ...startRequest.client, kind } };
      expect(protocol.parseClientSignInStartRequest(request)).toEqual(request);
      const sharing = { ...request, machine: remoteStatus.registration };
      expect(protocol.parseClientSignInStartRequest(sharing)).toEqual(sharing);
    }
    for (const fields of [
      { protocol: 2 }, { device: { id: 'invalid', name: 'MacBook' } }, { device: { id: deviceId, name: '' } },
      { device: { id: deviceId, name: 'é'.repeat(65) } }, { client: { kind: 'acp', version: '1' } },
      { client: { kind: 'tui', version: '' } }, { client: { kind: 'tui', version: 'v'.repeat(129) } },
      { machine: null }, { machine: {} }, { machine: { ...remoteStatus.registration, installId: 'invalid' } },
      { machine: { ...remoteStatus.registration, name: 'é'.repeat(65) } }, { machine: { ...remoteStatus.registration, daemonVersion: '' } },
      { machine: { ...remoteStatus.registration, protocol: 2 } }, { machine: { ...remoteStatus.registration, rowSchemaVersion: -1 } },
    ]) expect(() => protocol.parseClientSignInStartRequest({ ...startRequest, ...fields })).toThrow();
    expect(protocol.parseClientSignInStartRequest({ ...startRequest, pairing: true })).toEqual(startRequest);
  });

  it('validates device and user codes and same-origin HTTP verification URIs', () => {
    expect(protocol.ClientSignInStartResponseSchema.properties.deviceCode).toBe(protocol.DeviceCodeSchema);
    expect(protocol.ClientSignInStartResponseSchema.properties.userCode).toBe(protocol.UserCodeSchema);
    expect(protocol.UserCodeSchema).toMatchObject({ pattern: protocol.CLIENT_SIGN_IN_USER_CODE_PATTERN });
    for (const interval of [1, 60]) {
      const response = { ...startResponse, interval, verificationUri: 'http://localhost:3000/start', verificationUriComplete: 'http://localhost:3000/approve?code=BCDF-GHJK' };
      expect(protocol.parseClientSignInStartResponse(response)).toEqual(response);
    }
    for (const fields of [
      { deviceCode: 'short' }, { deviceCode: 'd'.repeat(129) }, { deviceCode: 'd'.repeat(32) + '.' },
      { userCode: 'ABCD-EFGH' }, { userCode: 'bcdf-ghjk' }, { userCode: 'BCDFGHJK' },
      { interval: 0 }, { interval: 61 }, { interval: 1.5 }, { expiresAt: -1 }, { expiresAt: Number.MAX_SAFE_INTEGER + 1 },
      { verificationUri: '' }, { verificationUriComplete: '' }, { verificationUriComplete: 'https://other.example/connect' }, { verificationUriComplete: 'http://app.felan.ai/connect' },
      { verificationUriComplete: 'https://app.felan.ai:8443/connect' },
    ]) {
      const response = { ...startResponse, ...fields };
      expect(() => protocol.parseClientSignInStartResponse(response)).toThrow();
    }
    for (const field of ['verificationUri', 'verificationUriComplete']) {
      for (const uri of ['not a URL', '/connect', 'ftp://app.felan.ai/connect', 'https://user:password@app.felan.ai/connect', 'https://app.felan.ai/connect#code', 'https://app.felan.ai/' + 'x'.repeat(2048)]) {
        expect(() => protocol.parseClientSignInStartResponse({ ...startResponse, [field]: uri })).toThrow();
      }
    }
  });

  it('uses the sign-in device-code pattern when polling', () => {
    expect(protocol.ClientSignInPollRequestSchema.properties.deviceCode).toBe(protocol.DeviceCodeSchema);
    for (const deviceCode of ['d'.repeat(32), 'a_0-'.repeat(32)]) {
      expect(protocol.parseClientSignInPollRequest({ deviceCode })).toEqual({ deviceCode });
    }
    for (const deviceCode of ['', 'd'.repeat(31), 'd'.repeat(129), 'a'.repeat(32) + '!']) {
      expect(() => protocol.parseClientSignInPollRequest({ deviceCode })).toThrow();
    }
  });

  it('accepts optional identity details and a machine credential bound to a host and team', () => {
    const response = { ...grant, user: { id: userId, email: 'user@example.com', name: 'User' }, machine };
    expect(protocol.parseClientSignInGrant(response)).toEqual(response);
    for (const fields of [
      { user: { id: 'invalid' } }, { user: { id: userId, email: '' } }, { user: { id: userId, email: 'é'.repeat(161) } },
      { user: { id: userId, name: '' } }, { user: { id: userId, name: 'é'.repeat(129) } }, { device: { id: 'invalid' } },
      { machine: null }, { machine: { host: machine.host } }, { machine: { credential: machine.credential } },
      { machine: { ...machine, credential: '' } }, { machine: { ...machine, credential: 'test-token' } },
      { machine: { ...machine, credential: 'fln_pat_' + 'a'.repeat(505) } },
      { machine: { ...machine, host: { id: 'invalid', teamId } } }, { machine: { ...machine, host: { id: hostId, teamId: 'invalid' } } },
    ]) expect(() => protocol.parseClientSignInGrant({ ...grant, ...fields })).toThrow();
    expect(protocol.parseClientSignInGrant({
      ...response, machine: { ...machine, extra: true, host: { ...machine.host, userId } }, pairing: { grant: 'old-grant', teamId, expiresAt: 1 },
    })).toEqual(response);
  });
});

describe('client tokens', () => {
  it('bounds refresh tokens in refresh and sign-out requests', () => {
    for (const parse of [protocol.parseClientTokenRefreshRequest, protocol.parseClientSignOutRequest]) {
      expect(parse({ refreshToken: 'é'.repeat(256) })).toEqual({ refreshToken: 'é'.repeat(256) });
      for (const refreshToken of ['', 'x'.repeat(513), 'é'.repeat(257), null]) {
        expect(() => parse({ refreshToken })).toThrow();
      }
    }
  });

  it('applies the same token bounds to grants and refreshed tokens', () => {
    for (const parse of [protocol.parseClientSignInGrant, protocol.parseClientTokenResponse]) {
      expect(parse({ ...grant, accessToken: 'é'.repeat(4096), refreshToken: 'x'.repeat(512), expiresAt: 0 })).toMatchObject({ expiresAt: 0 });
      for (const fields of [
        { accessToken: '' }, { accessToken: 'x'.repeat(8193) }, { accessToken: 'é'.repeat(4097) },
        { refreshToken: '' }, { refreshToken: 'é'.repeat(257) }, { expiresAt: -1 }, { expiresAt: 1.5 }, { expiresAt: Number.MAX_SAFE_INTEGER + 1 },
      ]) expect(() => parse({ ...grant, ...fields })).toThrow();
    }
  });
});

describe('client API errors', () => {
  it('includes optional supported protocol and row schema versions in sign-in errors', () => {
    expect(protocol.CLIENT_SIGN_IN_ERROR_CODES).toEqual(['authorization_pending', 'slow_down', 'access_denied', 'expired_token', 'unsupported_schema', 'rate_limited']);
    const error = { code: 'unsupported_schema', message: 'Update required.' };
    const supported = { protocol: [1], rowSchemaVersion: [1, 2] };
    expect(protocol.parseClientSignInError({ ...error, supported })).toEqual({ ...error, supported });
    for (const invalid of [{}, { protocol: [1] }, { protocol: [-1], rowSchemaVersion: [1] },
      { protocol: [1], rowSchemaVersion: [1.5] }]) {
      expect(() => protocol.parseClientSignInError({ ...error, supported: invalid })).toThrow(protocol.ProtocolValidationError);
    }
  });
  it.each([
    [protocol.parseClientSignInError, ['authorization_pending', 'slow_down', 'access_denied', 'expired_token', 'unsupported_schema', 'rate_limited']],
    [protocol.parseClientTokenError, ['invalid_grant', 'rate_limited']],
    [protocol.parseClientApiError, ['unauthorized', 'forbidden', 'not_found', 'invalid_request', 'rate_limited', 'unavailable']],
  ] as const)('accepts only declared codes and bounded diagnostic text for %s', (parse, codes) => {
    for (const code of codes) {
      expect(parse({ code, message: '' })).toEqual({ code, message: '' });
      expect(parse({ code, message: 'é'.repeat(2048) }).message).toHaveLength(2048);
    }
    expect(() => parse({ code: 'future_error', message: 'Unknown.' })).toThrow();
    for (const message of ['x'.repeat(4097), 'é'.repeat(2049), 'line\nbreak', '\u0000', 1]) {
      expect(() => parse({ code: codes[0], message })).toThrow();
    }
  });
});

describe('client sessions query', () => {
  it('defaults the limit and normalizes decimal strings without mutating input', () => {
    const expected: protocol.ClientSessionsQuery = { limit: protocol.LIMITS.pageEntries };
    expect(protocol.parseClientSessionsQuery({})).toEqual(expected);
    expect(protocol.parseSchema(protocol.ClientSessionsQuerySchema, expected)).toEqual(expected);
    for (const limit of [1, protocol.LIMITS.pageEntries, '1', String(protocol.LIMITS.pageEntries), '0001']) {
      const query = { limit, cursor: 'opaque+/=cursor' };
      expect(protocol.parseClientSessionsQuery(query)).toEqual({ ...query, limit: Number(limit) });
      expect(query.limit).toBe(limit);
    }
    expectTypeOf(protocol.parseClientSessionsQuery({})).toEqualTypeOf<protocol.ClientSessionsQuery>();
  });

  it('rejects invalid limits rather than coercing arbitrary input', () => {
    for (const limit of [0, -1, 1.5, protocol.LIMITS.pageEntries + 1, Number.MAX_SAFE_INTEGER + 1, NaN, Infinity, true, null, [], {}, '', '0', String(protocol.LIMITS.pageEntries + 1), '1.0', '1e2', '0x10', '+1', '-1', ' 1', '1 ', '1\n', '١', '9'.repeat(512)]) {
      expect(() => protocol.parseClientSessionsQuery({ limit })).toThrow(protocol.ProtocolValidationError);
    }
    expect(() => protocol.parseClientSessionsQuery({ cursor: '' })).toThrow();
    expect(() => protocol.parseClientSessionsQuery({ cursor: 'é'.repeat(513) })).toThrow();
    const cursor = 'é'.repeat(512);
    expect(protocol.parseClientSessionsQuery({ cursor })).toEqual({ limit: protocol.LIMITS.pageEntries, cursor });
  });
});

describe('client session summaries and pages', () => {
  it('accepts each host kind, state and run state with optional activity', () => {
    for (const kind of ['workstation', 'cloud'] as const) {
      for (const state of ['open', 'closed'] as const) {
        for (const runState of ['idle', 'running', 'waiting', 'cancelling', 'interrupted'] as const) {
          const value = { ...summary, host: { ...summary.host, kind }, state, runState, title: '', directory: '', lastActivity: 0 };
          expect(protocol.parseClientSessionSummary(value)).toEqual(value);
        }
      }
    }
    for (const fields of [
      { session: 'invalid' }, { host: { ...summary.host, id: 'invalid' } }, { host: { ...summary.host, teamId: 'invalid' } },
      { host: { ...summary.host, name: '' } }, { host: { ...summary.host, name: 'é'.repeat(65) } }, { host: { ...summary.host, kind: 'server' } },
      { title: 'é'.repeat(513) }, { directory: 'é'.repeat(129) }, { state: 'deleted' }, { runState: 'stopped' },
      { updatedAt: -1 }, { updatedAt: Number.MAX_SAFE_INTEGER + 1 }, { lastActivity: 1.5 }, { lastActivity: -1 },
    ]) expect(() => protocol.parseClientSessionSummary({ ...summary, ...fields })).toThrow();
  });

  it('enforces page and cursor limits with case-insensitive UUID uniqueness', () => {
    expect(protocol.parseClientSessionsPage({ sessions: [] })).toEqual({ sessions: [] });
    const sessions = Array.from({ length: protocol.LIMITS.pageEntries }, (_, index) => ({ ...summary, session: uuid(index) }));
    const page = { sessions, cursor: 'é'.repeat(512) };
    expect(protocol.parseClientSessionsPage(page)).toEqual(page);
    expect(() => protocol.parseClientSessionsPage({ sessions: [...sessions, { ...summary, session: uuid(sessions.length) }] })).toThrow();
    for (const session of [summary.session, summary.session.toUpperCase()]) {
      expect(() => protocol.parseClientSessionsPage({ sessions: [summary, { ...summary, session, title: 'Different title' }] })).toThrow(/Duplicate client session/);
    }
    for (const cursor of ['', 'x'.repeat(1025), 'é'.repeat(513)]) {
      expect(() => protocol.parseClientSessionsPage({ ...sessionsPage, cursor })).toThrow();
    }
    expect(() => protocol.parseClientSessionsPage({ sessions: [{ ...summary, updatedAt: -1 }] })).toThrow();
  });
});

describe('client devices', () => {
  it('requires a sign-in or a pairing and accepts both', () => {
    const { signIn: _, ...unpaired } = device;
    for (const value of [device, { ...unpaired, pairing }, { ...device, pairing }]) {
      expect(protocol.parseClientDevice(value)).toEqual(value);
      expect(protocol.parseClientDevicesPage({ devices: [value] })).toEqual({ devices: [value] });
    }
    expect(() => protocol.parseClientDevice(unpaired)).toThrow(/sign-in or pairing/);
    expect(() => protocol.parseClientDevicesPage({ devices: [unpaired] })).toThrow(/sign-in or pairing/);
    for (const client of ['tui', 'voice', 'desktop'] as const) {
      const value = { ...device, signIn: { client, createdAt: 0, lastUsedAt: Number.MAX_SAFE_INTEGER } };
      expect(protocol.parseClientDevice(value)).toEqual(value);
    }
    for (const fields of [
      { id: 'invalid' }, { name: '' }, { name: 'é'.repeat(65) }, { current: 'true' }, { signIn: {} }, { pairing: {} },
      { signIn: { client: 'acp', createdAt: 0 } }, { signIn: { client: 'tui', createdAt: -1 } }, { signIn: { client: 'tui', createdAt: 0, lastUsedAt: 1.5 } },
      { pairing: { ...pairing, host: { ...pairing.host, id: 'invalid' } } }, { pairing: { ...pairing, host: { ...pairing.host, teamId: 'invalid' } } },
      { pairing: { ...pairing, host: { ...pairing.host, name: '' } } }, { pairing: { ...pairing, pairedAt: -1 } },
    ]) expect(() => protocol.parseClientDevice({ ...device, ...fields })).toThrow();
  });

  it('bounds device pages and rejects duplicate UUIDs even if their spelling differs', () => {
    expect(protocol.parseClientDevicesPage({ devices: [] })).toEqual({ devices: [] });
    const devices = Array.from({ length: 256 }, (_, index) => ({ ...device, id: uuid(index) }));
    expect(protocol.parseClientDevicesPage({ devices }).devices).toHaveLength(256);
    expect(() => protocol.parseClientDevicesPage({ devices: [...devices, { ...device, id: uuid(256) }] })).toThrow();
    for (const id of [device.id, device.id.toUpperCase()]) {
      expect(() => protocol.parseClientDevicesPage({ devices: [device, { ...device, id, current: false }] })).toThrow(/Duplicate client device/);
    }
  });
});
