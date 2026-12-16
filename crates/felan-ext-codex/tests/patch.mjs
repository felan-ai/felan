import { mkdir } from 'node:fs/promises';
import { join } from 'node:path';

export async function collectPatches(pkg, record, root){
  const cases=[];
  const casespec=[['*** Add File: nested/new\n+created\n*** Update File: old\n@@\n-before\n+after\n keep\n*** Delete File: delete'],['*** Delete File: old\n*** Add File: old\n+after'],['*** Delete File: old\n*** Add File: other\n+other\n*** Add File: old\n+after'],['*** Update File: old\n*** Move to: dest\n@@\n-before\n+after'],['*** Update File: old\n*** Move to: dest'],['*** Add File: one\n+first\n*** Delete File: missing'],['*** Delete File: missing'],['*** Update File: old\n@@ anchor\n- before\n+fixed\n*** End of File'],['*** Update File: old\n@@\n-before \n+fixed'],['*** Update File: old\n@@\n-missing\n+added'],['*** Add File: @"one"\n+😀'],['*** Add File: old\ninvalid'],['*** Update File: old\n@@'],['*** Begin malformed'],['']];
  casespec.push([casespec[1][0], {write:'old'}], [casespec[3][0], {remove:['old']}], [casespec[3][0],{remove:['old','dest']}]);
  for(const [body,faults] of casespec){let files={old:'before\nkeep\n',delete:'delete\n'};const initial={...files};const runtime={cwd:'/fixture',mkdir:async()=>{},readFile:async p=>{if(!(p in files))throw Object.assign(Error('missing'),{code:'ENOENT'});return new TextEncoder().encode(files[p]);},writeFile:async(p,b,opts)=>{if(p===faults?.write)throw Error('fixture write failed');if(opts?.exclusive&&p in files)throw Error('exists');files[p]=new TextDecoder().decode(b);},remove:async p=>{if(faults?.remove?.includes(p))throw Error('fixture remove failed');delete files[p]}};
    const h={},tools=[];await pkg.default({runtime,config:{},services:{get:()=>undefined},on:(name,fn)=>h[name]=fn,events:{on(){}},registerTool:t=>tools.push(t)});const tool=tools[0];const input=`*** Begin Patch\n${body?body+'\n':''}*** End Patch`;let result,error,reply;
    try{result=await tool.execute('patch',{input});reply=await h.tool_result({toolName:'apply_patch',...result});}catch(e){error=e.message;}
    cases.push({initial,input,faults,result,error,reply,files});
  }
  await record('patch.json',cases);
  await collectConcurrentAdd(record, root);
}

async function collectConcurrentAdd(record, root) {
  const { HostAgentRuntime } = await import('../../../original/packages/agent-core/dist/index.js');
  const { applyPatch } = await import('../../../original/packages/ext-codex/dist/patch.js');
  const cwd = join(root, 'workspace');
  const sessionStorageRoot = join(root, 'session');
  const agentStorageRoot = join(root, 'agent-storage');
  const agentDir = join(root, 'agent');
  await Promise.all([cwd, sessionStorageRoot, agentStorageRoot].map(path => mkdir(path)));
  const host = new HostAgentRuntime(cwd, { sessionStorageRoot, agentStorageRoot, agentDir });
  const writes = [];
  const runtime = {
    cwd,
    mkdir: (path, opts) => host.mkdir(path, opts),
    writeFile: (path, bytes, opts) => {
      writes.push([path, opts?.exclusive ?? false]);
      return host.writeFile(path, bytes, opts);
    },
  };
  const path = 'race.txt';
  const input = `*** Begin Patch\n*** Add File: ${path}\n+winner\n*** End Patch`;
  const results = await Promise.allSettled([applyPatch(runtime, input), applyPatch(runtime, input)]);
  const fulfilled = results.flatMap(result => result.status === 'fulfilled' ? [result.value] : []);
  const rejected = results.filter(result => result.status === 'rejected').length;
  const contents = new TextDecoder().decode(await host.readFile(path));
  await record('concurrent-add.json', { input, path, fulfilled, rejected, writes, contents });
}
