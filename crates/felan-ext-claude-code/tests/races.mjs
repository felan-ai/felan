import { mkdir } from 'node:fs/promises';
import { setImmediate as tick } from 'node:timers/promises';
import { join } from 'node:path';
import { clean, recording, until, user, withCliFixture } from './legacy-cli-fixture.mjs';

const tool = toolCallId => ({role:'toolResult', timestamp:0, toolName:'read',toolCallId,isError:true,content:[{type:'text',text:`result ${toolCallId}`}]});
const tools = [{name:'read',description:'Read',parameters:{type:'object',properties:{}}}];
const append = (c, a, ...messages) => ({...c,messages:[...c.messages,{...a,timestamp:0},...messages]});
await withCliFixture(async ({ dir, bridge: { __test, supportsPerTurnEffort }, activate, configure }) => {
  const { hooks, provider: cfg, model: getModel } = activate({}, ['claude-haiku-4-5', 'claude-opus-5-5']);
  const cases = [];
  for (const name of ['rewrite-once','rewrite-before-query','rewrite-twice','rewrite-siblings','rewrite-late-result','rewrite-both','rewrite-unattributed','steer-image','steer-undrained','steer-rejected','cancel-retire','cancel-effort','late-new','late-resume','late-fork','late-shutdown','late-success','late-error','late-abort','summary-compact','summary-tree','cursor-system','cursor-short','clear-sibling','clear-shutdown','failed-retry','untracked','orphan-start','orphan-aborted','orphan-retry','cross-child','thinking-off','rate-held','rate-aborted','orphan-failed','orphan-sibling','orphan-late','rate-rejected-followup','effort-report','queue-interleaved']) {
    const modelId=name==='effort-report'?'claude-opus-5-5':'claude-haiku-4-5';
    const model = getModel(modelId);
    const ctx = {}, actions = [];
    const signals = {};
    const { trace, received, release: openGate } = await configure(name, { mode: 'race', name, recordBridge: name.startsWith('rate-') });
    async function start(id, reason='new', suffix=id) {
      const cwd=join(dir,`${name}-${suffix}`); await mkdir(cwd,{recursive:true});
      const c={cwd,sessionManager:{getSessionId:()=>id},ui:{notify(){}}};
      ctx[id]=c; await hooks.session_start({reason},c); actions.push({start:id,reason,cwd:`${name}-${suffix}`});
    }
    function begin(key, context, opts={sessionId:'A',reasoning:'high'}, signalName) {
      const controller=signalName ? signals[signalName] : new AbortController();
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
      if (result.errorMessage) result.errorMessage = result.errorMessage.replaceAll(dir, '<agent>');
      await drain;
      actions.push({finish:key,result,...(log && {events:log.splice(0)})}); await tick(); return result;
    }
    async function acknowledge(run) {
      await until(() => run.reports.length, `${name} rate report`, 5_000);
      await tick();
      const {ack,response,model}=run.reports.shift();
      actions.push({report:run.key,response,model,events:run.log.splice(0)});
      ack.resolve();
    }
    async function reached(marker, value) {
      await until(async () => (await trace()).some(row => value === undefined ? marker in row : row[marker] === value), `${name}/${marker}/${value}`);
      actions.push({reached:marker,value});
    }
    async function release(key) {actions.push({release:key});await openGate(key);}
    function abort({key,controller}) {actions.push({abort:key});controller.abort();}
    async function clear(id) {actions.push({shutdown:id});await hooks.session_shutdown({},ctx[id]);delete ctx[id];}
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
      if(name==='clear-shutdown') await clear('A');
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
      const marker = name === 'rate-rejected-followup' ? 0.15 : 0.1;
      await until(async () => (await received()).some(row => row.rate_limit_info?.unifiedWindows?.five_hour?.utilization === marker), `${name} held rate report`);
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
        await release('late');
        await reached('closed',1);
        await until(() => ![...__test.activeQueryContexts].some(context => context.piSessionId === 'A'), `${name} provider cleanup`);
        await finish(begin('retry',append(first,parked,tool('toolu_1'))));
      } else {
        const p=begin('before-abort',first);
        await finish(p);await reached('parked','toolu_1');
        abort(p);
        if(name==='orphan-aborted') {
          actions.push({reuseSignal:p.key,id:'aborted'});
          signals.aborted=p.controller;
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
      await release('late');const parent=await finish(a);
      await release('child');await finish(b);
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
        signals[id]=new AbortController();
        const hook=name.endsWith('compact')?'session_before_compact':'session_before_tree';
        actions.push({summary:hook,id});hooks[hook]({signal:signals[id].signal},ctx[id]);
      }
      const beginSummary = id => begin(id,{messages:[{role:'system',content:`Summarize ${id}`,timestamp:0,toolsAdded:tools},{role:'system',content:'',timestamp:0,toolsRemoved:[{name:'read'}]},user(id)]},{sessionId:'unrelated',cacheRetention:'none'},id);
      const a = beginSummary('A');
      await reached('spawn', 1);
      const b = beginSummary('B');
      await reached('spawn',2);await release('summary');
      for(const run of [a, b]) await finish(run);
    } else if(name.startsWith('late-')) {
      const p=begin('old',first);await reached('gate','late');
      const reason=name.slice(5);
      if(reason==='shutdown') await clear('A');
      else await start('A', ['success','error','abort'].includes(reason)?'resume':reason,'new-cwd');
      const replacement = ['success','error','abort'].includes(reason) ? await finish(begin('replacement',first)) : undefined;
      if(reason==='abort') abort(p);
      await release('late');
      await finish(p);
      if(reason!=='shutdown') await finish(begin('next',replacement ? append(first,replacement,user('after clear')) : {...first,messages:[user('after clear')]}));
    } else {
      const a=await finish(begin('first',first));
      if(name==='cancel-retire') {
        hooks.model_select({model:{provider:'anthropic',id:model.id}},ctx.A);
        actions.push({retire:'A'});await reached('gate','retire');
      }
      const p=begin('cancelled',append(first,a,user('must not send')),{sessionId:'A',reasoning:name==='cancel-effort'?'low':'high'});
      if(name==='cancel-effort') await reached('gate','effort');
      abort(p); await finish(p);
      await release(name==='cancel-effort'?'effort':'retire');
      await __test.retireLiveQuery('A','test');
    }
    for (const id of Object.keys(ctx)) { await clear(id); await __test.retireLiveQuery(id, 'fixture complete'); }
    const rows = await until(async () => {
      const rows = await trace();
      return rows.filter(row => row.spawn).length === rows.filter(row => row.closed).length && rows;
    }, `${name} CLI shutdown`);
    const processes = [...Map.groupBy(rows, row => row.generation).entries()]
      .sort(([a],[b]) => a - b).map(([, process]) => process.map(({generation, ...row}) => row));
    cases.push({name, actions, processes});
  }
  await recording('races', cases);
});
