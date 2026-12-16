import { readFile, writeFile } from 'node:fs/promises';

const temp = process.env.TMPDIR;
if (process.version !== 'v22.23.4' || !temp?.startsWith('/tmp/') || process.env.HOME !== `${temp}/home`
    || process.env.FELAN_AGENT_DIR !== `${temp}/agent` || process.env.FELAN_DEPENDENCY_INSTALLS !== 'deny'
    || process.env.PATH?.split(':')[0] !== `${temp}/bin`) {
  throw Error('Run record.sh with Node 22.23.4.');
}

const pi = new URL('../../original/packages/agent-core/node_modules/@earendil-works/', import.meta.url);
const agent = new URL('pi-coding-agent/dist/', pi);
const codemode = new URL('pi-codemode/dist/', pi);
const pinned = '1.10.0';
for (const name of ['pi-codemode', 'pi-coding-agent']) {
  const { version } = JSON.parse(await readFile(new URL(`${name}/package.json`, pi), 'utf8'));
  if (version !== pinned) throw Error(`Expected ${name} ${pinned}, found ${version}`);
}
const { PRELUDE_SOURCE } = await import(new URL('runtime/prelude-source.js', codemode));
const { createCodemodeSection, createCodemodeToolDefinition, CODEMODE_DOCS_PATH } =
  await import(new URL('extensions/codemode/tool.js', agent));
const { executeCodemode } = await import(new URL('extensions/codemode/execute.js', agent));
const { createExtensionRuntime, loadExtensionFromFactory } = await import(new URL('core/extensions/loader.js', agent));
const { createEventBus } = await import(new URL('core/event-bus.js', agent));
const { SETTINGS_DEFAULTS } = await import(new URL('core/settings-defaults.js', agent));
const load = (base, name) => readFile(new URL(name, base), 'utf8');
const check = process.argv[2] === '--check';
if (process.argv.length > (check ? 3 : 2)) throw Error('Usage: record.sh [--check]');
const save = async (name, value) => {
  const file = new URL(name, import.meta.url);
  if (!check) await writeFile(file, value);
  else if (await readFile(file, 'utf8') !== value) throw Error(`Recording differs: ${name}`);
};
const between = (text, start, end) => {
  const a = text.indexOf(start), b = text.indexOf(end, a + 1);
  if (a < 0 || b < 0) throw Error(`Missing source markers: ${start}, ${end}`);
  return text.slice(a, b);
};
const trimModule = text => text.replace(/^(import |export \{|\/\/# sourceMappingURL=).*\n?/gm, '').replace(/^export /gm, '');
const replaceOnce = (text, from, to) => {
  if (text.indexOf(from) < 0 || text.indexOf(from) !== text.lastIndexOf(from)) throw Error(`Expected one ${from}`);
  return text.replace(from, to);
};
const definition = createCodemodeToolDefinition({ models: false });
const docs = `https://cdn.jsdelivr.net/npm/@earendil-works/pi-coding-agent@${pinned}/docs/codemode.md`;
await save('src/prelude.js', PRELUDE_SOURCE + '\n');
await save('src/definition.json', JSON.stringify({
  name: definition.name, description: replaceOnce(definition.description, CODEMODE_DOCS_PATH, docs),
  parameters: definition.parameters, constrainedSampling: definition.constrainedSampling,
  promptSnippet: definition.promptSnippet, promptGuidelines: definition.promptGuidelines,
  inlineBudget: SETTINGS_DEFAULTS.codemode.inlineBudget,
}) + '\n');
const toolSource = await load(agent, 'extensions/codemode/tool.js');
const section = between(toolSource, 'export function toCodemodeDeclaration', 'export function createCodemodeToolDefinition');
const wrap = (source, exports) => `(() => {
${trimModule(source)}
return { ${exports} };
})()`;
const rank = replaceOnce(await load(codemode, 'ranking.js'),
  'const wordSegmenter = new Intl.Segmenter(undefined, { granularity: "word" });',
  'const wordSegmenter = { segment: (text) => segmentWords(text).map(segment => ({ segment, isWordLike: true })) };');
const discovery = replaceOnce(await load(codemode, 'discovery.js'), 'a.name.localeCompare(b.name)', 'compareNames(a.name, b.name)');
await save('src/catalog.js', `(function(segmentWords, compareNames, json) {
const SETTINGS_DEFAULTS = { codemode: { mode: "on", inlineBudget: ${SETTINGS_DEFAULTS.codemode.inlineBudget} } };
const CODEMODE_TOOL_NAME = "codemode";
const { toCodemodeIdentifier } = ${wrap(await load(codemode, 'names.js'), 'toCodemodeIdentifier')};
const { describeToolOutput, renderToolSample, resolveSchemaRef } = ${wrap(await load(codemode, 'declarations.js'), 'describeToolOutput, renderToolSample, resolveSchemaRef')};
const { rankDocuments, toolSearchText } = ${wrap(rank, 'rankDocuments, toolSearchText')};
const { codemodeSection, discover, namedNamespaces, DISCOVERY_GLOBALS } = ${wrap(discovery, 'codemodeSection, discover, namedNamespaces, DISCOVERY_GLOBALS')};
${between(toolSource, 'const TEXT_OUTPUT_SCHEMA', 'export const codemodeSchema')}
${trimModule(section)}
const { declared, callable, registered, active, listed, pending, mode, budget } = JSON.parse(json);
function discoveryCatalog() {
  const namespaces = new Map();
  const tools = callable.map(tool => {
    const namespace = tool.namespace;
    if (namespace && !namespaces.has(namespace.name)) namespaces.set(namespace.name, namespace);
    return { ...toCodemodeDeclaration(tool, tool.promptGuidelines), namespace: namespace?.name };
  });
  for (const namespace of pending) {
    namespaces.set(namespace.name, { ...(namespaces.get(namespace.name) ?? namespace), pending: true });
  }
  return { tools, namespaces: [...namespaces.values()] };
}
let catalog;
const current = () => catalog ??= discoveryCatalog();
const discoverCurrent = (name, args) => JSON.stringify(discover(current(), name, JSON.parse(args)));
return {
  loadout() {
    return JSON.stringify(prepareCodemodeLoadout({
      declared, callable, getExposure: name => declared.find(tool => tool.name === name)?.exposure,
    }, { getMode: () => mode, getListedTools: () => listed == null ? undefined : new Set(listed) }));
  },
  section() {
    return JSON.stringify(createCodemodeSection(registered, pending.map(namespace => ({ namespace })),
      new Set(active), mode, budget ?? SETTINGS_DEFAULTS.codemode.inlineBudget) ?? null);
  },
  runtime() {
    return {
      tools: JSON.stringify(callable.map(tool => ({ name: tool.name, jsName: toCodemodeIdentifier(tool.name),
        description: renderToolSample(toCodemodeDeclaration(tool, tool.promptGuidelines)) }))),
      globals: JSON.stringify(DISCOVERY_GLOBALS.map(name => ({ name, spread: true }))),
      discover: discoverCurrent,
    };
  },
  discover: discoverCurrent,
  named(name, args) {
    return namedNamespaces(current(), name, JSON.parse(args)).filter(ns => ns.pending === true).map(ns => ns.name);
  },
};
})\n`);

const text = text => ({ type: 'text', text });
const echo = { name: 'echo', description: 'Echo a message.', parameters: {
  type: 'object', properties: { message: { description: 'A message to repeat.', type: 'string' } }, required: ['message'],
} };
const fail = { name: 'fail', description: 'Return a tool error.', parameters: { type: 'object', properties: {} } };
const structured = { name: 'structured', description: 'Return a structured result when a call fails.',
  parameters: { type: 'object', properties: {} }, outputSchema: { type: 'object' } };
const tools = [echo, fail, structured];
await save('tests/tools.json', JSON.stringify(tools) + '\n');
const namespace = { name: 'fixture', description: 'Fixture tools.' };
const notes = { name: 'work__notes', aliases: ['Notebook', 'shared'], description: 'Knowledge browser.',
  instructions: 'Use only fixture notes.' };
const files = { name: 'work__files', aliases: ['shared'], description: 'Knowledge files.', instructions: 'x'.repeat(450) };
const large = { name: 'large', description: 'Bulk lookup.' };
const address = { type: 'object', title: 'Address', properties: { city: { type: 'string' } }, required: ['city'] };
const addressRef = { $ref: '#/$defs/address' };
const namedOutput = { $ref: '#/$defs/result', $defs: { address, result: {
  type: 'object', properties: { tag: { const: 'found' }, hint: { type: 'string' }, address: addressRef }, required: ['tag', 'address'],
} } };
const tool = (name, description, opts = {}) => ({
  name, description, parameters: { type: 'object', properties: {} }, exposure: 'direct', ...opts,
});
const discoveryTools = [
  tool('work__notes__getPage', 'Get a single page.', { namespace: notes,
    parameters: { type: 'object', properties: { address: addressRef, fallback: addressRef }, required: ['address'],
      $defs: { address: structuredClone(address) } }, outputSchema: namedOutput,
    promptGuidelines: ['Use the canonical address.'] }),
  tool('work__notes__findPage', 'Find pages with a research term. Include archived pages on request.', { namespace: notes,
    outputSchema: { anyOf: [
      { type: 'object', properties: { matches: { type: 'number' } }, required: ['matches'] },
      { type: 'object', properties: { error: { type: 'string' }, suggested: { type: 'string' } }, required: ['error'] },
    ] } }),
  tool('work__notes__list_issues', '列出历史记录和待办事项。', { namespace: notes }),
  tool('work__files__getPage', 'Get a file page.', { namespace: files }),
  tool('work__files__go', 'Find research files.', { namespace: files,
    parameters: { $ref: '#/$defs/filter', $defs: { filter: {
      type: 'object', properties: { annotation: { type: 'string', description: 'Stencil color.' } },
    } } } }),
  tool('make-file', 'Create or replace a file.'),
  tool('make_file', 'Create a file without replacing one.'),
  tool('get-item', 'Get a numbered item.'),
  tool('getItem', 'Get a named item.'),
  tool('late_native', 'A text tool declared after the prompt hook.'),
  ...Array.from({ length: 8 }, (_, i) => tool(`large__set_${i}`, 'Set fixture fields.', { namespace: large,
    exposure: 'codemode', parameters: { type: 'object', properties: Object.fromEntries(Array.from({ length: 32 },
      (_, j) => [`parameter_${j}_with_a_long_name`, { type: 'string' }])) } })),
];
await save('tests/discovery-tools.json', JSON.stringify(discoveryTools) + '\n');
const promptTools = [
  { ...echo, exposure: 'direct', promptGuidelines: ['Use the message argument.'] },
  { ...fail, exposure: 'deferred', namespace },
  { ...structured, exposure: 'codemode', namespace },
  ...discoveryTools.filter(tool => tool.namespace !== large),
];
await save('tests/prompt-tools.json', JSON.stringify(promptTools) + '\n');
const active = ['echo', 'work__notes__getPage', 'work__notes__findPage', 'late_native', 'codemode'];
const loadout = {
  declared: promptTools.filter(tool => active.includes(tool.name)),
  callable: promptTools, getExposure: name => promptTools.find(tool => tool.name === name)?.exposure,
};
const configurations = [
  { mode: 'on', active }, { mode: 'only', active },
  { mode: 'only', active: active.filter(name => name !== 'late_native') },
  { mode: 'on', active, budget: 120 },
  { mode: 'on', active, pending: [{ name: 'queue', description: 'Queued fixture.' }] },
];
await save('tests/loadout.json', JSON.stringify(configurations.map(config => {
  const { mode, active, budget } = config;
  return { ...config, loadout: createCodemodeToolDefinition({ models: false, getMode: () => mode,
    getListedTools: () => new Set(active) }).prepareLoadout(loadout),
  section: createCodemodeSection(promptTools, (config.pending ?? []).map(namespace => ({ namespace })),
      new Set(active), mode, budget ?? SETTINGS_DEFAULTS.codemode.inlineBudget) };
})) + '\n');
const bridge = { name: 'bridge', description: 'Parent bridge.' };
const manual = { name: 'bridge__docs', aliases: ['manual'], description: 'Delayed documents.' };
const late = tool('bridge__docs__read-page', 'Read a page.', {
  exposure: 'codemode', namespace: manual, outputSchema: { type: 'object', properties: { kind: { type: 'string' } } },
});
await save('tests/pending-tools.json', JSON.stringify([late]) + '\n');

async function pendingFixture(suite, callable) {
  if (!suite?.startsWith('pending-')) return {};
  const abort = new AbortController();
  const parent = Promise.withResolvers();
  const child = Promise.withResolvers();
  const runtime = createExtensionRuntime();
  let api;
  const { error } = await loadExtensionFromFactory(pi => { api = pi; }, temp, createEventBus(), runtime);
  if (error || !api) throw Error(error ?? 'Could not load the fixture extension');
  api.registerPendingNamespace(bridge, parent.promise);
  api.registerPendingNamespace(manual, child.promise);
  let settled = false;
  const settle = () => {
    if (settled || suite === 'pending-timeout') return;
    settled = true;
    if (suite === 'pending-replaced') api.registerPendingNamespace(manual, new Promise(() => {}));
    if (suite === 'pending-failed') child.reject(Error('fixture refused'));
    else if (suite === 'pending-abort') queueMicrotask(() => abort.abort(Error('Execution aborted')));
    else {
      if (suite !== 'pending-empty') callable.push(late);
      child.resolve();
    }
  };
  return {
    signal: abort.signal,
    getPendingNamespaces: () => api.getPendingNamespaces(),
    getToolNamespace: name => name === late.name ? manual : undefined,
    connect: settle,
    onUpdate(update) {
      if (update.details.calls.some(row => row.status === 'running' && row.name.startsWith('bridge__docs__'))) settle();
    },
  };
}

const records = [
  ['plain-results', 'return { value: 42, nested: [true, null] }'],
  ['several-text-items', 'text("first"); text({second: true}); return [3]'],
  ['console-output', 'console.log("first", {x: 2}); text("middle"); console.warn(false); return "last"'],
  ['shadow-tools', 'const tools = {echo: "local tools"}; return [tools.echo, await globalThis.tools.echo({message:"global tools"})]'],
  ['shadow-console', 'let console = {log: value => `local ${value}`}; globalThis.console.warn("global console"); return console.log("console")'],
  ['throw-error', 'const one = () => { throw new Error("boom") }; one()'],
  ['syntax-error', 'return ('],
  ['awaited-tool-call', 'const message = await tools.echo({message:"hello"}); return message'],
  ['parallel-tool-calls', 'return await Promise.all([tools.echo({message:"one"}), tools.echo({message:"two"})])'],
  ['failing-tool-call', 'text("before"); await tools.fail({})'],
  ['structured-tool-error', 'return await tools.structured({})'],
  ['store-load', ['store("count", { n: 1 }); text(load("count"))', 'const prior = load("count"); store("count", undefined); store("next", prior.n + 1); return prior']],
  ['store-aborted', ['store("count", 1); throw "stop"', 'return load("count") ?? null']],
  ['exit', 'text("kept"); exit(); text("lost")'],
  ['output-budget', '// @options: {"max_output_tokens": 3}\ntext("🌳😀🍐eleven🙂🙂🙂"); text("last")'],
  ['output-limit', 'text("x".repeat(16*1024*1024 + 1))'],
  ['timeout', '// @options: {"timeout_ms": 30}\nwhile(true) {}'],
  ['memory-limit', 'try { new ArrayBuffer(300 * 1024 * 1024); text("allocated") } catch (e) { text(e.name); text(e.message) }'],
  ['stack-limit', 'try { (function recurse() { recurse() })() } catch (e) { text(e.name); text(e.message) }'],
  ['image', 'image("data:image/png;base64,iVBORw0KGgo="); image({type:"image",data:"iVBORw0KGgo=",mimeType:"image/png"})'],
  ['image-error', 'try { image("https://example.invalid/x.png") } catch (e) { return e.message }'],
  ['discovery', 'return {all: ALL_TOOLS, search: await searchTools("echo message"), tool: await describeTool("echo"), ns: await describeNamespace("missing")}'],
  ['discovery-errors', 'return (await Promise.allSettled([searchTools(3), searchTools("x",{limit:0}), searchTools("x", {namespace:5}), describeTool(3), describeNamespace(3)])).map(r=>r.reason.message)'],
  ['api-discovery', 'return await api(["Notebook", "getPage"], {query:"stencil", namespace:"work__files"}, {namespace:"missing"}, {})', 'discovery'],
  ['api-namespace-fallbacks', 'return await api("LARGE", "shared")', 'discovery'],
  ['api-output-types', 'return await api("WORK.Notes.GETPAGE", "findPage")', 'discovery'],
  ['ranked-lookup', `return Object.fromEntries(await Promise.all([
    ["exact", "getPage"], ["scoped", "stencil knowledge", { namespace: "work__files" }],
    ["global", "knowledge research"], ["schema", "stencil"], ["unicode", "历史记录"],
    ["coverage", "research page"], ["ties", "file", { limit: 3 }],
  ].map(async ([key, query, options]) => [key, (await searchTools(query, options)).map(tool => tool.name)])))`, 'discovery'],
  ['matching-tools', `return await Promise.all([
    tools["make-file"](), tools.make_file(), tools.get_item(), tools.getItem(), tools.work__notes.getpage(), tools.work.notes.Get_Page(),
    tools["work__notes__get page"](),
  ])`, 'discovery'],
  ['missing-members', `return [() => tools.GETITEM({}), () => tools.work.notes({}), () => tools.noSuchTool({}),
    () => tools.work.notes.noSuchTool({})].map(call => { try { call() } catch (e) { return e.message } })`, 'discovery'],
  ['shadow-api-diagnostic', 'const api = await api("echo"); return api'],
  ['shadow-local-diagnostic', 'const local = local; return local'],
  ['pending-longest', `const early = await api({query:"no_fixture_match"});
    const other = await tools.echo({message:"ready"});
    const page = await tools.Bridge.Docs.Read_Page({});
    return {early, other, page, late: await api("manual")}`, 'pending-longest'],
  ['pending-named-lookup', `const early = await api({query:"no_fixture_match"});
    const late = await Promise.all([api({namespace:"manual"}), tools.echo({message:"connect"})]);
    return {early, late}`, 'pending-named-lookup'],
  ['pending-failed', 'try { await tools.bridge.docs.get({}); } catch (e) { return e.message }', 'pending-failed'],
  ['pending-missing', 'try { await tools.bridge.docs.get({}); } catch (e) { return e.message }', 'pending-missing'],
  ['pending-empty', 'try { await tools.bridge.docs.get({}); } catch (e) { return e.message }', 'pending-empty'],
  ['pending-abort', 'await tools.bridge.docs.get({})', 'pending-abort'],
  ['pending-replaced', 'return await tools.bridge.docs.Read_Page({})', 'pending-replaced'],
  ['pending-timeout', `return await Promise.all([
    describeNamespace("manual"), tools.bridge.docs.get({}).catch(e => e.message),
  ])`, 'pending-timeout'],
  ['pending-unrelated', 'try { await tools.unrelated.get({}) } catch (e) { return e.message }', 'pending-unrelated'],
  ['sandbox-globals', 'return [typeof process, typeof require, typeof fetch, typeof setTimeout, typeof std, typeof os, typeof models]'],
  ['stalled', 'text("waiting"); await new Promise(() => {})'],
  ['options-order', '\n  // @options: {}\nreturn 1'],
  ['options-empty', '// @options: \nreturn 1'],
  ['options-no-script', '// @options: {}'],
  ['options-unknown', '// @options: {"max_tokens":5}\nreturn 1'],
  ['options-invalid-budget', '// @options: {"max_output_tokens":-1}\nreturn 1'],
  ['options-invalid-timeout', '// @options: {"timeout_ms":0}\nreturn 1'],
  ['options-bad-json', '// @options: {\nreturn 1'],
  ['options-empty-source', ' \t\r\n'],
];

function normalize(result, artifacts) {
  for (const [i, block] of result.content.entries()) {
    if (block.type !== 'text') continue;
    if (i === 0) block.text = block.text.replace(/\nWall time \d+\.\d seconds\n/, '\nWall time <seconds> seconds\n');
    block.text = block.text.replace(/(\[Full output: |\[Image saved to )([^\n]+?)(?= \()/g, (_, prefix, path) => prefix + artifacts.get(path));
  }
  for (const call of result.details.calls) if (call.durationMs !== undefined) call.durationMs = '<duration>';
  if (result.details.fullOutputPath) result.details.fullOutputPath = artifacts.get(result.details.fullOutputPath);
}

const output = [];
for (const [name, scripts, suite] of records) {
  const code = Array.isArray(scripts) ? scripts : [scripts];
  const branch = [];
  const runs = [];
  for (const [i, source] of code.entries()) {
    const id = `script-${i + 1}`;
    let next = 0;
    const appendEntry = (customType, data) => branch.push({ type: 'custom', customType, data });
    const callable = [...(suite === 'discovery' ? discoveryTools : tools)];
    const pending = await pendingFixture(suite, callable);
    const context = {
      tools: callable,
      sessionManager: { getBranch: () => branch },
      async executeTool(name, args) {
        const toolCall = { id: `${id}/${++next}` };
        if (suite === 'discovery') return { toolCall, result: { content: [text(name)] }, isError: false };
        if (name === late.name) return { toolCall, result: { content: [text('page')], structuredContent: { kind: 'page' } }, isError: false };
        if (name === 'echo') {
          if (args.message === 'connect') pending.connect?.();
          return { toolCall, result: { content: [text(args.message), text('echoed')] }, isError: false };
        }
        if (name === 'structured') return { toolCall, result: { content: [text('failed')], structuredContent: { problem: 'known' } }, isError: true };
        return { toolCall, result: { content: [text('fixture failure')] }, isError: true };
      },
    };
    const before = branch.length;
    let result;
    try {
      const discovery = suite === 'discovery' ? {
        getToolNamespace: name => discoveryTools.find(tool => tool.name === name)?.namespace,
        getToolGuidelines: () => new Map(discoveryTools.map(tool => [tool.name, tool.promptGuidelines])),
      } : {};
      result = await executeCodemode(id, { code: source }, pending.signal, pending.onUpdate, context, {
        appendEntry, models: false, ...pending, ...discovery,
      });
    } catch (error) {
      runs.push({ error: error.message });
      continue;
    }
    const paths = new Map();
    const artifacts = {};
    for (const block of result.content) {
      if (block.type !== 'text') continue;
      for (const [, path] of block.text.matchAll(/(?:\[Full output: |\[Image saved to )([^\n]+?)(?= \()/g)) {
        if (!paths.has(path)) {
          const alias = `<file-${paths.size + 1}>`;
          paths.set(path, alias);
          artifacts[alias] = (await readFile(path)).toString('base64');
        }
      }
    }
    normalize(result, paths);
    const run = { result, writes: branch.length > before ? branch.at(-1).data : null, artifacts };
    if (suite === 'pending-replaced') run.pending = pending.getPendingNamespaces().map(entry => entry.namespace.name);
    runs.push(run);
  }
  output.push({ name, suite, code, runs });
}
await save('tests/original.jsonl', output.map(value => JSON.stringify(value)).join('\n') + '\n');
