import { stripVTControlCharacters } from 'node:util';
export const strip = stripVTControlCharacters;

function rules(frame, { root, port, sessionId, processes = new Map() }) {
  const tasks = new Map();
  for (const [, id] of strip(frame).matchAll(/\b(bash-\d{14}-[a-f0-9]{6})(?=  (?:completed|running|failed|killed)\b)/g)) {
    if (!processes.has(id)) processes.set(id, `<process:${processes.size + 1}>`);
  }
  for (const [, id] of strip(frame).matchAll(/\b(T-[A-F0-9]{6})(?= \[P[0-4]\])/g)) {
    if (!tasks.has(id)) tasks.set(id, `<task:${tasks.size + 1}>`);
  }
  return text => {
    text = text.replaceAll(root, '<fixture>').replaceAll(`127.0.0.1:${port}/`, '127.0.0.1:<port>/');
    if (sessionId) text = text.replaceAll(sessionId, '<session>');
    for (const [id, token] of tasks) text = text.replaceAll(id, token);
    for (const [id, token] of processes) {
      text = text.replaceAll(id, token).replaceAll(`Background process completed · ${id.slice(-6)}`, `Background process completed · ${token}`)
        .replaceAll(`Background process killed · ${id.slice(-6)}`, `Background process killed · ${token}`);
    }
    return text.replace(/^(\s*✓ (?:Read \d+ files?|Updated \d+ task actions?|Ran \d+ commands?) · )\d+(?:\.\d+)?(?:ms|s|m(?: \d+s)?)(?=\s*$)/gm, '$1<duration>');
  };
}
export function normalize(frame, side) { return rules(frame, side)(strip(frame)); }
function sgr(line, normalizeLine) {
  return [...line.matchAll(/\x1b\[([\d;:]*)m/g)].map(m => [normalizeLine(strip(line.slice(0, m.index))).length, m[1]]);
}
export function compare(left, right, a, b) {
  const x = left.split('\n'), y = right.split('\n');
  const nx = rules(left, a), ny = rules(right, b);
  for (const kind of ['text', 'sgr']) for (let i = 0; i < Math.max(x.length, y.length); i++) {
    const value = (lines, normalizeLine) => lines[i] === undefined ? null : kind === 'text' ? normalizeLine(strip(lines[i])) : sgr(lines[i], normalizeLine);
    const left = value(x, nx), right = value(y, ny);
    if (JSON.stringify(left) !== JSON.stringify(right)) return { match: false, kind, line: i + 1, left, right };
  }
  return { match: true };
}
