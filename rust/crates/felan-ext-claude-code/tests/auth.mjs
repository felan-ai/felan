import assert from 'node:assert/strict';
import {mkdir, mkdtemp, readFile, rm, writeFile} from 'node:fs/promises';
import {join} from 'node:path';

const dir = await mkdtemp('/tmp/felan-claude-auth-');
try {
  process.chdir(dir);
  for (const k of ['HOME','CLAUDE_CONFIG_DIR','FELAN_AGENT_DIR','PI_CODING_AGENT_DIR']) {
    process.env[k]=join(dir,k); await mkdir(process.env[k]);
  }
  delete process.env.CLAUDE_BRIDGE_DEBUG;
  delete process.env.CLAUDE_BRIDGE_RECORD_STREAM;
  const keys=['ANTHROPIC_API_KEY','ANTHROPIC_AUTH_TOKEN','ANTHROPIC_BASE_URL'];
  for (const k of keys) process.env[k]=`test-${k}`;
  process.env.FELAN_BRIDGE_TEST_ENV='preserved';
  process.env.CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC='daemon-value';
  const {activateClaudeCodeBridge,setClaudeAgentSdk}=await import('../../../../packages/ext-claude-code/dist/index.js');
  const {__test}=await import('../../../../packages/ext-claude-code/dist/bridge/index.js');
  const {fakeSdk}=await import('../../../../packages/ext-claude-code/test/upstream/lib/fake-sdk.mjs');
  setClaudeAgentSdk(fakeSdk());
  const cases=[];
  const scenarios=[
    ...['Invalid API key','Please run /login','not logged in','authentication_error','OAuth token has expired','Invalid bearer token']
      .map(result=>({frame:{type:'result',subtype:'success',is_error:true,result}})),
    {syncError:'Invalid API key'}, {asyncError:'Invalid bearer token'},
    {frame:{type:'result',subtype:'error_during_execution',errors:['overloaded']}},
    {frame:{type:'result',subtype:'error_during_execution',error:{message:'not logged in'}}},
    {frame:{type:'result',subtype:'error_during_execution',result:'not logged in'}},
    {frame:{type:'result',subtype:'success',result:'Please run /login'}},
  ];
  const options={reasoning:'high'};
  for (const inherit of [false,true]) {
    const settings={inheritAnthropicEnvironment:inherit,autoMemoryEnabled:inherit};
    const environment={...process.env};
    let cfg;
    const hooks={};
    activateClaudeCodeBridge({on(n,f){hooks[n]=f;},registerProvider(_n,v){cfg=v;}},{settings,agentDir:dir,supportedModels:[{value:'claude-haiku-4-5'}]});
    const model={...cfg.models[0],provider:'claude-code',api:'claude-code',baseUrl:'claude-code'};
    for (const live of [false,true]) {
      for (const script of scenarios) {
        __test.resetSharedSession();
        const session={cwd:dir,sessionManager:{getSessionId:()=> 'auth'},ui:{notify(){}}};
        if (live) hooks.session_start({reason:'new'},session);
        let env, autoMemory;
        __test.setQuery(({prompt,options})=>{
          const ks=[...keys,'FELAN_BRIDGE_TEST_ENV','DISABLE_AUTO_COMPACT','ENABLE_CLAUDEAI_MCP_SERVERS','CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC'];
          env=Object.fromEntries(ks.filter(k=>k in options.env).map(k=>[k,options.env[k]]));
          autoMemory=options.settings.autoMemoryEnabled;
          if (script.syncError) throw Error(script.syncError);
          const q=(async function*(){
            if (typeof prompt !== 'string') await prompt.next();
            if(script.asyncError)throw Error(script.asyncError);
            yield script.frame;
          })();
          q.close=()=>{};q.interrupt=async()=>{};return q;
        });
        const context={messages:[{role:'user',timestamp:0,content:'Check provider result.'}]};
        const stream=cfg.streamSimple(model,context,live?{...options,sessionId:'auth'}:options);
        const events=[];
        for await(const {type} of stream) events.push(type);
        const {stopReason,errorMessage,content}=await stream.result();
        if (live) hooks.session_shutdown({},session);
        cases.push({inherit,live,context,script,env,autoMemory,stopReason,errorMessage,content,events});
      }
    }
    assert.deepEqual({...process.env},environment);
  }
  const target=new URL('./auth.json',import.meta.url), data=JSON.stringify(cases,null,2)+'\n';
  if(process.argv.includes('--write'))await writeFile(target,data);else assert.equal(data,await readFile(target,'utf8'));
} finally {process.chdir('/tmp');await rm(dir,{recursive:true,force:true});}
