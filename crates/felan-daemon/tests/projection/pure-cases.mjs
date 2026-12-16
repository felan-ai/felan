import {readFileSync} from 'node:fs';
import {stripTypeScriptTypes} from 'node:module';
import {createHash} from 'node:crypto';
import {expect,vi} from '../../../../original/node_modules/vitest/dist/index.js';

export async function pureCases(root,assistant){
  const protocol=await import(new URL('packages/session-protocol/dist/index.js',root));
  const projection=await import(new URL('apps/daemon/dist/daemon/projection.js',root));
  const sanitize=await import(new URL('apps/daemon/dist/daemon/message-sanitize.js',root));
  const bounds=await import(new URL('apps/daemon/dist/daemon/snapshot-bounds.js',root));
  const result={messages:[],bounds:[]}, tests=[];
  const describe=(_,body)=>body(), it=(name,body)=>tests.push({name,body});
  const inactive=()=>{}; inactive.each=()=>inactive;
  describe.skipIf=b=>b?inactive:describe;it.runIf=b=>b?it:inactive;it.skipIf=b=>b?inactive:it;
  it.each=rows=>(name,body)=>rows.forEach(x=>it(name,()=>body(x)));
  function projectPiMessage(e,...args){const expected=projection.projectPiMessage(e,...args);let input=e;
    if(e.message?.content?.some?.(p=>p.arguments?.cycle)||e.message?.details?.cycle){const m={...e.message};if(m.details)m.details=sanitize.plainJson(m.details);m.content=m.content.map(p=>p.arguments?{...p,arguments:sanitize.plainJson(p.arguments)}:p);input={...e,message:m};}
    result.messages.push({e:input,id:args[0]??e.id,expected});return expected;
  }
  function boundSnapshot(v,budget=bounds.SNAPSHOT_BYTE_BUDGET){const call={v,budget};result.bounds.push(call);
    try{const expected=bounds.boundSnapshot(v,budget);call.digest=createHash('sha256').update(JSON.stringify(expected)).digest('hex');return expected}catch(e){call.error=e.message;throw e;}
  }
  globalThis.projectionTestBindings={...protocol,...bounds,...sanitize,projectPiMessage,boundSnapshot,describe,it,expect,vi,afterEach:inactive,supported:false,assistant};
  for(const name of ['daemon-projection','daemon-snapshot-bounds','daemon-projection-sanitize','daemon-transcript-projection']){
    const ts=readFileSync(new URL(`apps/daemon/test/${name}.test.ts`,root),'utf8');const js=stripTypeScriptTypes(ts,{mode:'transform'}).replace(/^import .* from .*;$/gm,'');
    const bindings=Object.keys(globalThis.projectionTestBindings).filter(k=>k!=='default');
    await import('data:text/javascript;base64,'+Buffer.from(`const {${bindings}}=globalThis.projectionTestBindings;\n${js}`).toString('base64'));
  }
  for(const t of tests)await t.body();return result;
}
