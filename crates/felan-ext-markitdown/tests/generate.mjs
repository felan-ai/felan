import { offlineEnvironment } from '../../../migration/tools/offline-environment.mjs';
import { access,mkdir,mkdtemp,readFile,rm,writeFile } from 'node:fs/promises';
import { collect } from './cases.mjs';
const dir=await mkdtemp('/tmp/felan-markitdown-oracle-');
try {
  Object.assign(process.env, offlineEnvironment(dir));
  for(const [k,v] of Object.entries({ HOME:'home', FELAN_AGENT_DIR:'agent', PI_CODING_AGENT_DIR:'pi', TMPDIR:'tmp' })) { process.env[k]=`${dir}/${v}`;await mkdir(process.env[k]); }
  const entry=new URL('../../../original/packages/ext-markitdown/dist/index.js',import.meta.url);
  if(!await access(entry).then(()=>true,()=>false)) console.error('Skipping live MarkItDown oracle: built package missing.');
  else {const cases=await collect(await import(entry));const file=new URL('recorded.jsonl',import.meta.url),data=cases.map(x=>JSON.stringify(x)).join('\n')+'\n';if(process.argv.includes('--write'))await writeFile(file,data);else if(await readFile(file,'utf8')!==data)throw Error('Stale MarkItDown cases');}
} catch(e){if(e.code!=='ERR_MODULE_NOT_FOUND'||!e.message.includes('/dist/'))throw e;console.error('Skipping live MarkItDown oracle: built dependency missing.');}finally{await rm(dir,{recursive:true,force:true})}
