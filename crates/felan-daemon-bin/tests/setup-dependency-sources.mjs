import assert from 'node:assert/strict';
import { mkdtemp, mkdir, rm, writeFile } from 'node:fs/promises';
import { join } from 'node:path';
import { offlineEnvironment } from '../../../migration/tools/offline-environment.mjs';

const root = await mkdtemp('/tmp/felan-setup-sources-');
try {
  const dirs = { HOME: join(root, 'home'), FELAN_AGENT_DIR: join(root, 'agent'), TMPDIR: join(root, 'tmp') };
  await Promise.all(Object.values(dirs).map(path => mkdir(path)));
  Object.assign(process.env, dirs, offlineEnvironment(root));
  const { setupDependencies } = await import('../../../original/apps/felan/dist/providers/dependencies.js');
  const cli = join(root, 'claude');
  await writeFile(cli, '#!/bin/sh\n[ "$1" = --version ] || exit 1\nprintf "2.1.322 (Claude Code)\\n"\n', { mode: 0o700 });
  const checks = setupDependencies(async () => ({ extensionConfig: { 'claude-code': { pathToClaudeCodeExecutable: cli } } }));
  const versions = { 'agent-browser': 'agent-browser 0.37.1', 'markitdown': 'markitdown 0.1.7', 'rtk': 'rtk 0.45.0' };
  const cases = [
    ['agent-browser', 'path'], ['claude-code', 'path'], ['markitdown', 'managed'],
    ['markitdown', 'path'], ['rtk', 'managed'], ['rtk', 'path'],
  ];
  const records = [];
  for (const [id, source] of cases) {
    const check = checks.find(dep => dep.id === id).check;
    const runtime = {
      kind: 'daytona', cwd: root,
      storage: () => ({ root: dirs.FELAN_AGENT_DIR, mkdir: async () => {}, writeFile: async () => {},
        remove: async () => {}, readFile: async () => Buffer.from('Felan MarkItDown PDF probe') }),
      exec: async (cmd, args) => {
        assert(args.includes('--version') || args.includes('-o'));
        const path = cmd === id;
        const managed = cmd.startsWith(`${dirs.FELAN_AGENT_DIR}/${id === 'rtk' ? 'rtk-optimizer' : id}/`);
        const available = source === 'managed' ? managed : path;
        return { code: available ? 0 : 1, killed: false, stdout: available ? versions[id] : '', stderr: '' };
      },
    };
    const status = await check(runtime);
    assert(status.available && status.source === source, JSON.stringify({ id, source, status }));
    records.push({ id, source, status });
  }
  process.stdout.write(JSON.stringify(records, null, 2) + '\n');
} finally {
  await rm(root, { recursive: true, force: true });
}
