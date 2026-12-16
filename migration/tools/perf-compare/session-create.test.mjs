import assert from 'node:assert/strict';
import { test } from 'node:test';
import { probeCalls, repeatedProbes } from './session-create.mjs';

test('probe trace pairs overlapping starts and ends, and ignores pre-request probes', () => {
  const calls = probeCalls([
    'start\t10\tagy\t--version\t1000.000',
    'start\t11\tclaude\t--version\t1000.012',
    'start\t12\tgit\trev-parse --show-toplevel\t1000.013',
    'end\t12\t128\t1000.014',
    'end\t11\t127\t1000.015',
    'end\t10\t127\t1000.016',
    'start\t13\tagy\t--version\t1000.017',
  ].join('\n'), 1_000_010);
  assert.deepEqual(calls, [
    { name: 'claude', args: '--version', startMs: 2, endMs: 5, code: 127 },
    { name: 'git', args: 'rev-parse --show-toplevel', startMs: 3, endMs: 4, code: 128 },
    { name: 'agy', args: '--version', startMs: 7 },
  ]);
});

test('repeat check reports failing CLI probes with the same result and ignores Git and changed results', () => {
  const claude = { name: 'claude', args: '--version', code: 127 };
  const agy = { name: 'agy', args: '--version', code: 0 };
  const git = { name: 'git', args: 'rev-parse --show-toplevel', code: 128 };
  assert.deepEqual(repeatedProbes([claude, agy, git], [git, { ...agy, code: 127 }, claude]), [claude]);
});
