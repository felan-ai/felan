import { mkdtemp, rm } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { expect, it, vi } from 'vitest';
import type { RemoteStatus } from '@felan-ai/session-protocol';
import { identityFor } from '../../daemon/src/daemon/target.js';
import { runCli } from '../src/cli-main.js';
import { SessionClient } from '../src/client/client.js';
import { runRemoteCommand } from '../src/remote-command.js';
import { FakeTransport, remoteRegistration } from './client-fixtures.js';

it('dispatches the remote command from the CLI', async () => {
  const writeOutput = vi.fn();
  const writeError = vi.fn();
  expect(await runCli(['remote', '--help'], { writeOutput, writeError })).toBe(0);
  expect(writeOutput).toHaveBeenCalledWith(expect.stringContaining('felan remote [status|workspace [off|view|control]]'));
  expect(writeOutput).toHaveBeenCalledWith(expect.stringContaining('existing terminal output, and the browser'));
  expect(writeError).not.toHaveBeenCalled();
});

it('reads, sets and reports the workspace access of this device', async () => {
  const directory = await mkdtemp(join(tmpdir(), 'remote-command-'));
  try {
    const fake = new FakeTransport();
    const status: RemoteStatus = { configured: false, state: 'off', share: 'on-request', apiUrl: 'https://app.felan.ai',
      registration: remoteRegistration, projects: [], pending: 0, sessions: 0, workspaceAccess: 'off' };
    const createClient = () => {
      const client = new SessionClient({ target: { kind: 'isolated', directory, namespaceId: 'remote-command' },
        kind: 'headless', clientVersion: 'fixture', connector: fake.connector, reconnectAttempts: 0 });
      fake.onSend = (request, connection) => {
        if (request.op === 'hello') fake.reply(request, { attachmentId: 'client', principal: 'principal', daemonVersion: 'fixture', protocol: 1,
          identity: identityFor(client.target, 'instance'), operations: ['remote.status', 'remote.configure'], interactionKinds: [] }, connection);
        if (request.op === 'remote.configure' && request.params.action === 'workspace') {
          status.workspaceAccess = request.params.access;
          fake.reply(request, status, connection);
        }
        if (request.op === 'remote.status') fake.reply(request, status, connection);
      };
      return client;
    };
    const io = { writeOutput: vi.fn(), writeError: vi.fn() };
    const run = (...args: string[]) => runRemoteCommand(args, io, createClient);
    expect(await run('workspace')).toBe(0);
    expect(io.writeOutput).toHaveBeenLastCalledWith('Workspace access: off');
    for (const access of ['view', 'control', 'off']) {
      expect(await run('workspace', access)).toBe(0);
      expect(io.writeOutput).toHaveBeenLastCalledWith(`Workspace access: ${access}`);
      expect(await run('status')).toBe(0);
      expect(io.writeOutput).toHaveBeenLastCalledWith(`Workspace access: ${access}`);
    }
    expect(fake.requests.filter(request => request.op === 'remote.configure').map(request => request.params)).toEqual([
      { action: 'workspace', access: 'view' }, { action: 'workspace', access: 'control' }, { action: 'workspace', access: 'off' },
    ]);
    expect(io.writeError).not.toHaveBeenCalled();
    expect(await run('workspace', 'write')).toBe(1);
    expect(io.writeError).toHaveBeenLastCalledWith(expect.stringContaining('Usage: felan remote'));
    expect(fake.requests.filter(request => request.op === 'remote.configure')).toHaveLength(3);
  } finally { await rm(directory, { recursive: true, force: true }); }
});
