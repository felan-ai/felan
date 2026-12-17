import assert from 'node:assert/strict';
import { readFileSync, realpathSync, writeFileSync } from 'node:fs';
import { registerHooks } from 'node:module';
import { pathToFileURL } from 'node:url';
import ts from '../../../original/node_modules/typescript/lib/typescript.js';

const reference = pathToFileURL(`${realpathSync(new URL('../../../original/packages/ext-rtk-optimizer/', import.meta.url))}/`);
const source = new URL('src/', reference).href;
const tests = new URL('test/', reference).href;
const dist = new URL('dist/', reference).href;
const fixture = new URL('compact-oracle.json', import.meta.url);
const cases = {};
let active;

function it(name, run) {
  assert.equal(active, undefined);
  assert.ok(!Object.hasOwn(cases, name), name);
  active = cases[name] = [];
  run();
  assert.ok(active.length > 0, name);
  active = undefined;
}

function expect(actual, negative = false) {
  const check = (condition) => assert.equal(Boolean(condition), !negative);
  return {
    get not() { return expect(actual, !negative); },
    toBe: (value) => check(Object.is(actual, value)),
    toBeNull: () => check(actual === null),
    toBeUndefined: () => check(actual === undefined),
    toEqual: (value) => negative ? assert.notDeepEqual(actual, value) : assert.deepEqual(actual, value),
    toContain: (value) => check(actual.includes(value)),
    toBeLessThanOrEqual: (value) => check(actual <= value),
    toBeGreaterThan: (value) => check(actual > value),
    toMatchObject: (value) => assert.deepEqual(Object.fromEntries(Object.keys(value).map((key) => [key, actual[key]])), value),
  };
}

globalThis.compactOracle = {
  describe: (_name, run) => run(),
  expect,
  it,
  wrap: (name, fn) => (...args) => {
    const result = fn(...args);
    active.push(JSON.parse(JSON.stringify({ name, args, result })));
    return result;
  },
};

const stubs = 'compact-oracle:assertions';
const wrapper = 'compact-oracle:wrapper/';
const compact = new URL('output-compactor.js', source).href;
const techniques = new URL('techniques/', source).href;
const hooks = registerHooks({
  resolve(specifier, context, next) {
    if (specifier === 'vitest') return { url: stubs, shortCircuit: true };
    if (context.parentURL?.startsWith(tests)) {
      const target = new URL(specifier, context.parentURL).href;
      if (target === compact || target.startsWith(techniques)) return { url: wrapper + target.slice(source.length), shortCircuit: true };
      if (target.startsWith(source)) return next(dist + target.slice(source.length), context);
    }
    return next(specifier, context);
  },
  load(url, context, next) {
    if (url === stubs) {
      return { source: 'export const { describe, expect, it } = globalThis.compactOracle;', format: 'module', shortCircuit: true };
    }
    if (url.startsWith(wrapper)) {
      const target = dist + url.slice(wrapper.length);
      const exports = readFileSync(new URL(target), 'utf8').matchAll(/^export function (\w+)/gm);
      const body = [...exports].map(([, name]) => `export const ${name} = globalThis.compactOracle.wrap(${JSON.stringify(name)}, actual.${name});`).join('\n');
      return { source: `import * as actual from ${JSON.stringify(target)};\n${body}`, format: 'module', shortCircuit: true };
    }
    if (url.startsWith(tests) && url.endsWith('.test.ts')) {
      return { source: ts.transpileModule(readFileSync(new URL(url), 'utf8'), { compilerOptions: { target: ts.ScriptTarget.ESNext, module: ts.ModuleKind.ESNext } }).outputText, format: 'module', shortCircuit: true };
    }
    return next(url, context);
  },
});
await import(new URL('output-compactor.test.ts', tests));
await import(new URL('techniques.test.ts', tests));
hooks.deregister();

const { compactToolResult } = await import(new URL('output-compactor.js', dist));
const { DEFAULT_RTK_OPTIMIZER_CONFIG } = await import(new URL('types.js', dist));
const { groupSearchResults } = await import(new URL('techniques/search.js', dist));
const { filterMinimal } = await import(new URL('techniques/source.js', dist));
const { truncate } = await import(new URL('techniques/truncate.js', dist));
const options = { cwd: '/workspace', agentDir: '/agent' };
const text = (value) => ({ type: 'text', text: value });
const call = (name, fn) => globalThis.compactOracle.wrap(name, fn);

it('records mixed content counts, failure truncation, and per-block technique order', () => {
  const config = structuredClone(DEFAULT_RTK_OPTIMIZER_CONFIG);
  config.outputCompaction.truncate.maxChars = 123;
  const input = { command: 'npx vitest' };
  const content = [text(''), text('\u001b[33m3 passed\u001b[0m'), { type: 'image', data: 'abc', mimeType: 'image/png' }, text('🙂\n'.repeat(65)), text('')];
  call('compactToolResult', compactToolResult)({ toolName: 'bash', input, content }, config, options);
  call('compactToolResult', compactToolResult)({ toolName: 'bash', input, content }, config, { ...options, failed: true });
  call('compactToolResult', compactToolResult)({ toolName: 'bash', input: { ...input, background: true }, content }, config, options);
});

it('records anchor-preserving transforms and guarded read filters', () => {
  const config = structuredClone(DEFAULT_RTK_OPTIMIZER_CONFIG);
  Object.assign(config.outputCompaction, { readCompaction: { enabled: true }, sourceCodeFilteringEnabled: true, sourceCodeFiltering: 'minimal', smartTruncate: { enabled: true, maxLines: 14 }, truncate: { enabled: true, maxChars: 290 } });
  const body = Array.from({ length: 95 }, (_, i) => `>>>${i + 1}:ab|${i % 3 === 0 ? '// comment' : `export const value${i} = ${i};`}`);
  const content = [text(['<file>', '[Range 1 through 95]', ...body, '</file>', ''].join('\r\n'))];
  const run = call('compactToolResult', compactToolResult);
  run({ toolName: 'read', input: { path: 'example.ts' }, content }, config, options);
  run({ toolName: 'read', input: { path: 'example.ts', limit: null }, content }, config, options);
  run({ toolName: 'read', input: { path: 'example.ts' }, content: [text(body.slice(0, 80).join('\n') + '\n')] }, config, options);
  body.splice(8, 0, 'not an anchor');
  run({ toolName: 'read', input: { path: 'example.ts' }, content: [text(body.join('\n'))] }, config, options);
  run({ toolName: 'read', input: { path: 'example.ts' }, content: [text(body.map((line) => line.replace(/^>>>\d+:ab\|/, '')).join('\n'))] }, config, options);
});

it('records Unicode-safe truncation and preserved source directives', () => {
  const run = call('truncate', truncate);
  run('ab🙂cd🙂e', 7);
  run('🙂🙂🙂🙂🙂', 8);
  run('a🙂🙂🙂🙂🙂', 6);
  const filter = call('filterMinimal', filterMinimal);
  filter('// ==UserScript==\n// @name example\n// ==/UserScript==\n// note\n/** keep */\nexport const x = 0;\n\n\n\nexport const y = 1;', 'typescript');
  filter('/// documentation\n// comment\nfn main() {}\n', 'rust');
  call('groupSearchResults', groupSearchResults)(Array.from({ length: 12 }, (_, i) => `a.ts:${i}:value\nb.ts:${i}:second`).join('\n'), 3);
});

const contents = JSON.stringify(cases, null, 2) + '\n';
if (process.argv.includes('--check')) assert.equal(readFileSync(fixture, 'utf8'), contents);
else writeFileSync(fixture, contents);
const counts = Object.values(cases).map((calls) => calls.length);
console.log(`Recorded ${counts.length} cases and ${counts.reduce((sum, count) => sum + count, 0)} calls`);
