import { readFile, writeFile, access } from 'node:fs/promises';
import {pureCases} from './pure-cases.mjs';
import { createHash } from 'node:crypto';
const root = new URL('../../../../', import.meta.url);
const dist = new URL('original/apps/daemon/dist/daemon/', root);
try { await access(new URL('projection.js', dist)); } catch {
  console.error('Skipping projection comparison: the TypeScript daemon dist is missing.'); process.exit(77);
}
const {SessionProjection,projectPiMessage} = await import(new URL('projection.js', dist));
const {boundSnapshot} = await import(new URL('snapshot-bounds.js', dist));
const {toolId,toolName} = await import(new URL('message-sanitize.js',dist));
const engine = JSON.parse(await readFile(new URL('crates/felan-engine/tests/oracle.json',root)));
const hash = v => createHash('sha256').update(JSON.stringify(v)).digest('hex');
const cases=[];
function record(id,initial,steps) {
  const entries = [...initial]; const frames=[]; const products=[]; let receive; let leaf=entries.at(-1)?.id;
  const meta={id,root:id,cwd:'/project',title:'',state:'open',residency:'warm',revision:1,run:{state:'idle'},policy:{effective:'host-default',generation:0},projections:[]};
  const commit=patch=>{Object.assign(meta,patch);meta.revision++;return {value:meta,revisions:{[id]:meta.revision}}};
  const store={owner:{assertCurrent(){}},session:()=>meta,sessionMetadata:()=>meta,project:(_,values)=>{for(const value of values){const key=value.type==='queue'?'queue':'message:'+value.id;meta.projections=meta.projections.filter(r=>r.key!==key);meta.projections.push({key,value});}return commit({})},reconcilePi:(_,{present,absentEntryIds})=>store.project(id,[...present.map(x=>({type:'message',...x,state:'observed'})),...meta.projections.filter(r=>absentEntryIds.includes(r.value.entryId)).map(r=>({...r.value,state:'missing'}))]),advanceTransientRevision:()=>++meta.revision,updateSession:(_,p)=>commit(p),transitionSessionForSafety:(_,state)=>meta.run.state===state?{value:meta,revisions:{}}:commit({run:{...meta.run,state}})};
  let queued=[];const queue= {steer:m=>queued.push(m),followUp:m=>queued.push(m),hasQueuedMessages:()=>queued.length>0,clearSteeringQueue(){},clearFollowUpQueue(){},clearAllQueues(){queued=[];}};
  const session={sessionManager:{getEntries:()=>entries,getSessionId:()=>id,getLeafId:()=>leaf,getBranch:()=>{const branch=[];for(let e=entries.find(x=>x.id===leaf);e;e=entries.find(x=>x.id===e.parentId))branch.unshift(e);return branch;},getSessionName:()=>''},subscribe:fn=>{receive=fn;return ()=>{}},pendingMessageCount:0,agent:queue,isIdle:true,getSteeringMessages:()=>[],getFollowUpMessages:()=>[],getActiveToolNames:()=>[],getAllTools:()=>[],extensionRunner:{getRegisteredCommands:()=>[]},resourceLoader:{getSkills:()=>({skills:[]})},scopedModels:[],modelRuntime:{getAvailableSnapshot:()=>[]},model:{provider:'m1',id:'script'},thinkingLevel:'off'};
  const extras={children:[],processes:[],interactions:[]}; let enabled=true;const binding={sessionId:id,runtime:{session},tools:{provenance:[]}};const create=()=>new SessionProjection({binding,store,commandAvailable:()=>enabled,extras:()=>extras,publish:v=>frames.push(structuredClone(v)),onError:e=>{throw e},coalesceMs:600000});let p=create();
  let last;const origin={kind:'automation',source:'fixture'};p.setOrigin(origin);
  try {for(const step of steps){const [op,x,y]=step;
    if(op==='append'){const row=structuredClone(x);if(row.type==='message' && last && JSON.stringify(last)===JSON.stringify(row.message))row.message=last;entries.push(row);leaf=row.id;}
    else if(op==='event'){const e=structuredClone(x);if(e.type==='agent_start')session.isIdle=false;if(e.type==='agent_settled')session.isIdle=true;if(e.type==='message_start'&&queued.length && JSON.stringify(queued[0])===JSON.stringify(e.message))e.message=queued.shift();if(e.type==='message_end')last=e.message;receive(e);}
    else if(op==='units')receive({type:'message_update',message:{},assistantMessageEvent:{type:y==='thinking'?'thinking_delta':'text_delta',contentIndex:x.index,delta:String.fromCharCode(...x.units)}});
    else if(op==='repeat')receive({type:'message_update',message:{},assistantMessageEvent:{type:'text_delta',contentIndex:x,delta:'x'.repeat(y)}});
    else if(op==='queue')session.agent[x.kind==='follow_up'?'followUp':'steer'](x.message??x);
    else if(op==='reopen'){p.dispose();p=create();}
    else if(op==='origin')p.setOrigin(x);
    else if(op==='held')products.push(p.heldInput()??null);
    else if(op==='hold'){p.beginManualCompaction();p.prepareCompactionInput(x.kind,x.prompt,origin,'request')();}
    else if(op==='restore')products.push(p.queueRestoreResult('request'));
    else if(op==='take')products.push(p.takeCompactionInput()??null);
    else if(op==='discard'){products.push(p.discardCompactionInput());p.endManualCompaction();}
    else if(op==='projector'){binding.projectMessage=(e,m)=>{if(x==='fail')throw Error('fixture');if(x==='identity')return {...m,id:'foreign'};return {...m,customType:'fixture.projected',details:{tokensBefore:e.tokensBefore??0}}}}
    else if(op==='selection'){session.model=x.model;session.thinkingLevel=x.thinking;}
    else if(op==='title')session.sessionManager.getSessionName=()=>x;
    else if(op==='next'){const page=products[x];try{products.push(p.history(page.cursor,meta.revision,y??256))}catch(e){products.push(e.message)}}
    else if(op==='catalog'){session.getAllTools=()=>x.tools;session.getActiveToolNames=()=>x.active;session.extensionRunner.getRegisteredCommands=()=>x.commands;session.resourceLoader.getSkills=()=>({skills:x.skills});session.modelRuntime.getAvailableSnapshot=()=>x.available_models;session.scopedModels=x.scoped_models.map(model=>({model}));session.settingsManager={getEnableSkillCommands:()=>!x.disable_skill_commands};binding.tools.provenance=x.provenance;enabled=y;products.push(p.catalog(),p.skills());}

    else if(op==='refresh')p.refresh();else if(op==='present')p.setPresentation(x);else if(op==='generation')p.setExecutionsGeneration(x);else if(op==='leaf')leaf=x;
    else if(op==='snapshot')products.push(p.snapshot());else if(op==='page')products.push(p.history(undefined,meta.revision,x));else throw Error(op);
  }}finally{p.dispose()}
  cases.push({id,initial,steps,frames,products});
}
for(const session of engine.sessions){let previous=0;
  for(const phase of session.phases){const rows=phase.transcript.trim().split('\n').map(JSON.parse).slice(1);const initial=rows.slice(0,previous);const steps=[];let i=previous;while(i<rows.length && ['model_change','thinking_level_change'].includes(rows[i].type))initial.push(rows[i++]);
    for(const event of phase.events){steps.push(['event',event]);if(event.type==='message_end'||event.type==='entry_appended'){if(!rows[i])throw Error('Missing transcript entry');steps.push(['append',rows[i++]]);}if(event.type==='tool_execution_start')steps.push(['snapshot']);}
    if(i!==rows.length)throw Error('Unconsumed transcript entries');steps.push(['snapshot'],['page',2]);record('case'+cases.length,initial,steps);previous=i;
  }
}
const message=engine.sessions[0].phases[0].events.filter(e=>e.type==='message_end'&&e.message.role==='assistant').at(-1).message;
const start=['event',{type:'message_start',message}];const update=(idx,text,kind='text_delta')=>['event',{type:'message_update',message,assistantMessageEvent:{type:kind,contentIndex:idx,delta:text}}];
record('streams',[],[['event',{type:'agent_start'}],start,['units',{index:0,units:[65,55357]},'assistant'],['units',{index:0,units:[56832,66]},'assistant'],update(0,'C'),['units',{index:1,units:[55357]},'thinking'],['units',{index:1,units:[56832]},'thinking'],['units',{index:2,units:[56320]},'assistant'],...Array.from({length:7},(_,i)=>update(i+3,'!','thinking_delta')),['snapshot'],['event',{type:'message_end',message}],['append',{type:'message',id:'answer',parentId:null,timestamp:'2026-02-01T10:00:00Z',message}],['refresh'],update(0,'late'),['snapshot']]);
record('limits',[],[start,['repeat',0,1048577],update(0,'ignored'),['snapshot']]);
const queued={role:'user',timestamp:0,content:'next'};
record('queue',[],[['event',{type:'agent_start'}],['queue',queued],['refresh'],['event',{type:'message_start',message:queued}],['snapshot'],['event',{type:'compaction_start'}],['refresh'],['event',{type:'compaction_end'}],['generation','f'.repeat(64)],['snapshot']]);
const entry=(id,parentId,message)=>({type:'message',id,parentId,timestamp:'2026-03-01T12:00:00Z',message});
const user=text=>({role:'user',timestamp:0,content:text});
const append=(id,parent,msg)=>['append',entry(id,parent,msg)];
const done=['event',{type:'message_end',message}];
record('surrogates',[],[start,...['assistant','thinking'].flatMap((kind,i)=>[[65,55357],[],[56832,66],[55357],[56835],[97,55296,98]].flatMap(units=>[['units',{index:i,units},kind],['snapshot']])),['units',{index:2,units:[55357]},'assistant'],done,['snapshot'],append('entry',null,message),['snapshot']]);
record('stream-bytes',[],[start,...Array.from({length:3},(_,i)=>['repeat',i,1048576]),['repeat',3,1048572],['units',{index:3,units:[55357]},'assistant'],['units',{index:3,units:[56832]},'assistant'],['snapshot'],update(3,'x'),['repeat',4,1048576],['snapshot'],done,append('entry',null,message),['snapshot']]);
const later={...message,content:[{type:'text',text:'Second'}]};
record('omitted',[],[start,...Array.from({length:8},(_,i)=>update(i,'First')),done,['event',{type:'message_start',message:later}],update(0,'Dropped'),append('first',null,message),['snapshot'],update(0,'Still omitted'),update(1,'Visible'),['snapshot']]);
record('navigation',[],[append('first',null,user('First')),append('second','first',message),['refresh'],['leaf','first'],append('other','first',later),['append',{type:'compaction',id:'summary',parentId:'other',timestamp:'2026-03-01T12:00:00Z',summary:'Summary',firstKeptEntryId:'first',tokensBefore:1024}],['refresh'],append('after','summary',user('After')),['refresh'],['page',2],['next',0],append('new-tail','after',later),['refresh'],['next',0],['leaf','second'],['snapshot'],['next',0],['reopen'],['snapshot']]);
record('decoration',[],[append('first',null,user('First')),['refresh'],['projector','custom'],['page',1],['page',1],['projector','fail'],['page',1],['projector','identity'],['page',1],['origin',{kind:'automation',source:'second'}],append('second','first',user('Changed')),['snapshot']]);
record('deferred-compaction',[],[...Array.from({length:256},(_,i)=>['present',{id:'busy:'+i,kind:'notification',text:'Busy',level:'info'}]),['event',{type:'compaction_start'}],['refresh'],['present',{id:'busy:0',remove:true}],['refresh'],['event',{type:'compaction_end'}],['snapshot']]);
record('manual-queue',[],[['event',{type:'agent_start'}],['queue',user('ordinary')],['held'],['hold',{kind:'steer',prompt:{text:'next',attachments:[{type:'text',text:'extra'}]}}],['hold',{kind:'follow_up',prompt:{text:'later'}}],['held'],['restore'],['take'],['discard'],['snapshot']]);
record('display-recovery',[],[['event',{type:'message_start',message:{...message,usage:undefined}}],['snapshot'],update(0,'Think','thinking_delta'),['snapshot']]);
const readTool={name:'read',parameters:{properties:{path:{type:'string'}}}};
const catalog={tools:[readTool,{name:'',parameters:{}},{name:'x'.repeat(129),parameters:{}}],active:['read'],provenance:[{name:'read',source:'builtin',sourceId:'runtime'}],commands:[{name:'fixture',sourceInfo:{scope:'project',path:'/fixture'}}],skills:[{name:'review',description:'Review',filePath:'/review',sourceInfo:{scope:'project'}}],available_models:[{provider:'m1',id:'reason',name:'Reason',reasoning:true,thinkingLevelMap:{minimal:null,xhigh:'extra'}},{provider:'m1',id:'',name:'bad'}],scoped_models:[],disable_skill_commands:false};
record('catalog',[],[['catalog',catalog,true],['snapshot'],['catalog',{...catalog,active:[],scoped_models:[{provider:'m1',id:'narrow',name:'Narrow',reasoning:false}]},false],['snapshot'],['refresh'],['selection',{model:{provider:'m1',id:'x'.repeat(129)},thinking:'high'}],['snapshot'],['selection',{model:{provider:'m1',id:'next'},thinking:'bad'}],['snapshot'],['selection',{model:{provider:'m1',id:'next'},thinking:'off'}],['title',{}],['snapshot'],['title','Named'],['snapshot']]);
const sample=cases[0].products.at(-2);const bounds=[];for(const budget of [1,2000,5000,8000,20000]){const v=structuredClone(sample);v.tools.push({id:'extra',name:'extra',message:'source',state:'failed',output:'x\\\t😀'.repeat(350),truncated:false});bounds.push({v,budget,expected:boundSnapshot(v,budget)})}
const messages=[];for(const input of [null,17,{},[],'','界'.repeat(60),'normal'])messages.push({input,id:toolId(input),name:toolName(input)});
const raw=[];for(const [mimeType,data]of [['image/png','YQ=='],['image/jpg','data:image/jpeg;base64, YQ=='],['image/png','bogus'],['text/plain','YQ==']]){const e={type:'message',id:'img',parentId:null,timestamp:'2026-08-24T10:00:00.000Z',message:{role:'toolResult',toolCallId:'tool',toolName:'image',content:[{type:'text',text:'out'},{type:'image',mimeType,data}],timestamp:0,details:{x:1},isError:false}};raw.push({e,expected:projectPiMessage(e)})}
const boundedEntry={type:'message',id:'big',parentId:null,timestamp:'2026-01-01T00:00:00Z',message:{role:'assistant',content:[{type:'toolCall',id:'call',name:'tool',arguments:{data:'x'.repeat(4e6)}},{type:'image',mimeType:'image/png',data:'YQ=='}]}};
const pure=await pureCases(new URL('original/', root),(text='done')=>({...message,content:[{type:'text',text}]}));
await writeFile(process.argv[2],JSON.stringify({cases,bounds,messages,raw,pure,big:hash(projectPiMessage(boundedEntry))}));
