import assert from 'node:assert/strict';
import { createHash, randomUUID } from 'node:crypto';
import { existsSync, mkdirSync, readFileSync, realpathSync, writeFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { DatabaseSync } from 'node:sqlite';
import { setTimeout as sleep } from 'node:timers/promises';
import { fileURLToPath } from 'node:url';
import { FELAN_VERSION } from '../../../original/apps/felan/dist/version.js';
import { applyDeclared } from '../../tools/session-compare/normalize.mjs';
import { provider } from '../../tools/session-compare/provider.mjs';
import { connect } from '../../tools/store-copy/client.mjs';

const [mode, selected, ...only] = process.argv.slice(2);
assert(mode === 'record' && selected === 'ts' || ['compare', 'capture'].includes(mode) && selected,
  'Use record ts or compare|capture ts|<binary>, followed by optional case names.');
const bin = selected === 'ts' ? undefined : realpathSync(selected);
const fixtureRoot = join(realpathSync('/tmp'), `k44-case.${randomUUID().slice(0, 15)}`);
process.env.FELAN_POWERLINE_FIXTURE_ROOT = fixtureRoot;
await import('./isolation-root.mjs');
const { portableCodemodeDocs, rustCodemodeDocs, tsCodemodeDocs } = await import('../k15/recording.mjs');
const docsPath = bin ? rustCodemodeDocs : tsCodemodeDocs();
const { cleanup, daemon, isolate, stop } = await import('../../tools/session-compare/isolation.mjs');
const { protocolTarget } = await import('../../../original/apps/daemon/dist/daemon/target.js');
const count = 4096;
const checkout = realpathSync(fileURLToPath(new URL('../../../original/', import.meta.url)));
const declared = JSON.parse(readFileSync(new URL('../declared-differences.json', import.meta.url), 'utf8'));
const llamaRule = { serverFrames: declared.serverFrames.filter(row => row.name === 'llama-command-source') };
const used = new Set();
const root = 'e9d47b12-56da-409c-889e-5fff6d841008';
const child = '53b7f422-50c6-479a-b7c3-70326763a079';
const warm = '7710ae8e-e409-409d-a854-46b855381a93';
const model = { provider: 'm1', id: 'script' };
const thinking = 'off';
const timestamp = Date.UTC(2022, 0, 3);
const stamp = new Date(timestamp).toISOString();
const usage = { input: 12, output: 3, cacheRead: 4, cacheWrite: 5, totalTokens: 24,
  cost: { input: 0, output: 0, cacheRead: 0, cacheWrite: 0, total: 0 } };

function seed(i, session, messages, { legacy = false, extension } = {}) {
  const dir = join(i.agent, 'sessions', `--${i.work.slice(1).replaceAll('/', '-')}--`);
  mkdirSync(dir, { recursive: true, mode: 0o700 });
  const piPath = join(dir, `${stamp.replaceAll(':', '-')}_${session}.jsonl`);
  const rows = [{ type: 'session', version: 3, id: session, timestamp: stamp, cwd: i.work }];
  function append(type, fields) {
    rows.push({ type, id: rows.length.toString(16).padStart(8, '0'), parentId: rows.at(-1).type === 'session' ? null : rows.at(-1).id,
      timestamp: stamp, ...fields });
  }
  append('model_change', { provider: model.provider, modelId: model.id });
  append('thinking_level_change', { thinkingLevel: thinking });
  for (let n = 0; n < messages; n++) {
    const content = [{ type: 'text', text: `Fixture message ${n + 1}. ${'A violet bicycle. '.repeat(12)}` }];
    const common = { content, timestamp: timestamp + n };
    append('message', { message: n % 2 === 0 ? { role: 'user', ...common } : {
      role: 'assistant', ...common, api: 'openai-completions', provider: model.provider, model: model.id, usage, stopReason: 'stop',
    } });
  }
  const transcript = rows.map(row => JSON.stringify(row) + '\n').join('');
  writeFileSync(piPath, transcript, { mode: 0o600, flag: 'wx' });
  if (legacy) return piPath;
  const row = { id: session, root: session === child ? root : session,
    ...(extension ? { profile: { extensionPaths: [extension] } } : {}), ...(session === child ? { parent: root, execution: {
    request: { prompt: 'Read the fixture.', description: 'Read the fixture' }, createdAt: stamp,
    completedAt: stamp, outcome: 'completed', deliveryId: 'fixture-delivery', completionPending: false,
  } } : {}), cwd: i.work, piPath, title: '', revision: 1, updatedAt: timestamp, activityAt: timestamp,
  state: 'open', residency: 'evicted', run: { state: 'idle' }, policy: { effective: 'host-default', generation: 0 },
  branch: rows.at(-1).id, observedTip: rows.at(-1).id, model, thinking };
  const db = new DatabaseSync(join(i.agent, 'daemon-control/control.sqlite'));
  try {
    db.prepare('INSERT INTO sessions (id, ord, data) SELECT ?, COALESCE(MAX(ord), 0) + 1, ? FROM sessions')
      .run(session, JSON.stringify(row));
  } finally { db.close(); }
  return piPath;
}

function storedTranscript(i, session, piPath) {
  const db = new DatabaseSync(join(i.agent, 'daemon-control/control.sqlite'), { readOnly: true });
  try {
    const stored = db.prepare('SELECT data FROM sessions WHERE id=?').get(session);
    const revision = stored ? JSON.parse(stored.data).revision : 0;
    const transcript = readFileSync(piPath, 'utf8');
    return { revision, entries: transcript.trimEnd().split('\n').length - 1,
      bytes: Buffer.byteLength(transcript) };
  } finally { db.close(); }
}

async function get(peer, op, params, session) {
  const frame = await peer.request(op, params, session);
  assert.equal(frame.outcome, 'accepted', `${op}: ${JSON.stringify(frame.error)}`);
  return frame.result;
}

async function hello(i, daemon, peer) {
  const result = await get(peer, 'hello', { clientVersion: FELAN_VERSION, protocol: 1, kind: 'headless',
    interactionKinds: ['form'], capabilities: [], target: protocolTarget(i.resolved) });
  assert.deepEqual(result.identity, daemon.identity);
}

const stages = ['default', 'powerline', 'output-style', 'codemode', 'builtins', 'memory', 'warning', 'skills', 'extension'];

function settings(i, stage) {
  const has = name => stages.indexOf(stage) >= stages.indexOf(name);
  const config = {};
  const value = { extensionConfig: config };
  if (has('powerline')) config.powerline = { lines: [
    { segments: { directory: { enabled: true }, git: { enabled: true } } },
    { segments: { session: { enabled: true, type: 'breakdown' }, context: { enabled: true } } },
    { segments: { status: { enabled: true } } },
  ] };
  if (has('output-style')) {
    const instructionsFile = 'output-styles/local.md';
    mkdirSync(join(i.agent, 'output-styles'), { mode: 0o700 });
    writeFileSync(join(i.agent, instructionsFile), 'Use plain sentences.\n');
    config.outputStyle = { style: 'custom', instructionsFile };
  }
  if (has('codemode')) value.codemode = { mode: 'on' };
  if (has('builtins')) {
    value.builtinExtensions = { prewalk: false, backgroundBash: true, browser: true,
      markitdown: true, rtkOptimizer: true, claudeCode: true };
    value.piExtensions = { user: true, project: true, llamaCpp: true };
    Object.assign(config, { prewalk: { entryApproval: 'ask', targetThinking: 'medium' },
      codex: { fast: true, verbosity: 'low', forceCachedWebSockets: true, priority: 'ultrafast' },
      rtkOptimizer: { enabled: true, mode: 'rewrite', trackSavings: true }, askUser: { displayMode: 'inline' },
      jev: { provider: 'auto' }, browser: { authorizationPolicy: 'always-allow' },
      sessionCompaction: { method: 'classifier' } });
  }
  if (has('memory')) {
    const canonicalRoot = realpathSync(i.work);
    const key = createHash('sha256').update(canonicalRoot).digest('hex');
    const project = join(i.agent, 'memory/v1/projects', key);
    mkdirSync(project, { recursive: true, mode: 0o700 });
    writeFileSync(join(project, 'project.json'), JSON.stringify({ version: 1, canonicalRoot }));
    if (has('warning')) writeFileSync(join(project, 'control.json'), JSON.stringify({
      version: 1, generation: 1, consecutiveFailures: 3, updatedAt: stamp,
      autoDisabled: { reason: 'Three consecutive memory processing attempts failed', runId: root, at: stamp },
    }));
  }
  if (has('skills')) {
    const dir = join(i.root, 'skills/fixture');
    mkdirSync(dir, { recursive: true, mode: 0o700 });
    writeFileSync(join(dir, 'SKILL.md'), '---\nname: fixture\ndescription: Check the fixture.\n---\nRead fixture.txt.\n');
    Object.assign(value, { skills: [dir], enableSkillCommands: true });
  }
  if (has('extension')) {
    const extension = join(i.root, 'fixture-extension.mjs');
    writeFileSync(extension, 'export default function () {}\n');
    value.extensions = [extension];
  }
  return value;
}

async function run(kind, stage) {
  const i = isolate('jsonl', 'packaged', {});
  i.env.FELAN_POWERLINE_FIXTURE_ROOT = fixtureRoot;
  i.env.NODE_OPTIONS = `--import=${new URL('./isolation-root.mjs', import.meta.url).href} ${i.env.NODE_OPTIONS}`;
  const session = kind === 'child' ? child : root;
  const legacy = kind === 'legacy';
  const childFirst = kind === 'root-after-child';
  let c, scripted;
  try {
    const config = settings(i, stage);
    scripted = await provider(i, [], [], 'packaged', [], { settings: config });
    await stop((await daemon(i)).child);
    if (kind === 'child') seed(i, root, 0);
    const piPath = seed(i, session, count, { legacy, extension: config.extensions?.[0] });
    if (childFirst) seed(i, child, 0);
    const warmMemory = kind !== 'child' && stages.indexOf(stage) >= stages.indexOf('warning');
    if (warmMemory) seed(i, warm, 0);
    const tasks = join(i.agent, 'storage', 'sessions', root, 'tasks');
    mkdirSync(tasks, { recursive: true, mode: 0o700 });
    writeFileSync(join(tasks, 'state.json'), JSON.stringify({ schemaVersion: 1, revision: 1, tasks: [
      { id: 'T-000000', title: 'Read the fixture', priority: 2, status: 'pending', blockedBy: [], createdAt: stamp, updatedAt: stamp },
    ] }), { mode: 0o600, flag: 'wx' });
    if (!legacy) {
      const previous = await daemon(i);
      const peer = await connect(i.resolved.endpoint, AbortSignal.timeout(60000));
      try {
        await hello(i, previous, peer);
        const { attachmentId } = await get(peer, 'attach', { expected: previous.identity }, session);
        await get(peer, 'detach', { attachmentId }, session);
      } finally { peer.close(); await stop(previous.child); }
    }
    const { revision, entries, bytes } = storedTranscript(i, session, piPath);
    assert.equal(revision === 0, legacy);
    const d = await daemon(i, bin);
    const notifications = [];
    let last = performance.now();
    c = await connect(i.resolved.endpoint, AbortSignal.timeout(60000), frame => {
      notifications.push(frame);
      last = performance.now();
    });
    await hello(i, d, c);
    async function quiet() {
      last = performance.now();
      while (performance.now() - last < 500) await sleep(50);
    }
    if (warmMemory) {
      const { attachmentId } = await get(c, 'attach', { expected: d.identity }, warm);
      await quiet();
      await get(c, 'detach', { attachmentId }, warm);
      notifications.length = 0;
    }
    if (childFirst) {
      const { attachmentId } = await get(c, 'attach', { expected: d.identity }, child);
      await quiet();
      await get(c, 'detach', { attachmentId }, child);
      notifications.length = 0;
    }
    const { attachmentId, snapshot } = await get(c, 'attach', {
      expected: d.identity, ...(legacy ? { sessionDir: dirname(piPath) } : {}),
    }, session);
    await quiet();
    await get(c, 'detach', { attachmentId }, session);
    scripted.verify();
    const ids = new Map();
    const normalize = value => {
      if (typeof value !== 'string') return value;
      if (value.startsWith('ui:')) {
        if (!ids.has(value)) ids.set(value, `ui:${ids.size + 1}`);
        return ids.get(value);
      }
      return value.replaceAll(i.work, '$cwd').replaceAll(i.agent, '$agent').replaceAll(i.root, '$fixture');
    };
    const result = { entries, bytes, snapshotRevisionDelta: snapshot.revision - revision,
      presentation: snapshot.presentation, notifications: notifications.map(frame => ({
        revisionDelta: frame.rev - snapshot.revision, change: frame.change,
      })) };
    if (childFirst) {
      const capture = applyDeclared({
        'fixture.json': JSON.stringify({ checkout }),
        'server-frames.jsonl': JSON.stringify({ frame: { outcome: 'accepted', result: { snapshot } } }),
      }, llamaRule, used);
      const { 'server-frames.jsonl': frames } = portableCodemodeDocs(capture, docsPath);
      const { revision: _, presentation: __, history, ...fields } = JSON.parse(frames).frame.result.snapshot;
      const historyDigest = createHash('sha256').update(JSON.stringify(history.entries, (_, value) => normalize(value))).digest('hex');
      const transcript = readFileSync(piPath, 'utf8').trimEnd().split('\n').map(line => JSON.parse(line));
      const branch = id => {
        const index = transcript.findIndex(entry => entry.id === id);
        return index > count + 2 ? `<entry-${index}>` : id;
      };
      result.snapshot = { ...fields, branch: branch(fields.branch), history: { ...history, branch: branch(history.branch),
        entries: history.entries.length, digest: historyDigest } };
    }
    return JSON.stringify(result, (key, value) => childFirst && key === 'cursor' && typeof value === 'string'
      ? '<cursor>' : normalize(value), 2) + '\n';
  } finally {
    c?.close();
    scripted?.close();
    await cleanup(i);
  }
}

const kinds = ['root', 'child', 'legacy'];
const cases = stages.flatMap(stage => (['default', 'codemode', 'warning'].includes(stage)
  ? [...kinds, 'root-after-child'] : kinds).map(kind => ({ name: `${stage}-${kind}`, stage, kind })));
const chosen = cases.filter(({ name }) => !only.length || only.includes(name));
assert(!only.length || chosen.length === new Set(only).size, `Unknown case: ${only}`);
let matches = 0;
for (const { name, stage, kind } of chosen) {
  const file = new URL(`${name}.json`, import.meta.url);
  if (!only.length && mode !== 'capture' && !existsSync(file)) continue;
  try {
    const actual = await run(kind, stage);
    if (mode === 'capture') {
      console.log(JSON.stringify({ name, ...JSON.parse(actual) }));
    } else if (mode === 'record') {
      assert.deepEqual(JSON.parse(await run(kind, stage)), JSON.parse(actual), `${name} did not reproduce on TypeScript`);
      if (!existsSync(file)) writeFileSync(file, actual, { flag: 'wx' });
      else assert.equal(actual, readFileSync(file, 'utf8'), name);
      console.log(`${name} recorded and reproduced on TypeScript`);
    } else {
      assert.deepEqual(JSON.parse(actual), JSON.parse(readFileSync(file, 'utf8')), name);
      console.log(`${name} matched`);
    }
    matches++;
  } catch (error) {
    console.error(`${name}: ${error.stack}`);
    process.exitCode = 1;
  }
}
if (!process.exitCode) assert(matches > 0, 'No cases selected');
console.log(`${matches} cases ${mode === 'capture' ? 'captured' : mode === 'record' ? 'recorded twice' : 'matched'}`);
if (used.size) console.log(`Declared difference: ${[...used].join(', ')}`);
