import { createInterface } from 'node:readline';
import { pathToFileURL } from 'node:url';
import { once } from 'node:events';

const input = createInterface({ input: process.stdin, crlfDelay: Infinity });
const lines = input[Symbol.asyncIterator]();
const prompts = makePromptStream();
const pending = new Map();
const delivered = new Map();
let query;
let turn = 0;
let idle = false;
let stale = false;

async function send(frame) {
  if (!process.stdout.write(JSON.stringify(frame) + '\n')) await once(process.stdout, 'drain');
}

function childEnv(settings, probe) {
  const env = { ...process.env, ENABLE_CLAUDEAI_MCP_SERVERS: '0', DISABLE_AUTO_COMPACT: '1' };
  if (probe) {
    for (const key of ['DISABLE_ERROR_REPORTING','DISABLE_AUTOUPDATER','DISABLE_BUG_COMMAND']) env[key] ??= '1';
  } else env.CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC = '1';
  if (!settings.inheritAnthropicEnvironment) {
    for (const key of ['ANTHROPIC_API_KEY','ANTHROPIC_AUTH_TOKEN','ANTHROPIC_BASE_URL']) delete env[key];
  }
  return env;
}
function toolResult(id) {
  if (delivered.has(id)) {
    const result = delivered.get(id);
    delivered.delete(id);
    return result;
  }
  return new Promise((resolve) => pending.set(id, resolve));
}
async function controls() {
  for await (const line of lines) {
    const request = JSON.parse(line);
    if (request.op !== 'continue') throw Error('Invalid Claude helper request');
    if (stale) break;
    if (request.effort) {
      let timer;
      try {
        await Promise.race([query.applyFlagSettings({effortLevel: request.effort}), new Promise((_,reject) => {
          timer = setTimeout(()=>reject(Error('no answer within 10000 ms')),10000);
        })]);
      } catch {
        await send({retry:true});
        break;
      } finally { clearTimeout(timer); }
    }
    if (stale) break;
    idle = false;
    turn++;
    if (request.prompt) await prompts.push(userMessage(request.prompt, request.results?.length ? 'next' : undefined));
    for (const result of request.results ?? []) {
      if (pending.has(result.toolCallId)) {
        pending.get(result.toolCallId)(result);
        pending.delete(result.toolCallId);
      } else delivered.set(result.toolCallId, result);
    }
  }
}
async function main() {
  const first = await lines.next();
  if (first.done) return;
  const request = JSON.parse(first.value);
  let sdk;
  try { sdk = await import(pathToFileURL(request.entry).href); }
  catch { throw Error('Could not load Claude Agent SDK; run /claude-code install'); }
  for (const name of ['query','McpServer','CallToolRequestSchema','ListToolsRequestSchema']) {
    if (typeof sdk[name] !== (name.endsWith('Schema') ? 'object' : 'function') || sdk[name] === null) {
      throw Error(`Invalid Claude Agent SDK: missing ${name} export; run /claude-code install`);
    }
  }
  const probe = request.op === 'probe';
  const env = childEnv(request.settings, probe);
  const options = { ...request.options, env };
  if (request.history) { const resume=rebuild(options.cwd,options.extraArgs.model,request.history,request.previous,request.rotate); if(resume) options.resume=resume; }
  let prompt = prompts.stream;
  if (request.tools?.length) {
    options.mcpServers = {'custom-tools':createToolServer(sdk, 'custom-tools', request.tools.map(t=>({
      name:t.name, description:t.description, inputSchema:t.parameters, handler:toolResult,
    })))};
  }
  if (request.op === 'summary') {
    prompt = typeof request.prompt === 'string' ? request.prompt : (async function*(){ yield userMessage(request.prompt); })();
  } else if (!probe) {
    void prompts.push(userMessage(request.prompt)).catch(()=>{});
  }
  query = sdk.query({prompt, options});
  if (probe) {
    const rows = await query.supportedModels();
    if (!Array.isArray(rows)) throw Error('Claude Code returned an invalid model list');
    await send({models:rows.filter(r=>typeof r?.value === 'string').map(({value,resolvedModel}) => typeof resolvedModel === 'string' ? {value,resolvedModel} : {value})});
    return;
  }
  await send({inherited:['ANTHROPIC_API_KEY','ANTHROPIC_AUTH_TOKEN','ANTHROPIC_BASE_URL'].some(k=>env[k] !== undefined)});
  const stream = (async () => {
    for await (const message of query) {
      if (idle && message.type !== 'system') {
        if (!stale) { stale=true; await send({stale:true}); prompts.end(); }
        continue;
      }
      if (message.type==='result' && request.live && message.subtype==='success' && !message.is_error) idle=true;
      const reset = message.rate_limit_info?.resetsAt;
      await send({turn, message, ...(reset ? {resetTime:new Date(reset*1000).toLocaleTimeString()} : {})});
      if (message.type === 'result' && (!request.live || message.subtype !== 'success' || message.is_error)) break;
    }
    await send({end:true});
  })();
  await Promise.race([stream, controls().then(() => {prompts.end();return stream;})]);
}
try { await main(); }
catch (err) { await send(idle ? {stale:true,rotate:true} : {error:err instanceof Error ? err.message : String(err)}); }
finally {
  prompts.fail(Error('Query ended'));
  for (const resolve of pending.values()) resolve({content:[{type:'text',text:'Query ended'}],isError:true});
  query?.close();
  input.close();
  process.stdin.destroy();
}
