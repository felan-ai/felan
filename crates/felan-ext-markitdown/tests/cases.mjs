const text=(s)=>Buffer.from(s), pdf='%PDF-1.7\nreport';
const ok=(stdout='')=>({code:0,killed:false,stdout,stderr:''});
const bad=()=>({code:127,killed:false,stdout:'',stderr:'unavailable'});
const norm=s=>s.replace(/[0-9a-f]{8}-(?:[0-9a-f]{4}-){3}[0-9a-f]{12}/g,'UUID');
export async function collect(module) {
  const {default:extension, MARKITDOWN_PDF_EVENT,setActiveMarkitdownEnabled}=module;
  const cases=[];
  for(const [name,path,source] of [
    ['parallel-reads','shared.pdf',pdf],['parallel-read-cancel','shared.pdf',pdf],['parallel-read-probe','shared.pdf',pdf],['parallel-read-shutdown','shared.pdf',pdf],['provider-read-success','x.pdf',pdf],['provider-read-denied','x.pdf',pdf],['provider-read-office','x.docx','office'],['provider-read-cancelled','x.pdf',pdf],['provider-read-abort-event','skip.txt','x'],['external-setup','x.pdf',pdf],['parallel-read-event','shared.pdf',pdf],['malformed-event','skip.txt','x'],['oversize-event','skip.txt','x'],
    ['provider-join','skip.txt','x'],['provider-reject','skip.txt','x'],['cancel-queued','skip.txt','x'],['cancel-shutdown','skip.txt','x'],['parallel','skip.txt','x'],['office','/work/<notes>&.DOCX','office'],['pdf','book.pdf',pdf],['missing','x.pdf',pdf],['office-missing','x.msg','x'],['absent','absent.pdf',null],['ignored','foo.PNG','x'],['disabled','x.pdf',pdf],['not-read','x.pdf',pdf],['invalid','x.pdf','ordinary'],['renamed','x.xlsx',pdf],['image','x.pptx','GIF89a'],['failed','x.pdf',pdf],['timeout','x.xls','x'],['empty','x.epub','x'],['output-limit','x.rtf','x'],['input-limit','x.rtf','x'],['provider-ok','x.txt','x'],['provider-cancelled','x.txt','x'],['provider-unavailable','x.txt','x'],['provider-failure','x.txt','x'],['read-error','x.ppt','x'],['no-text','x.pptx','x']]){
    const files=new Map(source===null?[]:[[path,text(source)]]),commands=[],notices=[],installs=[],reports=[];let available=!['missing','office-missing','provider-ok','external-setup','parallel-read-probe'].includes(name)&&!name.startsWith('provider-read-');
    const read=async p=>{if(!files.has(p))throw Error('missing');if((name==='input-limit'&&p===path)||(name==='output-limit'&&p.includes('/staging/')&&p.endsWith('.md')))throw Error('limit');return files.get(p)};
    let release;const done=new Promise(r=>release=r);let entered;const started=new Promise(resolve=>entered=resolve);
    const runtime={cwd:'/work',storage:scope=>({root:'/'+scope,mkdir:async()=>{},writeFile:async(p,v)=>files.set('/'+scope+'/'+p,v),remove:async p=>files.delete('/'+scope+'/'+p),readFile:async p=>read('/'+scope+'/'+p)}),readFile:read,exec:async(cmd,args,opts)=>{
      commands.push([cmd,args.map(norm),opts.cwd,opts.timeout,opts.maxOutputBytes,!!opts.signal]);
      if(name==='parallel-read-probe'&&commands.length===1){entered();await done;}
      if(cmd!=='markitdown'||!available)return bad();if(args.includes('--version'))return ok('MarkItDown 0.1.7');const [,out,input]=args;if(!files.has(input))throw Error('missing staging');
      if(out.includes('/staging/')&&name.startsWith('parallel-read')){
        entered();
        if(name==='parallel-read-shutdown'){
          await new Promise(resolve=>opts.signal.addEventListener('abort',resolve,{once:true}));
          return bad();
        }
        await done;
      }
      if(out.includes('/staging/')&&name.startsWith('cancel-')){entered();await new Promise(resolve=>opts.signal.addEventListener('abort',resolve,{once:true}));return bad();}
      if(out.includes('/probe/'))files.set(out,text('Felan MarkItDown PDF probe'));else if(name==='failed')return {code:9,killed:false,stderr:'bad\x1b[31m converter',stdout:''};else if(name==='timeout')return {...bad(),killed:true};else files.set(out,text(name==='empty'?'\r\n':'converted \x1b[31mmarkdown\r\n'));
      return ok();}};
    const execResults=[]; const exec=runtime.exec; runtime.exec=async (...args)=>{const r=await exec(...args);execResults.push(r);return r;};
    const cap=[],hooks={},events={},cmds={};const dep=name.startsWith('provider-')?{install:async({id},o)=>{installs.push([id,!!o.signal]);if(name==='provider-join'||name==='provider-reject'){entered();await done;if(!o.signal.aborted)throw Error('missing cancellation');if(name==='provider-reject')throw new DOMException('Cancelled by host.','AbortError');return {status:'cancelled',message:'Cancelled by host.'}}if(name==='provider-failure'&&installs.length===1)throw Error('Provider failed');if(name==='provider-ok'||name==='provider-read-success'){available=true;return {status:'installed'}}if(name==='provider-read-abort-event'&&installs.length===1){entered();await new Promise(resolve=>o.signal.addEventListener('abort',resolve,{once:true}));return {status:'cancelled',message:'Caller cancelled.'}}if(name.startsWith('provider-read-'))return {status:name==='provider-read-cancelled'?'cancelled':'unavailable',message:' No\x1b[34m setup\u0007\t permitted. '};return {status:name==='provider-failure'?'cancelled':name.slice(9),message:'Host denied setup.'}}}:undefined;
    extension({runtime,registerCapability:c=>cap.push(c),services:{get:()=>dep},ui:{notify:async v=>notices.push(v)},savings:{report:async m=>reports.push(m)},events:{on:(n,h)=>events[n]=h},on:(n,h)=>hooks[n]=h,registerCommand:(n,c)=>cmds[n]=c});
    if(name==='disabled')setActiveMarkitdownEnabled(runtime,false);
    const ctx={model:{provider:'test',id:'document-model'}};const replies=[];
    let overlap;
    if(name.startsWith('parallel-read')){
      const read=async (id, signal)=>{const input={path};try{const result=await hooks.tool_call({toolName:'read',toolCallId:id,input},{...ctx,signal});return {result:result??null,path:input.path}}catch(e){return {error:e.message,path:input.path}}};
      const first=read('overlap-1');await started;
      const caller=new AbortController();
      const second=name==='parallel-read-event'?request(text(pdf),caller.signal):read('overlap-2',caller.signal);
      if(name==='parallel-read-cancel') { await Promise.resolve(); caller.abort(); await second; }
      if(name==='parallel-read-shutdown') await hooks.session_shutdown();
      release();overlap=await Promise.all([first,second]);
    }
    for(let i=0;i<(name==='parallel-read-shutdown'?0:2);i++){
      if(name==='external-setup'&&i===1)available=true;
      const toolName=name==='not-read'?'write':'read',toolCallId='call-'+i;const input={path,offset:4,limit:8};const result=await hooks.tool_call({toolName,toolCallId,input},ctx);
      const after={...input};const content=name==='no-text'?[{type:'image',data:'AA',mimeType:'image/png'}]:[{type:'text',text:'intro'},{type:'text',text:'result'}];
      const end=await hooks.tool_result({toolName,toolCallId,input,content,isError:name==='read-error'},ctx);
      replies.push({result:result??null,after,end:end??null,original:input.path});
    }
    function request(bytes,signal){let result,claimed=false;
      const job={version:1,bytes,signal,claim:()=>{if(claimed)return false;claimed=true;return true},respond:r=>result=r};events[MARKITDOWN_PDF_EVENT](job);events[MARKITDOWN_PDF_EVENT](job);
      return result.then(value=>({value}),e=>({error:norm(e.message)}));
    }
    let extra=null;
    const first=new AbortController(), second=new AbortController();const bytes=name==='oversize-event'?Buffer.alloc(module.MAX_MARKITDOWN_INPUT_BYTES+1):text(name==='invalid'?'bad':name==='malformed-event'?'%PDF-invalid':pdf);
    const work=request(bytes,first.signal);bytes.fill(0);
    if(name==='provider-read-abort-event'){await started;first.abort();}
    if(name.startsWith('cancel-')){await started;const queued=request(text(pdf+' queued'),second.signal);second.abort();extra=await queued;if(name==='cancel-shutdown')await hooks.session_shutdown();else first.abort();}
    if(name==='parallel'){extra=await request(text(pdf),second.signal);}
    const eventReply=await work;
    const commandErrors=[];if(name==='provider-join'||name==='provider-reject'){const caller=new AbortController();const installing=cmds.markitdown.handler('install',{signal:caller.signal});await started;await cmds.markitdown.handler('install',ctx);caller.abort();const stopping=hooks.session_shutdown();release();await installing;await stopping;}
    for(const arg of (name==='provider-failure'?['unknown',' INSTALL ','install','']:['unknown',' INSTALL ',''])){try{await cmds.markitdown.handler(arg,ctx);commandErrors.push(null);}catch(e){commandErrors.push(e.message)}}
    await hooks.session_shutdown();
    cases.push({name,path,source,extra,...(overlap?{overlap}:{}),registration:{cap,hooks:Object.keys(hooks),events:Object.keys(events),commands:Object.entries(cmds).map(([name,c])=>[name,c.description]),optional:extension.serviceRequirements.optional.map(k=>[k.id,k.major])},replies,eventReply,commands,execResults,notices,installs,reports,commandErrors,cache:[...files.entries()].filter(([k])=>k.startsWith('/session/')).map(([k,v])=>[k,v.toString?Buffer.from(v).toString():v])});
  }return cases;
}
