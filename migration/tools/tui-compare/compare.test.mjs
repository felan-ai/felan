import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import test from 'node:test';
import { mkdtempSync, realpathSync, rmSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { checkpointDifferences, compare, normalize } from './normalize.mjs';
import { clientLaunch, hostConfig, roots, rustClientPath, tmp } from './fixture.mjs';
import { tuiFixtureNames } from '../compare-slot.mjs';
import { initialArguments, launchReady, validate } from './validate.mjs';
import catalog, { scenariosForHost } from './scenarios/catalog.mjs';

test('loaded tmux scenarios use fixed history dates and completed-menu markers', () => {
  const scenarios = scenariosForHost('packaged');
  const history = scenarios.find(({ id }) => id === 'k4-prompt-history');
  assert.equal(history.legacy.transcript, 'session-tree-leaves');
  assert.equal(history.provider, undefined);
  const menu = scenarios.find(({ id }) => id === 'v13-at-files');
  const checkpoint = menu.steps.findIndex(step => step.checkpoint === 'at-menu');
  const marker = menu.steps.findIndex(step => step.wait?.text === `\n @ \n${'─'.repeat(120)}\n`);
  assert(marker > 0);
  assert(checkpoint > marker);
  const rtk = scenarios.find(({ id }) => id === 'm3-rtk-show');
  assert.equal(rtk.steps.find(step => step.wait?.text === '\n rtk 0.40.0').wait.timeoutMs, 30000);
  assert(rtk.steps.findIndex(step => step.prompt === '/rtk verify') < rtk.steps.findIndex(step => step.prompt === '/rtk show'));
});
import k4 from './scenarios/k4.mjs';
import k6 from './scenarios/k6.mjs';
import m3 from './scenarios/m3.mjs';

const a = { root: '/tmp/fixture-a', port: '55555', sessionId: '01234567-aaaa-7000-8000-0123456789ab' };
const b = { root: '/tmp/fixture-b', port: '55556', sessionId: '89abcdef-bbbb-7000-8000-0123456789ab' };
const match = (left, right) => compare(left, right, a, b).match;

test('Ultra declaration is limited to its checkpoints and the Rust client on the Rust daemon', () => {
  const scenario = m3.find(scenario => scenario.id === 'm3-login-nav');
  const declaration = scenario.declaredDifferences;
  assert.equal(declaration[0].name, 'ultra-setup-provider');
  assert.match(declaration[0].reason, /I-041/);
  assert.match(declaration[0].reason, /ADR-049/);
  for (const kind of ['m1', 'k4', 'packaged']) {
    assert.equal(scenariosForHost(kind).filter(item => item.id === scenario.id).length, 1);
  }
  for (const checkpoint of ['providers', 'provider-selection']) {
    assert.deepEqual(checkpointDifferences(scenario, checkpoint, ['ts', 'rust'], ['ts', 'rust']), declaration);
    assert.deepEqual(checkpointDifferences(scenario, checkpoint, ['ts', 'ts'], ['ts', 'rust']), []);
    assert.deepEqual(checkpointDifferences(scenario, checkpoint, ['ts', 'rust'], ['ts', 'ts']), []);
  }
  for (const checkpoint of ['methods', 'radius-provider', 'filtered', 'back', 'cancelled']) {
    assert.deepEqual(checkpointDifferences(scenario, checkpoint, ['ts', 'rust'], ['ts', 'rust']), []);
  }
});

test('Ultra rule preserves viewport rows, bottom alignment, counters and colors', () => {
  const declaredDifferences = m3.find(scenario => scenario.id === 'm3-login-nav').declaredDifferences;
  const labels = ['Anthropic', 'GitHub Copilot', 'Google AI Ultra plan', 'Kimi For Coding', 'Meta', 'OpenAI', 'OpenAI Codex', 'OpenRouter', 'Radius'];
  const screen = (ultra, selected = 1, visible = 8) => {
    const rows = labels.filter(label => ultra || label !== 'Google AI Ultra plan').slice(0, visible)
      .map((label, index) => `\x1b[${index + 1 === selected ? '32' : '37'}m${index + 1 === selected ? '→ ' : '  '}${label} • not configured\x1b[39m`);
    const dialog = ['─'.repeat(120), '', ' Select provider to configure:', '', '>  ', ...rows,
      `\x1b[90m  (${selected}/${ultra ? 10 : 9})\x1b[39m`, ' ↑↓ navigate · enter select · escape/ctrl+c cancel', '─'.repeat(120), ' footer'];
    return [' Header', ...Array(40 - dialog.length - 1).fill(''), ...dialog].join('\n');
  };
  const declared = (left, right) => compare(left, right, a, b, { declaredDifferences });
  for (const selected of [1, 2]) {
    const left = screen(true, selected), right = screen(false, selected);
    assert(!match(left, right));
    assert.deepEqual(declared(left, right), { match: true, declaredDifferences });
    assert(!declared(left, right.replace('Kimi For Coding', 'Changed provider')).match);
    assert.equal(declared(left, right.replace('\x1b[37m  Kimi', '\x1b[31m  Kimi')).kind, 'sgr');
    assert(!declared(left, right.replace('  Radius', '  Another provider')).match);
    assert(!declared(left, right.replace('\x1b[37m  Radius', '\x1b[31m  Radius')).match);
    assert(!declared(left, right.replace(`(${selected}/9)`, `(${selected}/8)`)).match);
    assert(!declared(left, right.replace(' footer', ' changed footer')).match);
    assert(!declared(left, right.replace(' Header', ' Changed header')).match);
    assert(!declared(left.replace('Google AI Ultra plan', 'Other provider'), right).match);
    assert(!declared(left.replace('\x1b[37m  Google', '\x1b[31m  Google'), right).match);
    assert(!declared(left.replace('Select provider to configure:', 'Other list:'), right).match);
    assert(!declared(left, screen(false, selected === 1 ? 2 : 1)).match);
    assert(declared(screen(true, selected, 7), screen(false, selected, 6)).match);
  }
  for (const frame of [screen(true), screen(false)]) {
    assert(match(frame, frame));
    assert.equal(declared(frame, frame).kind, 'declared-difference');
    assert.equal(declared(frame, frame).right, 'declared difference did not apply');
  }
  assert(!declared(screen(false), screen(true)).match);
  assert(!compare(screen(true), screen(false), a, b, { declaredDifferences: [{ name: 'unknown', reason: 'Unknown rule' }] }).match);
});

test('working indicator rule compares all six frames without masking status, colors or other rows', () => {
  const frames = ['⠐◉ ', '⠈◉ ', ' ◉⠁', ' ◉⠂', ' ◉⠄', '⠠◉ '];
  const screen = (frame, label = 'Working', color = '36', body = 'Request accepted') =>
    `${body}\n \x1b[${color}m${frame}\x1b[0m \x1b[2m${label}\x1b[0m\n${'─'.repeat(120)}\n draft`;
  const compareWorking = (left, right) => compare(left, right, a, b, { workingIndicatorFrame: true });
  for (const left of frames) for (const right of frames) {
    assert(compareWorking(screen(left), screen(right)).match, `${left} vs ${right}`);
  }
  assert(!match(screen(frames[0]), screen(frames[1])));
  assert(!compareWorking(screen(frames[0]), screen(frames[1], 'Thinking')).match);
  assert(!compareWorking(screen(frames[0]), screen(frames[1], 'Working ')).match);
  assert.equal(compareWorking(screen(frames[0]), screen(frames[1], 'Working', '31')).kind, 'sgr');
  assert(!compareWorking(screen(frames[0]), screen(frames[1], 'Working', '36', 'Request lost')).match);
  assert(!compareWorking(screen(frames[0]), screen('⠋◉ ')).match);
  assert(!compareWorking(` ${frames[0]} Working\nbody`, ` ${frames[1]} Working\nbody`).match);
  assert(!compareWorking(screen(frames[0], 'Working', '36', ` ${frames[0]} Working`),
    screen(frames[1], 'Working', '36', ` ${frames[1]} Working`)).match);
  const enabled = scenariosForHost('packaged').filter(scenario => scenario.workingIndicatorFrame);
  assert.deepEqual(enabled.map(scenario => scenario.id), ['mermaid', 'v13-ask-user-overlay']);
});

test('clipboard helper resolves the installed original without rewriting recordings', () => {
  const root = mkdtempSync(join(tmp, 'felan-clipboard-check-'));
  try {
    const text = 'café 🐈\nnext line';
    const result = spawnSync(process.execPath, [fileURLToPath(new URL('./scenarios/v12a.mjs', import.meta.url)),
      '--record-one', 'linux', 'Linux version fixture'], {
      env: { HOME: root, TMPDIR: root, PATH: root, FELAN_COMPARE_SLOT: process.env.FELAN_COMPARE_SLOT ?? '' },
      input: text, encoding: 'utf8', timeout: 8000,
    });
    assert.ifError(result.error);
    assert.equal(result.status, 0, result.stderr);
    assert.equal(result.stderr, '');
    assert.equal(result.stdout, `\x1b]52;c;${Buffer.from(text).toString('base64')}\x07`);
  } finally { rmSync(root, { recursive: true }); }
});

test('fixture roots and process seeds use only the selected comparison slot', () => {
  assert.deepEqual(roots, tuiFixtureNames().map(name => join(tmp, name)));
  for (const [slot, names] of [['', ['a', 'b']], ['4', ['i', 'j']], ['9', ['s', 't']]]) {
    const fixture = new URL('./fixture.mjs', import.meta.url).href;
    const scenarios = new URL('./scenarios/v12b.mjs', import.meta.url).href;
    const source = `
      import assert from 'node:assert/strict';
      import { roots, tmp } from ${JSON.stringify(fixture)};
      import { original } from ${JSON.stringify(scenarios)};
      import { join } from 'node:path';
      const names = ${JSON.stringify(names.map(name => `felan-tui-compare-${name}`))};
      assert.deepEqual(roots, names.map(name => join(tmp, name)));
      const seed = original.find(s => s.id === 'v12b-process-navigation').files['seed-processes.mjs'];
      assert(seed.includes(JSON.stringify(names)));
    `;
    const result = spawnSync(process.execPath, ['--input-type=module', '--eval', source], {
      env: { ...process.env, FELAN_COMPARE_SLOT: slot }, encoding: 'utf8', timeout: 8000,
    });
    assert.equal(result.status, 0, result.stderr);
  }
});

test('--list selects each host catalog without writes, fixture roots or child processes', () => {
  const run = new URL('./run.mjs', import.meta.url);
  const list = args => {
    const source = `
      import fs from 'node:fs';
      import childProcess from 'node:child_process';
      import { syncBuiltinESMExports } from 'node:module';
      for (const key of ['mkdirSync', 'mkdtempSync', 'writeFileSync', 'appendFileSync']) {
        fs[key] = () => { throw Error('Unexpected filesystem write: ' + key); };
      }
      for (const key of ['execFile', 'spawn', 'exec', 'spawnSync', 'execFileSync']) {
        childProcess[key] = () => { throw Error('Unexpected child process: ' + key); };
      }
      syncBuiltinESMExports();
      process.argv = [process.execPath, '--list', '--clients', 'ts,rust', ...${JSON.stringify(args)}];
      await import(${JSON.stringify(run.href)});
    `;
    return spawnSync(process.execPath, ['--input-type=module', '--eval', source], {
      env: { ...process.env, FELAN_TUI_RUST_CLIENT: '/missing-client', FELAN_TUI_RUST_DAEMON: '/missing-daemon' },
      encoding: 'utf8', timeout: 8000,
    });
  };
  for (const [kind, host] of [['m1'], ['k4', '../../session-cases/tui/host.k4.json'], ['packaged', '../../../original/apps/felan/src/host.json']]) {
    const args = host ? ['--host-config', fileURLToPath(new URL(host, import.meta.url))] : [];
    const expected = scenariosForHost(kind).map(scenario => scenario.id);
    const all = list(args);
    assert.equal(all.status, 0, all.stderr);
    assert.equal(all.stdout, expected.join('\n') + '\n');
    const selected = list([...args, '--scenario', expected.at(-1), '--scenario', expected[0]]);
    assert.equal(selected.status, 0, selected.stderr);
    assert.equal(selected.stdout, [expected[0], expected.at(-1)].join('\n') + '\n');
  }
  const unknown = list(['--scenario', 'unknown-scenario']);
  assert.equal(unknown.status, 1);
  assert.equal(unknown.stdout, '');
  assert.match(unknown.stderr, /Unknown scenario: unknown-scenario/);
});

test('only side b can select Rust and its client executable must be explicit', () => {
  assert.equal(rustClientPath('ts,ts', 'unused'), undefined);
  for (const clients of ['rust,ts', 'rust,rust', 'ts', 'ts,js', 'ts,ts,ts']) {
    assert.throws(() => rustClientPath(clients), /Expected --clients ts,ts or ts,rust/);
  }
  for (const path of [undefined, './felan']) {
    assert.throws(() => rustClientPath('ts,rust', path), /Set FELAN_TUI_RUST_CLIENT to an absolute executable path/);
  }
  assert.throws(() => rustClientPath('ts,rust', tmp), /Not a client executable/);
  const standIn = fileURLToPath(new URL('./client/stand-in.sh', import.meta.url));
  assert.equal(rustClientPath('ts,rust', standIn), realpathSync(standIn));
});

test('TypeScript client launch keeps the existing daemon loader rules', () => {
  const build = { directory: '/tmp/build', node: '/tmp/build/node', cli: '/tmp/build/cli.js' };
  assert.deepEqual(clientLaunch(build, 'ts'), { argv: [build.node, build.cli], env: {} });
  assert.deepEqual(clientLaunch(build, 'rust', '/bin/sh'), {
    argv: [build.node, build.cli], env: {
      NODE_OPTIONS: '--import=/tmp/build/rust-daemon/register.mjs', FELAN_TUI_RUST_DAEMON: realpathSync('/bin/sh'),
    },
  });
});

test('Rust client launch receives one executable per daemon without a Node loader', () => {
  const build = { rustClient: '/tmp/build/client/felan', tsDaemon: '/tmp/build/client/ts-daemon.mjs' };
  for (const [daemon, command] of [['ts', build.tsDaemon], ['rust', realpathSync('/bin/sh')]]) {
    assert.deepEqual(clientLaunch(build, daemon, '/bin/sh', 'rust'), {
      argv: [build.rustClient], env: { FELAN_DAEMON_COMMAND: command },
    });
  }
});

test('a Rust client that starts its own daemon gets no daemon command', () => {
  const build = { rustClient: '/tmp/build/client/felan', tsDaemon: '/tmp/build/client/ts-daemon.mjs' };
  assert.deepEqual(clientLaunch(build, 'rust', 'self', 'rust'), { argv: [build.rustClient], env: {} });
  assert.throws(() => clientLaunch(build, 'rust', 'self', 'ts'), /Only the Rust client/);
  assert.equal(clientLaunch(build, 'ts', 'self', 'rust').env.FELAN_DAEMON_COMMAND, build.tsDaemon);
});

test('only the fixture path, selected session, provider port and measured tool duration change', () => {
  const frame = side => `${side.root}/rt ${side.sessionId} http://127.0.0.1:${side.port}/v1`;
  assert(match(frame(a), frame(b)));
  assert(match(' ✓ Read 1 file · 9ms', ' ✓ Read 1 file · 105ms'));
  assert(!match(' ✓ Read 1 file · 9ms', ' ✓ Read 1 file'));
  assert(!match(' ✓ Read 1 file · 9ms', ' ✓ Read 2 files · 9ms'));
  assert(match(' ✓ Completed 1 web action · 39ms', ' ✓ Completed 1 web action · 11ms'));
  assert(!match(' ✓ Completed 1 web action · 39ms', ' ✓ Completed 2 web actions · 39ms'));
  for (const value of ['T-CAFE00', '6 minutes', 'deadline: 12ms', 'v0.41.1', '16 tokens', '$3.00', '13:00', 'http://127.0.0.1:8080/v1', b.sessionId]) {
    assert.equal(normalize(value, a), value);
  }
});
test('task and process IDs preserve references, counts and completion state', () => {
  assert(match('▶ ○ T-CAFE00 [P2] Write\nT-CAFE00', '▶ ○ T-CAFE42 [P2] Write\nT-CAFE42'));
  assert(!match('▶ ○ T-CAFE00 [P2] Write\nT-CAFE00', '▶ ○ T-CAFE42 [P2] Write\nT-123456'));
  const frame = (timestamp, id, short, status) => `✓ Background process completed · ${short} · $ echo violet\n▶ bash-${timestamp}-${id}  ${status}  echo violet`;
  const left = frame('20261201123456', 'aafe00', 'aafe00', 'completed');
  assert(match(left, frame('20261202235705', '001133', '001133', 'completed')));
  assert(!match(left, frame('20261202235705', '001133', '00abcd', 'completed')));
  assert(!match(left, frame('20261202235705', '001133', '001133', 'running')));
});
test('text takes priority over SGR; line breaks, whitespace and SGR boundaries survive', () => {
  const color = '\x1b[31m';
  assert.deepEqual(compare(`${color}one\ntwo`, 'one\nthree', a, b), { match: false, kind: 'text', line: 2, left: 'two', right: 'three' });
  assert.equal(compare(`${color}one`, `o${color}ne`, a, b).kind, 'sgr');
  assert.equal(compare(`${color}one`, '\x1b[34mone', a, b).kind, 'sgr');
  assert(!match('x ', 'x')); assert(!match('x\n', 'x'));
});
test('execution notices preserve identity references, status and result', () => {
  const notice = (id, text) => ` ✓ Subagent general completed · ${id} · ${text} · Alt+A details`;
  const left = notice('abcdef01', 'Done.');
  const right = notice('abcdef02', 'Done.');
  assert(match(left, right));
  assert(!match(left, notice('abcdef02', 'Error.')));
  assert(!match(`${left}\n${left}`, `${right}\n${notice('abcdef03', 'Done.')}`));
  assert(!match(`ID abcdef01\n${left}`, `ID abcdef02\n${right}`));
  assert(!match(left, right.replace('completed', 'cancelled')));
});
test('measured subagent and Fusion durations do not hide activity, usage or color', () => {
  const agent = time => `│Viewing general · m1/child · thinking… · $0.000 · ${time} · Esc returns│`;
  assert(match(agent('0.2s'), agent('0.4s')));
  assert(!match(agent('0.2s'), agent('0.4s').replace('thinking…', 'completed')));
  const read = time => `│ ✓ Read 1 file · \x1b[31m${time}${' '.repeat(8 - time.length)}\x1b[0m│`;
  assert(match(read('97ms'), read('104ms')));
  const fusion = time => `Fusion review (1/1)\nModel: m1/script; duration: ${time} ms; input: 12; output: 3`;
  assert(match(fusion(2), fusion(11)));
  assert(!match(fusion(2), fusion(11).replace('output: 3', 'output: 4')));
  assert(!match(fusion(2), fusion(11).replace(' ms', '\x1b[34m ms')));
});
test('the catalog validates, including bounded waits, resize and second-client resume', () => {
  assert.equal(validate(catalog), catalog);
  const steps = [{ wait: { ms: 0 } }, { wait: { text: 'Ready', timeoutMs: 2000, onTimeout: 'observe' } }, { checkpoint: 'ready' }];
  validate([{ id: 'check', steps }]);
});
test('host selection keeps login navigation shared and other M3 scenarios packaged', () => {
  assert.equal(hostConfig().kind, 'm1');
  assert.equal(hostConfig(new URL('../../../original/apps/felan/src/host.json', import.meta.url).pathname).kind, 'packaged');
  const dir = mkdtempSync(join(tmp, 'felan-tui-host-test-'));
  try {
    const file = join(dir, 'host.k4.json');
    writeFileSync(file, '{"version":1}');
    assert.deepEqual(hostConfig(file), { file, kind: 'k4' });
    const k4Catalog = validate(scenariosForHost(hostConfig(file).kind));
    const packaged = validate(scenariosForHost('packaged'));
    assert.deepEqual(scenariosForHost(hostConfig().kind).map(({ id }) => id),
      [...catalog.map(({ id }) => id), 'v13-session-tree-views', 'v13-mouse-input']);
    assert.deepEqual(k4Catalog, [...catalog, ...k4, ...k6]);
    assert.deepEqual(packaged.map(({ id }) => id), [...k4Catalog, ...m3.filter(scenario => scenario.id !== 'm3-login-nav')]
      .map(({ id }) => id).concat('m3-dependencies-cancel', 'v12b-savings-navigation'));
    const checkpoints = (scenarios, id) => scenarios.find(scenario => scenario.id === id).steps.flatMap(step => step.checkpoint ? [step.checkpoint] : []);
    assert(checkpoints(packaged, 'k7b-dependencies-install').includes('installed'));
    assert.deepEqual(checkpoints(packaged, 'm3-dependencies-cancel'), ['first-launch', 'add-ons', 'wrap-up', 'wrap-down', 'closed']);
    writeFileSync(file, '[]');
    assert.throws(() => hostConfig(file), /Invalid host config/);
  } finally { rmSync(dir, { recursive: true }); }
});
test('rejects ambiguous steps, unbounded waits, traversal and duplicate checkpoints', () => {
  const check = { checkpoint: 'check' };
  for (const step of [{ text: 'x', keys: 'Tab' }, { keys: [] }, { wait: { text: 'ready' } }, { wait: { idle: false, timeoutMs: 10 } },
    { wait: { ms: -1 } }, { wait: { idle: true, settle: true, timeoutMs: 100 } }, { resize: [80, 0] }, { checkpoint: '../oops' }, check, { resume: '--session' }, { restart: true }]) {
    assert.throws(() => validate([{ id: 'test', steps: [step, check] }]));
  }
  assert.throws(() => validate([{ id: 'test', steps: [check], files: { '../host.json': '' } }]));
  assert.throws(() => validate([{ id: 'test', steps: [check], legacy: { id: '../oops', title: 'Legacy', prompt: 'Old note' } }]));
  assert.throws(() => validate([catalog[0], catalog[0]]));
});

test('pre-session readiness requires its marker and does not forward the initial draft on resume', () => {
  const scenario = { id: 'setup', initialMessage: '--draft with spaces', readyBeforeSession: 'Log in', steps: [{ checkpoint: 'first-launch' }] };
  validate([scenario]);
  assert.deepEqual(initialArguments(scenario), ['--', scenario.initialMessage]);
  assert.deepEqual(initialArguments(scenario, true), ['--continue']);
  assert.deepEqual(initialArguments(scenario, 'picker'), ['--resume']);
  assert.deepEqual(initialArguments(scenario, 'fresh'), []);
  assert(launchReady('Banner\nLog in', scenario.readyBeforeSession, false));
  assert(!launchReady('Banner', scenario.readyBeforeSession, false));
  assert(!launchReady('Log in', scenario.readyBeforeSession, true));
  for (const bad of [{ initialMessage: '' }, { initialMessage: ['--resume'] }, { readyBeforeSession: '' }, { fixtureCredential: true }]) {
    assert.throws(() => validate([{ ...scenario, ...bad }]));
  }
});

test('validates multiple legacy files and requires a fixed transcript ID for task state', () => {
  const scenario = { id: 'check', steps: [{ checkpoint: 'ready' }] };
  const legacy = { id: 'legacy-note', prompt: 'Old note', timestamp: '2022-01-02T03:04:05.000Z' };
  validate([{ ...scenario, legacy: [legacy, { ...legacy, id: 'other-note', title: 'Archived note' }] }]);
  validate([{ ...scenario, legacy, taskFixture: true }]);
  for (const bad of [[], [legacy, legacy], { ...legacy, timestamp: '../outside' }, { ...legacy, transcript: 'insights-blue' }]) {
    assert.throws(() => validate([{ ...scenario, legacy: bad }]), /legacy session/);
  }
  assert.throws(() => validate([{ ...scenario, legacy: { transcript: 'insights-blue' }, taskFixture: true }]), /fixed legacy session ID/);
});

test('the TUI launcher creates a packaged session without installers or inherited model CLIs', {
  skip: process.platform !== 'darwin', timeout: 30000,
}, async t => {
  const { execFile } = await import('node:child_process');
  const { promisify } = await import('node:util');
  const exec = promisify(execFile);
  const { fixture, reserve, roots, stage } = await import('./fixture.mjs');
  const { logText, offlineProbe, packagedHost, reapPackagedDaemon } = await import('../offline-probe.mjs');
  const probe = await offlineProbe(t);
  const build = stage();
  let saved, side;
  try {
    saved = reserve(roots[0]);
    side = await fixture(saved, 'ts', build, { tools: probe.tools, provider: [{ parts: [{ text: 'Fixture reply.' }] }] },
      undefined, hostConfig(fileURLToPath(packagedHost)), 'ts');
    const run = (...args) => exec('/usr/bin/sandbox-exec', ['-f', side.profile, ...side.client,
      ...args, '--daemon-runtime', side.rt], { cwd: side.workspace, env: side.env, encoding: 'utf8', timeout: 8000 });
    try {
      const result = await run('--mode', 'json', 'One fixture turn');
      assert.match(result.stdout, /Fixture reply/);
      side.model.verify();
      const logs = await run('daemon', 'logs');
      probe.verify(side.env.HOME, logs.stdout + logText(join(side.rt, 'runtime/stderr.log')));
    } finally {
      try { await run('daemon', 'stop', '--force'); }
      finally { await reapPackagedDaemon(side.rt); }
    }
  } finally { side?.model.close(); saved?.remove(); build.remove(); }
});
