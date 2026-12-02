import assert from 'node:assert/strict';
import {spawnSync} from 'node:child_process';
import {mkdir, mkdtemp, readFile, rm, writeFile} from 'node:fs/promises';
import {join} from 'node:path';

const dir = await mkdtemp('/tmp/felan-claude-probe-');
const replay = process.argv.includes('--replay');
const keys = [
  'ANTHROPIC_API_KEY', 'ANTHROPIC_AUTH_TOKEN', 'ANTHROPIC_BASE_URL',
  'CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC', 'DISABLE_TELEMETRY',
  'DISABLE_ERROR_REPORTING', 'DISABLE_AUTOUPDATER', 'DISABLE_BUG_COMMAND',
  'ENABLE_CLAUDEAI_MCP_SERVERS', 'DISABLE_AUTO_COMPACT',
];
const rows = [{value:'opus',resolvedModel:'claude-opus-5-5',displayName:'Opus'}, null,
  {value:42}, {value:'haiku',resolvedModel:7}];

function queryDouble({prompt, options}, kind, rows, report, keys) {
  const {cwd, env, ...flags} = options;
  const request = {flags, env:Object.fromEntries(keys.filter(k=>k in env).map(k=>[k,env[k]]))};
  let closed = 0;
  const drained = (async () => { const seen=[]; for await (const m of prompt) seen.push(m); return seen; })();
  return {
    supportedModels: async () => {
      if (kind === 'failed') throw Error('Not logged in');
      if (kind === 'timeout') return new Promise(()=>{});
      return rows;
    },
    close() { closed++; report(() => drained.then(seen=>({request,closed,seen}))); },
  };
}
function speedUpTimeout() {
  const real = globalThis.setTimeout;
  globalThis.setTimeout = (cb, ms, ...args) => real(cb, ms === 20000 ? 0 : ms, ...args);
  return () => { globalThis.setTimeout = real; };
}

try {
  process.chdir(dir);
  for (const k of ['HOME','CLAUDE_CONFIG_DIR','FELAN_AGENT_DIR','PI_CODING_AGENT_DIR']) {
    process.env[k] = join(dir,k);
    await mkdir(process.env[k]);
  }
  delete process.env.CLAUDE_BRIDGE_DEBUG;
  delete process.env.CLAUDE_BRIDGE_RECORD_STREAM;
  const target = new URL('./probe.json',import.meta.url);
  const original = replay ? null : await import('../../../../packages/ext-claude-code/dist/bridge/index.js');
  if (original) {
    const {fakeSdk} = await import('../../../../packages/ext-claude-code/test/upstream/lib/fake-sdk.mjs');
    const {setClaudeAgentSdk} = await import('../../../../packages/ext-claude-code/dist/index.js');
    setClaudeAgentSdk(fakeSdk());
  }
  const helper = replay && (await Promise.all(['history','mcp-server','prompt-stream','logging','main'].map(
    name=>readFile(new URL(`../helper/${name}.mjs`,import.meta.url),'utf8')))).join('\n');
  const cases = [];
  for (const kind of ['filtered','opted-out','failed','recover','invalid','timeout']) {
    for (const k of keys) delete process.env[k];
    process.env.ANTHROPIC_API_KEY = 'test-key';
    const optedOut = kind === 'opted-out';
    if (optedOut) Object.assign(process.env,{CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC:'true',DISABLE_TELEMETRY:'1'});
    const settings = optedOut ? {inheritAnthropicEnvironment:true} : {pathToClaudeCodeExecutable:'/opt/claude'};
    const offered = kind === 'invalid' ? {models:[]} : optedOut ? [] : rows;
    let answer, trace;
    if (replay) {
      const entry = join(dir,'sdk.mjs'), log = join(dir,'probe-log.json');
      await writeFile(entry, `
        import {writeFileSync} from 'node:fs';
        export class McpServer {}
        export const CallToolRequestSchema={}, ListToolsRequestSchema={};
        if (${kind === 'timeout'}) (${speedUpTimeout})();
        export function query(input) {
          return (${queryDouble})(input,${JSON.stringify(kind)},${JSON.stringify(offered)},
            capture=>capture().then(trace=>writeFileSync(${JSON.stringify(log)},JSON.stringify(trace))),${JSON.stringify(keys)});
        }
      `);
      const options = {cwd:dir,tools:[],strictMcpConfig:true,persistSession:false};
      if (settings.pathToClaudeCodeExecutable) options.pathToClaudeCodeExecutable=settings.pathToClaudeCodeExecutable;
      const result = spawnSync(process.execPath,['--input-type=module','--eval',helper], {
        cwd:dir, input:JSON.stringify({op:'probe',entry,agentDir:dir,options,settings})+'\n', encoding:'utf8', timeout:5000,
      });
      assert.ifError(result.error);
      assert.equal(result.status,0,result.stderr);
      answer = JSON.parse(result.stdout);
      trace = JSON.parse(await readFile(log,'utf8'));
    } else {
      if (kind !== 'recover') original.__test.resetSupportedModels();
      let capture;
      original.__test.setQuery(input=>queryDouble(input,kind,offered,cb=>{capture=cb;},keys));
      const restore = speedUpTimeout();
      try { answer={models:await original.claudeCodeSupportedModels(settings)}; }
      catch (error) { answer={error:error.message}; }
      finally { restore(); }
      trace = await capture();
    }
    cases.push({kind,answer,trace});
  }
  const data = JSON.stringify(cases,null,2)+'\n';
  if (!replay && process.argv.includes('--write')) await writeFile(target,data);
  else assert.deepEqual(cases,JSON.parse(await readFile(target,'utf8')));
} finally { process.chdir('/tmp'); await rm(dir,{recursive:true,force:true}); }
