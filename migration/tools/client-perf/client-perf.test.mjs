import assert from 'node:assert/strict';
import test from 'node:test';
import { statistics } from '../perf-compare/report.mjs';
import { compareOutcome, results } from './report.mjs';
import { difference, Screen } from './screen.mjs';
import { clientExit } from './terminal.mjs';

const write = (screen, text) => screen.feed(Buffer.from(text));

test('terminal applies cursor movement, synchronized updates and line erases', () => {
  const screen = new Screen(8, 3);
  write(screen, 'first\r\nsecond\x1b[?2026h\x1b[1;3H!');
  assert.equal(screen.synced, true);
  write(screen, '\x1b[K\x1b[2;1H\x1b[1X\x1b[?2026l');
  assert.equal(screen.synced, false);
  assert.equal(screen.text(), 'fi!\n econd\n');
  assert.equal(screen.unknown.size, 0);
});

test('terminal handles split UTF-8, split escapes, wide cells and combining marks', () => {
  const screen = new Screen(12, 2);
  const bytes = Buffer.from('猫e\u0301\x1b[5GZ');
  screen.feed(bytes.subarray(0, 2));
  screen.feed(bytes.subarray(2, 8));
  screen.feed(bytes.subarray(8));
  assert.equal(screen.text(), '猫e\u0301 Z\n');
  assert.equal(screen.pending, '');
});

test('terminal preserves the main screen and answers probes in the alternate screen', () => {
  const replies = [], screen = new Screen(10, 2, reply => replies.push(reply));
  write(screen, 'main\x1b[?1049h\x1b[2;3Halt\x1b[6n\x1b[?u\x1b]11;?\x07\x1b[?2031h');
  assert.equal(screen.text(), '\n  alt');
  assert.deepEqual(replies, ['\x1b[2;6R', '\x1b[?0u', '\x1b]11;rgb:0000/0000/0000\x07']);
  write(screen, '\x1b[?1049l');
  assert.equal(screen.text(), 'main\n');
  assert.equal(screen.unknown.size, 0);
});

test('terminal records an unsupported control', () => {
  const screen = new Screen(10, 2);
  write(screen, '\x1b[2L');
  assert.deepEqual([...screen.unknown], ['CSI 2L']);
});

test('comparison reports the first text difference in either checkpoint', () => {
  assert.deepEqual(difference('甲猫\nnext', '甲狗\nnext'), { line: 1, column: 2, expected: '甲猫', actual: '甲狗' });
  assert.deepEqual(compareOutcome({ screen: '\na', up: 'one' }, { screen: '\na', up: 'only' }),
    { checkpoint: 'up', line: 1, column: 3, expected: 'one', actual: 'only' });
  assert.equal(compareOutcome({ screen: 'same' }, { screen: 'same' }), undefined);
});

test('summaries drop warm-ups, differences and failures without losing their diagnostics', () => {
  const trial = (client, round, screen, value, error) => ({ daemon: 'ts', client, round, warmup: round === 0,
    cases: [{ name: 'stream', screen, metrics: { wall: { value, unit: 'ms' } }, error }] });
  const actual = results([trial('ts', 0, 'not a reference', 6), trial('rust', 1, 'same', 20),
    trial('ts', 1, 'same', 30), trial('rust', 2, 'different', 1), trial('rust', 3, 'same', 40, 'timed out'),
    trial('rust', 4, 'same', 22)]);
  assert.equal(actual.rustMatched, 2);
  assert.equal(actual.differences.length, 1);
  assert.equal(actual.failures.length, 1);
  assert.deepEqual(actual.summary.find(row => row.client === 'rust'), { daemon: 'ts', client: 'rust', case: 'stream',
    name: 'wall', unit: 'ms', n: 2, min: 20, median: 21, p95: 22, max: 22, spread: 2 });
});

test('a client that ends early is reported with its own status, not the helper\'s', () => {
  assert.equal(clientExit(1 << 8), 'Client exited with status 1');
  assert.equal(clientExit(0), 'Client exited with status 0');
  assert.equal(clientExit(15), 'Client ended by signal 15');
  assert.equal(clientExit(undefined), 'Client was not reaped');
});

test('even-sample median, nearest-rank p95 and full spread', () => {
  assert.deepEqual(statistics([10, 2, 1, 4, 9, 6, 8, 7, 5, 3]), { n: 10, median: 5.5, p95: 10, min: 1, max: 10, spread: 9 });
  assert.equal(statistics(Array.from({ length: 200 }, (_, i) => i + 1)).p95, 190);
});

// The timeout only catches a hang. Staging the clients and starting a daemon took 29 s at a load average of 16.
test('the client perf prelaunch creates a packaged session without installers or inherited model CLIs', {
  skip: process.platform !== 'darwin', timeout: 120000,
}, async t => {
  const { fileURLToPath } = await import('node:url');
  const { createLocalSession, offlineProbe, packagedHost } = await import('../offline-probe.mjs');
  const { hostConfig } = await import('../tui-compare/fixture.mjs');
  const { diagnostic, dispose, makeFixture, prestart, stageClients } = await import('./fixture.mjs');
  const probe = await offlineProbe(t);
  const build = stageClients();
  let side;
  try {
    side = await makeFixture(build, 'ts', 'ts', undefined, { tools: probe.tools }, hostConfig(fileURLToPath(packagedHost)));
    try { await prestart(side, build, 'ts', AbortSignal.timeout(60000), 60000); }
    catch (error) {
      t.diagnostic(`Warm daemon readiness failed: ${error.message}\n${diagnostic(side)}`);
      throw error;
    }
    const logs = await createLocalSession(side.rt, side.workspace);
    probe.verify(side.env.HOME, logs + diagnostic(side));
  } finally { try { if (side) await dispose(side); } finally { build.remove(); } }
});
