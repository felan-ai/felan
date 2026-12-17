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
export function checkpointDifferences(scenario, checkpoint, pair, clients) {
  if (pair[1] !== 'rust' || clients[1] !== 'rust') return [];
  return (scenario.declaredDifferences ?? []).filter(item => item.checkpoints.includes(checkpoint));
}
function providerList(frame) {
  const lines = frame.split('\n'), text = lines.map(strip);
  const title = text.indexOf(' Select provider to configure:');
  if (title < 2 || text[title - 1] !== '' || !/^─+$/.test(text[title - 2]) || text[title + 1] !== '' || text[title + 2] !== '>  ') return;
  const start = title + 3;
  let end = start;
  while (/^(?:→ |  ).+ • not configured$/.test(text[end] ?? '')) end++;
  const counter = /^  \(([12])\/(\d+)\)$/.exec(text[end] ?? '');
  if (!counter || text[end + 1] !== ' ↑↓ navigate · enter select · escape/ctrl+c cancel' || !/^─+$/.test(text[end + 2] ?? '')) return;
  return { lines, text, start, end, selected: counter[1], total: Number(counter[2]), border: title - 2 };
}
function ultraSetupProvider(left, right) {
  const a = providerList(left), b = providerList(right);
  if (!a || !b || a.total !== 10 || b.total !== 9 || a.selected !== b.selected) return;
  const label = '  Google AI Ultra plan • not configured';
  const row = a.text.indexOf(label, a.start);
  if (row !== a.start + 2 || a.text.lastIndexOf(label) !== row || b.text.some(line => line.includes('Google AI Ultra plan'))) return;
  const kimi = a.lines[row + 1];
  if (a.text[row - 1] !== `${a.selected === '2' ? '→ ' : '  '}GitHub Copilot • not configured` || strip(kimi) !== '  Kimi For Coding • not configured') return;
  if (a.lines[row] !== kimi.replace('Kimi For Coding', 'Google AI Ultra plan')) return;
  // The eight-row viewport exposes Radius when Ultra is removed. Its filtered checkpoint
  // checks that provider against the original; its unselected style must match Kimi here.
  if (a.end - a.start === 8 && b.end - b.start === 8) {
    if (a.text[a.end - 1] !== '  OpenRouter • not configured' || b.lines[b.end - 1] !== kimi.replace('Kimi For Coding', 'Radius')) return;
    b.lines.splice(b.end - 1, 1);
    b.lines.splice(b.border, 0, '');
  } else if (a.end - a.start !== b.end - b.start + 1) return;
  a.lines[a.end] = a.lines[a.end].replace(`(${a.selected}/10)`, `(${a.selected}/9)`);
  a.lines.splice(row, 1);
  // Dialogs grow upwards from the footer. Removing a list row adds padding above the border.
  a.lines.splice(a.border, 0, '');
  return [a.lines.join('\n'), b.lines.join('\n')];
}
export function compare(left, right, a, b, { workingIndicatorFrame = false, declaredDifferences = [] } = {}) {
  const applied = [];
  for (const item of declaredDifferences) {
    const frames = item.name === 'ultra-setup-provider' && typeof item.reason === 'string' && item.reason.trim()
      ? ultraSetupProvider(left, right) : undefined;
    if (!frames) return { match: false, kind: 'declared-difference', line: 1, left: item.name, right: 'declared difference did not apply' };
    [left, right] = frames;
    applied.push(item);
  }
  const metadata = applied.length ? { declaredDifferences: applied } : {};
  const x = left.split('\n'), y = right.split('\n');
  const nx = rules(left, a, workingIndicatorFrame), ny = rules(right, b, workingIndicatorFrame);
  for (const kind of ['text', 'sgr']) for (let i = 0; i < Math.max(x.length, y.length); i++) {
    const value = (lines, normalizeLine) => lines[i] === undefined ? null : kind === 'text' ? normalizeLine(strip(lines[i]), i) : sgr(lines[i], text => normalizeLine(text, i));
    const left = value(x, nx), right = value(y, ny);
    if (JSON.stringify(left) !== JSON.stringify(right)) return { match: false, kind, line: i + 1, left, right, ...metadata };
  }
  return { match: true, ...metadata };
}
