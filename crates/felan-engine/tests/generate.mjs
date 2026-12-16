import { mkdir, readFile, writeFile, rm, access } from 'node:fs/promises';
import { join } from 'node:path';
import { createServer } from 'node:http';
import { once } from 'node:events';
import crypto from 'node:crypto';
import { syncBuiltinESMExports } from 'node:module';
import assert from 'node:assert/strict';
import { offlineEnvironment } from '../../../migration/tools/offline-environment.mjs';

const dist = new URL('../../../original/packages/agent-core/dist/', import.meta.url);
try { await access(new URL('index.js', dist)); } catch {
  console.error('Skipping Felan engine oracle: agent-core dist is missing.'); process.exit(0);
}
const root = '/tmp/felan-engine-pi-oracle-v1';
await mkdir(root, { mode: 0o700 });
let server;
try {
  for (const dir of ['work', 'agent', 'session', 'home', 'tmp', 'rt']) await mkdir(join(root, dir));
  const cwd = join(root, 'work'), agentDir = join(root, 'agent');
  Object.assign(process.env, { ...offlineEnvironment(root), HOME: join(root,'home'), FELAN_AGENT_DIR: agentDir, PI_CODING_AGENT_DIR: agentDir,
    TMPDIR: join(root,'tmp'), PI_OFFLINE:'1', PI_SKIP_VERSION_CHECK:'1' });
  let serial = 0;
  crypto.randomUUID = () => (++serial).toString(16).padStart(8, '0') + '-0000-4000-8000-000000000000';
  syncBuiltinESMExports();
  const stamp = 1700000000123, RealDate = Date;
  const originalFetch = globalThis.fetch;
  globalThis.fetch = (input, init) => {
    assert.equal(new URL(input.url ?? input).origin, `http://127.0.0.1:${server.address().port}`);
    return originalFetch(input, init);
  };
  globalThis.Date = class extends RealDate {
    constructor(...args) { super(...(args.length ? args : [stamp])); }
    static now() { return stamp; }
  };
  Object.defineProperty(performance, 'now', { value: () => 1000 });
  const { HostAgentRuntime } = await import(new URL('host-agent-runtime.js',dist));
  const { createAgentCoreSession, ModelRuntime, SessionManager, SettingsManager } = await import(new URL('index.js',dist));
  const { createRuntimeCodingTools } = await import(new URL('tools.js', dist));
  const runtime = new HostAgentRuntime(cwd,{sessionStorageRoot:join(root,'session'),agentStorageRoot:agentDir});
  const bash = createRuntimeCodingTools(runtime).find(tool => tool.name === 'bash');
  const bashData = Object.fromEntries(['name','description','parameters','constrainedSampling','outputSchema','promptSnippet','promptGuidelines'].filter(k => bash[k] !== undefined).map(k=>[k,bash[k]]));
  let requests, replies, scripts, onRequest;
  server = createServer(async (req, res) => {
    const chunks = []; for await (const chunk of req) chunks.push(chunk);
    const n = requests.length;
    requests.push(Buffer.concat(chunks).toString());
    const hook = onRequest; onRequest = undefined;
    if (hook) await hook();
    const script = scripts[n];
    if (script?.abort) {replies.push(null); res.destroy(); return;}
    if (!script) { res.writeHead(400); res.end(); return; }
    const emit = (delta, finish_reason=null,usage) => 'data: '+JSON.stringify({id:'scripted-completion',object:'chat.completion.chunk',created:1,model:'script',choices:[{index:0,delta,finish_reason}],...(usage && {usage})})+'\n\n';
    const sse = emit({role:'assistant'}) + emit(script.finish ? {} : typeof script === 'string' ? {content:script} : {tool_calls:[{index:0,id:'call-1',type:'function',function:{name:'read',arguments:JSON.stringify({path:'fixture.txt'})}}]}) + emit({},script.finish ?? (typeof script==='string'?'stop':'tool_calls'),{prompt_tokens:12,completion_tokens:3,total_tokens:15})+'data: [DONE]\n\n';
    replies.push(sse); res.writeHead(200,{'content-type':'text/event-stream'}); res.end(sse);
  });
  server.listen(0,'127.0.0.1'); await once(server,'listening');
  const spec = {id:'script',name:'Script',input:['text'],reasoning:false,contextWindow:128000,maxTokens:4096,cost:{input:0,output:0,cacheRead:0,cacheWrite:0}};
  const reasoningSpec = {...spec,id:'reason',name:'reason',reasoning:true};
  await writeFile(join(agentDir,'models.json'),JSON.stringify({providers:{m1:{api:'openai-completions',baseUrl:`http://127.0.0.1:${server.address().port}/v1`,apiKey:'fixture-only',models:[spec,reasoningSpec]}}}));
  const modelRuntime = await ModelRuntime.create({authPath:join(agentDir,'auth.json'),modelsPath:join(agentDir,'models.json')});
  const settings = { defaultProvider:'m1',defaultModel:'script',retry:{enabled:true,baseDelayMs:0,maxRetries:1,provider:{maxRetries:0}}, compaction:{enabled:false} };
  await writeFile(join(cwd,'fixture.txt'),'A violet bicycle.\n');
  const skillFile="---\nname: sample\ndescription: >-\n  Use <sample>\n  & read.\n---\nSample body.";await writeFile(join(cwd,'SKILL.md'),skillFile);

  let sessions = [];
  for (const probe of [false,true]) {
    serial=0; requests=[]; replies=[]; scripts=[{},'Read complete.','Resumed.'];
    if(probe)scripts.push('Skill loaded.','Boundary continued.');
    if(!probe)scripts.push('Started.','Steered.','Followed up.',{abort:true},{finish:'error'},'Recovered.');
    if(probe) await writeFile(join(cwd,'AGENTS.md'),'Use the fixture.\n');
    const settingsManager=SettingsManager.inMemory(settings);
    let manager=SessionManager.create(cwd,join(root,'session'),{id:probe?'probe':'plain'});
    let events=[],hooks=[];
    const modelSection = prompt => prompt.match(/<model>[^]*?<\/model>/)?.[0];
    const inspect = {name:'identity',factory(pi) {
      let getPrompt;
      pi.on('session_start', (_, ctx) => { getPrompt = ctx.getSystemPrompt; });
      pi.registerCommand('inspect_model', { handler(_, ctx) {
        hooks.push(JSON.stringify([modelSection(getPrompt()), ctx.getSystemPromptOptions().model]));
      }});
      pi.on('before_agent_start', (e, ctx) => {
        hooks.push(JSON.stringify([e.systemPromptOptions.model, modelSection(ctx.getSystemPrompt())]));
        if (!probe && e.prompt === 'Read fixture') e.systemPromptOptions.sections.codemode = 'Prompt hook section.';
        if (e.prompt === 'Queue prompt') e.systemPromptOptions.model = { id:'stale', name:'stale', provider:'old' };
      });
    }};
    const inlineExtensions = probe?[{name:'probe',factory(pi){
      let extend=false;
      for (const name of ['structured_probe','plain_probe']) pi.registerTool({
        name, label:name, description:name, parameters:{type:'object',properties:{}}, defaultActive:false,
        ...(name==='structured_probe'?{outputSchema:{type:'object',properties:{word:{type:'string'}},required:['word']}}:{}),
        execute(){throw Error('Projection probes are never called');},
      });
      pi.on('session_start', e=>{
        hooks.push(e.type, JSON.stringify(pi.getAllTools().filter(t=>t.name.endsWith('_probe')).map(({name,outputSchema})=>({name,outputSchema}))));
      });
      pi.on('input', e=>({action:'transform',text:e.text+'!'}));
      pi.on('agent_before_settle',()=>{if(extend){extend=false;return {entries:[{type:'custom_message',customType:'more',display:false,content:'Continue'}],continue:true};}});
      pi.on('before_agent_start',e=>{ extend=e.prompt.includes('<skill name=');e.systemPromptOptions.sections.probe='Only the test.'; return {...(extend?{systemPrompt:'Forced prompt.'}:{}),message:{customType:'oracle',content:'Hidden note',display:false,details:{x:1}}}; });
      pi.on('tool_call', e=>{hooks.push(e.type+':'+e.toolName);e.input.path='AGENTS.md'});
      pi.on('tool_result', e=>{hooks.push(e.type+':'+e.toolName+':'+e.input.path+':'+e.content[0].text);return {content:[{type:'text',text:'Probe read.'}]};});
      pi.on('message_end', e=>{if(e.message.role==='user'&&e.message.content[0]?.text==='Resume prompt!')return {message:{...e.message,content:[{type:'text',text:'Edited prompt.'}]}} ;});
      pi.on('before_provider_request', e=>({...e.payload,user:'probe'}));
      pi.on('agent_settled',e=>{hooks.push(e.type)});
    }},inspect]:[inspect];
    const phases=[];
    for (const prompt of ['Read fixture','Resume prompt',...(probe?['/skill:sample more']:['Queue prompt','Abort prompt','Retry prompt'])]) {
      const {session}=await createAgentCoreSession({runtime,agentDir,modelRuntime,settingsManager,sessionManager:manager,extensionPackages:[],importExtension(){ throw Error('Unexpected package'); }, inlineExtensions,
        ...(probe?{skillPaths:[join(cwd,'SKILL.md')]}:{skills:[]}),appendSystemPrompt:probe?[' ','  Appended.  ']:[]});
      try {
        await session.bindExtensions({});
        session.subscribe(e=>{events.push(JSON.parse(JSON.stringify(e)))});
        if (prompt==='Queue prompt') {
          await session.setModel(modelRuntime.getModel('m1','reason')); session.setThinkingLevel('high');
          await session.prompt('/inspect_model');
          onRequest=async()=>{await session.steer('A steering message');await session.followUp('A follow up');};
        } else if (prompt==='Abort prompt') onRequest=()=>session.abort();
        await session.prompt(prompt);
        const transcript=await readFile(manager.getSessionFile(),'utf8');
        phases.push({prompt,events,transcript}); events=[];
      } finally {session.dispose();}
      manager=SessionManager.open(manager.getSessionFile());
    }
    assert.equal(requests.length,scripts.length); sessions.push({probe,phases,requests,replies,hooks});
  }
  const save=async(path,data)=>{const file=new URL(path,import.meta.url),s=JSON.stringify(data,null,2)+'\n';if(process.argv.includes('--write')) await writeFile(file,s); else assert.equal(await readFile(file,'utf8'),s);};
  const tiers=await import(new URL('model-tiers.js',dist));
  const refs=['openai/gpt-6.2-sol','openai/gpt-6.1-sol','openai/gpt-6.3-astra','openai/gpt-6.2-terra','openai/gpt-6.2-luna','openai-codex/gpt-5.5','anthropic/claude-opus-5','anthropic/claude-haiku-4','deepseek/deepseek-r1','zai/glm-5.1','zai/glm-5-air','openrouter/vendor/qwen-100b','openrouter/vendor/qwen-14b','moonshotai/kimi-k2','minimax-cn/model-m3','mistral/ministral-large','google-vertex/gemini-flash_lite','google/gemini-pro','custom/nova-micro','xai/grok-non-reasoning','custom/llama-70b','xiaomi/mimo-pro','nvidia/nemotron-ultra','proxy/~o1'];
  const models=refs.map(tiers.parseModelReference);
  const choices=[];
  for(const tier of tiers.MODEL_TIERS)for(const preferredModel of [undefined,...models])choices.push({tier,preferredModel,model:tiers.selectModelForTier(tier,models,{preferredModel})?.model});
  await save('tiers.json',{models:models.map(m=>({...m,family:tiers.getModelFamily(m),strength:tiers.getModelStrength(m)})),choices});
  await save('oracle.json',{cwd,stamp,settings,spec,reasoningSpec,skillFile,sessions}); await save('../src/bash.json',bashData);
} finally { if(server){server.closeAllConnections();server.close();} await rm(root,{recursive:true,force:true}); }
