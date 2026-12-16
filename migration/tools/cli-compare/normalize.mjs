const generatedUuid = /\b[\da-f]{8}-[\da-f]{4}-([47])[\da-f]{3}-[89ab][\da-f]{3}-[\da-f]{12}\b/g;
const isoDate = /\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d\.\d{3}Z/u;

export const rules = {
  'fixture-paths': 'Fixture root, encoded workspace path, and the checkout path.',
  'loopback-port': 'Only the port allocated by the scripted provider.',
  'client-connection-ids': 'Number IPC connections by first frame, separately for each invocation.',
  'generated-uuids': 'Keep the UUID version and the equality of repeated UUIDs within an artifact.',
  'pi-entry-ids': 'Fresh eight-digit Pi branch and transcript entry IDs.',
  'daemon-namespace': 'Only the hash of the explicit fixture directory.',
  'native-event-clock': 'Fresh numeric and ISO timestamps in native JSON stdout timestamp fields.',
  'native-event-elapsed-clock': 'Monotonic clock subtraction in native assistant and tool result events, as in the session comparison.',
  'daemon-log-clock': 'Fresh ISO timestamps at the start of daemon log lines.',
  'daemon-process-id': 'Only fixture daemon process IDs in recovery messages.',
  'savings-fixture-clock': 'The current UTC day and the hash of the seeded fixture project.',
};

export function normalize(text, artifact, context) {
  const { path, directory, repo, port, namespaceId, started, pids = [], day, projectKey } = context;
  const ids = new Map(), connections = new Map();
  if (artifact === 'client.jsonl') {
    text = text.replace(/^\{"connection":"([^"\n]+)","frame":/gm, (_, id) => {
      if (!connections.has(id)) connections.set(id, connections.size + 1);
      return `{"connection":${connections.get(id)},"frame":`;
    });
  }
  if (directory) text = text.replaceAll(directory, '<fixture>/rt');
  if (path) text = text.replaceAll(path, '<fixture>').replaceAll(path.slice(1).replaceAll('/', '-'), '<fixture-slug>');
  // The original's files are in `original/`. A recording names them as it did when they were at the root of the checkout.
  if (repo) text = text.replaceAll(`${repo}/original`, '<checkout>').replaceAll(repo, '<checkout>');
  if (port) text = text.replace(new RegExp(`127\\.0\\.0\\.1:${port}(?!\\d)`, 'g'), '127.0.0.1:<port>');
  if (namespaceId) text = text.replaceAll(namespaceId, '<namespace>');
  text = text.replace(generatedUuid, (id, version) => {
    if (!ids.has(id)) ids.set(id, `<uuid${version}:${ids.size + 1}>`);
    return ids.get(id);
  });
  if (artifact === 'client.jsonl' || artifact === 'stdout') {
    const entries = new Map();
    const fields = artifact === 'client.jsonl' ? 'branch' : 'id|parentId|targetId';
    text = text.replace(new RegExp(`("(?:${fields})":")([a-f0-9]{8})(?=")`, 'g'), (_, key, id) => {
      if (['ab12bc34', 'ab12bc35', 'ab12bc36'].includes(id)) return key + id;
      if (!entries.has(id)) entries.set(id, `<entry:${entries.size + 1}>`);
      return key + entries.get(id);
    });
  }
  if (artifact === 'stdout' && started !== undefined) {
    text = text.replace(new RegExp(`("timestamp":")(${isoDate.source})(?=")`, 'g'), (original, prefix, stamp) =>
      Date.parse(stamp) >= started - 1000 && Date.parse(stamp) <= Date.now() ? `${prefix}<now-iso>` : original);
    text = text.replace(/("timestamp":)(\d{13})(?=[,}])/g, (original, prefix, stamp) =>
      +stamp >= started - 1000 && +stamp <= Date.now() ? `${prefix}"<now-ms>"` : original);
    text = text.replace(/^\{"type":"(?:agent_end|turn_end|message_end|message_start|message_update|tool_execution_end)"[^\n]*$/gm, line =>
      line.replace(/("durationMs":)(\d+)(?=[,}])/g, '$1"<elapsed-ms>"'));
    text = text.replace(new RegExp(`^${isoDate.source}(?= [a-z]+: )`, 'gm'), stamp =>
      Date.parse(stamp) >= started - 1000 && Date.parse(stamp) <= Date.now() ? '<now-iso>' : stamp);
  }
  if (artifact === 'stdout' || artifact === 'stderr') {
    for (const pid of pids) text = text.replace(new RegExp(`((?:kill (?:-KILL|-9) |\\(pid ))${pid}\\b`, 'gu'), '$1<pid>');
  }
  if (day && artifact === 'stdout') text = text.replaceAll(day, '<utc-today>').replaceAll(projectKey, '<project-key>');
  return text;
}

// Usage on a streamed delta depends on network timing in the TypeScript daemon. The Rust daemon
// reports the usage known at the event (ADR-022, declared as streaming-usage for the session comparison).
export function declareStreamingUsage(artifacts, used) {
  const out = { ...artifacts };
  for (const name of Object.keys(out)) {
    if (!/(^|-)stdout$/.test(name)) continue;
    out[name] = out[name].split('\n').map(line => {
      if (!line.startsWith('{')) return line;
      let event;
      try { event = JSON.parse(line); } catch { return line; }
      if (JSON.stringify(event) !== line || event?.type !== 'message_update' || event.usage === undefined
        || !/_(?:delta|start)$/.test(event.assistantMessageEvent?.type ?? '')) return line;
      event.usage = '<declared:streaming-usage>';
      used.add('streaming-usage');
      return JSON.stringify(event);
    }).join('\n');
  }
  return out;
}

export function differences(expected, actual) {
  const result = [];
  for (const name of new Set([...Object.keys(expected), ...Object.keys(actual)])) {
    if (expected[name] === actual[name]) continue;
    if (!(name in expected) || !(name in actual)) {
      result.push(`${name}:1:1: ${name in expected ? 'missing' : 'unexpected'} artifact`);
      continue;
    }
    const left = expected[name].split('\n'), right = actual[name].split('\n');
    let i = 0;
    while (left[i] === right[i]) i++;
    const a = Array.from(left[i] ?? ''), b = Array.from(right[i] ?? '');
    let j = 0;
    while (j < a.length && j < b.length && a[j] === b[j]) j++;
    const excerpt = (chars, line) => line === undefined ? '<EOF>' : JSON.stringify(chars.slice(Math.max(0, j - 20), j + 70).join(''));
    result.push(`${name}:${i + 1}:${j + 1}: expected ${excerpt(a, left[i])}, got ${excerpt(b, right[i])}`);
  }
  return result;
}
