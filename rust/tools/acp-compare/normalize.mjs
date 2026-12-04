import { root } from './isolation.mjs';

export const rules = Object.freeze({
  'fixture-root': 'The exact private temporary root, including the /tmp spelling.',
  'fixture-port': 'The current provider port in a loopback address.',
  'wire-clock': 'Clock fields whose millisecond or UTC value falls inside the capture interval.',
  'wire-ids': 'Generated UUIDs in ACP and daemon identifier fields, in order of first use.',
  'history-branch-id': 'Generated eight-digit branch IDs in daemon history requests.',
  'task-id': 'Generated task IDs in TaskCreate tool results and their copies in provider requests.',
  'setup-read-runs': 'In terminal login, compare each consecutive run of host.setup.read for the same connection and job as one request. The poll count depends on timing.',
});

const uuid = '[0-9a-f]{8}-[0-9a-f]{4}-[47][0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}';
const idField = '("(?:id|instanceId|session|sessionId|branch|runId|attachmentId|interactionId|jobId|promptId)":")';
const wireIds = new RegExp(`${idField}(${uuid})(?=")`, 'g');
const numberedIds = new RegExp(`${idField}<id:([1-9]\\d*)>(?=")`, 'g');
const setupRead = /^(\{"connection":"cli\d+","frame":\{"v":1,"id":")<id:([1-9]\d*)>(","op":"host\.setup\.read","params":\{"jobId":"<id:[1-9]\d*>"\}\}\})$/;
const branchId = /("branch":")([0-9a-f]{8})(?=")/g;
const taskId = /(?<=\bCreated )T-[0-9A-F]{6}(?=:)/g;
const clock = /("(?:timestamp|createdAt|updatedAt|startedAt)":)(\d{13}|"\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}\.\d{3}Z")(?=[,}])/g;

export function normalized(files, { port, startedAt, endedAt } = {}) {
  const ids = new Map(), taskIds = new Set((files['exchange.jsonl'] ?? '').match(taskId));
  const portAddress = port && new RegExp(`((?:127\\.0\\.0\\.1|localhost):)${port}(?![0-9])`, 'g');
  function id(value) {
    if (!ids.has(value)) ids.set(value, `<id:${ids.size + 1}>`);
    return ids.get(value);
  }
  return Object.fromEntries(Object.entries(files).sort(([a], [b]) => a.localeCompare(b)).map(([name, text]) => {
    let value = text.replaceAll(root, '<root>').replaceAll('/tmp/felan-acp-compare', '<root>');
    if (portAddress) value = value.replace(portAddress, '$1<port>');
    if (name === 'exchange.jsonl' || name === 'daemon-frames.jsonl') {
      value = value.replace(wireIds, (_, key, raw) => key + id(raw)).replace(clock, (match, key, raw) => {
        const time = raw.startsWith('"') ? Date.parse(raw.slice(1, -1)) : Number(raw);
        return time >= startedAt && time <= endedAt ? key + '"<instant>"' : match;
      });
    }
    if (name === 'daemon-frames.jsonl') value = value.replace(branchId, (_, key, raw) => key + id(raw));
    if (name === 'exchange.jsonl' || name === 'provider-requests.jsonl') {
      value = value.replace(taskId, raw => taskIds.has(raw) ? id(raw) : raw);
    }
    return [name, value];
  }));
}

function comparableDaemonFrames(files) {
  const frames = files['daemon-frames.jsonl'];
  if (!Object.hasOwn(files, 'terminal.stdout') || Object.hasOwn(files, 'exchange.jsonl') || !frames.includes('"op":"host.setup.read"')) return frames;
  const counts = new Map();
  for (const [, , id] of frames.matchAll(numberedIds)) counts.set(id, (counts.get(id) ?? 0) + 1);
  const removed = [];
  let previous;
  const kept = frames.split('\n').filter(line => {
    const poll = setupRead.exec(line);
    const signature = poll && poll[1] + poll[3];
    const duplicate = signature && signature === previous && counts.get(poll[2]) === 1;
    previous = signature;
    if (duplicate) removed.push(Number(poll[2]));
    return !duplicate;
  });
  if (!removed.length) return frames;
  return kept.join('\n').replace(numberedIds, (_, key, id) =>
    `${key}<id:${Number(id) - removed.filter(pollId => pollId < Number(id)).length}>`);
}

export function differences(expected, actual) {
  const diffs = [];
  for (const name of new Set([...Object.keys(expected), ...Object.keys(actual)])) {
    if (expected[name] === actual[name]) continue;
    if (!Object.hasOwn(expected, name) || !Object.hasOwn(actual, name)) {
      diffs.push(`${name}:1:1: ${Object.hasOwn(expected, name) ? 'missing' : 'unexpected'} artifact`);
      continue;
    }
    const leftText = name === 'daemon-frames.jsonl' ? comparableDaemonFrames(expected) : expected[name];
    const rightText = name === 'daemon-frames.jsonl' ? comparableDaemonFrames(actual) : actual[name];
    if (leftText === rightText) continue;
    const left = leftText.split('\n'), right = rightText.split('\n');
    let line = 0;
    while (left[line] === right[line]) line++;
    let column = 0;
    const x = left[line], y = right[line];
    const a = Array.from(x ?? ''), b = Array.from(y ?? '');
    while (column < a.length && column < b.length && a[column] === b[column]) column++;
    const excerpt = (chars, value) => value === undefined ? '<EOF>' : JSON.stringify(chars.slice(Math.max(0, column - 28), column + 80).join(''));
    diffs.push(`${name}:${line + 1}:${column + 1}: expected ${excerpt(a, x)}, got ${excerpt(b, y)}`);
  }
  return diffs;
}
