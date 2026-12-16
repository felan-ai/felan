import { AsyncLocalStorage } from 'node:async_hooks';
import { createHash } from 'node:crypto';
import { readFileSync, writeFileSync, existsSync } from 'node:fs';
import { join } from 'node:path';
import { stripTypeScriptTypes } from 'node:module';
import { expect, vi } from '../../../../original/node_modules/vitest/dist/index.js';
const root=new URL('../../../../original/',import.meta.url), output=process.argv[2];
const backend=new URL('apps/daemon/dist/session-history.js',root);
if(!existsSync(backend)){console.error('Skipping history comparison: the TypeScript daemon dist is missing.');process.exit(77)}
const {createSessionHistoryBackend:original}=await import(backend);
const {SESSION_HISTORY_LIMITS}=await import(new URL('packages/agent-core/dist/index.js',root));
const digest=v=>createHash('sha256').update(v).digest('hex');
const tests=[], cases=[], context=new AsyncLocalStorage(); let current;
function it(name,fn){tests.push([name,fn])}it.each=rows=>(name,fn)=>rows.forEach((v,i)=>it(`${name} [${i}]`,()=>fn(v)));
function createSessionHistoryBackend(o){const id=current.backends.push({current:o.current,project:o.project})-1;const inputs={...o};
  inputs.generation=()=>{const v=o.generation();context.getStore().io.push({op:'generation',value:v});return v};
  for(const name of ['read','refresh','inventory'])inputs[name]=async(...args)=>{const entry={op:name};if(name!=='inventory')entry.source=args[0];if(name==='read')entry.maxBytes=args[1].maxBytes;context.getStore().io.push(entry);try {const v=await o[name](...args);entry.abort=args.at(-1)?.signal?.aborted||false;if(name==='read'){const h=digest(v);if(!existsSync(join(output,h)))writeFileSync(join(output,h),v);entry.value=h;}else entry.value=structuredClone(v);return v;}catch(e){entry.error=e.code??'inaccessible';throw e}};
  const b=original(inputs);const wrapper={current:b.current};for(const op of ['list','history','checkpoint'])wrapper[op]=async(target,options={})=>{const call={id,op,target,options:{...options,signal:undefined},aborted:options.signal?.aborted||false,io:[]};current.calls.push(call);return context.run(call,async()=>{try{const result=await b[op](target,options);call.cursor=result.nextCursor;const normalized={...result};delete normalized.nextCursor;call.digest=digest(JSON.stringify(normalized));return result;}catch(e){call.error=e.name==='AbortError'?'abort':e.code;throw e;}})};return Object.freeze(wrapper);
}
globalThis.historyTestBindings={describe:(_,f)=>f(),it,expect,vi,createSessionHistoryBackend,SESSION_HISTORY_LIMITS};
const ts=readFileSync(new URL('apps/daemon/test/session-history.test.ts',root),'utf8');const js=stripTypeScriptTypes(ts,{mode:'transform'}).replace(/^import .* from '(?:vitest|@felan-ai\/agent-core|\.\.\/src\/session-history.js)';$/gm,'');
await import('data:text/javascript;base64,'+Buffer.from(`const {describe,it,expect,vi,createSessionHistoryBackend,SESSION_HISTORY_LIMITS}=globalThis.historyTestBindings;\n${js}`).toString('base64'));
for(const [name,test] of tests){current={name,backends:[],calls:[]};await test();cases.push(current)}writeFileSync(join(output,'history.json'),JSON.stringify(cases));
