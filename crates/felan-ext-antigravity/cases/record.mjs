import { createHash } from 'node:crypto';
import { mkdtemp, mkdir, readFile, rm, writeFile } from 'node:fs/promises';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';

const dir = await mkdtemp('/tmp/felan-agy-record-');
const node = process.execPath;
const dist = new URL('../../../original/packages/ext-antigravity/dist/', import.meta.url);
const fixture = fileURLToPath(new URL('./agy.sh', import.meta.url));
const load = name => import(new URL(`${name}.js`, dist));
const record = async (group, run) => {
  const selected = process.argv.find(arg => arg.startsWith('--only='))?.slice(7);
  if (selected && group !== selected) return;
  const rows = await run();
  const file = new URL(`${group}.json`, import.meta.url);
  const contents = JSON.stringify(rows, null, 2) + '\n';
  if (process.argv.includes('--write')) await writeFile(file, contents, { flag: 'wx' });
  else {
    const expected = JSON.parse(await readFile(file, 'utf8'));
    if (JSON.stringify(expected, null, 2) + '\n' !== contents) {
      for (const [i, row] of rows.entries()) {
        if (JSON.stringify(row) !== JSON.stringify(expected[i])) console.error(JSON.stringify({name: row.name, expected: expected[i], actual: row}));
      }
      throw new Error(`Difference in ${group}`);
    }
  }
  console.log(`${group}: ${rows.length} cases`);
};
const attempt = async run => {
  try { return { value: await run() }; }
  catch (error) { return { error: error.message }; }
};
const install = async (name, env = '') => {
  const bin = join(dir, name);
  await mkdir(bin);
  const command = join(bin, 'agy');
  await writeFile(command, (await readFile(fixture, 'utf8')).replace('\n', `\n${env}\n`), { mode: 0o700 });
  return command;
};

try {
  for (const key of Object.keys(process.env)) delete process.env[key];
  for (const key of ['HOME', 'FELAN_AGENT_DIR', 'PI_CODING_AGENT_DIR', 'TMPDIR', 'PATH']) {
    process.env[key] = join(dir, key);
    await mkdir(process.env[key]);
  }
  process.chdir(dir);
  await record('models', async () => {
    const { antigravitySettingsFromConfig } = await load('config');
    const { groupModels, agyModelId, toProviderModels } = await load('models');
    const rows = [];
    for (const [name, input] of Object.entries({ defaults: {}, override: { enabled: false, contextWindow: 12345,
      pathToAgyExecutable: '/some/agy' }, relative: { pathToAgyExecutable: 'agy' }, nul: { pathToAgyExecutable: '/agy\0' },
    fractional: { contextWindow: 2.5 }, zero: { contextWindow: 0 }, wrongType: { enabled: 'true' }, unknown: { other: true } })) {
      rows.push({ name, input, settings: await attempt(() => antigravitySettingsFromConfig(input)) });
    }
    for (const [name, input, options] of [
      ['plain', [{ id: 'plain', name: 'Plain' }, { id: 'gemini-any', name: 'Gemini' }]],
      ['tiers', [{ id: 'gemini-any-high', name: 'Gemini (HIGH) \ufeff' }, { id: 'plain-max', name: 'Plain (Max)' },
        { id: 'gemini-any-low', name: 'Gemini (Low)' }, { id: 'gemini-any-xhigh', name: 'Gemini (XHigh)' }], { contextWindow: 42 }],
      ['sparse', [{ id: 'family-xhigh', name: 'Different' }, { id: 'family-medium', name: 'Middle' },
        { id: 'family', name: 'Family' }, { id: 'lone-low', name: 'Lone (low)' }]],
    ]) {
      const entries = groupModels(input);
      const levels = [null, 'off', 'minimal', 'low', 'medium', 'high', 'xhigh', 'max'];
      rows.push({ name, input, options, entries, models: toProviderModels(entries, options), levels,
        selected: entries.map(entry => levels.map(level => agyModelId(entry, level ?? undefined))) });
    }
    return rows;
  });
  await record('activation', async () => {
    const { createAntigravityExtension, isAntigravityReady } = await load('index');
    const { findAgy, agyVersion, listAgyModels } = await load('cli');
    const rows = [];
    const realPlatform = process.platform;
    try {
      for (const [name, platform, offline, config, stub, path] of [
        ['disabled', 'linux', '', {enabled: false}],
        ['invalid', 'linux', '', {contextWindow: -1}],
        ['platform', 'win32', '1', {}],
        ['offline', 'linux', '0', {}],
        ['missing', 'linux', '', {}],
        ['invalidPath', 'linux', '', {pathToAgyExecutable: '/absent-ags-fixture'}],
        ['unreadableVersion', 'linux', '', {}, "VERSION=not-a-version"],
        ['oldVersion', 'linux', '', {}, "VERSION=1.4.99"],
        ['noModels', 'linux', '', {}, "MODELS=invalid"],
        ['signedOut', 'linux', '', {}, "MODEL_CODE=1; MODEL_ERROR='sign in'"],
        ['activated', 'darwin', '', {contextWindow: 12345}, '', true],
      ]) {
        const executable = stub === undefined ? undefined : await install(name, stub);
        process.env.PATH = path ? join(dir, name) : join(dir, 'PATH');
        process.env.PI_OFFLINE = offline;
        Object.defineProperty(process, 'platform', { value: platform });
        const calls = [];
        const deps = {
          findAgy: configured => { calls.push('find'); return findAgy(configured ?? (path ? undefined : executable)); },
          agyVersion: executable => { calls.push('version'); return agyVersion(executable); },
          listAgyModels: executable => { calls.push('models'); return listAgyModels(executable); },
        };
        const messages = [];
        const logger = Object.fromEntries(['warn','debug'].map(level => [level, (_, message) => messages.push({level, message})]));
        const ready = await isAntigravityReady(config, logger, deps);
        const repeatedReady = await isAntigravityReady(config, logger, deps);
        const readiness = { ready, repeatedReady, messages: messages.splice(0), calls: calls.splice(0) };
        const hooks = [];
        const providers = [];
        const extension = createAntigravityExtension(deps);
        const pi = { config, agentDir: dir, runtime: { logger }, on: name => hooks.push(name),
          registerProvider: (name, {api, apiKey, baseUrl, models}) => providers.push({name, api, apiKey, baseUrl, models}) };
        await extension(pi);
        await extension(pi);
        rows.push({ name, platform, offline, config, stub, path: Boolean(path), readiness,
          activation: { calls, messages, hooks, providers } });
      }
    } finally { Object.defineProperty(process, 'platform', { value: realPlatform }); }
    return rows;
  });

  await record('process', async () => {
    const { agyArguments, parseAgyLine, startAgy } = await load('process');
    const { agyVersion, isSupportedAgyVersion, listAgyModels } = await load('cli');
    const rows = [];
    for (const [name, line] of Object.entries({ invalid: 'not JSON', foreign: '{"event":"other"}',
      bare: '[]', omitted: '{"event":"init","init":{"agent":"felan"}}',
      invalidInit: '{"event":"init","conversation_id":42,"init":{"agent":null,"model":"m"}}',
      invalidStep: '{"event":"step_update","step_update":{"text_delta":3}}',
      invalidUsage: '{"event":"result","usage":{"thinking_tokens":null}}',
      invalidTool: '{"event":"step_update","step_update":{"tool_info":{"error":{"type":false}}}}',
      step: '{"event":"step_update","step_update":{"step_index":2.5,"text_delta":"🙂","custom":10}}',
      top: '{"event":"result","conversation_id":"example","usage":{"output_tokens":6}}',
      nested: '{"event":"result","result":{"status":"ERROR","error":"failure"}}',
    })) rows.push({ name, line, expected: parseAgyLine(line) ?? null });
    for (const [name, env] of [
      ['modelsWithNoise', "VERSION='  2.0.0-beta'; MODELS='not a row\nwrong id\tWrong\ngood\tGood \ngood\tAgain\nnext\t Next\tName\n'"],
      ['missingVersion', "VERSION='v1.5.0'; MODEL_CODE=1; MODEL_ERROR='bad listing'"],
      ['unavailable', "VERSION='1.4.0'; MODEL_ERROR='Sign-in required'; MODEL_CODE=1"],
    ]) {
      const executable = await install(name, env);
      const version = await agyVersion(executable) ?? null;
      rows.push({ name, env, version, supported: version !== null && isSupportedAgyVersion(version),
        models: await attempt(() => listAgyModels(executable)) });
    }
    const executable = await install('process');
    for (const [name, conversationId, prompts] of [
      ['double', 'continued', ['one\n"two" 🙂', 'next']], ['stderr', undefined, ['stderr']],
      ['withoutNewline', undefined, ['last']], ['cancel', undefined, []],
    ]) {
      const options = { model: 'gemini-fixture', agent: 'felan', settingsJson: '{"allow":[]}', conversationId };
      const trace = [];
      let promptIndex = 0;
      const child = startAgy({ executable, cwd: dir, ...options, onEvent(event) {
        trace.push(event);
        if (event.kind === 'init' || event.kind === 'result') {
          if (promptIndex < prompts.length) child.send(prompts[promptIndex++]);
          else if (name === 'cancel' || name === 'double') void child.stop();
        }
      }});
      const timer = setTimeout(() => { void child.stop(); }, 5000);
      try { await child.exited; } finally { clearTimeout(timer); }
      rows.push({ name, options, prompts, args: agyArguments(options), trace });
    }
    return rows;
  });

  await record('prompt', async () => {
    const { renderConversation, renderNewMessages, systemPromptChange, transcriptFingerprint, toolResultText } = await load('prompt');
    const rows = [];
    const image = { type: 'image', data: 'aW1hZ2U=', mimeType: 'image/png' };
    const text = text => ({ type: 'text', text });
    const user = content => ({ role: 'user', content, timestamp: 0 });
    const system = { role: 'system', content: 'Private', timestamp: 0 };
    const assistant = content => ({ role: 'assistant', content, api: 'antigravity', provider: 'antigravity', model: 'm',
      stopReason: 'stop', usage: { input: 0, output: 0, cacheRead: 0, cacheWrite: 0, totalTokens: 0,
        cost: { input: 0, output: 0, cacheRead: 0, cacheWrite: 0, total: 0 } }, timestamp: 0 });
    const tool = (content, isError = false) => ({ role: 'toolResult', content, toolCallId: 'id', toolName: 'test', isError, timestamp: 0 });
    for (const [name, messages] of [
      ['empty', []], ['user', [system, user('  exact 🙂\n'), system]],
      ['multimodal', [user([text('before'), image, text('after')])]],
      ['history', [system, user('first'), assistant([{type: 'thinking', thinking: 'hidden'}, text('answer'),
        {type: 'toolCall', id: 'id', name: 'test', arguments: { z: [{ b: 2, a: 1 }], '\u0001': '', '𐀀': 1, '\ue000': 2, 9: null, 2: true }}]),
        tool([text('found'), text(''), image], true), user('follow-up')]],
      ['continue', [user('test'), tool([text(''), text('')]), system]],
    ]) rows.push({ name, messages, replay: renderConversation(messages), delta: renderNewMessages(messages),
      fingerprint: transcriptFingerprint(messages), replies: messages.filter(m => m.role === 'toolResult').map(toolResultText) });
    for (const [name, before, input] of [
      ['same', ['same'], ['same']], ['insert', ['a', 'b', 'c', 'd'], ['a', 'b', 'x', 'c', 'd']],
      ['remove', ['a', 'b', 'c', 'd'], ['a', 'c', 'd']], ['replace', ['a', 'b', 'c'], ['a', 'x', 'c']],
      ['fromEmpty', [], ['x']], ['toEmpty', ['x'], []], ['rebuild', ['a'.repeat(4001)], ['b']],
    ]) rows.push({ name, before, input, change: systemPromptChange(before.join('\n'), input.join('\n')) });
    const digest = s => ({ length: s.length, sha256: createHash('sha256').update(s).digest('hex') });
    const messages = Array.from({length: 14}, (_, i) => user(`${i} ${'🙂'.repeat(26_000)}`)).concat(user('current'));
    const longResult = tool([text('x'.repeat(220_000))]);
    rows.push({ name: 'limits', replay: digest(renderConversation(messages)), delta: digest(renderNewMessages(messages)),
      reply: digest(toolResultText(longResult)) });
    return rows;
  });

  await record('provider', async () => {
    const { createAntigravityProvider } = await load('provider');
    const { startAgy } = await load('process');
    const { groupModels, toProviderModels } = await load('models');
    const models = groupModels([{id:'gemini-fixture-low',name:'Fixture (Low)'},{id:'gemini-fixture-high',name:'Fixture (High)'}]);
    const model = {...toProviderModels(models)[0], api: 'antigravity', provider: 'antigravity', baseUrl: 'antigravity'};
    const user = content => ({ role: 'user', content, timestamp: 0 });
    const rows = [];
    for (const [name, prompts, reasons] of [
      ['isolated', ['provider-echo']], ['continued', ['provider-echo', 'provider-next', 'provider-next'], ['low','low','high']],
      ['resultError', ['provider-failure']], ['exitAuth', ['provider-signin']], ['policy', ['provider-forbidden']],
      ['badAgent', ['provider-echo']], ['aborted', ['provider-wait']], ['unknown', ['provider-echo']],
      ['fallback', ['last']],
    ]) {
      const executable = await install(`provider-${name}`, name === 'badAgent' ? 'AGENT=other' : '');
      const calls = [];
      const provider = createAntigravityProvider({ executable, agentDir: dir, nodePath: node, models, startAgy(options) {
        calls.push({ model: options.model, conversationId: options.conversationId });
        const child = startAgy(options);
        return { ...child, send(prompt) { calls.push({ prompt }); child.send(prompt); } };
      }});
      try {
        const sessionId = 'record-session';
        const hooks = {};
        provider.registerSessionHooks({ on(name, fn) { hooks[name] = fn; } });
        const ctx = { sessionManager: { getSessionId: () => sessionId } };
        if (name === 'continued') await hooks.session_start({reason:'new'}, ctx);
        const trace = [];
        const messages = [];
        const systemPrompt = 'base prompt';
        for (const [i, prompt] of prompts.entries()) {
          messages.push(user(prompt));
          const controller = new AbortController();
          const stream = provider.streamSimple(name === 'unknown' ? {...model, id: 'unknown'} : model,
            { systemPrompt, messages }, { sessionId, reasoning: reasons?.[i], signal: controller.signal });
          const events = [];
          for await (const event of stream) {
            const { partial, message, error, ...rest } = event;
            if (message) rest.message = {...message, timestamp: 0, durationMs: undefined};
            if (error) rest.error = {...error, timestamp: 0, durationMs: undefined};
            events.push(rest);
            if (name === 'aborted' && event.type === 'text_delta') controller.abort();
          }
          trace.push(events);
          const result = await stream.result();
          messages.push({...result, timestamp: 0});
        }
        await hooks.session_shutdown({}, ctx);
        rows.push({ name, model, prompts, reasons, systemPrompt, calls, trace });
      } finally { await provider.dispose(); }
    }
    return rows;
  });

  await record('session-files', async () => {
    const { bridgeTools, toolsFingerprint, writeSessionFiles, removeSessionFiles } = await load('session-files');
    const { stat, access } = await import('node:fs/promises');
    const { spawnSync } = await import('node:child_process');
    const rows = [];
    for (const [name, textOnly, tools] of [
      ['tools', false, [{name:'read-file', description:'Read it', parameters:{type:'object',properties:{p:{type:'string'}}}},
        {name:'read_file'}, {name:'🙂'}, {name:'a'.repeat(50)}, {name:'a'.repeat(49)+'b'}]],
      ['textOnly', true, []], ['invalid', false, [{name:'invalid',parameters:{type:'array'}}]],
    ]) {
      const catalog = await attempt(() => bridgeTools(tools));
      if (!catalog.value) { rows.push({ name, tools, catalog }); continue; }
      const path = join(dir, `files-${name}'`);
      const socketPath = join(dir, 'fake.sock');
      const nodePath = "/path/to/no'de";
      const input = { nodePath, textOnly, systemPrompt: '# Instructions\n\nStart here.' };
      const settings = await writeSessionFiles({...input, dir:path, socketPath, tools:catalog.value});
      const files = [];
      for (const file of ['.agents/agents/felan/agent.md','.agents/mcp_config.json','.agents/hooks.json','mcp-shim.mjs','tool-hook.mjs']) {
        const full = join(path,file);
        const contents = (await readFile(full,'utf8')).replaceAll(JSON.stringify(path).slice(1,-1),'$SESSION')
          .replaceAll(path.replaceAll("'", "'\\''"), '$SESSION').replaceAll(socketPath,'$SOCKET');
        files.push({file, contents, mode: (await stat(full)).mode & 0o777});
      }
      const modes = await Promise.all(['.', '.agents', '.agents/agents', '.agents/agents/felan'].map(async name => (await stat(join(path,name))).mode & 0o777));
      const hook = ['mcp_felan_read_file', 'mcp_felan_read_file_2', 'mcp_felan_read_file_extra', 'read_file', null].map(name => {
        const input = name === null ? '{bad json' : JSON.stringify({ toolCall: {name} });
        const run = spawnSync(node, [join(path, 'tool-hook.mjs')], { input, encoding:'utf8' });
        if (run.status !== 0) throw new Error(run.stderr);
        return { input, expected: JSON.parse(run.stdout) };
      });
      await removeSessionFiles(path);
      const removed = await access(path).then(() => false, () => true);
      rows.push({ name, input, tools, catalog, hash: toolsFingerprint(catalog.value), settings: settings.settingsJson, files, modes, hook, removed });
    }
    return rows;
  });

  await record('tool-bridge', async () => {
    const { createToolBridge } = await load('tool-bridge');
    const { bridgeTools } = await load('session-files');
    const { createConnection } = await import('node:net');
    const { createInterface } = await import('node:readline');
    const { access } = await import('node:fs/promises');
    const bridge = await createToolBridge();
    const rows = [];
    try {
      const socket = createConnection({path:bridge.socketPath});
      const lines = createInterface({input:socket})[Symbol.asyncIterator]();
      let onCall;
      bridge.setTools(bridgeTools([{name:'some-tool',description:'Fixture tool'}]));
      const post = row => socket.write(`${JSON.stringify({jsonrpc:'2.0', ...row})}\n`);
      const read = async () => JSON.parse((await lines.next()).value);
      for (const [name, request] of [
        ['initialize', {id: null, method:'initialize',params:{protocolVersion:'2025-03-26'}}],
        ['initMissingVersion',{id:4,method:'initialize'}], ['ping',{id:'3',method:'ping'}],
        ['list',{id:4,method:'tools/list'}], ['unknownMethod',{id:5,method:'unknown'}],
        ['unknownTool',{id:6,method:'tools/call',params:{name:'ghost'}}],
        ['noListener',{id:7,method:'tools/call',params:{name:'some_tool'}}],
      ]) { post(request); rows.push({ name, request, response:await read() }); }
      const off = bridge.onCall(call => onCall(call));
      const waitCall = request => { const awaited = new Promise(resolve => { onCall = resolve; }); post(request); return awaited; };
      for (const isError of [false,true]) {
        const request = {id:7, method:'tools/call',params:{name:'some_tool',arguments:isError?[]:{name:'first'}}};
        const call = await waitCall(request);
        const reply = {text:isError?'Tool execution was not approved.':'Executed',isError};
        const pending = bridge.pending().includes(call.id);
        const replied = bridge.reply(call.id, reply);
        rows.push({ name:isError?'rejected':'approved', request, arguments:call.arguments, reply, pending, replied,
          response: await read(), repeated:bridge.reply(call.id,reply) });
      }
      const request = {id:7,method:'tools/call',params:{name:'some_tool',arguments:{}}};
      const notification = {method:'notifications/cancelled',params:{requestId:7}};
      const call = await waitCall(request);
      post(notification);
      post({id:9,method:'ping'});
      await read();
      rows.push({name:'cancelled',request,notification,pending:bridge.pending().includes(call.id),
        replied:bridge.reply(call.id,{text:'late',isError:false})});
      off();
    } finally { await bridge.close(); }
    rows.push({name:'removed',removed:await access(bridge.socketPath).then(()=>false,()=>true)});
    return rows;
  });
  await record('round-trip', async () => {
    const { createAntigravityProvider } = await load('provider');
    const { toProviderModels } = await load('models');
    const script = fileURLToPath(new URL('./agy-mcp.mjs', import.meta.url));
    const executable = join(dir,'agy');
    await writeFile(executable, `#!/bin/sh\nexec '${node}' '${script}' "$@"\n`, {mode:0o700});
    const models = [{id:'m',name:'Fixture',tiers:{}}];
    const model = {...toProviderModels(models)[0],provider:'antigravity',api:'antigravity',baseUrl:'antigravity'};
    const tool = {name:'probe',description:'Approval probe',parameters:{type:'object',properties:{label:{type:'string'}}}};
    const provider = createAntigravityProvider({executable,agentDir:dir,nodePath:node,models});
    try {
      const input = [{sessionId:'allowed',label:'allowed',text:'Executed',isError:false},
        {sessionId:'rejected',label:'rejected',text:'Tool execution was not approved.',isError:true}];
      let calls = await Promise.all(input.map(({sessionId,label}) => provider.streamSimple(model,
        {tools:[tool],messages:[{role:'user',content:label,timestamp:0}]},{sessionId}).result()));
      const ids = calls.map(call => call.content.find(item => item.type === 'toolCall').id);
      const unique = new Set(ids).size === input.length;
      const results = [];
      for (const i of [1,0]) {
        const {sessionId,label,text,isError} = input[i];
        const result = await provider.streamSimple(model,{tools:[tool],messages:[{role:'user',content:label,timestamp:0},calls[i],
          {role:'toolResult',toolCallId:ids[i],toolName:tool.name,isError,content:[{type:'text',text}],timestamp:0}]},{sessionId}).result();
        results.push({ sessionId, content:result.content, reason:result.stopReason });
      }
      calls = calls.map(call => ({reason:call.stopReason,content:call.content.map(({id,...rest})=>rest)}));
      return [{name:'same-request-id',input,model,tool,unique,calls,results}];
    } finally { await provider.dispose(); }
  });

  await record('process-group', async () => {
    const { startAgy } = await load('process');
    const script = fileURLToPath(new URL('./agy-group.mjs', import.meta.url));
    const executable = join(dir,'agy-group');
    await writeFile(executable, `#!/bin/sh\nexec '${node}' '${script}' "$@"\n`, {mode:0o700});
    const trace = [];
    const child = startAgy({executable,cwd:dir,agent:'felan',model:'fixture',settingsJson:'{}',onEvent(event) {
      trace.push(event);
      if (event.kind === 'init') void child.stop();
    }});
    const timer = setTimeout(() => { void child.stop(); }, 5000);
    try { await child.exited; } finally { clearTimeout(timer); }
    return [{ name:'reap-descendant', trace }];
  });

} finally {
  process.chdir('/tmp');
  await rm(dir, { recursive: true, force: true });
}
