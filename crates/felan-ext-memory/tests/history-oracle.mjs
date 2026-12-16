import { createHash } from 'node:crypto';
import { execFileSync } from 'node:child_process';
import { access, mkdir, mkdtemp, readFile, realpath, rm, symlink, unlink, utimes, writeFile } from 'node:fs/promises';
import { basename, dirname, join } from 'node:path';

const pkg = new URL('../../../original/packages/ext-memory/dist/local/', import.meta.url);
const core = new URL('../../../original/packages/agent-core/dist/index.js', import.meta.url);
const target = new URL('history.json', import.meta.url);
try { await Promise.all([access(new URL('history.js', pkg)), access(core)]); }
catch (error) {
  if (error.code !== 'ENOENT') throw error;
  console.log('SKIP: ext-memory or agent-core dist is missing');
  process.exit(77);
}
const root = await realpath(await mkdtemp('/tmp/felan-memory-history-'));
try {
  for (const [key, name] of Object.entries({ HOME: 'home', FELAN_AGENT_DIR: 'agent', PI_CODING_AGENT_DIR: 'pi', TMPDIR: 'tmp' })) {
    process.env[key] = join(root, name);
    await mkdir(process.env[key]);
  }
  const { HostAgentRuntime } = await import(core);
  const { listLocalSessionHistory, readMemoryHistorySnapshot, safeMemoryText } = await import(new URL('history.js', pkg));
  const { resolveLocalMemoryProject, localMemoryProjectDirectory } = await import(new URL('project.js', pkg));
  const { memoryTranscriptPages } = await import(new URL('transcript-pages.js', pkg));
  const { createMemoryPresentation } = await import(new URL('ui.js', pkg));
  const cwd = join(root, 'workspace');
  const agentDir = join(root, 'agent');
  const sessionDir = join(root, 'sessions');
  const viewDir = join(root, 'view');
  const other = join(root, 'other');
  await Promise.all([mkdir(cwd), mkdir(other)]);
  const runtime = new HostAgentRuntime(cwd, { pathAccess: 'host', sessionStorageRoot: sessionDir, agentStorageRoot: agentDir });
  const timestamp = '2026-03-04T05:06:07.345Z';
  const projects = await Promise.all([cwd, other].map(path => resolveLocalMemoryProject({ runtime }, path)));
  const keys = ['$WORKSPACE_KEY', '$OTHER_KEY'];
  const normalize = value => {
    if (value instanceof Date) return value.toISOString();
    if (typeof value === 'string') {
      let text = value.replaceAll(root, '$ROOT');
      projects.forEach((project, index) => { text = text.replaceAll(project.key, keys[index]); });
      return text;
    }
    if (Array.isArray(value)) return value.map(normalize);
    if (value && typeof value === 'object') return Object.fromEntries(Object.entries(value).map(([key, item]) => [key, normalize(item)]));
    return value;
  };
  const digest = value => createHash('sha256').update(JSON.stringify(normalize(value))).digest('hex');
  const sessions = {
    async list({ scope }, { cursor }) {
      const id = `${scope}-${cursor ?? 'first'}`;
      return {
        items: [{ id, cwd, title: id, updatedAt: Date.parse(timestamp) }],
        ...(cursor ? {} : { nextCursor: 'second' }),
      };
    },
  };
  const environment = { runtime, sessions };
  const metadata = (id, index, info) => ({
    version: 1, kind: 'memory', sessionId: id, sessionFile: `${id}.jsonl`, projectKey: projects[index].key,
    projectRoot: projects[index].canonicalRoot, startedAt: timestamp, status: 'failed', phase: 'model', checkpoints: [], baseFingerprint: 'fixture', ...info,
  });
  const entry = (type, id, parentId, data) => ({ type, id, parentId, timestamp, ...data });
  const msg = (id, parentId, role, content, extra) => entry('message', id, parentId, { message: { role, content, timestamp: Date.parse(timestamp), ...extra } });
  const mem = (id, parentId, data) => entry('custom', id, parentId, { customType: 'felan-memory-run', data });
  const inputs = [];
  const expand = value => {
    if (Array.isArray(value)) return value.map(expand);
    if (value?.$repeat) return value.$repeat[0].repeat(value.$repeat[1]);
    if (value && typeof value === 'object') return Object.fromEntries(Object.entries(value).map(([key, item]) => [key, expand(item)]));
    return value;
  };
  const encode = (input) => input.entries.map(value => typeof value === 'string' ? value : JSON.stringify(expand(value))).join('\n') + '\n' + (input.tail ? '{'.repeat(input.tail) : '');
  async function run(dir, id, n, entries, manifest, { index = 0, tail, header, malformedManifest } = {}) {
    const path = join(dir, 'memory', `${id}.jsonl`);
    const project = projects[index];
    const manifestPath = join(localMemoryProjectDirectory(agentDir, project), 'runs', id, 'manifest.json');
    const input = {
      path, manifestPath, modifiedAt: Date.parse(timestamp) - 345 + n * 1000,
      entries: [{ type: 'session', version: 3, id, timestamp, cwd: project.canonicalRoot, ...header }, ...entries],
      ...(tail ? { tail } : {}), ...(manifest ? { manifest } : {}), ...(malformedManifest ? { malformedManifest } : {}),
    };
    inputs.push(input);
    await mkdir(dirname(path), { recursive: true });
    await writeFile(path, encode(input));
    await utimes(path, input.modifiedAt / 1000, input.modifiedAt / 1000);
    if (manifest || malformedManifest) {
      await mkdir(dirname(manifestPath), { recursive: true });
      await writeFile(manifestPath, malformedManifest ?? JSON.stringify(manifest));
    }
    return input;
  }
  const error = 'apiKey: case-secret; Bearer abc; sk-abcdefgh\n<pre>private</pre>\x00';
  const valid = await run(sessionDir, 'detailed', 9, [
    msg('first', null, 'user', 'Project #hello\t[read] <www>& 🍎'),
    msg('invalid', 'first', 'assistant', null),
    'this is malformed',
    msg('second', 'invalid', 'assistant', [{ type: 'image', data: 'IMAGE_DATA' }, { type: 'toolCall', id: 'tool', name: 'read_file', arguments: { path: 'index.md' } }]),
    msg('third', 'second', 'toolResult', [{ type: 'text', text: 'Tool output <b>&' }], { toolName: 'read_file', toolCallId: 'tool', isError: true }),
    entry('branch_summary', 'branch', 'third', { summary: 'Retained branch notes', fromId: 'second' }),
    entry('custom_message', 'custom', 'branch', { customType: 'test', content: 'custom context', display: false }),
    mem('meta-invalid', 'custom', metadata('bad-run', 0)),
    mem('meta', 'meta-invalid', metadata('detailed', 0, { status: 'worker_completed' })),
  ], metadata('detailed', 0, { phase: 'validate', finishedAt: timestamp, model: { provider: 'fixture', id: 'model' }, error }),
  { header: { parentSession: 'original.jsonl' } });
  await run(sessionDir, 'other-project', 8, [], metadata('other-project', 1, { status: 'started', phase: 'materialize' }), { index: 1 });
  const truncated = await run(sessionDir, 'truncated', 7, [msg('user', null, 'user', 'A retained prompt')], undefined, { tail: 16 * 1024 * 1024, malformedManifest: '{invalid JSON' });
  await run(sessionDir, 'orphan', 6, [msg('user', null, 'user', 'A recovered prompt'), entry('context_edit', 'broken', 'user', { targetId: 'user' }), mem('meta', 'broken', metadata('orphan', 0))]);
  await run(sessionDir, 'compact', 3, [msg('old', null, 'user', 'Older content'), msg('kept', 'old', 'user', 'Kept user prompt'),
    entry('compaction', 'compact', 'kept', { summary: 'Compact notes', tokensBefore: 12, firstKeptEntryId: 'kept', systemMessage: { role: 'system', content: 'Compact system', timestamp: 0 } }),
    msg('answer', 'compact', 'assistant', 'Original answer'), entry('context_edit', 'edit', 'answer', { targetId: 'answer', replacement: { content: 'Edited answer' } }),
  ], { ...metadata('compact', 0), projectRoot: other }, { header: { timestamp: 'invalid' } });
  const missing = await run(sessionDir, 'missing', 5, []);
  const changed = await run(sessionDir, 'changed', 4, []);
  await run(sessionDir, 'unsafe-id', 10, [], undefined, { header: { id: '../unsafe' } });
  await run(sessionDir, 'bad-directory', 11, [], undefined, { header: { cwd: 'bad\x00directory' } });
  const specials = [];
  if (process.platform !== 'win32') {
    specials.push({ link: join(sessionDir, 'memory', 'link.jsonl'), target: valid.path });
    await symlink(valid.path, specials[0].link);
    specials.push({ fifo: join(sessionDir, 'memory', 'pipe.jsonl') });
    execFileSync('mkfifo', [specials[1].fifo]);
  }
  const options = { cwd, agentDir, sessionDir };
  const catalog = [];
  for (const variant of [{}, { memoryLimit: 2 }, { memoryLimit: 0, memoryOnly: true }, { memoryOnly: true }, { sessionDir: join(root, 'missing-directory') }]) {
    const history = await listLocalSessionHistory(environment, { ...options, ...variant });
    catalog.push({ variant, expected: { current: history.currentSessions.map(row => row.id), all: history.allSessions.map(row => row.id), memory: [...history.memorySessions.values()].map(({ allMessagesText, ...row }) => ({ ...row, allMessagesTextDigest: digest(allMessagesText) })), truncated: history.memorySessionsTruncated ?? false } });
  }
  const rows = await listLocalSessionHistory(environment, options);
  await unlink(missing.path);
  const replacedHeader = { ...changed.entries[0], id: 'replaced' };
  await writeFile(changed.path, JSON.stringify(replacedHeader) + '\n');
  const previews = [];
  for (const session of rows.memorySessions.values()) {
    const before = await readFile(session.path).catch(error => error.code);
    const { session: _, ...snapshot } = await readMemoryHistorySnapshot(environment, session);
    const after = await readFile(session.path).catch(error => error.code);
    const pages = memoryTranscriptPages({ session, ...snapshot });
    previews.push({ id: session.id, unchanged: typeof before === 'string' ? before === after : before.equals(after), snapshot, pages });
  }
  for (let n = 0; n < 42; n++) {
    const id = 'view-' + String(n).padStart(2, '0');
    const entries = [];
    if (n === 0) {
      let parent = null;
      for (let i = 0; i < 10; i++) {
        const user = `user${i}`, assistant = `assistant${i}`, tool = `tool${i}`;
        entries.push(msg(user, parent, 'user', i === 0 ? 'Every run, only oldest.' : { $repeat: ['x', 9100] }),
          msg(assistant, user, 'assistant', [{ type: 'text', text: { $repeat: ['x', 9100] } }, { type: 'toolCall', id: tool, name: 'read_file', arguments: {} }]),
          msg(tool, assistant, 'toolResult', [{ type: 'text', text: { $repeat: ['π', 9000] } }], { toolCallId: tool, toolName: 'read_file' }));
        parent = tool;
      }
    } else entries.push(msg('first', null, 'user', 'Every run.'));
    await run(viewDir, id, n, entries, undefined);
  }
  const normalizeElement = element => normalize({ ...element, id: '$ELEMENT',
    ...(element.items ? { items: element.items.map((row, i) => ({ ...row, id: `$ITEM${i}` })) } : {}),
    ...(element.kind === 'document' ? { markdown: digest(element.markdown), hint: { ...element.hint, data: digest(element.hint.data) } } : {}),
  });
  const ui = [];
  for (const [name, dir, actions] of [
    ['empty', join(root, 'missing-directory'), [{ id: 'refresh' }, { id: 'query', query: 'nothing' }, { id: 'close' }]],
    ['history paging and search', viewDir, [{ id: 'query', query: ' missing ' }, { id: 'query', query: ' every RUN ' }, { id: 'next' }, { id: 'previous' },
      { id: 'query', query: 'only oldest' }, { id: 'inspect', item: 0 }, { id: 'next' }, { id: 'previous' }, { id: 'back' }, { id: 'refresh' }, { id: 'query', query: '' }, { id: 'close' }]],
  ]) {
    const screens = [];
    let closes = 0;
    let index = 0;
    const presentation = createMemoryPresentation({ ui: {
      async present(element, { onAction }) {
        const step = actions[index++];
        if (!step || !element.actions.some(action => action.id === step.id)) throw new Error(`Unexpected ${name} step ${index}: ${step?.id}`);
        screens.push(normalizeElement(element));
        await onAction({ actionId: step.id, outcome: step.id === 'close' ? 'cancel' : 'submit', itemId: element.items?.[step.item]?.id, values: { query: step.query } });
        return { async close() { closes++; } };
      },
    } }, environment);
    await presentation.showHistory({ cwd, sessionManager: { getSessionDir: () => dir } }, agentDir, 'status fixture', new AbortController().signal);
    ui.push({ name, dir, actions, screens: screens.map(screen => screen.kind === 'document' ? screen : digest(screen)), closes });
  }
  const result = normalize({ timestamp, inputs, specials, catalog, previews, mutations: { delete: missing.path, replace: { path: changed.path, header: replacedHeader } }, ui,
    diagnostic: { error, safe: safeMemoryText(error) }, sizes: { truncated: truncated.tail },
  });
  const json = JSON.stringify(result, null, 2) + '\n';
  if (process.argv.includes('--write')) await writeFile(target, json);
  else if (await readFile(target, 'utf8') !== json) throw new Error('Memory history oracle output differs from history.json.');
  console.log(`Memory history oracle: ${catalog.length} catalogs, ${previews.length} previews, ${ui.flatMap(c => c.screens).length} UI screens.`);
} finally {
  await rm(root, { force: true, recursive: true });
}
