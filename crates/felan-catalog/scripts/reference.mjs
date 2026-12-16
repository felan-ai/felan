import { access, mkdir, mkdtemp, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';

const packages = new URL('../../../original/packages/agent-core/node_modules/@earendil-works/', import.meta.url);
export const ai = new URL('pi-ai/dist/', packages);
export const core = new URL('pi-coding-agent/dist/core/', packages);

export async function inReferenceEnvironment(run) {
  try {
    await access(new URL('providers/all.js', ai));
    await access(new URL('model-config.js', core));
  } catch (error) {
    if (error.code !== 'ENOENT') throw error;
    console.error('Skipping catalog oracle: the installed Pi dist is missing.');
    process.exitCode = 77;
    return;
  }
  const dir = await mkdtemp(join(process.platform === 'win32' ? tmpdir() : '/tmp', 'felan-catalog-'));
  const fetch = globalThis.fetch;
  try {
    const agent = join(dir, 'agent');
    const bin = join(dir, 'bin');
    await Promise.all([mkdir(agent), mkdir(bin)]);
    const windows = process.platform === 'win32';
    await Promise.all(['claude', 'agy'].map(name => windows
      ? writeFile(join(bin, `${name}.cmd`), '@exit /b 127\r\n')
      : writeFile(join(bin, name), '#!/bin/sh\nexit 127\n', { mode: 0o700 })));
    const systemRoot = process.env.SystemRoot;
    for (const key of Object.keys(process.env)) delete process.env[key];
    Object.assign(process.env, {
      HOME: dir, USERPROFILE: dir, TMPDIR: dir, FELAN_AGENT_DIR: agent,
      PI_CODING_AGENT_DIR: agent, PI_OFFLINE: '1', FELAN_DEPENDENCY_INSTALLS: 'deny', PATH: bin,
    });
    if (systemRoot) process.env.SystemRoot = systemRoot;
    globalThis.fetch = (input, init) => {
      const { protocol, hostname } = new URL(input instanceof Request ? input.url : input);
      if (protocol !== 'http:' || hostname !== '127.0.0.1') throw Error('Expected loopback HTTP');
      return fetch(input, { ...init, redirect: 'error' });
    };
    await run(dir);
  } finally {
    globalThis.fetch = fetch;
    await rm(dir, { recursive: true, force: true });
  }
}
