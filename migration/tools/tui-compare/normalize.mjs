import { stripVTControlCharacters } from 'node:util';
export const strip = stripVTControlCharacters;

function rules(frame, { root, port, sessionId, processes = new Map(), executions = new Map() }, workingIndicatorFrame = false) {
  const tasks = new Map();
  const screen = strip(frame);
  const indicator = /^ (?:⠐◉ |⠈◉ | ◉⠁| ◉⠂| ◉⠄|⠠◉ )/;
  const workingRow = workingIndicatorFrame ? screen.split('\n').findIndex((line, i, lines) =>
    indicator.test(line) && /^─+$/.test(lines[i + 1] ?? '')) : -1;
  const notice = /^([ \t]*[✓■✗] Subagent [\w-]+ (?:completed|failed|cancelled|timed out) · )([a-f0-9]{8})/gm;
  const timedAgent = /^(│Viewing .+? · \$\d+\.\d{3} · )(\d+\.\d+s|\d+m \d+s)(?= · Esc returns|$)/gm;
  const timedAgentRow = /^((?:│› |  )[●◦✓✗■] [\w-]+ · \S+ .*?)( {2,})(\$\d+\.\d{3} · )(\d+\.\d+s|\d+m \d+s)(?=│|$)/gm;
  for (const [, id] of screen.matchAll(/\b(bash-\d{14}-[a-f0-9]{6})(?=  (?:completed|running|failed|killed)\b)/g)) {
    if (!processes.has(id)) processes.set(id, `<process:${processes.size + 1}>`);
  }
  for (const [, id] of screen.matchAll(/\b(T-[A-F0-9]{6})(?= \[P[0-4]\])/g)) {
    if (!tasks.has(id)) tasks.set(id, `<task:${tasks.size + 1}>`);
  }
  for (const [, , id] of screen.matchAll(notice)) {
    if (!executions.has(id)) executions.set(id, `<sub:${executions.size + 1}>`);
  }
  return (text, row) => {
    if (workingRow >= 0 && row === workingRow) text = text.replace(indicator, ' ◉');
    text = text.replaceAll(root, '<fixture>').replaceAll(`127.0.0.1:${port}/`, '127.0.0.1:<port>/');
    if (sessionId) text = text.replaceAll(sessionId, '<session>');
    for (const [id, token] of tasks) text = text.replaceAll(id, token);
    for (const [id, token] of processes) {
      text = text.replaceAll(id, token).replaceAll(`Background process completed · ${id.slice(-6)}`, `Background process completed · ${token}`)
        .replaceAll(`Background process killed · ${id.slice(-6)}`, `Background process killed · ${token}`);
    }
    text = text.replace(notice, (_, lead, id) => lead + (executions.get(id) ?? id));
    if (screen.includes('Fusion review (')) text = text.replace(/^(Model: \S+; duration: )\d+(?= ms(?:; input:|$))/gm, '$1<duration>');
    return text
      .replace(timedAgent, '$1<duration>')
      .replace(timedAgentRow, (_, lead, gap, cost, duration) => lead + ' '.repeat(gap.length + duration.length - 1) + cost + '~')
      .replace(/^(\s*✓ (?:Read \d+ files?|Updated \d+ task actions?|Ran \d+ commands?|Coordinated \d+ subagent actions?|Completed \d+ web actions?) · )\d+(?:\.\d+)?(?:ms|s|m(?: \d+s)?)(?=\s*$)/gm, '$1<duration>')
      .replace(/^(│ +✓ Read \d+ files? · )(\d+(?:\.\d+)?(?:ms|s|m(?: \d+s)?))( *)(?=│|$)/gm,
        (_, lead, duration, pad) => lead + '~' + (pad.length ? ' '.repeat(pad.length + duration.length - 1) : ''));
  };
}
export function normalize(frame, side) { return rules(frame, side)(strip(frame)); }
function sgr(line, normalizeLine) {
  return [...line.matchAll(/\x1b\[([\d;:]*)m/g)].map(m => [normalizeLine(strip(line.slice(0, m.index))).length, m[1]]);
}
export function compare(left, right, a, b, { workingIndicatorFrame = false } = {}) {
  const x = left.split('\n'), y = right.split('\n');
  const nx = rules(left, a, workingIndicatorFrame), ny = rules(right, b, workingIndicatorFrame);
  for (const kind of ['text', 'sgr']) for (let i = 0; i < Math.max(x.length, y.length); i++) {
    const value = (lines, normalizeLine) => lines[i] === undefined ? null : kind === 'text' ? normalizeLine(strip(lines[i]), i) : sgr(lines[i], text => normalizeLine(text, i));
    const left = value(x, nx), right = value(y, ny);
    if (JSON.stringify(left) !== JSON.stringify(right)) return { match: false, kind, line: i + 1, left, right };
  }
  return { match: true };
}
