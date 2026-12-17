import { mkdtemp, mkdir, readdir, realpath, symlink, access, rm, writeFile } from 'node:fs/promises';
import { join } from 'node:path';
import { AsyncLocalStorage } from 'node:async_hooks';
import { setTimeout as sleep } from 'node:timers/promises';

const root = await realpath(await mkdtemp('/tmp/felan-bash-oracle-'));
Object.assign(process.env, { HOME: root, TMPDIR: root, FELAN_AGENT_DIR: join(root, 'agent') });
try {
  const { default: extension, BackgroundBashManager, supportsBackgroundBashModel, inspectBackgroundBashRuntime } = await import('../../../original/packages/ext-background-bash/dist/index.js');
  const { HostAgentRuntime } = await import('../../../original/packages/agent-core/dist/host-agent-runtime.js');
  const { getBackgroundBashRoot, isBackgroundBashJobId } = await import('../../../original/packages/ext-background-bash/dist/job-store.js');
  const { normalizeBackgroundCommand } = await import('../../../original/packages/ext-background-bash/dist/command-normalizer.js');
  const data = await import('../../../original/packages/ext-background-bash/dist/data.js');
  const cwd = join(root, 'workspace');
  const session = join(root, 'session');
  await Promise.all([cwd, session, join(root, 'agent')].map(p => mkdir(p)));
  const runtime = new HostAgentRuntime(cwd, { agentStorageRoot: join(root, 'agent'), sessionStorageRoot: session });
  let fault={}, calls=0, writes=0, passive=0;
  const scope=new AsyncLocalStorage();runtime.passive=op=>scope.run(true,op);const count=()=>scope.getStore()?passive++:calls++;
  const baseShell=runtime.shell.bind(runtime);
  runtime.shell=async (cmd,opts)=>{count();if(fault.tail&&cmd.startsWith('tail -c '))return fault.tail;if(fault.groupFailure && /^kill -(TERM|KILL) -[0-9]+$/u.test(cmd))return {code:1,killed:false,stdout:'',stderr:'fixture group failure'};if (fault.probe && cmd.startsWith('missing=')) return fault.probe;const r=await baseShell(cmd,opts);if(fault.omitWaitFlag && r.stdout.startsWith('done\n'))return {...r,stdout:r.stdout.replace(/\n[a-f0-9]{32}:removed\n$/u,''),killed:true,code:143};return r;};
  const baseStorage=runtime.storage('session'); const counted=new Proxy(baseStorage,{ get(target,key){const value=Reflect.get(target,key);if(typeof value!=='function')return value;return (...args)=>{count();if(key==='listFiles'&&fault.query)throw Error('fixture query failed');if(key==='readFile'&&fault.readLog&&args[0].endsWith('output.log'))throw Error('Path escapes storage root');if(key==='writeFile'){writes++;if(fault.file && args[0].endsWith('/'+fault.file) && (!fault.pid || JSON.parse(new TextDecoder().decode(args[1])).pid!==undefined)){const msg=fault.message;fault={};throw Error(msg);}}return value.apply(target,args);};}});
  runtime.storage=()=>counted;
  const handles=new Map(),origTerminals=runtime.terminals;
  const sharedTerminals={async startShell(cmd,opts){const p=await origTerminals.startShell(cmd,opts);handles.set(opts.id,p);return p;},attach:id=>handles.get(id)};
  const jobs = join(getBackgroundBashRoot(session, cwd), 'jobs');
  const manager = new BackgroundBashManager(runtime);
  const messages = [], elements = new Map(), commands = new Map(), tools = new Map(), hooks = new Map();
  const ctx = { cwd, mode: 'print', sessionManager: { getSessionId: () => 'session-1' } };
  const ui = { async present(element, { onAction }) {
    const row = { element, onAction, closed: false }; elements.set(element.kind, row);
    return { async update(element) { row.element = element; }, async close() { row.closed = true; } };
  } };
  let active = ['bash'];
  async function load(config) {hooks.clear();tools.clear();commands.clear();messages.length=0;active=["bash"];await extension({ runtime, ui, config, on: (n, h) => hooks.set(n, h), registerTool: t => tools.set(t.name, t), registerCommand: (n,c) => commands.set(n,c), registerShortcut() {}, sendMessage: (m,o) => messages.push({m,o}), getActiveTools: () => active, setActiveTools: n => active = n });
  await hooks.get('session_start')({}, ctx);}
  const parts = [];
  for await (const part of process.stdin) parts.push(part);
  const input = JSON.parse(Buffer.concat(parts).toString('utf8') || 'null');
  const template = process.argv[2] === 'definitions' && process.argv.includes('--template');
  await load(template ? { foregroundTimeoutSeconds: Number.MAX_SAFE_INTEGER } : process.argv[2] === 'definitions' ? input ?? undefined : undefined);
  const cleanups = [];
  try {
    if (process.argv[2] === 'definitions') {
      const declarations = [...tools.values()].map(({name,label,description,parameters,promptSnippet,promptGuidelines}) => ({name,label,description,parameters,promptSnippet,promptGuidelines}));
      const text = JSON.stringify(declarations, null, 2);
      console.log(template ? text.replaceAll(String(Number.MAX_SAFE_INTEGER), '{timeout}') : text);
    } else {
      const steps = input;
      const results = []; let id, cursor;
      for (const [name,args] of steps) {
        if (args.id === '$id') args.id = id;
        if (args.cursor === '$cursor') args.cursor = cursor;
        try {
          let result;
          switch (name) {
            case '$reload': await hooks.get('session_shutdown')({reason:args.reason??'reload'},ctx);await load(args.config);result=[...tools.keys()];break;
            case '$passive': {const prev=passive;const fg=calls;const end=Date.now()+10000;while(passive===prev && Date.now()<end)await sleep(20);result={polled:passive>prev,active:calls!==fg};break;}
            case '$fault': fault=args; runtime.terminals=fault.shared?sharedTerminals:origTerminals;result=null;break;
            case '$reset': calls=0; writes=0;result=null;break;
            case '$budget': result={withinFive:calls<=5,storageWrites:writes>0};break;
            case '$seed':
              for (const row of args.rows) {
                if (!isBackgroundBashJobId(row.id)) throw Error('Invalid fixture id');
                const dir = join(jobs, row.id); await mkdir(dir,{recursive:true});
                for (const k of ['info','completion','status','meta']) if (row[k]) await writeFile(join(dir,k+'.json'),JSON.stringify({id:row.id,...row[k],...(row[k].cwd==='$cwd' && {cwd})}));
                if ('log' in row) await writeFile(join(dir,'output.log'),row.log);
                if (row.foreignFile) await writeFile(join(dir,'unrelated'),'keep');
                if (row.link) await symlink(cwd,join(dir,'output.log'));
                if (row.marker) { const notices=join(jobs,'..','notices'); await mkdir(notices,{recursive:true}); await writeFile(join(notices,row.id),''); }
              }
              result=null; break;
            case '$remove': if (!isBackgroundBashJobId(args.id)) throw Error('Invalid fixture id');await rm(join(jobs,args.id),{recursive:true});result=null;break;
            case '$screen': result=Object.fromEntries([...elements].map(([k,r])=>[k,r.closed?null:r.element]));break;
            case '$files': result=await readdir(jobs); result.sort(); break;
            case '$get': result=await manager.get(args.id); break;
            case '$list': result=await manager.list(args.status); break;
            case '$sessionStart': await hooks.get('session_start')({},ctx); result=null; break;
            case '$notice': {
              const end=Date.now()+10000; while (!messages.length && Date.now()<end) await sleep(20);
              result=messages.at(-1)??null; break;
            }
            case '$storeNotice': {
              const msg={...messages.at(-1).m,role:'custom'}; await hooks.get('message_end')({message:msg},ctx); await hooks.get('message_start')({},ctx);
              const end=Date.now()+10000; while ((await manager.get(msg.details.job.id)).info.notice==='pending' && Date.now()<end) await sleep(20);
              result=(await manager.get(msg.details.job.id)).info.notice; break;
            }
            case '$open': await commands.get('processes').handler('',ctx); result=elements.get('view').element; break;
            case '$action': {
              const row=elements.get(args.kind); const { element }=row;
              await row.onAction({elementId:element.id,revision:element.revision,outcome:'submit',values:{},...args.request},{requestId:'test',signal:new AbortController().signal});
              if (args.request.actionId==='close') { const end=Date.now()+10000;while(!row.closed && Date.now()<end)await sleep(5); }
              result=Object.fromEntries([...elements].map(([k,r])=>[k,r.closed?null:r.element])); break;
            }
            case '$normalize': result=normalizeBackgroundCommand(args.command); break;
            case '$model': result=supportsBackgroundBashModel(args.model); break;
            case '$probe': result=await inspectBackgroundBashRuntime(args.missing?{}:runtime); break;
            case '$clip': result=data.clipProcessText(args.text,args.max); break;
            case '$chunks': result=data.splitProcessLog(args.text); break;
            case '$viewJob': result=data.processViewJob(args.job); break;
            case '$request': result=data.parseProcessViewRequest(args.request); break;
            case '$viewAction': result=data.parseProcessViewAction(args.action,args.request); break;
            case '$awaitReady': {const end=Date.now()+10000;while(!await access(join(cwd,'ready')).then(()=>true,()=>false)){if(Date.now()>=end)throw Error('ready file not written');await sleep(5);}result=null;break;}
            case '$release': await writeFile(join(cwd,'release'),'');result=null;break;
            case '$cancelRunning': {const c=new AbortController();const running=tools.get('bash').execute('case',args,c.signal,undefined,ctx).then(x=>x,e=>({error:e.message}));const end=Date.now()+10000;while(!await access(join(cwd,'ready')).then(()=>true,()=>false)){if(Date.now()>=end)break;await sleep(5);}c.abort();result=await running;await rm(join(cwd,'ready'),{force:true});break;}
            case '$cancelled': {const c=new AbortController(); c.abort();result=await tools.get('bash').execute('case',args,c.signal,undefined,ctx);break;}
            default:
              result=await tools.get(name).execute('case',args,undefined,undefined,ctx);
              if (result.details.background) {id=result.details.id; cleanups.push(id);}
              cursor=result.details.nextCursor;
          }
          results.push(result);
        } catch (e) { results.push({error:e.message}); }
      }
      console.log(JSON.stringify(results));
    }
  } finally {
    for (const id of cleanups) await manager.stop(id,'SIGKILL').catch(()=>{});
    await hooks.get('session_shutdown')({reason:'shutdown'},ctx);
    for (const p of handles.values()){if((await p.read(0)).running)await p.terminate('SIGKILL');await p.dispose();}
  }
} finally { await rm(root,{recursive:true,force:true}); }
