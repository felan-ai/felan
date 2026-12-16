import { access } from 'node:fs/promises';

const dist = new URL('../../../original/packages/ext-rtk-optimizer/dist/', import.meta.url);
try {
  await access(new URL('rtk-gain.js', dist));
} catch (error) {
  if (error.code !== 'ENOENT') throw error;
  console.error('Skipping runtime recording: the built TypeScript extension is missing.');
  process.exit(0);
}

const NOW = 1_700_000_000_000;
Date.now = () => NOW;
const load = (name) => import(new URL(`${name}.js`, dist));
const [paths, rewrite, gain, installer] = await Promise.all([
  load('runtime-path'), load('command-rewriter'), load('rtk-gain'), load('installer'),
]);

const result = (stdout = '', code = 0, stderr = '') => ({ stdout, code, stderr, killed: false });
const scenario = (responses = [], root = '/agent-storage') => {
  const contents = new Map();
  const calls = [];
  const storage = {
    root,
    readFile: async (path, options) => {
      const value = contents.get(path);
      if (!value || options?.maxBytes < value.length) throw Error(`Cannot read: ${path}`);
      return value;
    },
    mkdir: async () => {},
    listFiles: async (path, options) => [...contents.keys()].filter((file) => file.startsWith(`${path}/`)).slice(0, options?.limit),
    writeFile: async (path, bytes) => { contents.set(path, bytes); },
    remove: async (path) => { contents.delete(path); },
  };
  const runtime = {
    cwd: '/workspace',
    storage: () => storage,
    exec: async (command, args, options) => {
      calls.push({ command, args, options });
      if (responses.length === 0) throw Error('unrecorded exec');
      const response = responses.shift();
      if (typeof response === 'string') throw Error(response);
      if (typeof response === 'function') return response(command, args, contents);
      return response;
    },
  };
  return { runtime, contents, calls };
};

const pathCases = [
  ['joinRuntimePath', '/agent/storage', 'rtk-optimizer/bin/rtk'],
  ['joinRuntimePath', 'C:\\Users\\agent\\storage', 'rtk-optimizer/bin/rtk'],
  ['joinRuntimePath', 'C:/Users/agent/storage', 'rtk-optimizer/bin/rtk'],
  ['normalizeRuntimePath', '.\\src\\..\\.agents\\skills\\demo\\SKILL.md', 'C:\\Workspace\\project'],
  ['isRuntimePathUnderRoot', 'C:\\WORKSPACE\\project\\.agents\\skills\\demo\\SKILL.md', 'c:\\workspace\\project\\.agents\\skills', 'C:\\Workspace\\project'],
  ['normalizeRuntimePath', '../../skills/demo/SKILL.md', '/workspace/project'],
  ['normalizeRuntimePath', '..\\..\\..\\Ä\\ς', '\\\\SERVER\\Share\\work'],
  ['isRuntimePathUnderRoot', '/workspace/skill-not', '/workspace/skill', '/workspace'],
  ['isRuntimePathUnderRoot', '/usr/bin', '/', '/workspace'],
  ['normalizeRuntimePath', 'C:', 'C:\\Workspace\\project'],
  ['joinRuntimePath', '/', ''],
  ['isWindowsRuntimePath', 'rel\\win'],
].map(([fn, ...args]) => ({ fn, args, expected: paths[fn](...args) }));

const executable = '/agent storage/rtk-optimizer/bin/rtk';
const managed = `(PATH='/agent storage/rtk-optimizer/bin':"$PATH"; export PATH; rtk git status && rtk npm test\n\n)`;
const rewriteCases = await Promise.all([
  ['git status', undefined, result('rtk git status\n')],
  ['git status', executable, result('rtk git status && rtk npm test\n')],
  [managed, executable],
  ['rtk gain', executable],
  ['git status', executable, result('rtk git status # keep comment\n')],
  ['git status', executable, result('rtk git status \\\n')],
  ['  '],
  ['CI=1 RTK_DB_PATH=/tmp/db rtk git status'],
  ['CI=1 rtk git status'],
  ['CI="hello world" KEY=\'it\'\\\'\'s ok\' rtk git status'],
  ['rm -rf build', undefined, result('', 2, 'unsafe command')],
  ['git status', undefined, result('', 9)],
  ['git status', undefined, result('', 2, '\uFEFF')],
  ['git status', undefined, result('\uFEFF', 3)],
  ['git status', undefined, result('rtk git status', 3)],
  ['git status', undefined, result('git status')],
  ['git status', undefined, result('', 1, 'nomatch')],
  ['git status', undefined, 'cannot start'],
].map(async ([command, executable, response]) => {
  const { runtime, calls } = scenario(response === undefined ? [] : [response]);
  const decision = await rewrite.computeRewriteDecision(runtime, command, { executable });
  return {
    command, executable, response, calls,
    output: decision.changed ? decision.rewrittenCommand : null,
    warning: decision.warning,
  };
}));

const inspectCases = await Promise.all([
  ['/agent-storage', [result('', 127, 'not found'), result('rtk 1.2.3\n')]],
  ['/agent-storage', [result('', 127, 'rtk: not found'), result('', 127, 'rtk: not found')]],
  ['C:\\agent-storage', [result('rtk 1.2.3\n')]],
  ['/agent-storage', [result('rtk\uFEFF\u00a01.2.3')]],
  ['/agent-storage', [{ ...result('late'), killed: true }, 'cannot start']],
].map(async ([root, responses]) => {
  const { runtime, calls } = scenario([...responses], root);
  return { root, responses, calls, status: await rewrite.inspectRtkRuntime(runtime) };
}));

const gainModel = { provider: 'openai', id: 'gpt-4o' };
const otherModel = { provider: 'anthropic', id: 'claude' };
const gainScenario = scenario([], '/agent storage');
const gainOptions = { now: () => NOW };
const first = await gain.createRtkGainSegment(gainScenario.runtime, gainModel, gainOptions);
const second = await gain.createRtkGainSegment(gainScenario.runtime, gainModel, gainOptions);
const other = await gain.createRtkGainSegment(gainScenario.runtime, otherModel, gainOptions);
const manifests = [...gainScenario.contents].map(([path, bytes]) => [path, new TextDecoder().decode(bytes)]);
const quotedScenario = scenario([], "/agent's storage");
const quoted = await gain.createRtkGainSegment(quotedScenario.runtime, undefined, gainOptions);
const windowsScenario = scenario([], 'C:\\agent-storage');
const windows = await gain.createRtkGainSegment(windowsScenario.runtime, undefined, gainOptions);
const commands = [
  ["rtk git status && printf '%s' ok", gain.wrapCommandWithRtkGain("rtk git status && printf '%s' ok", first)],
  ['rtk git status', gain.wrapCommandWithRtkGain('rtk git status', quoted)],
];

const summary = { total_commands: 1, total_input: 8, total_output: 2, total_saved: 6 };
const summaries = [
  JSON.stringify({ summary }), '', '{}',
  JSON.stringify({ summary: { ...summary, total_commands: -1 } }),
  JSON.stringify({ summary: { ...summary, total_input: 1.5 } }),
  JSON.stringify({ summary: { ...summary, total_output: Number.MAX_SAFE_INTEGER + 1 } }),
  JSON.stringify({ summary: { ...summary, total_saved: 7 } }),
  JSON.stringify({ summary: { total_commands: 0, total_input: 1, total_output: 1, total_saved: 0 } }),
  '{"summary":{"total_commands":0e0,"total_input":-0,"total_output":0.0,"total_saved":0}}',
].map((text) => [text, gain.parseRtkGainSummary(text) ?? null]);

const responses = [
  result(JSON.stringify({ summary: { total_commands: 2, total_input: 100, total_output: 25, total_saved: 75, avg_savings_pct: 75, total_time_ms: 5, avg_time_ms: 2 } })),
  result('', 1, 'unsupported'),
  { ...result('{"summary":'), truncated: true },
  { ...result('', 143), killed: true },
];
const reads = await Promise.all(responses.map(async (response) => {
  const { runtime, contents, calls } = scenario([response]);
  const segment = await gain.createRtkGainSegment(runtime, undefined, gainOptions);
  const files = ['', '-wal', '-shm', '-journal'].map((suffix) => `${segment.relativeDatabasePath}${suffix}`);
  for (const file of files) contents.set(file, new Uint8Array([1]));
  const totals = await gain.readRtkGainSegment(runtime, '/managed/rtk', segment);
  const remaining = [...contents.keys()].sort();
  await gain.discardRtkGainSegment(runtime, segment);
  return { response, files, calls, totals: totals ?? null, remaining, afterDiscard: [...contents.keys()] };
}));

const discoveryScenario = scenario();
const segment = await gain.createRtkGainSegment(discoveryScenario.runtime, gainModel, gainOptions);
const initial = [
  'rtk-optimizer/gain/not-a-manifest.db',
  `rtk-optimizer/gain/${'a'.repeat(64)}.db`,
  `rtk-optimizer/gain/${'b'.repeat(64)}.json`,
];
for (const path of initial) discoveryScenario.contents.set(path, new Uint8Array([1]));
const discovered = await gain.discoverRtkGainSegments(discoveryScenario.runtime);
const remaining = [...discoveryScenario.contents.keys()].sort();
await gain.discardRtkGainSegment(discoveryScenario.runtime, segment);
const afterDiscard = await gain.discoverRtkGainSegments(discoveryScenario.runtime);

const pruneScenario = scenario();
const old = `rtk-optimizer/gain/${NOW - 86_400_001}-11111111-1111-4111-8111-111111111111.db`;
const pruneFiles = [old, `${old}-wal`, `rtk-optimizer/gain/${NOW - 1}-22222222-2222-4222-8222-222222222222.db`, 'rtk-optimizer/gain/keep.txt'];
for (const file of pruneFiles) pruneScenario.contents.set(file, new Uint8Array([1]));
await gain.createRtkGainSegment(pruneScenario.runtime, undefined, gainOptions);

const outputPath = /rtk-optimizer\/install-[a-f0-9-]+\.sh$/u;
const changed = scenario([(_command, args, contents) => {
  contents.set(args.at(-1).match(outputPath)[0], new TextEncoder().encode('changed'));
  return result();
}]);
const statuses = [];
const changedStatus = await installer.installManagedRtk(changed.runtime, (message) => statuses.push(message));
for (const call of changed.calls) call.args = call.args.map((arg) => arg.replace(outputPath, 'rtk-optimizer/install-<uuid>.sh'));
const windowsStatus = await installer.installManagedRtk(windowsScenario.runtime);

console.log(JSON.stringify({
  now: NOW, pathCases, rewriteCases, inspectCases,
  gain: {
    gainModel, otherModel, first, second, other, manifests, quoted, windows: windows ?? null, commands, summaries, reads,
    discovery: { initial, discovered, remaining, afterDiscard },
    prune: { files: pruneFiles, remaining: [...pruneScenario.contents.keys()].sort() },
  },
  installer: {
    directory: installer.managedRtkDirectory(changed.runtime), executable: installer.managedRtkExecutable(changed.runtime),
    windowsExecutable: installer.managedRtkExecutable(windowsScenario.runtime),
    changed: { status: changedStatus, statuses, calls: changed.calls, remaining: [...changed.contents.keys()] },
    windows: { status: windowsStatus, calls: windowsScenario.calls },
  },
}, null, 2));
