import {liveQuery} from './live-sdk.mjs';
import {mkdtemp,mkdir,readFile,rm,writeFile} from 'node:fs/promises';
import {setImmediate as tick} from 'node:timers/promises';
const dir=await mkdtemp('/tmp/felan-claude-live-');const cwd=process.cwd();
try {
 for(const k of ['HOME','CLAUDE_CONFIG_DIR','FELAN_AGENT_DIR','PI_CODING_AGENT_DIR']){process.env[k]=`${dir}/${k}`;await mkdir(process.env[k]);}process.chdir(dir);
 delete process.env.CLAUDE_BRIDGE_DEBUG;delete process.env.CLAUDE_BRIDGE_RECORD_STREAM;
 const pkg=new URL('../../../../packages/ext-claude-code/',import.meta.url);const {activateClaudeCodeBridge,setClaudeAgentSdk}=await import(new URL('dist/index.js',pkg));const {__test}=await import(new URL('dist/bridge/index.js',pkg));const {fakeSdk}=await import(new URL('test/upstream/lib/fake-sdk.mjs',pkg));setClaudeAgentSdk(fakeSdk());let cfg;const hooks={},trace=[];activateClaudeCodeBridge({on(name,cb){hooks[name]=cb;},registerProvider(_id,c){cfg=c;}},{settings:{},agentDir:dir,supportedModels:[{value:'claude-haiku-4-5'}]});__test.setQuery(r=>liveQuery(r,x=>trace.push(x)));const id='checked-session',ctx={cwd:dir,sessionManager:{getSessionId:()=>id},ui:{notify(){}}};hooks.session_start({reason:'new'},ctx);
 const model={...cfg.models[0],provider:'claude-code',api:'claude-code',baseUrl:'claude-code'};const user=content=>({role:'user',timestamp:0,content});const context={messages:[user('first')],tools:[{name:'read',description:'Read',parameters:{type:'object',properties:{}}}]};const turns=[];
 for(const i of [0,1,2]){const opts={sessionId:id,reasoning:i<2?'high':'low'};const {timestamp,durationMs,...result}=await cfg.streamSimple(model,context,opts).result();turns.push({context:structuredClone(context),opts,result});context.messages.push({...result,timestamp:0});if(i===0){for(const id of ['alpha','beta'])context.messages.push({role:'toolResult',toolCallId:id,toolName:'read',isError:false,timestamp:0,content:[{type:'text',text:`answer to ${id}`}]});}else context.messages.push(user('second'));await tick();}
 await hooks.session_shutdown({},ctx);const data=JSON.stringify({turns,trace},null,2)+'\n';const path=new URL('live.json',import.meta.url);if(process.argv.includes('--write'))await writeFile(path,data);else if(await readFile(path,'utf8')!==data)throw Error('Live query oracle changed');
} finally {process.chdir(cwd);await rm(dir,{recursive:true,force:true});}
