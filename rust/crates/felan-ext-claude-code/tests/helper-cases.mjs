import {mkdtemp, mkdir, readFile, rm, writeFile} from 'node:fs/promises';
import {isDeepStrictEqual} from 'node:util';
import assert from 'node:assert/strict';
import {seededHistoryCases} from './history-seeded.mjs';
const dir=await mkdtemp('/tmp/felan-claude-helper-cases-'),cwd=process.cwd();
const replay=process.argv.includes('--replay');
try {
 for(const k of ['HOME','CLAUDE_CONFIG_DIR','FELAN_AGENT_DIR','PI_CODING_AGENT_DIR']){process.env[k]=`${dir}/${k}`;await mkdir(process.env[k]);}process.chdir(dir);
 const pkg=new URL('../../../../packages/ext-claude-code/',import.meta.url);
 const sdk={McpServer:class {handlers=new Map();server={setRequestHandler:(s,h)=>this.handlers.set(s.method,h)};},CallToolRequestSchema:{method:'tools/call'},ListToolsRequestSchema:{method:'tools/list'}};
 let server, prompt;
 if(replay) {
   const {createToolServer}=await import('../helper/mcp-server.mjs');server=tools=>createToolServer(sdk,'custom-tools',tools);
   prompt=await import('../helper/prompt-stream.mjs');
 }else{
   const {setClaudeAgentSdk}=await import(new URL('dist/sdk/runtime.js',pkg));setClaudeAgentSdk(sdk);
   const {createToolServer}=await import(new URL('dist/bridge/mcp-server.js',pkg));server=tools=>createToolServer('custom-tools',tools);
   prompt=await import(new URL('dist/bridge/prompt-stream.js',pkg));
 }
 const trace={};
 async function outcome(name,f){try{trace[name]={result:await f()};}catch(e){trace[name]={error:e.message};}}
 const prop={type:'string',enum:['a','b']}, a={type:'object',properties:{x:prop},required:['x']}, b={type:'object',properties:{y:prop},required:['y']};
 const schemas={nested:{type:'object',properties:{items:{type:'array',items:a},choice:{anyOf:[a,b]},nested:b},required:['items']},any:{...a,anyOf:[a,b]},all:{...a,allOf:[b]},refs:{type:'object',$defs:{a,b},oneOf:[{$ref:'#/$defs/a'},{$ref:'#/$defs/b'}]},bad:{type:'integer'}};
 const tools=Object.entries(schemas).map(([name,inputSchema])=>({name,inputSchema,description:'Tool '+name,handler:async toolCallId=>({content:[{type:'text',text:`${name}:${toolCallId}`}],isError:name==='nested',toolCallId})}));
 for(const tool of tools)await outcome(tool.name,()=>server([tool]).instance.handlers.get('tools/list')({}));
 const handlers=server(tools.slice(0,-1)).instance.handlers;
 for(const [name,id] of [['nested','second'],['any','first'],['nested',null],['unknown','unserved']])await outcome(name+' '+id,()=>handlers.get('tools/call')({params:{name,_meta:{'claudecode/toolUseId':id},arguments:{invalid:true}}}));
 const {makePromptStream,userMessage}=prompt;
 const message=userMessage([{type:'text',text:'input'}],'next');
 const ps=makePromptStream(), it=ps.stream[Symbol.asyncIterator]();let ack=false;
 const first=ps.push(message).then(()=>{ack=true;});trace.first=(await it.next()).value;trace.beforeAck=ack;
 const second=ps.push(userMessage([{type:'text',text:'second'}]));trace.second=(await it.next()).value;await first;trace.afterAck=ack;
 ps.end();trace.ended=(await it.next()).done;await second;await outcome('after-end',()=>ps.push(message));
 const failed=makePromptStream(), f=failed.stream[Symbol.asyncIterator]();const active=outcome('inflight-failure',()=>failed.push(message));await f.next();const queued=outcome('queued-failure',()=>failed.push(message));failed.fail(Error('first failure'));failed.fail(Error('second failure'));await Promise.all([active,queued]);await outcome('late-failure',()=>failed.push(message));
 const abandoned=makePromptStream(),iter=abandoned.stream[Symbol.asyncIterator]();const a1=outcome('abandon',()=>abandoned.push(message));await iter.next();await iter.return();await a1;await outcome('after-abandon',()=>abandoned.push(message));
 trace.history=await seededHistoryCases(dir,replay);
 const target=new URL('helper-cases.json',import.meta.url), data=JSON.stringify(trace,null,2)+'\n';
 if(process.argv.includes('--write'))await writeFile(target,data);
 else {
   const expected=JSON.parse(await readFile(target,'utf8'));
   assert.deepEqual(trace.history,expected.history);
   for(const name of Object.keys(trace.history.attachments)){
     assert.equal(JSON.stringify(trace.history.attachments[name]),JSON.stringify(expected.history.attachments[name]),name);
   }
   if(!isDeepStrictEqual(expected,JSON.parse(data)))throw Error('Helper behavior differs from original');
 }
} finally {process.chdir(cwd);await rm(dir,{recursive:true,force:true});}
