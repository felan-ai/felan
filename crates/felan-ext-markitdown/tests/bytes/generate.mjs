import { offlineEnvironment } from '../../../../migration/tools/offline-environment.mjs';
import { access, mkdir, mkdtemp, readFile, rm, writeFile } from 'node:fs/promises';

const dir = await mkdtemp('/tmp/felan-markitdown-bytes-');
try {
  Object.assign(process.env, offlineEnvironment(dir));
  for (const [k,v] of Object.entries({ HOME:'home', FELAN_AGENT_DIR:'agent', PI_CODING_AGENT_DIR:'pi', TMPDIR:'tmp' })) {
    process.env[k] = `${dir}/${v}`;
    await mkdir(process.env[k]);
  }
  const entry = new URL('../../../../original/packages/ext-markitdown/dist/index.js', import.meta.url);
  if (!await access(entry).then(()=>true,()=>false)) {
    console.error('Skipping live MarkItDown bytes oracle: the built TypeScript package is missing.');
  } else {
    const { convertPdfBytes, getDocumentExtension, isMarkitdownDocument } = await import(entry);
    const paths = ['/workspace/report.DOCX','C:\\workspace\\report.PPTX','/workspace/archive.tar.gz','.xls','/workspace.dot/file',...['pdf','docx','pptx','ppt','xlsx','xls','rtf','epub','msg','doc','txt','html','jpg','jpeg','png','bmp','tiff','tif','gif','webp','json','zip','wav','mp3'].map(ext=>`report.${ext}`)];
    const result = { paths: paths.map(path=>({path, extension:getDocumentExtension(path),allowed:isMarkitdownDocument(path)})), bytes:[] };
    for (const [version, output] of [
      ['0.1.7',[...Buffer.from('\ufeff\0 hello\r\nworld\x1b[34m!\x1b[0m\r\u0085\u009f\x7f\u2029')]],
      ['0.1.8',[0xff,0xff,9,65,66,32]],
      ['0.1.7',[...Buffer.from(' 🐈\rline two\u00a0\n')]],
    ]) {
      const files = new Map(), storage = {root:'/session', mkdir:async()=>{}, writeFile:async(k,v)=>files.set('/session/'+k,v), remove:async(k)=>files.delete('/session/'+k)};
      const runtime = {cwd:'/workspace', storage:()=>storage, readFile:async p=>{if(!files.has(p)) throw Error('missing'); return files.get(p);},exec:async (c,args)=>{if(c!=='fake') throw Error(c); files.set(args[1],Uint8Array.from(output)); return {code:0,killed:false,stdout:'',stderr:''};}};
      const bytes=Uint8Array.from(Buffer.from('%PDF-1.7\nversioned'));
      const converted=await convertPdfBytes(runtime,{command:'fake',args:[],source:'path',version},bytes);
      result.bytes.push({ version, source:[...bytes], output, cachePath:converted.cachePath, markdown:converted.markdown });
    }
    const file = new URL('./recorded.json',import.meta.url), data=JSON.stringify(result,null,2)+'\n';
    if(process.argv.includes('--write')) await writeFile(file,data);
    else if(await readFile(file,'utf8')!==data) throw Error('Stale MarkItDown bytes fixture');
  }
} catch(e) {
  if(e.code !== 'ERR_MODULE_NOT_FOUND' || !e.message.includes('/dist/')) throw e;
  console.error('Skipping live MarkItDown bytes oracle: a built TypeScript dependency is missing.');
} finally { await rm(dir,{recursive:true,force:true}); }
