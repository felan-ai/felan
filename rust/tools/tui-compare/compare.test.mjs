import assert from 'node:assert/strict';
import test from 'node:test';
import { mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { compare, normalize } from './normalize.mjs';
import { hostConfig, tmp } from './fixture.mjs';
import { validate } from './validate.mjs';
import catalog, { scenariosForHost } from './scenarios/catalog.mjs';
import k4 from './scenarios/k4.mjs';
import k6 from './scenarios/k6.mjs';
import m3 from './scenarios/m3.mjs';

const a = { root: '/tmp/fixture-a', port: '55555', sessionId: '01234567-aaaa-7000-8000-0123456789ab' };
const b = { root: '/tmp/fixture-b', port: '55556', sessionId: '89abcdef-bbbb-7000-8000-0123456789ab' };
const match = (left, right) => compare(left, right, a, b).match;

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
test('host selection adds M3 only on the packaged host', () => {
  assert.equal(hostConfig().kind, 'm1');
  assert.equal(hostConfig(new URL('../../../apps/felan/src/host.json', import.meta.url).pathname).kind, 'packaged');
  const dir = mkdtempSync(join(tmp, 'felan-tui-host-test-'));
  try {
    const file = join(dir, 'host.k4.json');
    writeFileSync(file, '{"version":1}');
    assert.deepEqual(hostConfig(file), { file, kind: 'k4' });
    const k4Catalog = validate(scenariosForHost(hostConfig(file).kind));
    const packaged = validate(scenariosForHost('packaged'));
    assert.equal(scenariosForHost(hostConfig().kind), catalog);
    assert.deepEqual(k4Catalog, [...catalog, ...k4, ...k6]);
    assert.deepEqual(packaged.map(({ id }) => id), [...k4Catalog, ...m3].map(({ id }) => id).concat('m3-dependencies-cancel'));
    const checkpoints = (scenarios, id) => scenarios.find(scenario => scenario.id === id).steps.flatMap(step => step.checkpoint ? [step.checkpoint] : []);
    assert(checkpoints(packaged, 'k7b-dependencies').includes('installed'));
    assert.deepEqual(checkpoints(packaged, 'm3-dependencies-cancel'), ['first-launch', 'navigated', 'dismissed', 'checked', 'confirmation', 'cancelled']);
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
