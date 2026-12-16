import { access, mkdir, mkdtemp, readFile, rm, writeFile } from 'node:fs/promises';

const pkg = new URL('../../../original/packages/ext-output-style/dist/', import.meta.url);
const core = new URL('../../../original/packages/agent-core/dist/index.js', import.meta.url);
const entries = [new URL('extension.js', pkg), new URL('index.js', pkg), core];

if (process.platform === 'win32') {
  console.error('Skipping live output-style reference: file fixtures use POSIX paths.');
} else if (!(await Promise.all(entries.map((url) => access(url).then(() => true, () => false)))).every(Boolean)) {
  console.error('Skipping live output-style reference: built TypeScript packages are missing.');
} else {
  const scratch = await mkdtemp('/tmp/felan-output-style-reference-');
  try {
    for (const [key, dir] of Object.entries({ HOME: 'home', FELAN_AGENT_DIR: 'agent', PI_CODING_AGENT_DIR: 'pi', TMPDIR: 'tmp' })) {
      process.env[key] = `${scratch}/${dir}`;
      await mkdir(process.env[key]);
    }
    await generate();
  } finally {
    await rm(scratch, { recursive: true, force: true });
  }
}

async function record(path, bytes) {
  const url = new URL(path, import.meta.url);
  if (process.argv.includes('--write')) await writeFile(url, bytes);
  else if (await readFile(url, 'utf8') !== bytes) throw Error(`Stale fixture: ${url.pathname}`);
}

async function capture(callback) {
  try {
    return { value: (await callback()) ?? null };
  } catch (error) {
    return { error: error.message };
  }
}

async function generate() {
  const [root, api, core] = await Promise.all(entries.map((url) => import(url)));
  const { OUTPUT_STYLE_CONFIG: definition, OUTPUT_STYLES, DEFAULT_OUTPUT_STYLE, createOutputStyleExtension,
    formatOutputStyleSection, parseOutputStyle, resolveCustomOutputStyleSource } = api;
  const { getExtensionConfigDefinition, resolveExtensionConfigs } = core;
  for (const style of OUTPUT_STYLES.filter((style) => style !== 'custom')) {
    await record(`../src/${style}.md`, formatOutputStyleSection(style));
  }

  const apiCases = [];
  for (const [op, fn, cases] of [
    ['parse', parseOutputStyle, [[], ['concise'], ['explanatory'], ['custom'], ['verbose'], ['caveman'], [' concise '], [null], [{ style: 'concise' }]]],
    ['source', resolveCustomOutputStyleSource, [[], ['  Keep blockers.  '], ['', '  style.md  '], ['text', 'file'], [' ', '\uFEFF'], [1], ['', false], [null], ['\u0085']]],
    ['format', formatOutputStyleSection, [['concise'], ['explanatory', 1], ['custom', '\uFEFF\u00A0Use one sentence.\n\n- Keep exact errors.\u3000'], ['custom'], ['custom', '  '], ['custom', 1]]],
    ['factory', (...args) => { createOutputStyleExtension(...args); }, [[{ style: 'concise' }], ['custom'], ['custom', '\uFEFF']]],
  ]) {
    for (const args of cases) apiCases.push({ op, args, ...(await capture(() => fn(...args))) });
  }

  const activation = [];
  for (const input of [
    { name: 'default' },
    { name: 'explicit concise', config: { style: 'concise', instructions: 'ignored', instructionsFile: 'also ignored' } },
    { name: 'explanatory', config: { style: 'explanatory' }, sections: { earlier: 'first', output_style: 'old', later: 'last' } },
    { name: 'inline', config: { style: 'custom', instructions: '  Inline instructions.  ' } },
    { name: 'portable inline', mode: 'portable', config: { style: 'custom', instructions: '  Inline instructions.  ' } },
    { name: 'portable file', mode: 'portable', config: { style: 'custom', instructionsFile: 'style.md' } },
    { name: 'factory multiline', mode: 'factory', args: ['custom', '  Respond terse.\n\n## Rules\n- Keep exact errors.\n'] },
    { name: 'relative', config: { style: 'custom', instructionsFile: 'draft/../style.md' } },
    { name: 'absolute', config: { style: 'custom', instructionsFile: '/explicit//style.md' }, agentDir: '' },
    { name: 'tilde', config: { style: 'custom', instructionsFile: '~/draft/../style.md' }, agentDir: '' },
    { name: 'no agent dir', config: { style: 'custom', instructionsFile: 'style.md' }, agentDir: '\uFEFF  ' },
    { name: 'malformed UTF-8', config: { style: 'custom', instructionsFile: 'style.md' }, bytes: [239, 187, 191, 32, 195, 40, 32] },
    { name: 'missing', config: { style: 'custom', instructionsFile: 'missing.md' }, failure: 'missing' },
    { name: 'denied', config: { style: 'custom', instructionsFile: 'style.md' }, failure: 'denied' },
    { name: 'empty', config: { style: 'custom', instructionsFile: 'empty.md' }, bytes: [239, 187, 191, 32, 9] },
    { name: 'both sources', config: { style: 'custom', instructions: 'inline', instructionsFile: 'style.md' } },
    { name: 'no sources', config: { style: 'custom', instructions: '  ' } },
    { name: 'NUL file', config: { style: 'custom', instructionsFile: 'bad\0path' } },
    { name: 'NUL file for built-in', config: { instructionsFile: 'bad\0path' } },
    { name: 'unchecked NUL file', mode: 'raw', config: { style: 'custom', instructionsFile: 'bad\0path' } },
    { name: 'unknown style', config: { style: 'verbose' } },
    { name: 'wrong field type', config: { style: 'custom', instructionsFile: 1 } },
  ]) {
    const handlers = {};
    const reads = [];
    const result = await capture(async () => {
      const extension = input.mode === 'factory' ? createOutputStyleExtension(...input.args)
        : input.mode === 'portable' ? api.default : root.default;
      const config = input.mode === 'raw' ? input.config : resolveExtensionConfigs([definition], [{
        extensionId: definition.id, values: input.config ?? {}, source: 'settings.json.outputStyle',
      }]).get(definition.id);
      await extension({ config, agentDir: input.agentDir ?? '/agent', on: (name, handler) => { handlers[name] = handler; },
        runtime: { async readFile(path) {
          reads.push(path);
          if (input.failure === 'missing') throw Object.assign(Error('missing'), { code: 'ENOENT' });
          if (input.failure === 'denied') throw Error('Read denied by runtime');
          return input.bytes ? Uint8Array.from(input.bytes) : new TextEncoder().encode('  Runtime instructions.  ');
        } },
      });
      const sections = { ...input.sections };
      const event = { type: 'before_agent_start', messageType: 'user', prompt: '', systemPrompt: 'Base', systemPromptOptions: { sections } };
      const reply = handlers.before_agent_start(event) ?? null;
      return { sections, reply };
    });
    activation.push({ ...input, reads, hooks: Object.keys(handlers), ...result });
  }

  const text = (value) => ({ type: 'text', text: value });
  const thinking = { type: 'thinking', thinking: 'not visible' };
  const assistant = (content, stopReason = 'stop') => ({ role: 'assistant', content, stopReason,
    api: 'message-api', provider: 'message-provider', model: 'message-model', timestamp: 0 });
  const model = { provider: 'test', id: 'model' };
  const savings = [];
  for (const input of [
    { name: 'baseline ratio', message: assistant([text('a'.repeat(68))]) },
    { name: 'mixed UTF-8', message: assistant([text('éééé'), thinking, text('x')]) },
    { name: 'split UTF-8', message: assistant([text('é'), text('é')], 'toolUse') },
    { name: 'explanatory', style: 'explanatory', message: assistant([text('visible response')]) },
    { name: 'custom', style: 'custom', message: assistant([text('visible response')]) },
    { name: 'empty', message: assistant([text('')]) },
    { name: 'thinking only', message: assistant([thinking]) },
    { name: 'error', message: assistant([text('failed')], 'error') },
    { name: 'aborted', message: assistant([text('aborted')], 'aborted') },
    { name: 'no model', model: null, message: assistant([text('missing model')]) },
    { name: 'no reporter', reporter: 'missing', message: assistant([text('visible response')]) },
    { name: 'asynchronous reporter error', reporter: 'reject', message: assistant([text('visible response')]) },
    { name: 'synchronous reporter error', reporter: 'throw', message: assistant([text('visible response')]) },
    { name: 'pending report does not block the hook', reporter: 'pending', message: assistant([text('visible response')]) },
    { name: 'other role', message: { role: 'user', content: [text('visible input')] } },
  ]) {
    const reports = [];
    let turn;
    createOutputStyleExtension(input.style, 'Custom response rules.')({
      on(name, handler) { if (name === 'turn_end') turn = handler; },
      savings: input.reporter === 'missing' ? undefined : { report(measurement) {
        reports.push(measurement);
        if (input.reporter === 'throw') throw Error('unavailable');
        if (input.reporter === 'reject') return Promise.reject(Error('unavailable'));
        if (input.reporter === 'pending') return new Promise(() => {});
        return Promise.resolve();
      } },
    });
    const context = (input.model === null) ? {} : { model };
    const result = await capture(() => turn?.({ message: input.message, toolResults: [], turnIndex: 0 }, context));
    savings.push({ ...input, model: context.model ?? null, reports, ...result });
  }

  let before;
  root.default({ on(name, handler) { if (name === 'before_agent_start') before = handler; } });
  const legacy = [{}, { systemPromptOptions: {} }].map((event) => before({ systemPrompt: 'Base', ...event }));
  const metadata = {
    styles: OUTPUT_STYLES,
    default: DEFAULT_OUTPUT_STYLE,
    definition: { id: definition.id, title: definition.title, fields: Object.fromEntries(Object.entries(definition.fields).map(([name, f]) => [name, {
      type: f.type, default: f.default, description: f.description, cliName: f.cliName, ...(f.values ? { values: f.values } : {}),
    }])) },
    requirements: root.default.serviceRequirements,
    sharedDefinition: [root.default, api.default].every((ext) => getExtensionConfigDefinition(ext) === definition),
    fixedDefinition: getExtensionConfigDefinition(createOutputStyleExtension()) ?? null,
  };
  await record('./reference.json', JSON.stringify({ metadata, api: apiCases, activation, savings, legacy }, null, 2) + '\n');
  console.log(`Output-style reference: ${apiCases.length} API, ${activation.length} activation, ${savings.length} savings, ${legacy.length} legacy cases.`);
}
