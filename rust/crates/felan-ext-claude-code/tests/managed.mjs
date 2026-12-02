import assert from 'node:assert/strict';
import { existsSync } from 'node:fs';
import { readFile, writeFile } from 'node:fs/promises';
import { fileURLToPath } from 'node:url';

const dist = new URL('../../../../packages/ext-claude-code/dist/', import.meta.url);
if (!existsSync(new URL('managed/index.js', dist))) {
  console.error('Skipping managed Claude SDK oracle: built TypeScript dist is missing');
  process.exit(77);
}
const { installManagedClaudeAgentSdk: install, inspectClaudeCodeRuntime: inspect,
  MANAGED_CLAUDE_AGENT_SDK_VERSION: version } = await import(new URL('managed/index.js', dist));
const { CLAUDE_AGENT_SDK_ENTRY_FILE: entry, CLAUDE_AGENT_SDK_ENTRY_SOURCE: entrySource } =
  await import(new URL('sdk/runtime.js', dist));
const lock = JSON.parse(await readFile(new URL('managed/agent-sdk-package-lock.json', dist), 'utf8'));
const deps = lock.packages[''].dependencies;
const sdk = '@anthropic-ai/claude-agent-sdk';
const target = `claude-code/agent-sdk-${version}`;
const suffix = process.platform === 'linux' && !process.report.getReport().header.glibcVersionRuntime ? '-musl' : '';
const host = `${process.platform}/${process.arch}${suffix}`;
const binary = `${sdk}-${process.platform}-${process.arch}${suffix}`;
const wrongBinary = `${sdk}-${process.platform}-${process.arch === 'arm64' ? 'x64' : 'arm64'}${suffix}`;
const missing = path => ({ code: 'ENOENT', message: `Missing ${path}` });
const denied = { code: 'EACCES', message: 'permission denied' };
const success = { code: 0, stdout: '', stderr: '', killed: false };
const failed = { ...success, code: 1, stderr: '\u001b[33mOffline\u001b[0m\nfixture' };
const stage = name => `${target}.staging-${name}`;

class MemoryRuntime {
  cwd = '/workspace';
  trace = [];
  contents = new Map();
  directories = new Map();
  storageCalls = 0;
  stage = undefined;
  logger = { warn: message => this.record(['warn', message]) };

  constructor(options) {
    this.options = options;
    this.kind = options.kind ?? 'host';
    this.root = options.root ?? '/agent-storage';
    this.files = options.noMove ? undefined : {
      inspect: async absolute => {
        const path = this.relative(absolute);
        if (options.sweepFailure === 'inspect' && path === stage('failure'))
          return this.reject(['inspect', path], denied);
        const found = this.directories.has(path);
        const age = this.directories.get(path) ?? 0;
        const kind = found ? 'directory' : 'file';
        this.record(['inspect', path], { kind, age });
        return { kind, size: 0, identity: path, modifiedAt: age === 'non-finite' ? -Infinity : Date.now() - age };
      },
      move: async (from, to) => {
        const source = this.relative(from);
        const destination = this.relative(to);
        assert.equal(destination, target);
        assert.equal(this.contents.get(`${source}/${entry}`), entrySource);
        assert(!this.contents.has(`${destination}/existing`));
        if (options.promotionFails) return this.reject(['move', source, destination], { message: 'rename failed' });
        this.record(['move', source, destination]);
        assert(this.directories.delete(source));
        this.directories.set(destination, 0);
        for (const [path, content] of this.contents) {
          if (path.startsWith(`${source}/`)) {
            this.contents.set(destination + path.slice(source.length), content);
            this.contents.delete(path);
          }
        }
      },
    };
    for (const state of options.initial ?? []) {
      if (state === 'old') this.complete('claude-code/agent-sdk-0.2.9', '0.2.9');
      else if (state === 'partial') this.contents.set(`${target}/existing`, 'preserved');
      else if (state === 'entry-only') this.contents.set(`${target}/${entry}`, entrySource);
      else if (state === 'entry-missing') this.manifests(target);
      else if (state === 'complete') this.complete(target);
      else if (state === 'completed-staging') this.complete(stage('old'));
      else assert.fail(`Unknown fixture state ${state}`);
    }
    for (const [path, age] of options.stages ?? []) {
      if (age === 'file') this.contents.set(path, 'not a directory');
      else {
        this.complete(path);
        this.directories.set(path, age);
      }
    }
    if (options.edits) {
      for (const [path, content] of options.edits) {
        if (content === null) this.contents.delete(path);
        else this.contents.set(path, content);
      }
    }
  }

  normalize(value) {
    const text = JSON.stringify(value).replaceAll(wrongBinary, '$wrong-platform')
      .replaceAll(binary, '$platform').replaceAll(`for ${host}:`, 'for $host:');
    return JSON.parse(this.stage
      ? text.replaceAll(this.stage, '$staging').replaceAll(this.stage.slice('claude-code/'.length), '$staging-name')
      : text);
  }

  record(request, response = null) {
    this.trace.push(this.normalize([request, response]));
    return response;
  }

  reject(request, error) {
    this.record(request, { error });
    throw Object.assign(new Error(error.message), { code: error.code });
  }

  relative(absolute) {
    const prefix = this.root.endsWith('/') ? this.root : `${this.root}/`;
    assert(absolute.startsWith(prefix));
    return absolute.slice(prefix.length);
  }

  manifests(directory, versions = {}) {
    for (const [name, pin] of Object.entries({ ...deps, ...versions })) {
      this.contents.set(`${directory}/node_modules/${name}/package.json`, JSON.stringify({ version: pin }));
    }
  }

  platform(directory, name = binary, pin = version, haveBinary = true) {
    this.contents.set(`${directory}/node_modules/${name}/package.json`, JSON.stringify({ version: pin }));
    if (haveBinary) this.contents.set(`${directory}/node_modules/${name}/claude`, 'fake binary');
  }

  complete(directory, pin = version) {
    this.directories.set(directory, 0);
    this.manifests(directory, { [sdk]: pin });
    this.platform(directory);
    this.contents.set(`${directory}/${entry}`, entrySource);
  }

  storage(scope) {
    assert.equal(scope, 'agent');
    this.storageCalls++;
    return {
      root: this.root,
      readFile: async path => {
        const content = this.contents.get(path);
        if (content === undefined) return this.reject(['read', path], missing(path));
        return Buffer.from(this.record(['read', path], content));
      },
      listFiles: async (path, { pattern, includeDirectories = false, recursive = false, limit = null }) => {
        const request = ['list', path, pattern, includeDirectories, recursive, limit];
        if (pattern === 'agent-sdk-*.staging-*') {
          if (this.options.sweepFailure === 'list') return this.reject(request, denied);
          if (this.options.sweepFailure === 'missing') return this.reject(request, missing(path));
          if (this.options.listing) return this.record(request, this.options.listing);
        }
        if (path === 'claude-code') {
          return this.record(request, [...new Set([...this.directories.keys(), ...this.contents.keys()])]
            .filter(value => value.startsWith('claude-code/'))
            .map(value => value.slice('claude-code/'.length))
            .filter(value => pattern === 'agent-sdk-*' ? /^agent-sdk-[^/]+$/.test(value) : /^agent-sdk-[^/]+\.staging-[^/]+$/.test(value)));
        }
        return this.record(request, this.contents.has(`${path}/claude`) ? ['claude'] : []);
      },
      mkdir: async (path, { recursive }) => {
        assert(path.startsWith(`${target}.staging-`));
        assert.match(path.slice(`${target}.staging-`.length), /^[a-f0-9-]{36}$/);
        this.stage = path;
        this.directories.set(path, 0);
        this.record(['mkdir', path, recursive]);
      },
      writeFile: async (path, bytes) => {
        const content = Buffer.from(bytes).toString();
        if (path.endsWith('/package-lock.json')) {
          assert.equal(content, `${JSON.stringify(lock, null, 2)}\n`);
          this.record(['write-lock', path]);
        } else this.record(['write', path, content]);
        this.contents.set(path, content);
      },
      remove: async (path, { recursive }) => {
        const request = ['remove', path, recursive];
        if ((this.options.cleanupFails && path === this.stage)
          || (this.options.sweepFailure === 'remove' && path === stage('failure')))
          return this.reject(request, denied);
        let found = this.directories.delete(path);
        for (const key of this.contents.keys()) {
          if (key === path || key.startsWith(`${path}/`)) {
            this.contents.delete(key);
            found = true;
          }
        }
        if (!found) return this.reject(request, missing(path));
        this.record(request);
      },
    };
  }

  async exec(command, args, { cwd, timeout }) {
    assert.equal(command, 'npm');
    const request = ['exec', command, args, cwd === this.cwd ? cwd : this.relative(cwd), timeout];
    const probe = args[0] === '--version';
    const mode = probe ? this.options.probe : this.options.ci;
    if (mode === 'exception') return this.reject(request, { message: 'spawn npm ENOENT' });
    if (!probe) {
      const directory = this.relative(cwd);
      assert.equal(directory, this.stage);
      if (mode === 'failure' || mode === 'timeout' || mode === 'exception') {
        this.contents.set(`${directory}/partial`, 'incomplete');
      } else if (mode !== 'no-manifests') {
        this.manifests(directory, this.options.versions);
        if (mode !== 'missing-platform') this.platform(directory, binary,
          mode === 'wrong-platform-version' ? '0.0.0' : version, mode !== 'missing-binary');
      }
      if (this.options.race) {
        this.complete(target);
        this.contents.set(`${target}/${entry}`, 'concurrent installer');
      }
    }
    return this.record(request, mode === 'failure' ? failed : mode === 'timeout' ? { ...success, killed: true } : success);
  }
}

export const inspectCases = [
  ['empty'],
  ['entry-missing', { initial: ['entry-missing'] }],
  ['manifest-missing', { initial: ['entry-only'] }],
  ['staging-only', { initial: ['completed-staging'] }],
  ...Object.keys(deps).map(name => [`wrong version ${name}`, { initial: ['complete'], edits: [
    [`${target}/node_modules/${name}/package.json`, '{"version":"0.0.0"}'],
  ] }]),
  ...['null', '{}', '{"version":293}', 'not json'].map(manifest => [`manifest ${manifest}`, {
    initial: ['complete'], edits: [[`${target}/node_modules/${sdk}/package.json`, manifest]],
  }]),
  ['accepted-native-platform', { initial: ['complete'] }],
  ['absolute-root', { root: '/', initial: ['complete'] }],
  ['not-a-windows-drive', { root: '9:/agent-storage', initial: ['complete'] }],
  ...[
    ['missing-platform', [['package.json', null], ['claude', null]]],
    ['wrong-platform-version', [['package.json', '{"version":"0.0.0"}']]],
    ['missing-binary', [['claude', null]]],
    ['wrong-architecture', [['package.json', null], ['claude', null]]],
  ].map(([name, edits]) => [name, { initial: ['complete'], edits: edits.map(([path, value]) =>
    [`${target}/node_modules/${binary}/${path}`, value]).concat(name === 'wrong-architecture' ? [
    [`${target}/node_modules/${wrongBinary}/package.json`, JSON.stringify({ version })],
    [`${target}/node_modules/${wrongBinary}/claude`, 'fake binary'],
  ] : []) }]),
  ...['docker', 'daytona'].flatMap(kind => [[`${kind}-preinstalled`, { kind, initial: ['complete'] }], [`${kind}-missing`, { kind }]]),
  ...['C:\\agent-storage', 'C:/agent-storage', '\\\\server\\share'].map(root => [`windows-storage ${root}`, { root }]),
];

export async function oracle(name, options = {}, operation = 'install') {
  const runtime = new MemoryRuntime(options);
  const status = message => runtime.record(['status', message]);
  const serialize = value => {
    if (value.available) value.entryPath = runtime.relative(value.entryPath);
    return runtime.normalize(value);
  };
  const result = serialize(await (operation === 'inspect' ? inspect(runtime) : install(runtime, status)));
  const followup = options.followup ? serialize(await inspect(runtime)) : undefined;
  return { name, kind: runtime.kind, root: runtime.root, noMove: !!options.noMove,
    passive: runtime.storageCalls === 0, trace: runtime.trace, result, followup };
}

const groups = [
  ['no-npm', { probe: 'failure' }, [
    ['probe-exception', { initial: ['partial'], probe: 'exception' }],
    ['no-move', { initial: ['partial'], noMove: true }],
    ...['docker', 'daytona'].map(kind => [`${kind}-install`, { kind }]),
    ...['C:\\agent-storage', 'C:/agent-storage', '\\\\server\\share'].map(root => [`windows-storage ${root}`, { root }]),
  ]],
  ['ci-fails', { ci: 'failure' }, [
    ['failed-update', { initial: ['old'], ci: 'failure', followup: true }],
    ...['failure', 'exception', 'timeout'].map(ci => [`ci-${ci}`, { initial: ['partial'], ci }]),
    ['failed-cleanup', { initial: ['partial'], ci: 'failure', cleanupFails: true }],
    ...Object.keys(deps).map(name => [`install-wrong-version ${name}`, { initial: ['partial'], versions: { [name]: '0.0.0' } }]),
    ...['missing-platform', 'wrong-platform-version', 'missing-binary', 'no-manifests'].map(ci => [ci, { initial: ['partial'], ci }]),
    ['promotion-fails', { promotionFails: true }],
  ]],
  ['installed', {}, [
    ['replace-incomplete', { initial: ['entry-only', 'partial'], followup: true }],
    ['successful-update', { initial: ['old'], followup: true }],
    ['available-without-move', { initial: ['complete', 'completed-staging'], noMove: true }],
    ['staging-expiry', { stages: [
      ['claude-code/agent-sdk-0.1.0.staging-crashed', 1_800_000], [stage('expired'), 1_800_000],
      [stage('recent'), 60_000], ['claude-code/agent-sdk-0.1.0', 1_800_000],
      ['claude-code/other.staging-old', 1_800_000], [stage('file'), 'file'], [stage('invalid-date'), 'non-finite'],
    ] }],
    ...['list', 'inspect', 'remove'].map(sweepFailure => [`sweep-${sweepFailure}-fails`, {
      sweepFailure, stages: [[stage('failure'), 1_800_000], [stage('other'), 1_800_000]],
    }]),
    ['missing-staging-storage', { sweepFailure: 'missing' }],
    ['unexpected-staging-paths', { listing: [
      '../agent-sdk-0.1.0.staging-escape', 'agent-sdk-0.1.0.staging-nested/child',
      'agent-sdk-0.1.0.staging-back\\slash', 'agent-sdk-0.1.0.staging-trailing/',
      '/agent-sdk-0.1.0.staging-absolute', 'agent-sdk-.staging-empty-version', 'agent-sdk-0.1.0.staging-', target,
    ] }],
    ...[false, true].map(cleanupFails => [`promotion-race-cleanup-${cleanupFails}`, { race: true, cleanupFails }]),
  ]],
];

export function formatRecording(value) {
  return JSON.stringify(value, (key, value) => key === 'trace' ? value.map(row => `TRACE ${JSON.stringify(row)}`) : value, 2)
    .replace(/^([ ]+)("TRACE .*?")(,?)$/gm, (_, indent, encoded, comma) => indent + JSON.parse(encoded).slice(6) + comma) + '\n';
}

export async function checkRecording(path, data) {
  if (process.argv.includes('--write')) return writeFile(path, data);
  const saved = await readFile(path, 'utf8');
  if (data === saved) return;
  const current = data.split('\n');
  const before = saved.split('\n');
  const line = before.findIndex((value, i) => value !== current[i]);
  throw Error(`${fileURLToPath(path)} changed at line ${line + 1}\nrecorded: ${before[line]}\nactual: ${current[line]}`);
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  const cases = [];
  for (const [scenario, options, variants] of groups) {
    const base = await oracle(scenario, options);
    const result = { ...base.result };
    delete result.entryPath;
    const calls = base.trace.filter(([[op]]) => op === 'exec').map(([[, command, args, cwd, timeout]]) =>
      ({ command, args, cwd: cwd === '/workspace' ? 'workspace' : 'staging', timeout }));
    const status = base.trace.filter(([[op]]) => op === 'status').map(([[, message]]) => message);
    const replay = [base, ...await Promise.all(variants.map(([name, options]) => oracle(name, options)))];
    cases.push({ scenario, result, status, calls, replay });
  }
  await checkRecording(new URL('managed.json', import.meta.url), formatRecording(cases));
}
