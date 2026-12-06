import { readFile, writeFile } from 'node:fs/promises';

const temp = process.env.TMPDIR;
if (!temp?.startsWith('/tmp/') || !process.env.HOME?.startsWith(temp) || !process.env.FELAN_AGENT_DIR?.startsWith(temp)) {
  throw Error('Run with TMPDIR, HOME, and FELAN_AGENT_DIR inside a fresh /tmp directory.');
}

const pi = new URL('../../packages/agent-core/node_modules/@earendil-works/', import.meta.url);
const agent = new URL('pi-coding-agent/dist/', pi);
const codemode = new URL('pi-codemode/dist/', pi);
for (const name of ['pi-codemode', 'pi-coding-agent']) {
  const { version } = JSON.parse(await readFile(new URL(`${name}/package.json`, pi), 'utf8'));
  if (version !== '1.8.0') throw Error(`Expected ${name} 1.8.0, found ${version}`);
}
const { PRELUDE_SOURCE } = await import(new URL('runtime/prelude-source.js', codemode));
const { CODEMODE_SOURCE_GRAMMAR } = await import(new URL('source.js', codemode));
const { createCodemodeToolDefinition } = await import(new URL('extensions/codemode/tool.js', agent));
const { executeCodemode } = await import(new URL('extensions/codemode/execute.js', agent));
const { SETTINGS_DEFAULTS } = await import(new URL('core/settings-defaults.js', agent));
const load = (base, name) => readFile(new URL(name, base), 'utf8');
const save = (name, value) => writeFile(new URL(name, import.meta.url), value);
const between = (text, start, end) => {
  const a = text.indexOf(start), b = text.indexOf(end, a + 1);
  if (a < 0 || b < 0) throw Error(`Missing source markers: ${start}, ${end}`);
  return text.slice(a, b);
};
const trimModule = text => text.replace(/^(import |export \{|\/\/# sourceMappingURL=).*\n?/gm, '').replace(/^export /gm, '');
const definition = createCodemodeToolDefinition({ models: false });
await save('src/prelude.js', PRELUDE_SOURCE + '\n');
await save('src/definition.json', JSON.stringify({
  name: definition.name, description: definition.description, parameters: definition.parameters,
  constrainedSampling: { type: 'grammar', variants: { openai_lark: CODEMODE_SOURCE_GRAMMAR } },
  promptSnippet: definition.promptSnippet, promptGuidelines: definition.promptGuidelines,
  inlineBudget: SETTINGS_DEFAULTS.codemode.inlineBudget,
}) + '\n');
const tool = await load(agent, 'extensions/codemode/tool.js');
const execute = await load(agent, 'extensions/codemode/execute.js');
const search = (await load(agent, 'extensions/tool-search/tool.js'));
const helpers = [
  await load(codemode, 'identifier.js'),
  await load(codemode, 'declarations.js'),
  between(tool, 'const TEXT_OUTPUT_SCHEMA', 'export const codemodeSchema'),
  between(tool, 'const DESCRIPTION_INTRO', '/** Script globals')
    .replace('a.namespace.name.localeCompare(b.namespace.name)', 'compareNames(a.namespace.name, b.namespace.name)'),
  between(search, 'export const DEFAULT_TOOL_SEARCH_LIMIT', 'export const toolSearchSchema')
    .replace('const wordSegmenter = new Intl.Segmenter(undefined, { granularity: "word" });', 'const wordSegmenter = { segment: (text) => segmentWords(text).map(segment => ({ segment, isWordLike: true })) };'),
  between(execute, 'function isNamespaceName', '/**\n * `models.*` for scripts:'),
].map(trimModule).join('\n');
await save('src/catalog.js', `(function(segmentWords, compareNames, json) {
const SETTINGS_DEFAULTS = { codemode: { mode: "on", inlineBudget: ${SETTINGS_DEFAULTS.codemode.inlineBudget} } };
const CODEMODE_TOOL_NAME = "codemode";
${helpers}
const { declared, callable, metadata, mode, budget } = JSON.parse(json);
const namespaces = name => metadata[name]?.namespace;
const guidelines = name => metadata[name]?.guidelines ?? [];
return {
  loadout() {
    return JSON.stringify(prepareCodemodeLoadout({
      declared, callable, getNamespace: namespaces, getPromptGuidelines: guidelines,
      getExposure: name => metadata[name]?.exposure
    }, { getMode: () => mode, getInlineBudget: () => budget }));
  },
  runtime() {
    const samples = new Map(callable.map(tool => [tool.name, renderToolSample(toCodemodeDeclaration(tool, guidelines(tool.name)))]));
    const globals = createDiscoveryGlobals(callable, samples, { getToolNamespace: namespaces });
    return {
      tools: JSON.stringify(callable.map(({ name }) => ({ name, jsName: toCodemodeIdentifier(name), description: samples.get(name) }))),
      discover(name, args) {
        return JSON.stringify(globals.find(global => global.name === name).execute(JSON.parse(args)));
      }
    };
  }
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
const loadout = {
  declared: [echo], callable: tools,
  getExposure: name => ({ echo: 'direct', fail: 'deferred', structured: 'codemode' })[name],
  getNamespace: name => name === 'structured' ? namespace : undefined,
  getPromptGuidelines: name => name === 'echo' ? ['Use the message argument.'] : [],
};
await save('tests/loadout.json', JSON.stringify(['on', 'only'].map(mode =>
  createCodemodeToolDefinition({ models: false, getMode: () => mode }).prepareLoadout(loadout)
)) + '\n');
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
for (const [name, scripts] of records) {
  const code = Array.isArray(scripts) ? scripts : [scripts];
  const branch = [];
  const runs = [];
  for (const [i, source] of code.entries()) {
    const id = `script-${i + 1}`;
    let next = 0;
    const appendEntry = (customType, data) => branch.push({ type: 'custom', customType, data });
    const context = {
      tools,
      sessionManager: { getBranch: () => branch },
      async executeTool(name, args) {
        const toolCall = { id: `${id}/${++next}` };
        if (name === 'echo') return { toolCall, result: { content: [text(args.message), text('echoed')] }, isError: false };
        if (name === 'structured') return { toolCall, result: { content: [text('failed')], structuredContent: { problem: 'known' } }, isError: true };
        return { toolCall, result: { content: [text('fixture failure')] }, isError: true };
      },
    };
    const before = branch.length;
    let result;
    try {
      result = await executeCodemode(id, { code: source }, undefined, undefined, context, { appendEntry, models: false });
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
    runs.push({ result, writes: branch.length > before ? branch.at(-1).data : null, artifacts });
  }
  output.push({ name, code, runs });
}
await save('tests/original.jsonl', output.map(value => JSON.stringify(value)).join('\n') + '\n');
