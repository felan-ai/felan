import { createInterface } from 'node:readline';
import { pathToFileURL } from 'node:url';
import { once } from 'node:events';

const input = createInterface({ input: process.stdin, crlfDelay: Infinity });
const lines = input[Symbol.asyncIterator]();
const prompts = makePromptStream();
const toolMailbox = makeToolMailbox();
let query;
let turn = 0;
let idle = false;
let stale = false;
let steered = false;
let discarding = false;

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
async function controls() {
  for await (const line of lines) {
    const request = JSON.parse(line);
    if (request.op === 'discard') {
      discarding = true;
      prompts.fail(Error('conversation rewritten'));
      toolMailbox.release('Context was compacted; this query was discarded.');
      void query.interrupt?.().catch(()=>{});
      // Let the released MCP handlers return before Rust disposes this helper.
      await new Promise(setImmediate);
      await send({discarded:true});
      return true;
    }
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
    if (request.results?.length) await send({continued:turn});
    steered = !!request.prompt && !!request.results?.length;
    if (request.prompt) {
      try { await prompts.push(userMessage(request.prompt, steered ? 'next' : undefined)); }
      catch (error) {
        if (!steered) throw error;
        await send({missedSteer:true});
      }
    }
    for (const result of request.results ?? []) toolMailbox.deliver(result);
  }
}
async function main() {
  const first = await lines.next();
  if (first.done) return;
  const request = JSON.parse(first.value);
  const logs = queryLogs(request.agentDir, request.op);
  if (request.op === 'diagnostic') {
    logs.diagnostic(request.label, request.data);
    await send({end:true});
    return;
  }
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
  const options = { ...request.options, ...logs.cli, env };
  if (request.diagnostic) logs.diagnostic('empty_prompt', request.diagnostic);
  if (request.history) {
    const warnings = [];
    const resume = rebuild(options.cwd, options.extraArgs.model, request.history, request.previous, request.rotate,
      (message, path) => warnings.push(logs.integrity(message, options.cwd, path)));
    if (resume) options.resume = resume;
    for (const warning of warnings) await send({sessionWarning:warning});
  }
  logs.debug(`spawn Claude Code ${request.op}`);
  let prompt = prompts.stream;
  if (request.tools?.length) {
    options.mcpServers = {'custom-tools':createToolServer(sdk, 'custom-tools', request.tools.map(t=>({
      name:t.name, description:t.description, inputSchema:t.parameters, handler:toolMailbox.take,
    })))};
  }
  if (request.op === 'summary') {
    prompt = typeof request.prompt === 'string' ? request.prompt : (async function*(){ yield userMessage(request.prompt); })();
  } else if (!probe) {
    void prompts.push(userMessage(request.prompt)).catch(()=>{});
  }
  if (!probe) {
    await send({inherited:['ANTHROPIC_API_KEY','ANTHROPIC_AUTH_TOKEN','ANTHROPIC_BASE_URL'].some(k=>env[k] !== undefined)});
  }
  try { query = sdk.query({prompt, options}); }
  catch (error) {
    if (probe) throw error;
    await send({queryError:error instanceof Error ? error.message : String(error)});
    return;
  }
  if (probe) {
    let rows, timer;
    try {
      rows = await Promise.race([query.supportedModels(), new Promise((_, reject) => {
        timer = setTimeout(() => reject(Error('Claude Code did not list its models within 20s')), 20000);
      })]);
      if (!Array.isArray(rows)) throw Error('Claude Code returned an invalid model list');
    } finally {
      clearTimeout(timer);
      prompts.end();
      const completed = query;
      query = undefined;
      completed.close();
    }
    await send({models:rows.filter(r=>typeof r?.value === 'string').map(({value,resolvedModel}) => typeof resolvedModel === 'string' ? {value,resolvedModel} : {value})});
    return;
  }
  const stream = (async () => {
    for await (const message of query) {
      logs.record(message);
      if (logs.enabled) logs.debug(`SDK event: ${message.type}${message.subtype ? `/${message.subtype}` : ''}`);
      if (idle && message.type !== 'system') {
        if (!stale) { stale=true; await send({stale:true}); prompts.end(); }
        continue;
      }
      if (message.type==='result' && message.subtype==='success' && !message.is_error) {
        if (steered) prompts.end();
        else if (request.live) idle=true;
      }
      const reset = message.rate_limit_info?.resetsAt;
      await send({turn, message, ...(reset ? {resetTime:new Date(reset*1000).toLocaleTimeString()} : {})});
      if (message.type === 'result' && ((!request.live && !steered) || message.subtype !== 'success' || message.is_error)) break;
    }
    await send({end:true});
  })();
  const control = controls().then(discarded => {if (!discarded) {prompts.end();return stream;}});
  await Promise.race([stream, control]);
  if (discarding) await control;
}
let failure;
try { await main(); }
catch (err) { failure = idle ? {stale:true,rotate:true} : {error:err instanceof Error ? err.message : String(err)}; }
finally {
  prompts.fail(Error('Query ended'));
  toolMailbox.release('Query ended');
  query?.close();
  input.close();
  process.stdin.destroy();
}
if (failure) await send(failure);
