import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { readFileSync } from 'node:fs';
import { bounded, startChild } from './isolation.mjs';

const subsystemRules = [
  ['waiting', /^(?:_*(?:psynch_|pthread_cond|ulock_|kqueue|kevent|semwait|mach_msg|semaphore_wait|poll |select |wait4|sigsuspend))/],
  ['JSON writing', /felan_json::(?:write|to_string)|serde_json::ser::|encode_frame/],
  [
    'cloning messages',
    /(?:clone|Clone).*?(?:Message|Content|Transcript|StreamEvent)|(?:Message|Content|Transcript|StreamEvent).*?(?:clone|Clone)/,
  ],
  ['SQLite', /sqlite|rusqlite|walIndex|unix(?:Sync|Write)|full_fsync/i],
  ['socket writes', /sendmsg|sendto|socket.*write|write.*socket|(?:Tcp|Unix)Stream.*(?:write|send)|hyper.*flush/i],
  ['extension hooks', /felan_ext_|felan_extension|ExtensionRunner|felan_engine::hooks/],
  ['engine', /felan_engine|felan_agent|felan_models/],
];

export function summarizeSample(raw) {
  const start = raw.indexOf('Call graph:');
  const end = raw.indexOf('Total number in stack', start);
  assert(start >= 0 && end > start, 'sample did not report a call graph');
  const stats = new Map(), functions = new Map(), stack = [];
  const sum = (map, key, count) => map.set(key, (map.get(key) ?? 0) + count);
  function flush() {
    const node = stack.pop();
    const self = node.count - node.children;
    if (self <= 0) return;
    let subsystem = 'other';
    for (const candidate of [node, ...stack.slice().reverse()]) {
      const match = subsystemRules.find(([, pattern]) => pattern.test(candidate.name));
      if (match) {
        subsystem = match[0];
        break;
      }
    }
    sum(stats, subsystem, self);
    if (subsystem !== 'waiting') sum(functions, node.name, self);
  }
  for (const line of raw.slice(start, end).split('\n')) {
    const match = /^([ +|!:\-]+)(\d+) (\S.*)$/.exec(line);
    if (!match) continue;
    const [, prefix, count, label] = match;
    const indent = prefix.length;
    while (stack.at(-1)?.indent >= indent) flush();
    if (stack.length) stack.at(-1).children += Number(count);
    stack.push({ indent, name: label.replace(/ \+ \d+.*$| \[0x[0-9a-f]+\].*$/i, ''), count: Number(count), children: 0 });
  }
  while (stack.length) flush();
  const waiting = stats.get('waiting') ?? 0;
  const selfSamples = [...stats.values()].reduce((sum, n) => sum + n, 0) - waiting;
  assert(selfSamples > 0, 'sample did not capture working stacks');
  const sorted = (rows) => [...rows].sort((a, b) => b[1] - a[1]);
  return {
    selfSamples,
    waiting,
    functions: sorted(functions).slice(0, 12),
    subsystems: sorted(
      [...subsystemRules.map(([name]) => name), 'other'].filter((name) => name !== 'waiting').map((name) => [name, stats.get(name) ?? 0]),
    ),
  };
}

export async function beginProfile(fixture, pid, path) {
  const child = startChild(fixture, '/usr/bin/sample', [String(pid), '1', '1', '-file', path], ['ignore', 'ignore', 'pipe']);
  let stderr = '';
  const started = new Promise((resolve, reject) => {
    child.stderr.setEncoding('utf8').on('data', (data) => {
      stderr += data;
      if (stderr.includes('Sampling process ')) resolve(performance.now());
    });
    child.done.then((exit) => reject(new Error(`sample exited before sampling: ${JSON.stringify(exit)} ${stderr}`)), reject);
  });
  const start = await bounded(started, 5000, 'Starting sample');
  return async () => {
    const exit = await bounded(child.done, 8000, 'Finishing sample');
    assert.equal(exit.code, 0, `sample: ${stderr}`);
    const raw = readFileSync(path, 'utf8');
    const demangled = execFileSync('/usr/bin/c++filt', { input: raw, encoding: 'utf8', maxBuffer: 32 * 1024 * 1024 });
    return { start, ...summarizeSample(demangled) };
  };
}
