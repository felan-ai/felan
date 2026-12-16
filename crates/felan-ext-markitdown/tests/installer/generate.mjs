import { offlineEnvironment } from '../../../../migration/tools/offline-environment.mjs';
import { access,mkdir,mkdtemp,readFile,rm,writeFile } from 'node:fs/promises';
const dir=await mkdtemp('/tmp/felan-markitdown-installer-');
async function record(where,bytes) {
  const url=new URL(where,import.meta.url);
  if(process.argv.includes('--write')) await writeFile(url,bytes);
  else if(!Buffer.from(bytes).equals(await readFile(url))) throw Error(`Stale fixture: ${where}`);
}
try {
  Object.assign(process.env, offlineEnvironment(dir));
  for(const [k,v] of Object.entries({ HOME:'home', FELAN_AGENT_DIR:'agent', PI_CODING_AGENT_DIR:'pi', TMPDIR:'tmp' })) { process.env[k]=`${dir}/${v}`; await mkdir(process.env[k]); }
  const entry=new URL('../../../../original/packages/ext-markitdown/dist/installer.js',import.meta.url);
  if(!await access(entry).then(()=>true,()=>false)) console.error('Skipping live installer oracle: built TypeScript package is missing.');
  else {
    const { detectMarkitdown, installManagedMarkitdown }=await import(entry);
    const { joinRuntimePath }=await import(new URL('runtime-path.js',entry));
    const paths=[['C:\\Users\\agent','markitdown/cache','file.md'],['C:/Users/agent','markitdown/cache'],['/session/storage','file.md'],['/','/a/b/'],['\\\\host\\share','a'],['','a\\b']].map(([root,...segments])=>({root,segments,value:joinRuntimePath(root,...segments)}));
    const cases=[]; let probe;
    for (const mode of ['managed','path','windows','obsolete','timeout','bad-probe','install','pip-failure','missing-python','venv-failure','unverified']) {
      const windows=mode==='windows', agent=windows?'C:/Agent':'/agent', session=windows?'C:/Session':'/session';
      const calls=[],status=[],files=new Map();const commands=[];let created=false,installed=false;
      const norm=s=>s.replace(/[0-9a-f]{8}-(?:[0-9a-f]{4}-){3}[0-9a-f]{12}/g,'UUID');
      const success=(stdout='')=>({code:0,killed:false,stdout,stderr:''}); const failure=()=>({code:1,killed:false,stderr:'missing\x00\x1b[34m cli',stdout:''});
      const isInstall=['install','pip-failure','missing-python','venv-failure','unverified'].includes(mode);
      const runtime={cwd:'/work', storage:scope=>{const root=scope==='agent'?agent:session;return {root,mkdir:async(path,o)=>calls.push(['mkdir',scope,path,o.recursive]),writeFile:async(path,v)=>{probe=Buffer.from(v);files.set(path,v);},remove:async path=>files.delete(path),readFile:async(path,o)=>{calls.push(['read',norm(path),o.maxBytes]);return Buffer.from(mode==='bad-probe'?'wrong':'Felan MarkItDown PDF probe');}};},exec:async(cmd,args,options)=>{
        commands.push([cmd,args.map(norm),options.cwd,options.timeout,options.maxOutputBytes]);
        if(mode==='timeout')return {...failure(),killed:true};
        if(args.includes('pip')){installed=mode!=='pip-failure'; return installed?success():failure();}
        if(args[1]==='venv'){created=mode!=='venv-failure';return created?success():failure();}
        if(isInstall && args.length===1 && args[0]==='--version'){return cmd==='python3'&&mode!=='missing-python'||created?success('Python 3.12.4'):failure();}
        const available=(isInstall && installed && mode!=='unverified')||(['managed','windows','bad-probe'].includes(mode)&&cmd!=='markitdown')||(['path','obsolete'].includes(mode)&&cmd==='markitdown');
        if(!available)return failure();
        return success(mode==='obsolete'?'markitdown 0.0.2':'markitdown 0.1.7');
      }};
      const execResults=[]; const exec=runtime.exec; runtime.exec=async (...args)=>{const result=await exec(...args);execResults.push(result);return result;};
      const result=isInstall?await installManagedMarkitdown(runtime,s=>status.push(s)):await detectMarkitdown(runtime);
      cases.push({mode,isInstall,result,commands,execResults,calls,status,remaining:files.size});
    }
    await record('../../src/probe.pdf',probe);
    await record('recorded.json',JSON.stringify({paths,cases},null,2)+'\n');
  }
} catch(e) { if(e.code!=='ERR_MODULE_NOT_FOUND'||!e.message.includes('/dist/')) throw e; console.error('Skipping live installer oracle: built dependency missing.'); }
finally { await rm(dir,{recursive:true,force:true}); }
