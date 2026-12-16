import assert from 'node:assert/strict';
import { mkdtemp, mkdir, readFile, writeFile, rm } from 'node:fs/promises';
import { join } from 'node:path';
import { registerClaudeCodeCommand } from '../../../original/packages/ext-claude-code/dist/command.js';
import { inspectHostClaudeCodeCli } from '../../../original/packages/ext-claude-code/dist/cli/detect.js';

const dir = await mkdtemp('/tmp/cc-detect-');
try {
  const env = { HOME: dir, TMPDIR: dir, FELAN_AGENT_DIR: dir, FELAN_DEPENDENCY_INSTALLS: 'deny', PATH: 'relative' };
  const probes = [];
  for (const [name, version, mode, configured] of [
    ['missing'],
    ['too-old', '2.1.321 (Claude Code)', 0o700],
    ['bad-path', '2.1.322 (Claude Code)', 0o600, '$fixture/claude'],
    ['relative-configured-path', '2.1.322 (Claude Code)', 0o700, 'claude'],
    ['bad-version', 'claude 2.1.322', 0o700],
    ['configured', '3.0.0 (Claude Code)', 0o700, '$fixture/selected'],
    ['floor', '2.1.322 (Claude Code)', 0o700],
    ['too-much-output', '2.1.322 (Claude Code)', 0o700],
    ['too-much-stderr', '2.1.322 (Claude Code)', 0o700],
    ['timeout', '2.1.322 (Claude Code)', 0o700],
  ]) {
    const fixture = join(dir, name);
    await mkdir(fixture);
    const script = name === "timeout" ? "#!/bin/sh\nexec /bin/sleep 8\n" : version && `#!/bin/sh\n[ "$1" = --version ] || exit 1\nprintf '%s\\n' '${version}'\n`
      + (name === 'too-much-stderr' ? "printf '%8193s' x >&2\n" : name === 'too-much-output' ? "printf '%8193s' x\n" : '');
    if (script) await writeFile(join(fixture, name === 'configured' ? 'selected' : 'claude'), script, { mode });
    const result = await inspectHostClaudeCodeCli(configured?.replace('$fixture', fixture), { ...env, PATH: `relative:${fixture}` });
    if (result.available) result.path = result.path.replace(fixture, '$fixture');
    probes.push({ name, script, mode, configured, result });
  }
  const commands = [];
  for (const [name, state, settings] of [
    ['unavailable', { reason: probes[0].result.reason }, {}],
    ['unsigned', { cli: probes[5].result, registered: false, modelsListed: false }, {}],
    ['registered', { cli: probes[6].result, registered: true, modelsListed: true }, { plan: 'max', longContextExtraUsage: true, forceTwoHundredK: ['opus'] }],
  ]) {
    const replies = [];
    const pi = {
      registerCommand(_, command) { this.command = command; },
      ui: { notify(notification) { replies.push(notification); } },
    };
    registerClaudeCodeCommand(pi, settings, () => state);
    const args = ['', '  STATUS ', 'install', 'status extra'];
    for (const arg of args) await pi.command.handler(arg);
    const prefixes = ['', ' ST', 'ins', 'status '];
    commands.push({ name, state, settings, description: pi.command.description, args, replies, prefixes,
      completions: prefixes.map(prefix => pi.command.getArgumentCompletions(prefix)) });
  }
  const path = new URL('./detection.json', import.meta.url);
  const recording = JSON.stringify({ probes, commands }, null, 2) + '\n';
  if (process.argv.includes('--write')) await writeFile(path, recording);
  else assert.equal(recording, await readFile(path, 'utf8'));
  console.log(`${probes.length} detection cases and ${commands.length} command cases`);
} finally {
  await rm(dir, { recursive: true, force: true });
}
