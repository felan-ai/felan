import { pathToFileURL } from 'node:url';
import { resolve, join } from 'node:path';
import { readFile,writeFile } from 'node:fs/promises';
const [repo,dir]=process.argv.slice(2);
const {createConfiguredProviders}=await import(pathToFileURL(resolve(repo,'original/apps/daemon/dist/daemon/provider-loader.js')));
const {BoundedDaemonLogs}=await import(pathToFileURL(resolve(repo,'original/apps/daemon/dist/daemon/supervisor.js')));
const contract=key=>({id:key.split('@')[0],major:1,key});
const make=(id,extra={})=>({id,provides:[`${id}@1`],scope:'daemon',requires:[],optional:[],...extra});
const cases=[
  [make('test.a',{requires:['test.b@1']}),make('test.b',{optional:['test.missing@1']})],
  [make('test.a',{requires:['test.b@1']})],
  [make('test.a',{optional:['test.b@1']}),make('test.b',{scope:'session'})],
  [make('test.a',{requires:['test.b@1']}),make('test.b',{requires:['test.a@1']})],
  [make('test.a',{requires:['felan.host.maintenance@1']}),make('test.b',{optional:['felan.host.maintenance@1']})],
  [make('test.a',{omit:true}),make('test.b',{requires:['test.a@1']})],
  [make('test.a',{fails:'create'}),make('test.b')].reverse(),
  [make('test.a',{fails:'activate'}),make('test.b')],
  [make('test.a',{fails:'settle'}),make('test.b')],
  [make('test.a',{fails:'dispose'}),make('test.b')],
];
const rows=[];
for(const modules of cases){
  const events=[];const errors=[];const defs=new Map();const take=(d,op)=>{events.push([d.id,op]);if(d.fails===op&&!d.failed){d.failed=true;throw Error(`${op} failed`);}};
  for(const d of modules){const url=`file:///test/${d.id}.js`;defs.set(url,{provides:d.provides.map(contract),scope:d.scope,requires:d.requires.map(contract),optional:d.optional.map(contract),create(c){take(d,'create');for(const dep of d.requires)c.services.get(contract(dep));return {implementations:d.omit?[]:d.provides.map(k=>({contract:contract(k),value:{}})),activate:()=>take(d,'activate'),settle:()=>take(d,'settle'),dispose:()=>take(d,'dispose')};}});}
  const config={version:1,services:modules.map(d=>({id:d.id,major:1,use:d.id})),extensions:[]};
  const attempt=async cb=>{try{return await cb()}catch(e){errors.push(e.message)}};
  const loaded=await attempt(()=>createConfiguredProviders({config,manager:{packageName:'test-manager',version:'1',resolveFrom:'file:///test/manager.js',resolveProvider:s=>`file:///test/${s}.js`},importModule:url=>({default:defs.get(url)})}));
  if(loaded){for(const name of ['activate','activate','settle','settle','dispose','dispose'])await attempt(()=>name==='settle'?loaded.settle('drain'):loaded[name]());}
  rows.push({modules,events,errors});
}
const owner={assertCurrent(){},target:{runtimeDirectory:dir,principal:String(process.getuid())}};await writeFile(join(dir,'stdout.log'),'start'.repeat(50),{mode:0o600});const logs=new BoundedDaemonLogs(owner,128);const initial=logs.read('stdout');const lines=['a\tb\u0000\u001b\n','🍂'.repeat(44)+'\u007f'];for(const line of lines)logs.write('stdout',line);const tail=logs.read('stdout');logs.close();const bytes=(await readFile(join(dir,'stdout.log'))).toString('hex');console.log(JSON.stringify({rows,initial,lines,tail,bytes}));
