import assert from 'node:assert/strict';
import { mkdtemp, mkdir, readFile, rm, writeFile } from 'node:fs/promises';
import { join } from 'node:path';
import extension from '../../../original/packages/ext-claude-code/dist/index.js';

const dir = await mkdtemp('/tmp/cc-activation-');
try {
  const fixture = join(dir, 'fake-claude.mjs');
  const agentDir = join(dir, 'agent');
  await mkdir(agentDir);
  process.env.HOME = dir;
  process.env.TMPDIR = dir;
  process.env.FELAN_AGENT_DIR = agentDir;
  process.env.FELAN_DEPENDENCY_INSTALLS = 'deny';
  process.env.PATH = dir;
  for (const name of ['claude', 'agy']) await writeFile(join(dir, name), '#!/bin/sh\nexit 127\n', { mode: 0o700 });
  await writeFile(fixture, await readFile(new URL('./fake-claude.mjs', import.meta.url)));
  const records = [];
  for (const input of [
    { name: 'missing', path: 'absent' },
    { name: 'signed-out', path: 'selected', mode: 'signed-out' },
    { name: 'retry-signed-in', path: 'selected' },
    { name: 'cache-hit', path: 'selected', mode: 'signed-out' },
    { name: 'cache-miss-version', path: 'selected', mode: 'signed-out', version: '2.1.333' },
    { name: 'retry-new-version', path: 'selected', version: '2.1.333' },
    { name: 'cache-miss-path', path: 'other', mode: 'signed-out', version: '2.1.333' },
    { name: 'incompatible-options', path: 'other', reject: '--verbose' },
    { name: 'remote-workspace', path: 'selected', kind: 'docker' },
  ]) {
    const { name, kind = 'host', mode = '', reject = '', version = '2.1.332' } = input;
    const log = join(dir, `${name}.jsonl`);
    const executable = input.path && join(dir, input.path);
    const sh = v => "'" + v.replaceAll("'", "'\\''") + "'";
    if (executable && name !== 'missing') await writeFile(executable, `#!/bin/sh\nFAKE_CLAUDE_RECORD=${sh(log)} FAKE_CLAUDE_MODE=${sh(mode)} FAKE_CLAUDE_REJECT_FLAG=${sh(reject)} FAKE_CLAUDE_VERSION=${sh(version)} exec ${sh(process.execPath)} ${sh(fixture)} "$@"\n`, { mode: 0o700 });
    const hooks = [], providers = [], mkdirs = [], logs = [], notifications = [];
    let command;
    const logger = Object.fromEntries(['warn', 'debug', 'error'].map(level => [level, (_, message) => logs.push({ level, message })]));
    await extension({
      config: executable ? { pathToClaudeCodeExecutable: executable } : {},
      runtime: { kind, logger, storage(scope) {
        assert.equal(scope, 'agent');
        return { root: agentDir, async mkdir(path, options) { mkdirs.push({ path, recursive: options.recursive }); } };
      } },
      agentDir, registerCommand(name, value) { assert.equal(name, 'claude-code'); command = value; },
      on(name) { hooks.push(name); },
      registerProvider(name, value) { providers.push({ name, models: value.models.map(m => m.id) }); },
      ui: { notify(row) { notifications.push({ ...row, text: row.text.replaceAll(dir, '$fixture') }); } },
    });
    await command.handler('status');
    const fixtureRows = (await readFile(log, 'utf8').catch(error => { if (error.code !== 'ENOENT') throw error; return ''; }))
      .split('\n').filter(Boolean).map(line => JSON.parse(line));
    records.push({ input, hooks, providers, mkdirs, logs, notifications,
      probes: fixtureRows.filter(row => row.args?.includes('--print')).length });
  }
  const target = new URL('./cli-activation.json', import.meta.url);
  const data = JSON.stringify(records, null, 2) + '\n';
  if (process.argv.includes('--write')) await writeFile(target, data);
  else assert.equal(data, await readFile(target, 'utf8'));
  console.log(`${records.length} CLI activation cases`);
} finally {
  await rm(dir, { recursive: true, force: true });
}
