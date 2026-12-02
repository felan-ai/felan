import {mkdtemp, mkdir, readFile, rm, writeFile} from 'node:fs/promises';
import {setImmediate as tick} from 'node:timers/promises';
import {recoveryQuery} from './recovery-sdk.mjs';
const dir = await mkdtemp('/tmp/felan-claude-recovery-');
const cwd = process.cwd();
const pkg = new URL('../../../../packages/ext-claude-code/', import.meta.url);
try {
  for(const k of ['HOME','CLAUDE_CONFIG_DIR','FELAN_AGENT_DIR','PI_CODING_AGENT_DIR']) {
    process.env[k]=`${dir}/${k}`; await mkdir(process.env[k]);
  }
  for(const k of ['CLAUDE_BRIDGE_DEBUG','CLAUDE_BRIDGE_RECORD_STREAM','ANTHROPIC_AUTH_TOKEN','ANTHROPIC_API_KEY','ANTHROPIC_BASE_URL']) delete process.env[k];
  process.chdir(dir);
  const {activateClaudeCodeBridge,setClaudeAgentSdk}=await import(new URL('dist/index.js',pkg));
  const {__test}=await import(new URL('dist/bridge/index.js',pkg));
  const {fakeSdk}=await import(new URL('test/upstream/lib/fake-sdk.mjs',pkg));
  setClaudeAgentSdk(fakeSdk());
  const hooks={}, cases=[];
  let cfg;
  activateClaudeCodeBridge({on(n,f){hooks[n]=f;},registerProvider(_n,v){cfg=v;}},{settings:{},agentDir:dir,supportedModels:[{value:'claude-haiku-4-5'}]});
  const model={...cfg.models[0],provider:'claude-code',api:'claude-code',baseUrl:'claude-code'};
  const user=content=>({role:'user',timestamp:0,content});
  for(const name of ['effort-failure','effort-stray','effort-timeout','changed-tools','exit-before-answer','idle-failure','abort-response','stale','diverged-history']) {
    const id='recovery-'+name, ctx={cwd:dir+'/'+name,sessionManager:{getSessionId:()=>id},ui:{notify(){}}};
    await mkdir(ctx.cwd);
    hooks.session_start({reason:'new'},ctx);
    const trace=[],turns=[]; let generation=0;
    __test.setQuery(r=>recoveryQuery(r,name,++generation,e=>trace.push(e),false));
    const context={messages:[user('first')]};
    for(let i=0;i<(name==='abort-response'?3:2);i++) {
      if(name==='changed-tools' && i===1)context.tools=[{name:'read',description:'Read',parameters:{type:'object',properties:{}}}];
      const opts={sessionId:id,reasoning:name.startsWith('effort-')&&i>0?'low':'high'};
      const abort=name==='abort-response'&&i===1;
      const controller=new AbortController();
      const stream=cfg.streamSimple(model,context,{...opts,signal:controller.signal});
      const events=[];
      for await(const event of stream) {
        const {partial,message,error,...rest}=event;events.push(rest);
        if(abort && event.type==='text_delta')controller.abort();
      }
      const {timestamp,durationMs,...result}=await stream.result();
      turns.push({context:structuredClone(context),opts,abort,result,events});
      await tick();
      if(name==='diverged-history' && i===0)context.messages.push(user('intervening message'));
      context.messages.push({...result,timestamp:0},user(`next ${i+1}`));
    }
    await hooks.session_shutdown({},ctx);
    cases.push({name,turns,trace});
  }
  const target=new URL('recovery.json',import.meta.url), data=JSON.stringify(cases,null,2)+'\n';
  if(process.argv.includes('--write'))await writeFile(target,data);else if(await readFile(target,'utf8')!==data)throw Error('Recovery oracle changed');
} finally {process.chdir(cwd);await rm(dir,{recursive:true,force:true});}
