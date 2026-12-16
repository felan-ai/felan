import { existsSync } from 'node:fs';
const pi = new URL('../../../original/packages/agent-core/node_modules/@earendil-works/',import.meta.url);
const modules=['pi-coding-agent/dist/core/nested-tool-calls.js','pi-agent-core/dist/agent-loop.js'].map(path=>new URL(path,pi));
if(!modules.every(url=>existsSync(url))){console.log('SKIP: Pi dist missing');process.exit(0);}
const [{NestedToolCallRunner},{runToolCall}]=await Promise.all(modules.map(url=>import(url)));
Object.defineProperty(performance,'now',{value:()=>8});
const events=[],hooks=[];
const tools=[{name:'child',description:'Probe',parameters:{type:'object',properties:{word:{type:'string'}}},
  execute:async (_id,args,_signal,update)=>{
    update({content:[]});
    return {content:[{type:'text',text:args.word}],details:{}};
  }
}];
const runner=new NestedToolCallRunner({
  getTools:()=>tools,isSequential:()=>false,emit:ev=>{events.push(structuredClone(ev))},
  runToolCall:(call,parent,signal,onUpdate)=>runToolCall(call,{
    tools,assistantMessage:{role:'assistant',content:[call]},context:{messages:[],tools},signal,onUpdate,
    beforeToolCall:({args})=>{hooks.push(['before',parent,args.word]);args.word='mutated';},
    afterToolCall:({args})=>{hooks.push(['after',parent,args.word]);},
  }),
});
const results=[];
for(const name of ['child','missing'])results.push(await runner.execute('parent',name,{word:'original'}));
console.log(JSON.stringify({events,hooks,results,nestedCalls:runner.takeRecord('parent').calls}));
