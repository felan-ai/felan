import { collectRequests, priorityIds } from './requests.mjs';

const baseTools = ['read', 'bash', 'edit', 'write', 'grep', 'find', 'ls', 'ask_user', 'Agent', 'TaskCreate'];
function recorder(config, initialTools = baseTools) {
  const hooks = new Map(), bus = new Map(), tools = [], active = [...initialTools];
  const pi = {
    config, runtime: {}, services: { get: () => undefined },
    on: (k, h) => hooks.set(k, [...hooks.get(k) ?? [], h]),
    events: { on: (k, h) => bus.set(k, h) },
    getActiveTools: () => [...active], setActiveTools: n => active.splice(0, active.length, ...n),
    registerTool: t => tools.push(t.name),
  };
  async function emit(k, event, ctx) {
    let reply;
    for (const cb of hooks.get(k) ?? []) reply = await cb(event, ctx);
    return reply;
  }
  return { pi, emit, hooks, bus, tools, active };
}
function configCases(pkg) {
  const inputs = [null, [], 1, {}, {fast:true}, {fast:true, verbosity:'high',forceCachedWebSockets:false,postAgentRunCompaction:false,imageGeneration:false}, {x: 2}];
  for (const k of ['fast', 'imageGeneration', 'forceCachedWebSockets', 'postAgentRunCompaction', 'verbosity','priority']) {
    for (const v of [true,false,'yes',null,[],{},1, ...(k === 'priority' ? ['normal','fast','ultrafast','priority','legacy',''] : k === 'verbosity' ? ['low','medium','high','max'] : [])]) inputs.push({[k]:v});
  }
  return inputs.map(input => {
    try { return {input, value: pkg.validateCodexConfig(input)}; }
    catch (e) {return {input, error:e.message};}
  });
}
const configs = [{}, {fast:true}, {priority:'normal',fast:true}, {priority:'ultrafast',verbosity:'high'}, {priority:'fast',verbosity:'medium',forceCachedWebSockets:false}, {priority:'normal'}, {priority:'fast',fast:true}, {priority:'ultrafast',fast:true}];
const models = [
  ['openai-codex','gpt-6-astra','openai-codex-responses'],['openai','gpt-6.1-sol','openai-responses'],
  ['openai-codex','gpt-6.2-astra','openai-codex-responses'],['openai','gpt-6.2-sol','openai-responses'],
  ['openai','gpt-6-sol','openai-responses'],['openai','GPT','openai-responses'],['openai','gpt-','openai-responses'],
  ['openai','gpt5','openai-responses'],['openai','o3','openai-responses'],['OpenAI','gpt-6-astra','openai-responses'],
  ['custom','gpt-6-astra','openai-responses'],['openai','gpt-6-astra','openai-completions'],['openai-codex','codex-mini','openai-codex-responses'],
  ['openai','gpt-6-astra','openai-codex-responses'],['openai-codex','gpt-6-astra','openai-responses'],
  ...priorityIds.map(id => ['openai-codex',id,'openai-codex-responses']),
].map(([provider,id,api])=>({provider,id,api}));
const payloads = [{}, {model:'keep',reasoning:{effort:'high'},text:{format:{type:'text'}},service_tier:'ultrafast'},
  {tools:[{type:'function',strict:null,name:'a'},{type:'function',strict:true},{type:'function',strict:false},{type:'function'}, {type:'other',strict:null},null,1],text:'bad'},
  {tools:{},text:null}, [],null, 1];
const options = [undefined, {transport:'websocket',serviceTier:'ultrafast'}, {transport:'sse'}, {transport:'websocket-cached'}, {transport:'auto',textVerbosity:'medium'}];
export async function collect(pkg, record) {
  await record('config.json', configCases(pkg));
  const matrix = [], activations = [];
  for (const [c, overrides] of configs.entries()) {
    const h = recorder(overrides);
    await pkg.default(h.pi);
    const execution = pkg.default.execution({config:overrides});
    for (const [m, model] of models.entries()) {
      const p = (m+c)%payloads.length, o = (m+c)%options.length;
      const output = await h.emit('before_provider_request', {payload:payloads[p]}, {model});
      let passed;
      execution.wrapStreamFunction((_m,_ctx,opts) => { passed=opts; })(model,{},options[o]);
      matrix.push({c,m,p,o, eligible:pkg.supportsCodexModel(model),native:execution.supportsNativeThinkingUpdates(model), output, passed});
    }
  }
  for (const initial of [baseTools, ['apply_patch','Agent','write','bash'], ['read','bash']]) {
    const h = recorder({}, initial);
    await pkg.default(h.pi);
    const replies = [];
    for (const m of [null, 0,1,7,5,12,10]) {
      const model = models[m];
      await h.emit(m === null ? 'session_start':'model_select',{model},{model}); replies.push({m, active:[...h.active]});
    }
    activations.push({initial, replies});
  }
  const h = recorder({}); await pkg.default(h.pi);
  await record('policy.json',{configs,models,payloads,options,matrix,activations,registrations:{hooks:[...h.hooks.keys()],bus:[...h.bus.keys()],tools:h.tools}});
  await collectRequests(pkg, recorder, record);
  await compactionCases(pkg,record);
}
async function compactionCases(pkg,record) {
  const cases = [
    ['default', {}, 'start run threshold hold settle hold threshold complete:0 threshold settle run threshold settle'],
    ['aborted',{},'threshold settle abort:0 threshold settle'], ['error',{},'threshold settle error:0'],
    ['manual',{},'threshold manual hold settle'], ['overflow',{},'threshold overflow hold settle'],
    ['immediate',{},'run threshold overflow persisted threshold settle'],
    ['replacement',{},'threshold settle start threshold settle complete:0 threshold complete:1 settle'],
    ['stale error',{},'threshold settle shutdown error:0 hold'], ['stale success',{},'threshold settle shutdown complete:0'],
    ['foreign entry',{},'overflow start run overflow foreign persisted threshold settle'],
    ['branch advanced',{},'run overflow advanced threshold settle'], ['retry',{},'run overflow failed overflow persisted threshold settle'],
    ['queued',{},'run threshold settle manual run threshold settle persisted idle complete:0 hold'],
    ['disabled',{postAgentRunCompaction:false},'run threshold hold settle'],
    ['ineligible',{},'other threshold hold settle'], ['change model',{},'threshold other settle gpt settle'], ['idle',{},'idle threshold settle'],
    ['foreign entry without successor',{},'run overflow foreign threshold hold settle'],
    ['foreign entry with reused id',{},'run overflow reused threshold hold settle'],
    ['queued while busy',{},'run threshold settle run threshold settle complete:0 hold settle'],
    ['failed immediate with deferred retry',{},'run overflow failed threshold hold settle'],
    ['cancelled after shutdown',{},'run threshold settle shutdown cancelled:0 hold'],
    ['explicit compaction',{},'run manual overflow settle'],
  ];
  const recorded=[];
  for (const [name,config,commands] of cases) {
    const h=recorder(config); await pkg.default(h.pi);
    let idle=false, current; const calls=[], events=[];
    const ctx={model:models[0],isIdle:()=>idle,compact:cb=>calls.push(cb),ui:{notify:(text,level)=>events.push({text,level})},sessionManager:{getEntry:id=>current?.id===id?current:undefined}};
    const steps=[];
    for(const cmd of commands.split(' ')) {
      let reply, entry, currentEntry;
      if (['start','shutdown','run','settle','failed'].includes(cmd)) await h.emit(({start:'session_start',shutdown:'session_shutdown',run:'agent_start',settle:'agent_settled',failed:'session_compact_failed'})[cmd],{},ctx);
      else if (['manual','overflow','threshold'].includes(cmd)) reply=await h.emit('session_before_compact',{reason:cmd},ctx);
      else if(['persisted','advanced','foreign','reused'].includes(cmd)) {
        entry = { id: cmd, parentId: cmd === 'advanced' ? 'new-custom-entry' : 'initial-leaf' };
        if (cmd === 'reused') current = { ...entry, parentId: 'other-leaf' };
        else if (cmd !== 'foreign') current = entry;
        currentEntry = ctx.sessionManager.getEntry(entry.id);
        await h.emit('session_compact',{compactionEntry:entry},ctx);
      } else if(cmd.includes(':')) {
        const [kind,idx]=cmd.split(':'); const cb=calls[Number(idx)];
        if(kind==='complete')cb.onComplete({});
        else cb.onError(new Error(kind==='abort'?'Turn prefix summarization failed: This operation was aborted':kind==='cancelled'?'Compaction cancelled':'disk full'));
      } else if(cmd==='idle')idle=true;
      else if(cmd==='other')ctx.model=models[8];
      else if(cmd==='gpt')ctx.model=models[0];
      const holds=[];h.bus.get('felan:run-hold')({refuse:r=>holds.push(r)});
      steps.push({cmd,entry,currentEntry,reply,calls:calls.length,holds,events:events.splice(0)});
    }
    recorded.push({name,config,steps});
  }
  await record('compaction.json',recorded);
}
