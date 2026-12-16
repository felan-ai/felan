import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { accessSync, constants, copyFileSync, existsSync, mkdirSync, readFileSync, readdirSync, realpathSync, rmSync, statSync, utimesSync, writeFileSync } from 'node:fs';
import { isAbsolute, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { StringDecoder } from 'node:string_decoder';
import { parseArgs } from 'node:util';
import { provider } from '../session-compare/provider.mjs';
import { attached, originalCases } from './catalog.mjs';
import { cli, fixture, killFixtureGroups, repo, reserve, root, sandbox, start, targetFor, tsDaemon } from './isolation.mjs';
import { buildTap, readTap } from './native-tap.mjs';
import { declareStreamingUsage, differences, normalize, rules } from './normalize.mjs';

const reference = fileURLToPath(new URL('../../cli-cases', import.meta.url));
const application = fileURLToPath(new URL('../../app-cases', import.meta.url));
const scenarios = fileURLToPath(new URL('../../session-cases', import.meta.url));
const options = {
  client: { type: 'string' }, 'client-cmd': { type: 'string' }, daemon: { type: 'string' },
  'daemon-cmd': { type: 'string' }, only: { type: 'string', multiple: true }, refresh: { type: 'boolean' },
};
const artifactNames = ['stdout', 'stderr', 'exit.json', 'client.jsonl', 'provider.jsonl'];
const json = value => JSON.stringify(value) + '\n';
const jsonl = rows => rows.map(json).join('');
const terminal = fileURLToPath(new URL('./terminal.py', import.meta.url));
const readIfPresent = file => existsSync(file) ? readFileSync(file, 'utf8') : '';

function command(path) {
  assert(isAbsolute(path), 'Executables must use absolute paths');
  const canonical = realpathSync(path);
  assert(statSync(canonical).isFile(), 'Expected an executable file');
  accessSync(canonical, constants.X_OK);
  return canonical;
}

function seedLegacy(i, location) {
  const text = readFileSync(join(scenarios, 'fixtures/insights-blue.jsonl'), 'utf8');
  const newline = text.indexOf('\n');
  const header = JSON.parse(text.slice(0, newline));
  assert.equal(header.cwd, '$cwd');
  const dir = location === 'custom' ? join(i.directory, 'other-sessions') : join(i.agent, 'sessions', `--${i.work.slice(1).replaceAll('/', '-')}--`);
  mkdirSync(dir, { recursive: true, mode: 0o700 });
  const file = join(dir, `${header.timestamp.replace(/[:.]/g, '-')}_${header.id}.jsonl`);
  writeFileSync(file, json({ ...header, cwd: i.work }).trimEnd() + text.slice(newline), { flag: 'wx', mode: 0o600 });
  utimesSync(file, new Date(header.timestamp), new Date(header.timestamp));
}

function seedSavings(i, day, projectKey) {
  const writerId = 'c892be1c-7393-4f82-a362-7ac743118014';
  const dir = join(i.agent, 'storage/agent/savings/v1/writers', writerId);
  mkdirSync(dir, { recursive: true, mode: 0o700 });
  const bucket = {
    projectKey, sessionId: 'insights-blue', producerId: 'fixture', category: 'other', operation: 'compare',
    basis: { kind: 'estimated-baseline', method: 'fixture' }, calls: 2,
    baseline: { priceSource: 'producer-reported', costUsd: 0.125 }, actual: { priceSource: 'producer-reported', costUsd: 0.03125 },
  };
  writeFileSync(join(dir, '1.json'), json({ version: 1, writerId, sequence: 1, updatedAt: '2022-01-03T03:04:08.000Z', buckets: [
    { day: '2022-01-03', ...bucket }, { day, ...bucket },
    { day, ...bucket, projectKey: 'other-project', sessionId: 'other-session' },
  ] }), { flag: 'wx', mode: 0o600 });
}

// macOS answers a signal to a process group with EPERM, not ESRCH, when every process left in it has exited and waits
// for its parent. Such a group is gone. A group that still has a running process and refuses the signal is an error.
function groupMembers(group) {
  const rows = execFileSync('/bin/ps', ['-axww', '-o', 'pgid=,pid=,ppid=,uid=,stat=,command='], { encoding: 'utf8', maxBuffer: 64 << 20 });
  return rows.split('\n').flatMap(row => {
    const match = /^\s*(\d+)\s+(\d+)\s+(\d+)\s+(\d+)\s+(\S+)\s*(.*)$/u.exec(row);
    return match && Number(match[1]) === group ? [{ pid: match[2], parent: match[3], uid: match[4], state: match[5], command: match[6].slice(0, 160) }] : [];
  });
}

function killGroup(group) {
  try { process.kill(-group, 'SIGKILL'); }
  catch (error) {
    if (error.code === 'ESRCH') return;
    const members = groupMembers(group);
    if (error.code === 'EPERM' && members.every(({ state }) => state.startsWith('Z'))) return;
    // Name what refused the signal, so a failure in a run log can be explained without reproducing it.
    error.message += `. Process group ${group}: ${JSON.stringify(members)}`;
    throw error;
  }
}

function fixtureProcesses(i) {
  const rows = execFileSync('/bin/ps', ['-axww', '-o', 'pid=,pgid=,stat=,command='], { encoding: 'utf8', maxBuffer: 64 << 20 });
  const pidFiles = new Set(readdirSync(join(i.path, 'pids')));
  return rows.split('\n').flatMap(row => {
    const match = /^\s*(\d+)\s+(\d+)\s+(\S+)\s+(.*)$/u.exec(row);
    if (!match) return [];
    const [, pid, group, state, cmd] = match;
    const traced = pidFiles.has(pid) && (cmd.includes(tsDaemon) || cmd.includes('daemon-wrapper.mjs'));
    return (cmd.includes(i.directory + ' ') || cmd.includes(`"${i.directory}"`) || traced) && !state.startsWith('Z')
      ? [{ pid: Number(pid), group: Number(group) }] : [];
  });
}

function cleanFixture(i, running) {
  killFixtureGroups(running, () => fixtureProcesses(i), killGroup);
  for (const dir of [i.path, i.directory, join(root, 'coordinator')]) rmSync(dir, { recursive: true, force: true });
}

function inputText(scenario) {
  return JSON.stringify({
    ...scenario,
    environment: {
      HOME: '@fixture@/home', FELAN_AGENT_DIR: '@runtime@/agent', PI_CODING_AGENT_DIR: '@runtime@/agent',
      TMPDIR: '@fixture@/tmp', XDG_CONFIG_HOME: '@fixture@/config', XDG_CACHE_HOME: '@fixture@/cache',
      XDG_DATA_HOME: '@fixture@/data', XDG_RUNTIME_DIR: '@fixture@/run', PATH: '@fixture@/bin:/usr/bin:/bin',
      SHELL: '/bin/sh', TZ: 'UTC', LANG: 'en_US.UTF-8', TERM: 'xterm-256color',
      PI_OFFLINE: '1', PI_SKIP_VERSION_CHECK: '1', FELAN_SKIP_VERSION_CHECK: '1', FELAN_DAEMON_FIXTURE_HOST_IO: '1',
      FELAN_DAEMON_COMMAND: '@fixture@/bin/fixture-daemon',
    },
  }, null, 2) + '\n';
}

let python;
function pythonCommand() {
  return python ??= join(execFileSync('/usr/bin/xcode-select', ['-p'], { encoding: 'utf8' }).trim(), 'usr/bin/python3');
}

function driveOutput(child, actions) {
  let pending = '', index = 0;
  if (!actions) return () => {};
  const decoder = new StringDecoder('utf8');
  child.stdout.on('data', chunk => {
    pending += decoder.write(chunk);
    for (let action = actions[index]; action; action = actions[index]) {
      const at = pending.indexOf(action.when);
      if (at < 0) {
        pending = pending.slice(-(action.when.length - 1));
        return;
      }
      pending = pending.slice(at + action.when.length);
      index++;
      if (action.send !== undefined) child.stdin.write(action.send);
      if (action.signal) child.kill(action.signal);
    }
    pending = '';
  });
  return () => assert.equal(index, actions.length, `Did not observe ${JSON.stringify(actions[index]?.when)}`);
}

let ordinal = 0;
let active;
async function runCase(scenario, client, daemon) {
  const i = fixture(++ordinal, daemon, scenario);
  const current = new Set();
  active = () => cleanFixture(i, current);
  const requests = [], started = Date.now();
  const day = new Date(started).toISOString().slice(0, 10);
  const projectKey = createHash('sha256').update(i.work).digest('hex');
  let model;
  try {
    const baseHost = join(scenarios, 'host.m1.json');
    if (scenario.prewalk) {
      const config = JSON.parse(readFileSync(baseHost, 'utf8'));
      config.extensions.push({ package: '@felan-ai/ext-prewalk' });
      writeFileSync(join(i.agent, 'host.json'), json(config), { flag: 'wx', mode: 0o600 });
    } else copyFileSync(baseHost, join(i.agent, 'host.json'), constants.COPYFILE_EXCL);
    writeFileSync(join(i.work, 'fixture.txt'), 'A violet bicycle.\n', { flag: 'wx', mode: 0o600 });
    writeFileSync(join(i.agent, 'auth.json'), '{}\n', { flag: 'wx', mode: 0o600 });
    if (scenario.legacy) seedLegacy(i, scenario.legacy);
    if (scenario.extension) writeFileSync(join(i.work, 'fixture-extension.mjs'), 'export default function fixtureExtension() {}\n', { flag: 'wx', mode: 0o600 });
    if (scenario.savings) seedSavings(i, day, projectKey);
    const needsProvider = !scenario.noModels && scenario.steps.some(({ args }) => args[0] === 'daemon' || args.includes('--mode'));
    if (needsProvider) model = await provider(i, scenario.provider ?? [], requests, 'm1', [], scenario.model);
    const port = model ? Number(new URL(JSON.parse(readFileSync(join(i.agent, 'models.json'), 'utf8')).providers.m1.baseUrl).port) : undefined;
    const profile = sandbox(i, port);
    const outputs = [];
    const wire = join(i.path, 'wire.jsonl');
    for (const step of scenario.steps) {
      const args = step.args.map(arg => arg.replaceAll('@runtime@', i.directory).replaceAll('@agent@', i.agent));
      const command = [client ?? process.execPath, ...(client ? [] : [cli]), ...args];
      const argv = step.terminal ? [pythonCommand(), '-I', '-B', terminal, ...command] : command;
      const { child, done } = start(i, profile, argv[0], argv.slice(1), step.stdin ?? null, step.terminal);
      const verifyOutput = driveOutput(child, step.terminalActions);
      current.add(child);
      const deadline = AbortSignal.timeout(20_000);
      const result = await Promise.race([
        done,
        new Promise((_, reject) => deadline.addEventListener('abort', () => reject(new Error('CLI did not exit within 20 seconds')), { once: true })),
        ...(step.signal ? [model.waitForRequests(requests.length + 1).then(() => {
          assert(child.kill(step.signal), `Could not signal the CLI with ${step.signal}`);
          return done;
        })] : []),
      ]);
      current.delete(child);
      verifyOutput();
      const wireText = daemon ? readTap(join(i.path, 'wire.bin')) : readIfPresent(wire);
      if (!daemon && wireText) writeFileSync(wire, '');
      const pids = readdirSync(join(i.path, 'pids'));
      const context = { path: i.path, directory: i.directory, repo, port, namespaceId: targetFor(i.directory).namespaceId, started, pids,
        ...(scenario.savings ? { day, projectKey } : {}) };
      const { code, signal, stdout, stderr } = result;
      assert(!stderr.startsWith('sandbox-exec:') && !stderr.includes('Unknown fixture build:'), stderr);
      outputs.push({
        // A TUI writes escape sequences whose count depends on render timing. The tmux comparison checks its screens.
        'stdout': step.terminal ? 'terminal output is compared by migration/tools/tui-compare\n' : normalize(stdout, 'stdout', context),
        'stderr': normalize(stderr, 'stderr', context),
        'exit.json': json({ code, signal }),
        'client.jsonl': normalize(wireText, 'client.jsonl', context),
      });
    }
    try { model?.verify(); }
    catch (error) {
      const diagnostics = [join(i.directory, 'runtime/stderr.log'), join(i.path, 'daemon.stderr')].map(readIfPresent).join('\n').slice(-1500);
      const summary = outputs.map(out => `${out['exit.json'].trim()}: ${out.stderr.trim().slice(-300) || out.stdout.slice(0, 120)}`).join('\n');
      throw new Error(`${error.message}\n${summary}\n${diagnostics}`.trimEnd());
    }
    return {
      ...Object.assign({}, ...outputs.map((output, index) => outputs.length === 1 ? output :
        Object.fromEntries(Object.entries(output).map(([name, value]) => [`${index + 1}-${name}`, value])))),
      'provider.jsonl': normalize(jsonl(requests), 'provider.jsonl', { path: i.path, directory: i.directory, repo, port }),
    };
  } finally {
    model?.close();
    active();
    active = undefined;
  }
}

function readReference(name, scenario) {
  const directory = join(reference, name);
  const seen = readdirSync(directory).sort();
  const names = scenario.steps.length === 1 ? artifactNames : [
    ...scenario.steps.flatMap((_, index) => artifactNames.filter(name => name !== 'provider.jsonl').map(name => `${index + 1}-${name}`)), 'provider.jsonl',
  ];
  assert.deepEqual(seen, ['input.json', ...names].sort(), `Artifact inventory changed: ${name}`);
  return Object.fromEntries(seen.map(file => [file, readFileSync(join(directory, file), 'utf8')]));
}

function applicationRecording(name, artifacts) {
  assert.equal(artifacts['client.jsonl'], '', 'Application cases cannot record daemon frames');
  assert.equal(artifacts['provider.jsonl'], '', 'Application cases cannot record provider requests');
  const { code, signal } = JSON.parse(artifacts['exit.json']);
  assert(signal === null && Number.isInteger(code), 'Application cases need a numeric exit code');
  const path = join(application, `${name}.toml`);
  return [application, {
    [`${name}.toml`]: readFileSync(path, 'utf8').replace(/^status\.code = \d+$/m, `status.code = ${code}`),
    [`${name}.stdout`]: artifacts.stdout,
    [`${name}.stderr`]: artifacts.stderr.replaceAll('<fixture>/rt', '/tmp/[..]/run'),
  }];
}

// A case is skipped only when it cannot say anything about the pair under test. Every skip is printed.
function skipReason(name, scenario, client, daemon) {
  if (daemon && (scenario.blocked || scenario.mismatch)) {
    return 'It needs a daemon state that the fixture can only inject into the TypeScript daemon.';
  }
  if (daemon && scenario.extension) {
    return 'It starts a session with a JavaScript extension, which a native daemon does not load (I-002).';
  }
  if (client && name === 'update-linked-install') {
    return 'A native binary is not a package linked from a checkout, so it names none (I-044).';
  }
  if (client && name === 'config-resumed-session') {
    return 'It records a defect of the TypeScript client, which exits with code 13 before it sends the prompt (I-027).';
  }
  return undefined;
}

async function main() {
  assert.equal(process.versions.node.split('.')[0], '22', 'Use Node 22');
  assert.equal(process.platform, 'darwin', 'The CLI comparison requires the macOS filesystem and network sandbox');
  accessSync(cli, constants.R_OK);
  accessSync(tsDaemon, constants.R_OK);
  const [mode, ...rest] = process.argv.slice(2);
  const { values } = parseArgs({ args: rest, options });
  assert(['record', 'compare'].includes(mode), 'Usage: node migration/tools/cli-compare/run.mjs record [--refresh] | compare --client ts | compare --client-cmd /path/to/felan [--daemon ts | --daemon-cmd /path/to/felan-daemon]');
  assert(!values.client || values.client === 'ts', '--client only accepts ts');
  assert(!values.daemon || values.daemon === 'ts', '--daemon only accepts ts');
  assert(!(values.daemon && values['daemon-cmd']), 'Select one daemon');
  assert(!(values.client && values['client-cmd']), 'Select one client');
  if (mode === 'record') assert(!values.client && !values.daemon && !values['client-cmd'] && !values['daemon-cmd'], 'Record only uses TypeScript');
  else {
    assert(!values.refresh, '--refresh only applies to record');
    assert(values.client || values['client-cmd'], 'Select a client');
  }
  const client = values['client-cmd'] && command(values['client-cmd']);
  const daemon = values['daemon-cmd'] && command(values['daemon-cmd']);
  const selected = [...originalCases(), ...Object.entries(attached)].filter(([name]) => !values.only || values.only.includes(name));
  assert(selected.length && (!values.only || new Set(values.only).size === selected.length), 'Unknown or duplicate case name');
  const release = reserve();
  const stop = signal => {
    try { active?.(); } finally { release(); }
    process.exit(signal === 'SIGINT' ? 130 : 143);
  };
  process.on('SIGINT', stop); process.on('SIGTERM', stop);
  console.log('Normalization rules:');
  for (const [name, reason] of Object.entries(rules)) console.log(`  ${name}: ${reason}`);
  const recordings = [];
  const declared = new Set();
  let matching = 0, skipped = 0;
  try {
    if (daemon) buildTap(root);
    for (const [name, scenario, original] of selected) {
      const reason = skipReason(name, scenario, client, daemon);
      if (reason) {
        console.log(`${name}: skipped. ${reason}`);
        skipped++;
        continue;
      }
      try {
        const actual = await runCase(scenario, client, daemon);
        const directory = join(reference, name);
        const input = original ? {} : { 'input.json': inputText(scenario) };
        const expected = original ?? (mode === 'compare' || existsSync(directory) ? readReference(name, scenario) : undefined);
        const withInput = { ...actual, ...input };
        if (mode === 'record') {
          const repeat = differences(actual, await runCase(scenario, client, daemon));
          if (repeat.length) {
            console.error(`${name}: TypeScript runs disagreed`);
            for (const line of repeat) console.error(`  ${line}`);
            continue;
          }
        }
        const observed = !expected ? [] : values.refresh ? differences(original ? {} : { 'input.json': expected['input.json'] }, input)
          : daemon ? differences(declareStreamingUsage(expected, declared), declareStreamingUsage(withInput, declared))
          : differences(expected, withInput);
        if (observed.length) {
          console.error(`${name}: ${values.refresh ? 'input changed' : 'mismatch'}`);
          for (const line of observed) console.error(`  ${line}`);
          continue;
        }
        if (mode === 'record' && (values.refresh || !expected)) {
          recordings.push(original ? applicationRecording(name, actual) : [directory, expected ? actual : withInput]);
        }
        matching++;
      } catch (error) {
        console.error(`${name}: ${error.message}`);
      }
    }
    if (mode === 'record' && (values.refresh || matching === selected.length)) {
      for (const [directory, artifacts] of recordings) {
        mkdirSync(directory, { recursive: true });
        for (const [file, content] of Object.entries(artifacts)) {
          writeFileSync(join(directory, file), content, { flag: values.refresh ? 'w' : 'wx' });
        }
      }
    }
    if (declared.has('streaming-usage')) console.log('declared difference applied: streaming-usage: usage on a streamed delta in JSON mode output (ADR-022, I-001).');
    const run = selected.length - skipped;
    console.log(`${matching}/${run} cases matched${skipped ? `, ${skipped} skipped` : ''}${mode === 'record' ? `; ${values.refresh || matching === run ? recordings.length : 0} cases recorded` : ''}.`);
    return Number(matching !== run);
  } finally {
    process.off('SIGINT', stop); process.off('SIGTERM', stop);
    release();
  }
}

try { process.exitCode = await main(); }
catch (error) { console.error(error.message); process.exitCode = 1; }
