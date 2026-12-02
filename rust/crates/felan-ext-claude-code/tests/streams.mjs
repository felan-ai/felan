import {routes} from './route-cases.mjs';
import {scripted} from './stream-cases.mjs';
import {history} from './records.mjs';
import {readFile,mkdtemp,mkdir,rm,writeFile} from 'node:fs/promises';
import {setImmediate as tick} from 'node:timers/promises';
const dir=await mkdtemp('/tmp/felan-claude-stream-');
const pkg=new URL('../../../../packages/ext-claude-code/',import.meta.url);
const originalCwd=process.cwd();
try {
 for(const k of ['HOME','CLAUDE_CONFIG_DIR','FELAN_AGENT_DIR','PI_CODING_AGENT_DIR']){process.env[k]=`${dir}/${k}`;await mkdir(process.env[k]);}
 for(const k of ['CLAUDE_BRIDGE_DEBUG','CLAUDE_BRIDGE_RECORD_STREAM','ANTHROPIC_AUTH_TOKEN','ANTHROPIC_API_KEY','ANTHROPIC_BASE_URL'])delete process.env[k];
 process.chdir(dir);
 const {activateClaudeCodeBridge,setClaudeAgentSdk}=await import(new URL('dist/index.js',pkg));
 const {__test,registerClaudeCodeWorkerHooks}=await import(new URL('dist/bridge/index.js',pkg));
 const {fakeSdk}=await import(new URL('test/upstream/lib/fake-sdk.mjs',pkg));setClaudeAgentSdk(fakeSdk());
 let config;const hooks={};activateClaudeCodeBridge({on(name,cb){hooks[name]=cb;},registerProvider(id,c){config=c;}},{settings:{},agentDir:dir,supportedModels:[{value:'claude-haiku-4-5'}]});
 const model={...config.models[0],provider:'claude-code',api:'claude-code',baseUrl:'claude-code'};
 const cases=[];
 const worker={};registerClaudeCodeWorkerHooks({on(n,f){worker[n]=f;}});
 await mkdir(dir+'/worker');
 for(const name of ['text','single-tool','parallel-tools','parallel-unserved','summary','error','invalid-login','unserved-tool','fallback','history','capture','image-summary','image-only-summary','orphan-result',...Object.keys(scripted),...routes.keys(),'worker']){
  const fixture = name==='parallel-unserved'?'parallel-tools':['text','single-tool','parallel-tools'].includes(name)?name:null;
  const messages=scripted[name]??(fixture?(await readFile(new URL(`test/upstream/fixtures/sdk-streams/${fixture}.jsonl`,pkg),'utf8')).trim().split('\n').map(l=>JSON.parse(l)):
    name==='error'?[{type:'result',subtype:'error_during_execution',errors:['offline']}]:name==='invalid-login'?[{type:'result',subtype:'success',is_error:true,result:'Invalid API key'}]:name==='unserved-tool'?[{type:'assistant',message:{id:'m1',content:[{type:'tool_use',id:'u1',name:'Bash',input:{}}]}},{type:'result',subtype:'success',result:'recovered'}]:name==='fallback'?[{type:'assistant',message:{id:'m1',content:[{type:'thinking',thinking:'think',signature:'sig'},{type:'text',text:'Hi'}]}},{type:'result',subtype:'success',result:'Hi'}]:[{type:'result',subtype:'success',result:'summary answer'}]);
  const special=routes.get(name);
  const context=special?.context??{messages:[{role:'user',content:'question',timestamp:0}],...(name.endsWith('summary')?{systemPrompt:'You are an advisor.'}:{tools:[{name:'read',description:'Read a file',parameters:{type:'object',properties:{}}}]})};
  const isWorker=name==='worker';
  const activeHooks=isWorker?worker:hooks;
  let capture=special?.capture, captureKey=special?.captureKey;
  if(isWorker) {
    capture={appendSystemPrompt:'Edit only staged memory.',selectedTools:['read']};
    context.systemPrompt='Worker rendered request';captureKey=context.systemPrompt;
  }
  if(capture) activeHooks.before_agent_start({systemPrompt:captureKey,systemPromptOptions:capture});
  if(name==='image-summary')context.messages[0].content=[{type:'text',text:'describe'},{type:'image',mimeType:'image/png',data:'eA=='}];
  if(name==='image-only-summary')context.messages[0].content=[{type:'image',mimeType:'image/png',data:'eA=='}];
  if(name==='capture') {
    capture={customPrompt:'Use local rules',appendSystemPrompt:'Stay in scope',contextFiles:[{path:'/test/AGENTS.md',content:'Project rule'}],skills:[{name:'a&b',description:'Use <x>',filePath:'/test/s.md'}],sections:{policy:'policy text'},selectedTools:['read']};context.systemPrompt='assembled test prompt';hooks.before_agent_start({systemPrompt:context.systemPrompt,systemPromptOptions:capture});
  }
  if(name==='history'||name==='orphan-result') {
    const user=(content)=>({role:'user',timestamp:0,content});
    const assistant={role:'assistant',api:model.api,provider:'other',model:model.id,timestamp:1,usage:{input:0,output:0,cacheRead:0,cacheWrite:0,totalTokens:0,cost:{input:0,output:0,cacheRead:0,cacheWrite:0,total:0}},stopReason:'toolUse',content:[{type:'thinking',thinking:'foreign',thinkingSignature:'omit'},...['a.b','c.d'].map(id=>({type:'toolCall',id,name:'read',arguments:{path:id}}))]};
    const result=id=>({role:'toolResult',toolCallId:id,toolName:'read',isError:false,timestamp:2,content:[{type:'text',text:id}]});
    context.messages=[user('first'),assistant,user('steer'),result('a.b'),result('c.d'),context.messages[0]];if(name==='orphan-result')context.messages.pop();
  }
  let request;const options=special?.opts??{sessionId:`test:${name}`,...(name==='default-effort-summary'?{}:{reasoning:'high'}),...(name.endsWith('summary')?{cacheRetention:'none'}:{})};__test.resetSharedSession();
  const lifecycle=special?.lifecycle ?? (name==='parallel-unserved'||name==='rate-warning'||isWorker?'new':undefined);
  if(name==='parallel-unserved')delete context.tools;
  const notices=[];
  const lifecycleContext={cwd:isWorker?dir+'/worker':dir,sessionManager:{getSessionId:()=>options.sessionId},ui:{notify(text,level){notices.push({text,level});}}};
  if(lifecycle) activeHooks.session_start({reason:lifecycle},lifecycleContext);
  __test.setQuery(({prompt,options})=>{
   const q=(async function*(){const first=typeof prompt==='string'?prompt:(await prompt[Symbol.asyncIterator]().next()).value;
    const {cwd,env,mcpServers,...sdk}=options;request={options:sdk,prompt:first,...(isWorker&&{cwd:cwd.slice(dir.length+1)})};if(sdk.resume){request.history=history(cwd,sdk.resume);sdk.resume='<resume>';}if(mcpServers){request.tools=(await mcpServers['custom-tools'].instance.handlers.get('tools/list')({})).tools;}
    for(const m of messages)yield m;})();q.close=()=>{};q.interrupt=async()=>{};return q;
  });
  const responses=[];const stream=config.streamSimple(model,context,{...options,onResponse(response,served){responses.push({response,model:served.id});if(name==='callback-error')throw Error('consumer bug');}});const events=[];
  for await (const event of stream){const {partial,message,error,...rest}=event;events.push(rest);}
  const {timestamp,durationMs,...result}=await stream.result();await tick();
  if(name==='routing-captured-refusal')result.errorMessage=result.errorMessage.replaceAll(dir,'<agent>');
  if(lifecycle) activeHooks.session_shutdown({},lifecycleContext);
  cases.push({name,model,context,options,capture,captureKey,lifecycle,...(isWorker&&{worker:true}),...(name==='rate-warning'&&{notices}),...(fixture?{fixture}:{messages}),request,events,result,responses});
 }
 const target=new URL('./streams.json',import.meta.url), data=JSON.stringify(cases,null,2)+'\n';if(process.argv.includes('--write'))await writeFile(target,data);else if(await readFile(target,'utf8')!==data)throw Error('Stream oracle changed');
} finally{process.chdir(originalCwd);await rm(dir,{recursive:true,force:true});}
