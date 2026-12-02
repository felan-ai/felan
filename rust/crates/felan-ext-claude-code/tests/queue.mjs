import assert from 'node:assert/strict';
import {mkdtemp, mkdir, readFile, rm, writeFile} from 'node:fs/promises';
import {join} from 'node:path';

const dir = await mkdtemp('/tmp/felan-claude-queue-');
const replay = process.argv.includes('--replay');
try {
  process.chdir(dir);
  for (const key of ['HOME','CLAUDE_CONFIG_DIR','FELAN_AGENT_DIR','PI_CODING_AGENT_DIR']) {
    process.env[key]=join(dir,key); await mkdir(process.env[key]);
  }
  delete process.env.CLAUDE_BRIDGE_DEBUG;
  delete process.env.CLAUDE_BRIDGE_RECORD_STREAM;
  const sdk = {
    McpServer: class { handlers=new Map(); server={setRequestHandler:(s,h)=>this.handlers.set(s.method,h)}; },
    CallToolRequestSchema:{method:'tools/call'}, ListToolsRequestSchema:{method:'tools/list'},
  };
  const tools=['alpha','beta','gamma'].map(name=>({name,description:name,parameters:{type:'object',properties:{}}}));
  let create;
  if (replay) {
    const {createToolServer,makeToolMailbox}=await import('../helper/mcp-server.mjs');
    create=()=>{
      const queue=makeToolMailbox();
      const server=createToolServer(sdk,'custom-tools',tools.map(t=>({...t,inputSchema:t.parameters,handler:queue.take})));
      return {server,pending:queue.pending,delivered:queue.delivered,deliver:queue.deliver,release:queue.release};
    };
  } else {
    const {setClaudeAgentSdk}=await import('../../../../packages/ext-claude-code/dist/sdk/runtime.js');
    const {QueryContext}=await import('../../../../packages/ext-claude-code/dist/bridge/query-state.js');
    const {__test}=await import('../../../../packages/ext-claude-code/dist/bridge/index.js');
    setClaudeAgentSdk(sdk);
    create=()=>{
      const c=new QueryContext(); c.turnToolCallIds=['toolu_1','toolu_2','toolu_3'];
      const server=Object.values(__test.buildMcpServers(tools,c))[0];
      return {server,pending:c.pendingToolCalls,delivered:c.pendingResults,deliver:r=>__test.deliverToolResults(c,[r],null,4),release:text=>c.releasePendingToolCalls(text)};
    };
  }
  const target=new URL('./queue.json',import.meta.url), cases={};
  function session() {
    const q=create(), trace=[];
    return {
      trace,
      snapshot(){trace.push({parked:[...q.pending.keys()],queued:[...q.delivered.keys()]});},
      call(n){return q.server.instance.handlers.get('tools/call')({params:{name:tools[n-1].name,_meta:{'claudecode/toolUseId':`toolu_${n}`}}});},
      deliver(n,isError){return q.deliver({toolCallId:`toolu_${n}`,content:[{type:'text',text:`r${n}`}],isError});},
      release:q.release,
    };
  }
  {
    const q=session();
    const one=q.call(1);q.snapshot();await q.deliver(1,false);q.snapshot();q.trace.push(await one);
    await q.deliver(2,true);q.snapshot();q.trace.push(await q.call(2));q.snapshot();cases.mixed=q.trace;
  }
  {
    const q=session();
    const one=q.call(1), two=q.call(2);await q.deliver(1,false);q.trace.push(await one);q.snapshot();
    await q.deliver(3,false);q.snapshot();q.release('Query ended');q.trace.push(await two);q.snapshot();cases.abandoned=q.trace;
  }
  {
    const q=session();
    const three=q.call(3),one=q.call(1),two=q.call(2);q.snapshot();
    for (const n of [2,3,1])await q.deliver(n,false);
    q.trace.push(...await Promise.all([one,two,three]));q.snapshot();cases.parallel=q.trace;
  }
  const data=JSON.stringify(cases,null,2)+'\n';
  if(!replay&&process.argv.includes('--write'))await writeFile(target,data);else assert.equal(data,await readFile(target,'utf8'));
} finally {process.chdir('/tmp');await rm(dir,{recursive:true,force:true});}
