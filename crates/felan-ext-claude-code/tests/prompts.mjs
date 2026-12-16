import {mkdtemp, mkdir, readFile, rm, writeFile} from 'node:fs/promises';
import {setImmediate as tick} from 'node:timers/promises';
const dir = await mkdtemp('/tmp/felan-claude-prompts-'), cwd=process.cwd();
const pkg = new URL('../../../original/packages/ext-claude-code/', import.meta.url);
try {
 for(const k of ['HOME','CLAUDE_CONFIG_DIR','FELAN_AGENT_DIR','PI_CODING_AGENT_DIR']){process.env[k]=`${dir}/${k}`;await mkdir(process.env[k]);}
 for(const k of ['CLAUDE_BRIDGE_DEBUG','CLAUDE_BRIDGE_RECORD_STREAM','CLAUDE_BRIDGE_DEBUG_PATH'])delete process.env[k];
 process.chdir(dir);
 const {activateClaudeCodeBridge,setClaudeAgentSdk}=await import(new URL('dist/index.js',pkg));
 const {__test}=await import(new URL('dist/bridge/index.js',pkg));
 const {fakeSdk}=await import(new URL('test/upstream/lib/fake-sdk.mjs',pkg));
 setClaudeAgentSdk(fakeSdk());let cfg;const hooks={},steps=[];
 activateClaudeCodeBridge({on(n,f){hooks[n]=f;},registerProvider(_n,v){cfg=v;}},{settings:{},agentDir:dir,supportedModels:[{value:'claude-haiku-4-5'}]});
 const model={...cfg.models[0],provider:'claude-code',api:'claude-code',baseUrl:'claude-code'};
 const source='before_agent_start';let saved={};
 function record(key,options,via=source){if(via===source)saved=options;steps.push({key,options:saved,source:via});
  if(via===source)hooks.before_agent_start({systemPrompt:key,systemPromptOptions:options});else hooks[via]({}, {getSystemPrompt:()=>key});}
 async function query(label,key,read=true,summary=false){
  let request=null;
  __test.setQuery(({options})=>{
   request={append:(typeof options.systemPrompt==='object'?options.systemPrompt.append:options.systemPrompt)??null};
   const q=(async function*(){yield {type:'result',subtype:'success',result:'OK'};})();q.close=()=>{};q.interrupt=async()=>{};return q;
  });
  const context={systemPrompt:key,messages:[{role:'user',timestamp:0,content:'go'}],tools:summary?[]:[{name:read?'read':'write',description:'tool',parameters:{type:'object',properties:{}}}]};
  const answer=await cfg.streamSimple(model,context,{sessionId:`prompt:${label}`,...summary?{cacheRetention:'none'}:{}}).result();
  const result={stop:answer.stopReason,request};if(answer.errorMessage)result.error=answer.errorMessage.replaceAll(dir,'<agent>');steps.push({label,key,read,summary,result});await tick();
 }
 const pre='You are a coding assistant running inside pi', a='[harness base 🌍]',b=`${a} [child environment]`,c=`${b} [grandchild environment]`;
 const skill=(name,disabled=false)=>({name,description:name+' help',filePath:'/skills/'+name,disableModelInvocation:disabled});
 await query('no-known-captures','uncaptured');
 const parent={contextFiles:[{path:'/A',content:'rule1'},{path:'/B',content:'rule2'}],skills:[skill('ancestor'),skill('hidden',true)],sections:{one:'section 1',none:''},appendSystemPrompt:'tail'};
 record(a,parent);record(b,{customPrompt:`pre ${a} post`,skills:[skill('ancestor'),skill('hidden'),skill('child')],sections:{two:'section 2'}});
 record(c,{customPrompt:`before ${b} between ${a} after`});
 await query('nested-longest-and-skills',c);await query('query-without-read',b,false);await query('wrapped-multiple',`${b}\nwrapper${b}`);await query('parent-isolated',a);
 record(a,{...parent,appendSystemPrompt:'new tail',sections:{}});await query('live-parent-update',b);
 const exact='unique replace key';const custom={customPrompt:'operator text\n',appendSystemPrompt:'post',skills:[skill('not selected')],selectedTools:['write']};record(exact,custom);await query('direct-custom-and-selected-tools',exact);record('forced replacement',custom,'agent_start');await query('agent-start-rekeys','forced replacement');record('tool list changed',custom,'turn_start');await query('turn-start-rekeys','tool list changed');
 const guardCases=[['mid-line',{customPrompt:`Mention: ${pre}.`}],['singleton-doc',{customPrompt:'docs/packages.md'}],['split-docs',{customPrompt:'docs/custom-provider.md',appendSystemPrompt:'docs/packages.md'}],['guard-custom',{customPrompt:`📎\n${pre}`}],['guard-context',{contextFiles:[{path:'/policy',content:'docs/custom-provider.md docs/packages.md'}]}],['guard-section',{sections:{policy:pre}}],['guard-nested',{customPrompt:`${a}\n${pre}`}]];
 for(const [label,o] of guardCases){record('key '+label,o);await query(label,'key '+label);}
 await query('guard-summary',pre,true,true);await query('truncated',a.slice(0,-1));await query('closest','nobody knows');
 const prefix='tie 🌱: ';for(const suffix of ['one','two','a','b','c','d','equal'])record(prefix+suffix,{});await query('same-length-diagnostic',prefix+'other');
 const full=pre+' with additions';record(full,{appendSystemPrompt:'project-specific rules'});const short=pre+' child environment';record(short,{customPrompt:short});await query('recorded-tail-stripped-child',short);
 const widened='widened head after tools';record('original head before tools',{appendSystemPrompt:'project-specific rules'});record(widened,{},'agent_start');record('child after widening',{customPrompt:`${widened} child`});await query('child-after-widening','child after widening');
 const keep='@PARENT@', child='@CHILD@';record(keep,{customPrompt:'persist'});record(child,{customPrompt:`${keep} first child`});
 steps.push({fill:255});for(let i=0;i<255;i++){hooks.before_agent_start({systemPrompt:`churn ${i};`,systemPromptOptions:{}});}
 await query('evicted-parent-child',child);record('@NEXT@',{customPrompt:`${keep} linked after eviction`});await query('relink-evicted','@NEXT@');await query('revive-evicted',keep);
 const durable='long-lived context key';record(durable,{customPrompt:'Parent stays while child prompts churn.'});
 for (const i of [0,1,2]) {
   await query(`durable-parent-${i}`,durable);
   const start=(i+1)*255;steps.push({fill:255,start});
   for(let j=start;j<start+255;j++)hooks.before_agent_start({systemPrompt:`churn ${j};`,systemPromptOptions:{}});
 }
 await query('durable-parent-final',durable);
 record('same key before widening',{customPrompt:'Do not duplicate.'});record('idempotent widened',{},'agent_start');
 const size=__test.promptCaptures.size; steps.push({countDeltaBase:true});
 record('idempotent widened',{},'turn_start');record('idempotent widened',{},'turn_start');
 steps.push({countDelta:__test.promptCaptures.size-size});
 await query('idempotent-notifications','idempotent widened');
 const sections={mcp_servers:'original distinct section'};
 record('capture-owned',{sections});steps.at(-1).options=structuredClone(steps.at(-1).options);
 sections.mcp_servers='mutated';
 await query('capture-owned','capture-owned');
 const path=new URL('prompts.json',import.meta.url), data=JSON.stringify(steps,null,2)+'\n';if(process.argv.includes('--write'))await writeFile(path,data);else if(await readFile(path,'utf8')!==data)throw Error('Prompt capture oracle changed');
} finally {process.chdir(cwd);await rm(dir,{recursive:true,force:true});}
