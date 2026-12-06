import {collectController} from './controller.mjs';
import {setImmediate as checkpoint} from 'node:timers/promises';
export async function collect(module){
  const {default:extension,POWERLINE_CONFIG,parseGitStatus,formatAge,parseUsageSnapshot,parseClaudeCodeUsageHeaders,parsePowerlineData}=module;
  const gitStatus='# branch.head main\n# branch.upstream origin/main\n# branch.ab +2 -1\n# stash 2\n? new.ts';
  const cases=[];
  for(const [mode,config,repository,variant] of [['rpc',{},true],['print',{showWorkingTree:false,showStashCount:true},true],['tui',{},false],...['fail','kill','throw','stale'].map(v=>['rpc',{},true,v]),...['claude-host','claude-local'].map(v=>['rpc',{},false,v]),['rpc',{periodDays:14,maxWindows:1},false]]){
    const hooks=new Map(),commands=[],views=[],statuses=[],remove=[],close=[];
    const map={'rev-parse --show-toplevel':repository?'/source/repo':'','rev-parse --short HEAD':'abc123','describe --tags --exact-match':'v1.0','rev-parse --abbrev-ref HEAD':'main','rev-parse --abbrev-ref @{upstream}':'origin/main','rev-list --left-right --count HEAD...@{upstream}':'2\t1','stash list --format=%H':'a\nb'};
    const ctx={mode,cwd:'/fixture/界\x1b[31m',modelRegistry:{getAvailable:()=>[]},sessionManager:{getEntries:()=>[]},getContextUsage:()=>undefined};
    const providers={},gate={},serviceCalls={subscription:[],savings:[],sessions:[],unsubscribe:[]};let model=null;
    if(config.periodDays){model={provider:'anthropic',id:'claude-fixture',reasoning:true,contextWindow:8192};ctx.model=model;ctx.thinkingLevel='off';
      providers['felan.models']={getSubscriptionUsage:async(ref,{signal})=>{serviceCalls.subscription.push([ref,!!signal]);await new Promise(r=>gate.model=r);return {ok:true,data:{five_hour:{utilization:25},seven_day:{utilization:50}}};}};
      providers['felan.usage']={querySavings:async({from,to,signal})=>{serviceCalls.savings.push([Math.floor(to/86400000)-from/86400000+1,!!signal]);await new Promise(r=>gate.savings=r);return {savedCostUsd:1.25,hasUnpricedMeasurements:false}}};
      providers['felan.sessions']={current:{id:'fixture-root',root:'fixture-root'},subscribe:()=>()=>serviceCalls.unsubscribe.push(true),executions:async({includeDescendants,cursor,signal})=>{serviceCalls.sessions.push([includeDescendants,cursor??null,!!signal]);if(!cursor)await new Promise(r=>gate.sessions=r);return {items:[{usage:{input:cursor?20:10,output:1,cacheRead:2,cacheWrite:3,cost:0.5}}],nextCursor:cursor?undefined:'next'};}};
    }
    if(variant?.startsWith('claude-')){
      model=ctx.model={provider:'claude-code',id:'opus',reasoning:true,contextWindow:8192};ctx.thinkingLevel='off';
      if(variant==='claude-host')providers['felan.models']={getSubscriptionUsage:async()=>{throw Error('Claude Code requested host usage')}};
    }
    let refresh=0;
    extension({config,runtime:{host:{name:'fixture',version:'1.2.3'},logger:{error(...e){throw Error(e[1])}}},on:(name,fn)=>hooks.set(name,fn),services:{get:key=>providers[key.id]},exec:async(cmd,args,o)=>{const key=args.join(' ');
      let stdout=args[0]==='status'?gitStatus:map[key]??'';
      if(variant==='stale'&&key==='rev-parse --short HEAD')stdout+=refresh;
      const failure=args[0]==='status'?(variant==='stale'&&refresh?['kill','fail'][refresh-1]:['fail','kill','throw'].includes(variant)?variant:undefined):undefined;
      commands.push([cmd,args,o.cwd,o.timeout,!!o.signal,stdout,...(failure?[failure]:[])]);
      if(failure==='throw')throw Error('git unavailable');
      return {code:failure==='fail'?1:0,killed:failure==='kill',stderr:'',stdout}},ui:{present:async el=>{views.push(el);return{update:async el=>views.push(el),close:async()=>close.push(true)}},status:async s=>statuses.push(s),removeStatus:async id=>remove.push(id)}});
    await hooks.get('session_start')({},ctx);await checkpoint();if(config.periodDays){for(const k of ['model','savings','sessions']){gate[k]();await checkpoint();}}
    const events=[];
    async function send(hook,payload){events.push({hook,payload,priorStatuses:statuses.length});await hooks.get(hook)(payload,ctx);await checkpoint();}
    if(variant?.startsWith('claude-')||config.periodDays)for(const value of ['0.14','0.27'])await send('after_provider_response',{status:200,headers:{'anthropic-ratelimit-unified-5h-utilization':value}});
    if(variant==='stale')for(refresh=1;refresh<=2;refresh++)await send('agent_start',{});
    await hooks.get('session_shutdown')({},ctx);
    cases.push({mode,config,model,...(variant?{variant}:{}),...(events.length?{events}:{}),serviceCalls,cwd:ctx.cwd,hooks:[...hooks.keys()],optional:extension.serviceRequirements.optional.map(k=>[k.id,k.major]),commands,views,statuses,remove,close});
  }
  const age=[0,59,60,1800,10800,86400,172800,2592000,31104000].map(s=>[s,formatAge(0,s*1000)]);
  const status=['',gitStatus,'# branch.oid abc\n# branch.head (detached)','## main...origin/main [ahead 1, behind 2]\n M one\n?? two','? files','## HEAD'].map(input=>[input,parseGitStatus(input)??null]);
  const now=Date.now;Date.now=()=>1786010400000;let usage,headers;
  try {const rate_limit={primary_window:{limit_window_seconds:18000, used_percent:130,reset_after_seconds:7260},secondary_window:{limit_window_seconds:604800,used_percent:-4}};
  usage=[['openai',{rate_limit}],['codex',{rate_limit}],['anthropic',{five_hour:{utilization:100,resets_at:'2026-08-06T12:00:00Z'},seven_day:{utilization:10},extra_usage:{is_enabled:true,used_credits:123,monthly_limit:2000,utilization:6.15}}],['xai',{config:{creditUsagePercent:12}}],['xai',{}],['xai',{config:{currentPeriod:{end:'2026-08-13T10:00:00Z'}}}],['openai',{rate_limit,additional_rate_limits:[{limit_name:'GPT',rate_limit}]}],['openai',{rate_limit:{primary_window:{used_percent:25,reset_at:Number.MAX_VALUE}}}]].map(([p,data])=>[p,data,parseUsageSnapshot(p,data).windows]);
  const prefix='anthropic-ratelimit-unified-';
  const rates=values=>Object.fromEntries(Object.entries(values).map(([k,v])=>[prefix+k,v]));
  headers=[{}, {'content-type':'application/json'},
    rates({'5h-utilization':'0.14','5h-reset':String(Date.parse('2026-08-06T12:00:00Z')/1000),'7d-utilization':'0.015','7d-reset':String(Date.parse('2026-08-11T18:00:00Z')/1000)}),
    rates({'5h-utilization':'2','5h-reset':'1e300','7d-utilization':'-1','7d-reset':'-1'}),
    rates({'5h-utilization':'NaN','7d-utilization':'Infinity'}),rates({'5h-utilization':'','7d-utilization':'  '}),
    ...[['allowed','allowed'],['allowed_warning','allowed_warning'],['rejected','allowed'],['rejected','allowed_warning'],...['rejected','disabled','unknown',''].map(s=>['rejected',s])].map(([status,overage])=>rates({status,'overage-status':overage,'5h-utilization':'0.14','7d-utilization':'1','7d_oi-utilization':'0.6'})), {'Anthropic-Ratelimit-Unified-5h-Utilization':'0.12345','anthropic-ratelimit-unified-5h-reset':'1786010400','anthropic-ratelimit-unified-overage-status':'allowed','anthropic-ratelimit-unified-status':'rejected'},{'anthropic-ratelimit-unified-7d-utilization':'1.1'}].map(h=>[h,parseClaudeCodeUsageHeaders(h)?.windows??null]);} finally {Date.now=now;}
  const base={name:'directory',colorKey:'directory',values:{cwd:'/workspace'}};
  const invalid=[{segments:[base]},{segments:[base],style:'capsule'},{segments:[{...base,values:{cwd:'\x1b]2;injected\x07'}}]},{segments:[{...base,colorKey:'__proto__'}]},{segments:[base,base]},{segments:[{...base,values:{cwd:'x'.repeat(8192)}}]},{segments:[{name:'session',colorKey:'session',values:{input:-1,output:0,cacheRead:0,cacheWrite:0,cost:0}}]},{segments:[{...base,values:{cwd:'/workspace',padding:1}}]}].map(d=>{try{return [d,parsePowerlineData(d)]}catch(e){return [d,e.message]}});
  return {config:POWERLINE_CONFIG,cases,age,status,usage,headers,invalid,controller:await collectController(module)};
}
