import { mkdir, mkdtemp, realpath, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { HostAgentRuntime, type AgentRuntime } from '@felan-ai/agent-core';
import { expect, it } from 'vitest';
import { folderFingerprint } from '../src/workspace/paths.js';

it('sees a HEAD change even when .git sorts after the fingerprint entry budget', async () => {
  const root = await realpath(await mkdtemp(join(tmpdir(), 'wk-fingerprint-')));
  try {
    for (let offset = 0; offset < 2_000; offset += 64) {
      await Promise.all(Array.from({ length: Math.min(64, 2_000 - offset) }, (_, index) => writeFile(join(root, `file-${offset + index}`), 'unchanged')));
    }
    await mkdir(join(root, '.git'));
    await writeFile(join(root, '.git', 'HEAD'), 'ref: refs/heads/main\n');
    const host = new HostAgentRuntime(root, { agentStorageRoot: root, sessionStorageRoot: root, pathAccess: 'host' });
    const exec: AgentRuntime['exec'] = (_command, args, options) => {
      const [mode, program, ...rest] = args;
      const orderedDirectory = `(() => {
        const fs = require('node:fs');
        fs.opendirSync = path => {
          const entries = fs.readdirSync(path, { withFileTypes: true });
          const git = entries.findIndex(entry => entry.name === '.git');
          if (git >= 0) entries.push(...entries.splice(git, 1));
          return { readSync: () => entries.shift(), closeSync() {} };
        };
      })();`;
      return host.exec(process.execPath, [mode!, orderedDirectory + program, ...rest], options);
    };
    const runtime = { kind: 'docker', cwd: root, exec } as AgentRuntime;
    const target = { runtime, folder: root };
    const before = await folderFingerprint(target);
    await writeFile(join(root, '.git', 'HEAD'), 'ref: refs/heads/another-branch\n');
    expect(await folderFingerprint(target)).not.toBe(before);
  } finally { await rm(root, { recursive: true, force: true }); }
});
