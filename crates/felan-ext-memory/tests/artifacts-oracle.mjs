import { access, mkdir, mkdtemp, readFile, rm, writeFile } from 'node:fs/promises';
import { join } from 'node:path';

const pkg = new URL('../../../original/packages/ext-memory/dist/index.js', import.meta.url);
const target = new URL('artifacts.json', import.meta.url);
try { await access(pkg); }
catch (error) {
  if (error.code !== 'ENOENT') throw error;
  console.log('SKIP: ext-memory dist is absent');
  process.exit(0);
}
const tmp = await mkdtemp('/tmp/felan-memory-artifacts-');
try {
  for (const [key, name] of Object.entries({ HOME: 'home', FELAN_AGENT_DIR: 'agent', PI_CODING_AGENT_DIR: 'pi', TMPDIR: 'tmp' })) {
    process.env[key] = join(tmp, name);
    await mkdir(process.env[key]);
  }
  const memory = await import(pkg);
  const wrap = (fn) => {
    try { return { value: fn() }; }
    catch (error) { return { error: error.message }; }
  };
  const memoryPath = '/work/.memory';
  const targetPath = '/session/.memory';
  const artifact = memory.createEmptyMemoryArtifact(memoryPath);
  artifact.files[0].content = '\n Compact orientation 🍎 [link](pages/ops/detail.md#checks) and [[pages/ops/index.md|notes]].\n';
  artifact.files[1].content += '- [Ops](/work/.memory/pages/ops/index.md)\n';
  artifact.files.push({ path: 'pages/ops/index.md', content: '[notes](detail.md)' },
    { path: 'pages/ops/detail.md', content: '# Checks\n\n## Sources\n- session:demo\n' });
  const provenance = { memoryPath, sourceSessionIds: ['demo'] };
  const canonical = memory.createMemorySnapshot(artifact, memoryPath, provenance);
  const projected = memory.createMemoryProjectionSnapshot(canonical, targetPath);
  const artifactCases = [
    ['complete wiki', artifact, provenance],
    ['normalization', [{ path: 'pages/ops/detail.md', content: 'No source in retained memory.' }], { mode: 'read', memoryPath }],
    ['retained incomplete navigation', [{ path: 'index.md', content: '[external](https://example.com) [[missing]]' }, { path: 'summary.md', content: 'Notes' }], {}],
    ['summary links', [{ path: 'summary.md', content: '[[missing]] [relative](elsewhere.md)' }, { path: 'index.md', content: '' }], {}],
    ['provenance and path', [...artifact.files, { path: '../escape.md', content: '' }, { path: 'pages/ops/second.md', content: 'session:not-in-input' }], provenance],
    ['duplicate', [...artifact.files, artifact.files[0]], {}],
    ['malformed input', { version: 5, files: 'text' }, {}],
    ['malformed entries', [null, { path: 'summary.md', content: 3 }], {}],
    ['byte and count limits', artifact, { limits: { maxFiles: 3, maxFileBytes: 60, maxTotalBytes: 65 } }],
  ].map(([name, artifact, options]) => ({ name, artifact, options, expected: memory.validateMemoryArtifact(artifact, options) }));
  const prompts = { canonical, input: artifact, projected, memoryPath, targetPath, label: 'Team', prompt: memory.formatMemoryPromptContext(projected, 'Team'), dream: [false, true].map(classified => memory.createMemoryDreamerInstructions({ memoryPath, inputPath: '/scratch/input', label: 'team', classified })) };

  const header = { type: 'session', id: 'demo', version: 3 };
  const msg = (id, parentId, role, content) => ({ type: 'message', parentId, id, message: { role, content, ...(role === 'toolResult' ? { toolName: 'read' } : {}) } });
  const root = msg('root', null, 'user', [{ type: 'text', text: 'Keep 🍎. Bearer abcdefghijklmnop' }, { type: 'image', data: 'image-data' }]);
  const hidden = { type: 'custom_message', id: 'hidden', parentId: 'root', customType: 'felan-memory-context', content: 'exclude' };
  const assistant = msg('assistant', 'hidden', 'assistant', [{ type: 'text', text: 'Calling a tool' }, { type: 'thinking', thinking: 'exclude' }, { type: 'toolCall', id: 'call', name: 'read', arguments: { apiKey: 'fixture-secret', 'sk-abcdefghijklmnop': 'fixture redact field' } }]);
  const tool = msg('tool', 'assistant', 'toolResult', [{ type: 'text', text: 'ghp_abcdefghijklmnopqrstuvwxyz' }]);
  const model = { type: 'model_change', id: 'model', parentId: 'tool', provider: 'test', modelId: 'small' };
  const compact = { type: 'compaction', id: 'compact', parentId: 'model', summary: 'Durable summary', firstKeptEntryId: 'root', tokensBefore: 42, details: { kind: 'fixture' } };
  const leaf = { type: 'branch_summary', id: 'leaf', parentId: 'compact', summary: 'Branch summary' };
  const fork = msg('fork', 'hidden', 'user', 'Correction.');
  const entries = [root, hidden, assistant, tool, model, compact, leaf];
  const toLines = records => records.map(entry => typeof entry === 'string' ? entry : JSON.stringify(entry));
  const cp = (branch, leaf) => ({ sessionId: 'demo', sessionFile: 'legacy.jsonl', leafId: leaf, transcriptDigest: memory.digestActiveBranch(memory.removeMemoryContextEntries(branch)) });
  const current = cp(entries, 'leaf'), first = cp([root], 'root'), empty = cp([], null);
  const cases = [
    { name: 'redacts projected evidence' },
    { name: 'appended', previous: first },
    { name: 'unchanged', previous: current },
    { name: 'diverged', records: [header, ...entries, fork], checkpoint: cp([root, hidden, fork], 'fork'), previous: current },
    { name: 'reordered keys', records: [header, ...entries.map(entry => Object.fromEntries(Object.entries(entry).reverse()))] },
    { name: 'output bytes', maxOutputBytes: 80 },
    { name: 'malformed header', records: [{ ...header, id: 'foreign' }], checkpoint: empty },
    { name: 'duplicate ids', records: [header, root, root], checkpoint: empty },
    { name: 'missing parent', records: [header, assistant], checkpoint: empty },
    { name: 'cycle', records: [header, msg('a', 'b', 'user', ''), msg('b', 'a', 'user', '')], checkpoint: empty },
    { name: 'bad JSONL', records: [header, '{"secret":"dummy"'], checkpoint: empty },
    { name: 'line order', records: [header, hidden, root], checkpoint: empty },
    { name: 'replayed source shorter', replay: [header, root] },
    { name: 'replayed source changed', replay: [header, { ...root, message: { role: 'user', content: 'changed' } }, ...entries.slice(1)] },
    { name: 'current digest', checkpoint: { ...current, transcriptDigest: 'a'.repeat(64) } },
    { name: 'previous digest', previous: { ...first, transcriptDigest: 'b'.repeat(64) } },
    { name: 'cancelled', cancelled: true },
  ];
  const materializer = [];
  for (const spec of cases) {
    const test = { checkpoint: current, records: [header, ...entries], ...spec };
    const lines = toLines(test.records), replay = test.replay && toLines(test.replay);
    let pass = 0;
    const expected = await memory.materializeMemoryInputDelta({
      checkpoint: test.checkpoint, previousCheckpoint: test.previous, maxOutputBytes: test.maxOutputBytes,
      signal: test.cancelled ? AbortSignal.abort() : undefined,
      lines: async function* () { yield* (++pass === 2 && replay ? replay : lines); },
    });
    materializer.push({ ...test, records: undefined, lines, replay, expected });
  }
  const date = '2026-01-01T00:00:00.000Z';
  const session = {
    checkpoint: current, metadataPath: 'sessions/demo/metadata.json', transcriptPath: 'sessions/demo/transcript.jsonl',
    materializedDigest: 'f'.repeat(64), byteLength: 900, redactionCount: 0,
    projection: { version: 1, relation: 'appended', includedEntryCount: 5, evidenceRecordCount: 4, removedEntryCount: 2, previousCheckpoint: first },
  };
  const other = { ...session, checkpoint: { ...empty, sessionId: 'A-root', leafId: null }, projection: undefined };
  const manifest = { version: 1, createdAt: date, baseMemoryFingerprint: 'a'.repeat(64), sessions: [session, other] };
  const manifests = [
    ['valid', manifest], ['version', { ...manifest, version: 8 }], ['date', { ...manifest, createdAt: 'impossible' }],
    ['fingerprint', { ...manifest, baseMemoryFingerprint: 'bad' }], ['sessions', { ...manifest, sessions: null }],
    ...[
      ['path', { transcriptPath: '../escape.jsonl' }], ['duplicate', {}, [session]], ['digest', { materializedDigest: '?' }],
      ['count', { byteLength: 4.5 }], ['projection relation', { projection: { ...session.projection, relation: 'other' } }],
      ['projection count', { projection: { ...session.projection, includedEntryCount: -1 } }],
      ['previous identity', { projection: { ...session.projection, previousCheckpoint: { ...first, sessionId: 'other' } } }],
    ].map(([name, changes, extra = []]) => [name, { ...manifest, sessions: [{ ...session, ...changes }, ...extra] }]),
  ].map(([name, input]) => ({ name, input, expected: wrap(() => memory.parseMemoryInputManifest(input)) }));
  const createManifest = [manifest, { ...manifest, baseMemoryFingerprint: 'bad' }].map(input => ({ input, expected: wrap(() => memory.createMemoryInputManifest(input)) }));
  const expected = JSON.stringify({ artifactCases, prompts, materializer, manifests, createManifest }, null, 2) + '\n';
  if (process.argv.includes('--write')) await writeFile(target, expected);
  else if (await readFile(target, 'utf8') !== expected) throw Error('Memory artifacts oracle differs');
  else console.log(`Memory artifacts oracle: ${artifactCases.length} artifact, ${materializer.length} materialization, ${manifests.length + createManifest.length} manifest cases`);
} finally { await rm(tmp, { recursive: true, force: true }); }
