import assert from 'node:assert/strict';
import { mkdirSync, readFileSync, utimesSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { setTimeout as delay } from 'node:timers/promises';
import { transcript } from '../../../original/perf/fixtures.mjs';
import { resources } from '../perf-compare/daemon.mjs';
import { statistics } from '../perf-compare/report.mjs';
import { normalize } from '../tui-compare/normalize.mjs';
import { control, daemonPid, session, transcriptPath, waitFor } from './fixture.mjs';
import { difference } from './screen.mjs';
import { ms } from './terminal.mjs';

export const full = { turns: 300, deltas: 20000, tools: 32, keys: 200, draft: 2000, pages: 50, idleMs: 30000 };
export const smoke = { turns: 24, deltas: 128, tools: 2, keys: 12, draft: 2000, pages: 2, idleMs: 250 };
export const settings = { settings: { builtinExtensions: { powerline: false }, compaction: { enabled: false } } };
const historyId = 'c0ffee00-cafe-4000-8000-0123456789ab';
const historyMarker = n => `HISTORY-${String(n).padStart(3, '0')}`;
const readId = n => `b3-read-${n}`;
const fileText = 'A violet bicycle.';
const end = { stream: 'STREAM COMPLETE B3', tools: 'TOOLS COMPLETE B3' };
const prompt = { stream: 'Show the long scripted reply.', tools: 'Read the local fixture repeatedly.' };
const flatten = text => text.split('\n').map(line => line.trim()).join('');

function streamPart(index, n) {
  if (index >= n - end.stream.length) return end.stream[index - n + end.stream.length];
  return 'visible synthetic words '[index % 'visible synthetic words '.length];
}

export function scenario(name, config) {
  const provider = name === 'stream' ? [{ parts: Array.from({ length: config.deltas }, (_, index) => ({
    text: streamPart(index, config.deltas), ...(index && index % 64 === 0 && { delay: 1 }),
  })) }] : name === 'tools' ? [{ startDelay: 100, finish: 'tool_calls', offeredTools: ['read'],
    parts: Array.from({ length: config.tools }, (_, n) => ({ tool: 'read', args: { path: 'fixture.txt' }, id: readId(n) })) },
    { parts: [{ text: end.tools }] }] : [];
  return { provider, model: settings, files: name === 'tools' ? { 'fixture.txt': `${fileText}\n` } : {} };
}

export function seedHistory(side, turns) {
  const directory = join(side.agent, 'sessions', `--${side.workspace.slice(1).replaceAll('/', '-')}--`);
  mkdirSync(directory, { recursive: true, mode: 0o700 });
  const epoch = 1700000000000, timestamp = new Date(epoch).toISOString();
  const rows = [{ type: 'session', id: historyId, cwd: side.workspace, version: 3, timestamp }];
  let parentId = null, turn = 0;
  const add = (type, data) => {
    const id = rows.length.toString(16).padStart(8, '0');
    rows.push({ type, id, parentId, timestamp: new Date(epoch + rows.length).toISOString(), ...data });
    parentId = id;
  };
  add('model_change', { provider: 'm1', modelId: 'script' });
  add('thinking_level_change', { thinkingLevel: 'off' });
  for (const { role, content, timestamp } of transcript(turns)) {
    const message = { role, content, timestamp };
    if (role === 'assistant') {
      const tool = content.some(part => part.type === 'tool_call');
      Object.assign(message, { api: 'openai-completions', provider: 'm1', model: 'script', stopReason: tool ? 'toolUse' : 'stop',
        usage: { input: 50, output: 20, cacheRead: 0, cacheWrite: 0, totalTokens: 70, cost: { input: 0, output: 0, cacheRead: 0, cacheWrite: 0, total: 0 } },
        content: content.map(part => part.type === 'tool_call' ? { ...part, type: 'toolCall' } : part.type === 'thinking'
          ? { type: 'thinking', thinking: part.text } : { ...part, text: `${part.text}\n\n${historyMarker(++turn)}` }) });
    } else if (role === 'tool') {
      const [part] = content;
      Object.assign(message, { role: 'toolResult', toolCallId: part.id, toolName: 'read', isError: false, content: [{ type: 'text', text: part.text }] });
    }
    add('message', { message });
  }
  assert.equal(turn, turns);
  const file = join(directory, `${timestamp.replace(/[:.]/g, '-')}_${historyId}.jsonl`);
  writeFileSync(file, rows.map(row => JSON.stringify(row) + '\n').join(''), { flag: 'wx' });
  utimesSync(file, new Date(epoch), new Date(epoch));
  return historyId;
}

const metric = (value, unit) => { assert(Number.isFinite(value) && value >= 0, `Invalid ${unit} sample: ${value}`); return { value, unit }; };
const cpu = (a, b) => metric(Math.round((b.cpu - a.cpu) * 1e4) / 1e4, 's');
const screen = (term) => {
  assert.equal(term.screen.unknown.size, 0, `Unhandled terminal controls: ${[...term.screen.unknown]}`);
  return normalize(term.text, term.side);
};

export async function ready(term, historyTurns, signal) {
  const { side } = term;
  const readyText = historyTurns ? historyMarker(historyTurns) : 'Felan Code';
  const onboarding = () => term.text.includes('Manage optional extensions');
  let dismissed = false;
  const visible = async () => {
    if (onboarding()) {
      if (!dismissed && term.text.includes('Esc decide later')) { dismissed = true; await term.send('\x1b'); }
      return false;
    }
    if (term.error) throw term.error;
    return term.text.includes(readyText);
  };
  try {
    await waitFor(async () => {
      if (!await visible() || !(side.sessionId = session(side))) return;
      side.status ??= await control(side);
      const { active, state } = await side.status.status();
      return state === 'ready' && active.attachments > 0 && active.work === 0;
    }, signal, 'Rendered, attached and idle');
    const attached = await term.send('');
    await term.stable(450);
    const at = Math.max(attached, term.frame.at);
    const local = resources(term.pid), daemon = resources(daemonPid(side));
    return { screen: screen(term), metrics: { first: metric(ms(term.first - term.started), 'ms'),
      ready: metric(ms(at - term.started), 'ms'), bytes: metric(term.bytes, 'B'), rss: metric(local.rss, 'bytes'),
      combined: metric(local.rss + daemon.rss, 'bytes') } };
  } catch (error) { side.status?.close(); throw error; }
}

function editorText(index) {
  let n = 0x5eed1234;
  return Array.from({ length: index }, () => {
    n ^= n << 13; n ^= n >>> 17; n ^= n << 5;
    return 'abcdefghijklmnopqrstuvwxyz0123456789'[(n >>> 0) % 36];
  }).join('');
}

export async function type(term, count, draft) {
  if (draft) {
    for (let offset = 0; offset < draft; offset += 500) {
      const marker = `DraftBenchMarker${offset}`;
      const prefill = 'a'.repeat(Math.min(500, draft - offset) - marker.length) + marker;
      await term.send(`\x1b[200~${prefill}\x1b[201~`);
      await term.wait(() => flatten(term.text).includes(marker), `Draft paste at ${offset}`);
    }
  }
  const text = 'EchoAnchor' + editorText(count);
  await term.send('EchoAnchor');
  await term.wait(() => flatten(term.text).includes('EchoAnchor'), 'Editor anchor');
  const samples = [];
  for (let i = 'EchoAnchor'.length; i < text.length; i++) {
    const before = term.frame.at;
    const after = term.send(text[i]);
    const marker = text.slice(i - 9, i + 1);
    const frame = await term.wait(() => term.frame?.at > before && flatten(term.text).includes(marker) && term.frame, `Editor echo ${i}`, 3000);
    samples.push(ms(frame.at - await after));
  }
  await term.stable(150);
  const { median, p95 } = statistics(samples);
  return { screen: screen(term), samples, metrics: { median: metric(median, 'ms'), p95: metric(p95, 'ms') } };
}

function rows(side) {
  return readFileSync(transcriptPath(side), 'utf8').trimEnd().split('\n').map(line => JSON.parse(line));
}

export async function reply(term, name, config, signal) {
  const before = resources(term.pid), bytes = term.bytes;
  const started = term.send(`${prompt[name]}\r`);
  const marker = end[name].replaceAll(' ', '');
  await term.wait(() => term.text.replace(/\s/g, '').includes(marker), `${name} output`, 20000);
  await waitFor(async () => (await term.side.status.status()).active.work === 0, signal, `${name} idle`, 5000);
  const final = await term.stable(450), after = resources(term.pid);
  assert(term.text.replace(/\s/g, '').includes(marker), `${name} reply is missing from the final viewport`);
  term.side.model.verify();
  const messages = rows(term.side).filter(row => row.type === 'message').map(row => row.message);
  const text = messages.at(-1)?.content?.map(part => part.text).join('');
  if (name === 'stream') {
    assert.equal(text, Array.from({ length: config.deltas }, (_, index) => streamPart(index, config.deltas)).join(''), 'Persisted stream differs');
  } else {
    assert.equal(text, end.tools);
    const calls = messages.filter(message => message.role === 'toolResult');
    assert.equal(calls.length, config.tools);
    assert.deepEqual(calls.map(call => call.toolCallId).sort(), Array.from({ length: config.tools }, (_, n) => readId(n)).sort());
    assert(calls.every(call => !call.isError && call.content.some(part => part.text?.includes(fileText))), 'Read did not return fixture text');
  }
  return { screen: screen(term), metrics: { cpu: cpu(before, after), bytes: metric(term.bytes - bytes, 'B'),
    ...(name === 'stream' && { wall: metric(ms(final.at - await started), 'ms') }) } };
}

export async function page(term, count, historyTurns) {
  const before = resources(term.pid), bytes = term.bytes, start = screen(term);
  let up;
  for (const [key, dir] of [['\x1b[5~', 'up'], ['\x1b[6~', 'down']]) {
    for (let i = 0; i < count; i++) {
      const previous = term.frame.at;
      await term.send(key);
      await term.wait(() => term.frame.at > previous, `Page ${dir} ${i + 1}/${count}`, 3000);
    }
    if (dir === 'up') {
      assert(!term.text.includes(historyMarker(historyTurns)), 'PageUp did not leave the latest turn');
      up = screen(term);
    }
  }
  assert(term.text.includes(historyMarker(historyTurns)), 'PageDown did not return to the latest turn');
  try { await term.wait(() => screen(term) === start, 'Restored history viewport', 3000); }
  catch (error) {
    const diff = difference(start, screen(term));
    if (!diff) throw error;
    throw Error(`History round trip line ${diff.line}, column ${diff.column}: expected ${JSON.stringify(diff.expected)}, got ${JSON.stringify(diff.actual)}`);
  }
  return { screen: screen(term), up, metrics: { cpu: cpu(before, resources(term.pid)), bytes: metric(term.bytes - bytes, 'B') } };
}

export async function idle(terms, idleMs, signal, record) {
  await delay(idleMs > 1000 ? 3000 : 100, undefined, { signal });
  const starts = terms.map(term => ({ term, before: resources(term.pid), at: performance.now(), screen: screen(term) }));
  await delay(idleMs, undefined, { signal });
  for (const { term, before, at, screen: expected } of starts) await record(term, () => {
    if (term.error) throw term.error;
    const used = cpu(before, resources(term.pid)), seconds = (performance.now() - at) / 1000;
    assert.equal(screen(term), expected, 'Idle client changed its screen');
    term.side.model.verify();
    return { screen: expected, metrics: { cpu: used, percent: metric(used.value * 100 / seconds, '% core'), window: metric(seconds, 's') } };
  });
}
