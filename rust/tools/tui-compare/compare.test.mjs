import assert from 'node:assert/strict';
import test from 'node:test';
import { mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { compare, normalize } from './normalize.mjs';
import { hostConfig, tmp } from './fixture.mjs';
import { validate } from './validate.mjs';
import catalog from './scenarios/catalog.mjs';
import k4 from './scenarios/k4.mjs';

const a = { root: '/tmp/fixture-a', port: '55555', sessionId: '01234567-aaaa-7000-8000-0123456789ab' };
const b = { root: '/tmp/fixture-b', port: '55556', sessionId: '89abcdef-bbbb-7000-8000-0123456789ab' };
const match = (left, right) => compare(left, right, a, b).match;

test('only the fixture path, selected session, provider port and measured tool duration change', () => {
  const frame = side => `${side.root}/rt ${side.sessionId} http://127.0.0.1:${side.port}/v1`;
  assert(match(frame(a), frame(b)));
  assert(match(' ✓ Read 1 file · 9ms', ' ✓ Read 1 file · 105ms'));
  assert(!match(' ✓ Read 1 file · 9ms', ' ✓ Read 1 file'));
  assert(!match(' ✓ Read 1 file · 9ms', ' ✓ Read 2 files · 9ms'));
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
test('the catalog validates, including bounded waits, resize and second-client resume', () => {
  assert.equal(validate(catalog), catalog);
  const steps = [{ wait: { ms: 0 } }, { wait: { text: 'Ready', timeoutMs: 2000, onTimeout: 'observe' } }, { checkpoint: 'ready' }];
  validate([{ id: 'check', steps }]);
});
test('host selection keeps the original catalog and enables K4 scenarios by host name', () => {
  assert.equal(hostConfig().kind, 'm1');
  const dir = mkdtempSync(join(tmp, 'felan-tui-host-test-'));
  try {
    const file = join(dir, 'host.k4.json');
    writeFileSync(file, '{"version":1}');
    assert.deepEqual(hostConfig(file), { file, kind: 'k4' });
    assert.equal(validate([...catalog, ...k4]).length, catalog.length + 8);
    assert(!catalog.some(scenario => scenario.id.startsWith('k4-')));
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
