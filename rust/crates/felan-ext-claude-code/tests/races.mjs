import {raceQuery} from './race-sdk.mjs';
import {mkdtemp, mkdir, readFile, rm, writeFile} from 'node:fs/promises';
import {setImmediate as tick} from 'node:timers/promises';
import {join} from 'node:path';

const dir = await mkdtemp('/tmp/felan-claude-races-');
const originalCwd = process.cwd();
const pkg = new URL('../../../../packages/ext-claude-code/', import.meta.url);
const user = content => ({role:'user', timestamp:0, content});
const tool = toolCallId => ({role:'toolResult', timestamp:0, toolName:'read',toolCallId,isError:true,content:[{type:'text',text:`result ${toolCallId}`}]});
const tools = [{name:'read',description:'Read',parameters:{type:'object',properties:{}}}];
const clean = ({timestamp,durationMs,...result}) => result;
const append = (c, a, ...messages) => ({...c,messages:[...c.messages,{...a,timestamp:0},...messages]});
try {
  for (const k of ['HOME','CLAUDE_CONFIG_DIR','FELAN_AGENT_DIR','PI_CODING_AGENT_DIR']) {
    process.env[k]=join(dir,k); await mkdir(process.env[k]);
  }
  for (const k of ['CLAUDE_BRIDGE_DEBUG','CLAUDE_BRIDGE_RECORD_STREAM','ANTHROPIC_AUTH_TOKEN','ANTHROPIC_API_KEY','ANTHROPIC_BASE_URL']) delete process.env[k];
  process.chdir(dir);
  const {activateClaudeCodeBridge,setClaudeAgentSdk}=await import(new URL('dist/index.js',pkg));
  const {__test,supportsPerTurnEffort}=await import(new URL('dist/bridge/index.js',pkg));
  const {fakeSdk}=await import(new URL('test/upstream/lib/fake-sdk.mjs',pkg));
  setClaudeAgentSdk(fakeSdk());
  let cfg;
  const hooks={}, cases=[];
  activateClaudeCodeBridge({on(n,f){hooks[n]=f;},registerProvider(_n,v){cfg=v;}},{settings:{},agentDir:dir,supportedModels:[{value:'claude-haiku-4-5'},{value:'claude-opus-5-5'}]});
  for (const name of ['rewrite-once','rewrite-before-query','rewrite-twice','rewrite-siblings','rewrite-late-result','rewrite-both','rewrite-unattributed','steer-image','steer-undrained','steer-rejected','cancel-retire','cancel-effort','late-new','late-resume','late-fork','late-shutdown','late-success','late-error','late-abort','summary-compact','summary-tree','cursor-system','cursor-short','clear-sibling','clear-shutdown','failed-retry','untracked','orphan-start','orphan-aborted','orphan-retry','cross-child','thinking-off','rate-held','rate-aborted','orphan-failed','orphan-sibling','orphan-late','rate-rejected-followup','effort-report','queue-interleaved']) {
    const modelId=name==='effort-report'?'claude-opus-5-5':'claude-haiku-4-5';
    const model={...cfg.models.find(m=>m.id===modelId),provider:'claude-code',api:'claude-code',baseUrl:'claude-code'};
    const ctx = {}, actions = [], trace = [];
    const gates = Object.fromEntries(['late','child','retire','effort','summary'].map(key=>[key,Promise.withResolvers()]));
    let generation=0;
    __test.setQuery(request=>raceQuery(request,name,++generation,row=>trace.push(row),key=>gates[key].promise));
    async function start(id, reason='new', suffix=id) {
      const cwd=join(dir,`${name}-${suffix}`); await mkdir(cwd,{recursive:true});
      const c={cwd,sessionManager:{getSessionId:()=>id},ui:{notify(){}}};
      ctx[id]=c; hooks.session_start({reason},c); actions.push({start:id,reason,cwd:`${name}-${suffix}`});
    }
    function begin(key, context, opts={sessionId:'A',reasoning:'high'}, signalName) {
      const controller=signalName ? gates[signalName].controller : new AbortController();
      const log = name.startsWith('rate-') ? [] : undefined;
      const reports = [];
      actions.push({begin:key,context,opts,...(signalName && {signal:signalName}),...(log && {collectEvents:true})});
      const onResponse = log && (async (response, served) => {
        const ack = Promise.withResolvers();
        reports.push({ack,response,model:served.id});
        await ack.promise;
        log.push(`usage ${response.headers['anthropic-ratelimit-unified-5h-utilization']}`);
      });
      const stream=cfg.streamSimple(model,context,{...opts,signal:controller.signal,onResponse});
      const drain = log && (async () => {for await (const event of stream) log.push(event.type);})();
      return {key,controller,stream,log,reports,drain};
    }
    async function finish({key,stream,log,drain}) {
      const result=clean(await stream.result());
      await drain;
      actions.push({finish:key,result,...(log && {events:log.splice(0)})}); await tick(); return result;
    }
    async function acknowledge(run) {
      const expires=Date.now()+5000;
      while(!run.reports.length) {if(Date.now()>expires) throw Error(`${name}: response missing`); await tick();}
      await tick();
      const {ack,response,model}=run.reports.shift();
      actions.push({report:run.key,response,model,events:run.log.splice(0)});
      ack.resolve();
    }
    async function reached(marker, value) {
      const matches=()=>trace.filter(row=>(value === undefined ? marker in row : row[marker]===value)).length;
      const expires=Date.now()+5000;
      while(!matches()) { if(Date.now()>expires) throw Error(`${name}: ${marker} ${value}`); await tick(); }
      actions.push({reached:marker,value});
    }
    function release(key) {actions.push({release:key});gates[key].resolve();}
    function abort({key,controller}) {actions.push({abort:key});controller.abort();}
    function clear(id) {actions.push({shutdown:id});hooks.session_shutdown({},ctx[id]);delete ctx[id];}
    await start('A');
    const first={messages:[user('first')],tools};
    if(name==='rewrite-before-query') {
      actions.push({rewrite:'A'});hooks.session_compact({},ctx.A);
      const assistant={role:'assistant',provider:'claude-code',api:'claude-code',model:model.id,stopReason:'toolUse',content:[{type:'toolCall',id:'toolu_1',name:'read',arguments:{path:'seeded'}}],usage:{input:0,output:0,cacheRead:0,cacheWrite:0,totalTokens:0,cost:{input:0,output:0,cacheRead:0,cacheWrite:0,total:0}}};
      await finish(begin('rewritten',append(first,assistant,tool('toolu_1'))));
    } else if(['rewrite-siblings','rewrite-late-result','rewrite-both','rewrite-unattributed'].includes(name)) {
      await start('B');
      const a=await finish(begin('first-A',first));
      await reached('parked','toolu_1');
      const b=await finish(begin('first-B',first,{sessionId:'B',reasoning:'high'}));
      await reached('parked','toolu_2');
      const rewrite=(id,c)=>{actions.push({rewrite:id});hooks.session_compact({},c);};
      if(name==='rewrite-unattributed') rewrite('',{sessionManager:{getSessionId:()=>undefined}});
      else rewrite('A',ctx.A);
      if(name==='rewrite-both') rewrite('B',ctx.B);
      const rewritten=(answer,generation)=>({...first,messages:[user(`compacted prefix ${generation}`),{...answer,timestamp:0},tool(`toolu_${generation}`)]});
      const ca=name==='rewrite-unattributed' ? append(first,a,tool('toolu_1')) : rewritten(a,1);
      const cb=name==='rewrite-both' ? rewritten(b,2) : append(first,b,tool('toolu_2'));
      const a2=await finish(begin('after-A',ca));
      const b2=await finish(begin('after-B',cb,{sessionId:'B',reasoning:'high'}));
      await finish(begin('next-A',append(ca,a2,user('Only A'))));
      await finish(begin('next-B',append(cb,b2,user('Only B')),{sessionId:'B',reasoning:'high'}));
    } else if(name.startsWith('rewrite') || name.startsWith('steer')) {
      let c = first;
      let a = await finish(begin('first',c));
      for(let i=1;i<=(name==='rewrite-twice'?2:1);i++) {
        await reached('parked',`toolu_${i}`);
        if(name.startsWith('rewrite')) {
          actions.push({rewrite:'A'});hooks.session_compact({},ctx.A);
          c = {...c,messages:[user(`compacted prefix ${i}`),{...a,timestamp:0},tool(`toolu_${i}`)]};
        } else {
          const steer = name==='steer-image' ? [{type:'text',text:'Also check the image'},{type:'image',mimeType:'image/png',data:'eA=='}] : 'Also mention testing';
          c = append(c,a,tool(`toolu_${i}`),user(steer));
        }
        a = await finish(begin(`continuation-${i}`,c));
      }
      await finish(begin('next',append(c,a,user('next'))));
    } else if(name.startsWith('cursor')) {
      const system={role:'system',content:'',timestamp:0,toolsAdded:tools};
      const patch={role:'system',content:'',timestamp:0,toolsRemoved:[{name:'grep'}]};
      const base=name==='cursor-system' ? {...first,messages:[system,...first.messages]} : first;
      const a=await finish(begin('first',base));
      const next=append(base,a,...(name==='cursor-system'?[patch]:[]),user('add history'));
      const b=await finish(begin('longer',next));
      if(name==='cursor-short') await finish(begin('shorter',{...first,messages:[user('child only')]}));
      await finish(begin('next',append(next,b,user('parent continues'))));
    } else if(name.startsWith('clear-')) {
      await start('B');
      const a=await finish(begin('a',first));
      const opts={sessionId:'B',reasoning:'high'};
      const b=await finish(begin('b',first,opts));
      actions.push({rewrite:'B'});hooks.session_compact({},ctx.B);
      if(name==='clear-shutdown') clear('A');
      else await start('A','resume','new-cwd');
      await finish(begin('next-B',append(first,b,user('still B')),opts));
      await finish(begin('next-A',{...first,messages:[user('new A')]}));
    } else if(name==='failed-retry') {
      await finish(begin('failed',first));
      await finish(begin('tracked',{messages:[user('stay tracked')],systemPrompt:'uncaptured while tracked'}));
      await finish(begin('retry',first));
    } else if(name==='untracked') {
      for(const i of [1,2]) await finish(begin(`untracked-${i}`,first,{sessionId:'untracked',reasoning:'high'}));
    } else if(name.startsWith('rate-')) {
      const initial=begin('first',first);
      const parked=await finish(initial);
      await reached('parked','toolu_1');
      if(name==='rate-aborted') {
        abort(initial);
        await finish(begin('next',append(first,parked,user('next'))));
      } else {
        const next=begin('continued',append(first,parked,tool('toolu_1')));
        await acknowledge(next);
        if(name==='rate-held') await acknowledge(next);
        await finish(next);
        if(name==='rate-rejected-followup') {
          await reached('closed',1);
          await finish(begin('unrelated',{...first,messages:[user('new prompt')]}));
        }
      }
    } else if(name.startsWith('orphan-')) {
      const assistant={role:'assistant',provider:'claude-code',api:'claude-code',model:model.id,stopReason:'toolUse',content:[{type:'toolCall',id:'toolu_checkpoint',name:'read',arguments:{path:'seeded'}}],usage:{input:0,output:0,cacheRead:0,cacheWrite:0,totalTokens:0,cost:{input:0,output:0,cacheRead:0,cacheWrite:0,total:0}}};
      if(name==='orphan-start') {
        await finish(begin('restart',append(first,assistant,tool('toolu_checkpoint'))));
      } else if(name==='orphan-late') {
        const parked=await finish(begin('parked',first));
        await reached('parked','toolu_1');
        release('late');
        await reached('closed',1);
        await finish(begin('retry',append(first,parked,tool('toolu_1'))));
      } else {
        const p=begin('before-abort',first);
        await finish(p);await reached('parked','toolu_1');
        abort(p);
        if(name==='orphan-aborted') {
          actions.push({reuseSignal:p.key,id:'aborted'});
          gates.aborted={controller:p.controller};
          await finish(begin('aborted-result',append(first,assistant,tool('toolu_checkpoint')),undefined,'aborted'));
        } else if(name==='orphan-failed') {
          const second={...first,messages:[user('second')]};
          const parked=await finish(begin('parked',second));
          await reached('parked','toolu_2');
          const history=append(second,parked,tool('toolu_2'));
          await finish(begin('failed-continuation',history));
          await reached('closed',2);
          await finish(begin('retry',history));
        } else if(name==='orphan-sibling') {
          await start('B');
          await finish(begin('sibling',append(first,assistant,tool('toolu_checkpoint')),{sessionId:'B',reasoning:'high'}));
        } else await finish(begin('later-result',append(first,assistant,tool('toolu_checkpoint'))));
      }
    } else if(name==='cross-child') {
      await start('B');
      const a=begin('parent',first);await reached('gate','late');
      const b=begin('child',first,{sessionId:'B',reasoning:'high'});await reached('gate','child');
      release('late');const parent=await finish(a);
      release('child');await finish(b);
      await finish(begin('parent-next',append(first,parent,user('same parent'))));
    } else if(name==='thinking-off') {
      let c=first;
      for(const [key,reasoning] of [['off',undefined],['on','high'],['off-again',undefined]]) {
        const answer=await finish(begin(key,c,{sessionId:'A',reasoning}));
        c=append(c,answer,user(key));
      }
    } else if(name==='effort-report') {
      actions.push({native:supportsPerTurnEffort(model)});
      await finish(begin('downgrade',first));
      actions.push({native:supportsPerTurnEffort(model)});
      await start('A','resume','new-cwd');
      await finish(begin('restore',first));
      actions.push({native:supportsPerTurnEffort(model)});
    } else if(name==='queue-interleaved') {
      const parked=await finish(begin('parallel',first));
      await finish(begin('results',append(first,parked,tool('alpha'),user('steer'),tool('beta'))));
    } else if(name.startsWith('summary')) {
      await start('B');
      for(const id of ['A','B']) {
        gates[id]={controller:new AbortController()};
        const hook=name.endsWith('compact')?'session_before_compact':'session_before_tree';
        actions.push({summary:hook,id});hooks[hook]({signal:gates[id].controller.signal},ctx[id]);
      }
      const runs=['A','B'].map(id=>begin(id,{messages:[{role:'system',content:`Summarize ${id}`,timestamp:0,toolsAdded:tools},{role:'system',content:'',timestamp:0,toolsRemoved:[{name:'read'}]},user(id)]},{sessionId:'unrelated',cacheRetention:'none'},id));
      await reached('spawn',2);release('summary');
      for(const run of runs) await finish(run);
    } else if(name.startsWith('late-')) {
      const p=begin('old',first);await reached('gate','late');
      const reason=name.slice(5);
      if(reason==='shutdown') clear('A');
      else await start('A', ['success','error','abort'].includes(reason)?'resume':reason,'new-cwd');
      const replacement = ['success','error','abort'].includes(reason) ? await finish(begin('replacement',first)) : undefined;
      if(reason==='abort') abort(p);
      release('late');
      await finish(p);
      if(reason!=='shutdown') await finish(begin('next',replacement ? append(first,replacement,user('after clear')) : {...first,messages:[user('after clear')]}));
    } else {
      const a=await finish(begin('first',first));
      if(name==='cancel-retire') {
        hooks.model_select({model:{provider:'anthropic',id:model.id}},ctx.A);
        actions.push({retire:'A'});await reached('gate','retire');
      }
      const p=begin('cancelled',append(first,a,user('must not send')),{sessionId:'A',reasoning:name==='cancel-effort'?'low':'high'});
      if(name==='cancel-effort') await reached('settings');
      abort(p); await finish(p);
      release(name==='cancel-effort'?'effort':'retire');
      await __test.retireLiveQuery('A','test');
    }
    for (const id of Object.keys(ctx)) {clear(id);await __test.retireLiveQuery(id,'test');}
    await tick();cases.push({name,actions,trace});
  }
  const target=new URL('races.json',import.meta.url), data=JSON.stringify(cases,null,2)+'\n';
  if(process.argv.includes('--write')) await writeFile(target,data);
  else if(await readFile(target,'utf8')!==data) throw Error('Claude race oracle changed');
} finally {process.chdir(originalCwd);await rm(dir,{recursive:true,force:true});}
